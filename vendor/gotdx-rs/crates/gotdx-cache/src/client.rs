use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use gotdx_client::Client;
use redis::aio::ConnectionManager;
use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio::sync::Mutex;

use crate::breaker::Breaker;
use crate::kv::EMPTY_FAIL;
use crate::ts::{decode_item, live_value, score_of, ts_key, TimeSeriesItem};
use gotdx_client::block::{parse_block_flat, parse_block_groups, BlockFlatItem, BlockGroup};

/// Cache-layer errors.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("redis: {0}")]
    Redis(String),
    #[error("source: {0}")]
    Source(#[from] gotdx_client::Error),
    #[error("codec: {0}")]
    Codec(String),
    #[error("circuit open")]
    CircuitOpen,
}

pub type Result<T> = std::result::Result<T, Error>;

/// Cache options.
#[derive(Debug, Clone)]
pub struct CacheOptions {
    pub key_prefix: String,
    pub empty_ttl: Duration,
    pub lock_timeout: Duration,
    pub live_ttl: Duration,
    pub circuit_fail_threshold: u32,
    pub circuit_open_timeout: Duration,
}

impl Default for CacheOptions {
    fn default() -> Self {
        Self {
            key_prefix: "gotdx".to_string(),
            empty_ttl: Duration::from_secs(5),
            lock_timeout: Duration::from_secs(5),
            live_ttl: Duration::from_secs(3600),
            circuit_fail_threshold: 5,
            circuit_open_timeout: Duration::from_secs(10),
        }
    }
}

/// Atomic cache statistics.
#[derive(Debug, Default)]
pub struct CacheStats {
    pub hits: AtomicU64,
    pub empty_hits: AtomicU64,
    pub fetches: AtomicU64,
    pub source_errors: AtomicU64,
    pub circuit_rejects: AtomicU64,
}

#[derive(Debug, Clone, Copy)]
pub struct StatsSnapshot {
    pub hits: u64,
    pub empty_hits: u64,
    pub fetches: u64,
    pub source_errors: u64,
    pub circuit_rejects: u64,
}

/// Redis-backed cache client.
pub struct CacheClient {
    conn: ConnectionManager,
    source: Client,
    options: CacheOptions,
    stats: CacheStats,
    breaker: Breaker,
    lock_guard: Mutex<()>,
}

impl CacheClient {
    pub async fn new(redis_url: &str, source: Client) -> Result<Self> {
        let client = redis::Client::open(redis_url).map_err(|err| Error::Redis(err.to_string()))?;
        let conn = client
            .get_connection_manager()
            .await
            .map_err(|err| Error::Redis(err.to_string()))?;
        Ok(Self::from_connection(conn, source))
    }

    pub fn from_connection(conn: ConnectionManager, source: Client) -> Self {
        Self {
            conn,
            source,
            options: CacheOptions::default(),
            stats: CacheStats::default(),
            breaker: Breaker::new(
                CacheOptions::default().circuit_fail_threshold,
                CacheOptions::default().circuit_open_timeout,
            ),
            lock_guard: Mutex::new(()),
        }
    }

    pub fn with_options(mut self, options: CacheOptions) -> Self {
        self.breaker = Breaker::new(options.circuit_fail_threshold, options.circuit_open_timeout);
        self.options = options;
        self
    }

    pub fn options(&self) -> &CacheOptions {
        &self.options
    }

    pub fn source(&self) -> &Client {
        &self.source
    }

    pub fn stats(&self) -> StatsSnapshot {
        StatsSnapshot {
            hits: self.stats.hits.load(Ordering::Relaxed),
            empty_hits: self.stats.empty_hits.load(Ordering::Relaxed),
            fetches: self.stats.fetches.load(Ordering::Relaxed),
            source_errors: self.stats.source_errors.load(Ordering::Relaxed),
            circuit_rejects: self.stats.circuit_rejects.load(Ordering::Relaxed),
        }
    }

    pub async fn get_kv_bytes(&self, key: &str) -> Option<Vec<u8>> {
        let mut conn = self.conn.clone();
        let raw: Option<Vec<u8>> = redis::cmd("GET")
            .arg(key)
            .query_async(&mut conn)
            .await
            .ok()
            .flatten();
        let raw = raw?;
        if raw == EMPTY_FAIL.as_bytes() || raw == b"ok" {
            self.stats.empty_hits.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        self.stats.hits.fetch_add(1, Ordering::Relaxed);
        Some(raw)
    }

    pub async fn set_kv_bytes(&self, key: &str, value: &[u8], ttl: Duration) -> Result<()> {
        let mut conn = self.conn.clone();
        let seconds = ttl.as_secs().max(1);
        redis::cmd("SET")
            .arg(key)
            .arg(value)
            .arg("EX")
            .arg(seconds)
            .query_async::<()>(&mut conn)
            .await
            .map_err(|err| Error::Redis(err.to_string()))
    }

    pub async fn get_kv<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let raw = self.get_kv_bytes(key).await?;
        rmp_serde::from_slice(&raw).ok()
    }

    pub async fn set_kv<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        let raw = rmp_serde::to_vec(value).map_err(|err| Error::Codec(err.to_string()))?;
        // Value cache has no size cap and is stored until eviction.
        self.set_kv_bytes(key, &raw, Duration::from_secs(86_400))
            .await
    }

    async fn set_empty(&self, key: &str, failed: bool) -> Result<()> {
        let marker: &[u8] = if failed { EMPTY_FAIL.as_bytes() } else { b"ok" };
        self.set_kv_bytes(key, marker, self.options.empty_ttl).await
    }

    /// Cache-aside fetch with a simple in-process lock and source breaker.
    pub async fn fetch_or_load<T, F, Fut>(&self, key: &str, fetch: F) -> Result<T>
    where
        T: Serialize + DeserializeOwned,
        F: FnOnce() -> Fut,
        Fut: Future<Output = gotdx_client::Result<T>>,
    {
        if let Some(value) = self.get_kv::<T>(key).await {
            return Ok(value);
        }
        if !self.breaker.before().await {
            self.stats.circuit_rejects.fetch_add(1, Ordering::Relaxed);
            return Err(Error::CircuitOpen);
        }
        let _guard = self.lock_guard.lock().await;
        if let Some(value) = self.get_kv::<T>(key).await {
            return Ok(value);
        }
        self.stats.fetches.fetch_add(1, Ordering::Relaxed);
        match fetch().await {
            Ok(value) => {
                self.breaker.success().await;
                self.set_kv(key, &value).await?;
                Ok(value)
            }
            Err(err) => {
                self.stats.source_errors.fetch_add(1, Ordering::Relaxed);
                self.breaker.failure().await;
                self.set_empty(key, true).await.ok();
                Err(err.into())
            }
        }
    }

    pub async fn stock_count(&self, market: u8) -> Result<u16> {
        let key = format!("{}:kv:stock_count:{market}", self.options.key_prefix);
        self.fetch_or_load(&key, || async { self.source.stock_count(market).await })
            .await
    }

    pub async fn stock_quotes_detail(
        &self,
        markets: &[u8],
        codes: &[&str],
    ) -> Result<Vec<gotdx_client::proto::protocols::SecurityQuote>> {
        let key = format!(
            "{}:kv:stock_quotes_detail:{}:{}",
            self.options.key_prefix,
            markets
                .iter()
                .map(u8::to_string)
                .collect::<Vec<_>>()
                .join(","),
            codes.join(",")
        );
        self.fetch_or_load(&key, || async {
            self.source.stock_quotes_detail(markets, codes).await
        })
        .await
    }

    /// Cached K-line query. Stores fetched bars by timestamp and returns the
    /// requested window in ascending time order.
    #[allow(clippy::too_many_arguments)]
    pub async fn stock_kline(
        &self,
        category: u16,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
        times: u16,
        adjust: u16,
    ) -> Result<Vec<gotdx_client::proto::protocols::SecurityBar>> {
        let key = ts_key(
            &self.options.key_prefix,
            &format!("stock_kline:{category}:{market}:{code}:{times}:{adjust}"),
        );
        if let Some(window) = self.read_ts_window(&key, start, count).await? {
            if !window.is_empty() {
                return Ok(window);
            }
        }
        let bars = self
            .source
            .stock_kline(category, market, code, start, count, times, adjust)
            .await?;
        self.store_ts(&key, &bars).await?;
        Ok(bars)
    }

    pub async fn get_index_bars(
        &self,
        category: u16,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
    ) -> Result<Vec<gotdx_client::proto::protocols::IndexBar>> {
        let key = ts_key(
            &self.options.key_prefix,
            &format!("index_bars:{category}:{market}:{code}"),
        );
        if let Some(window) = self.read_ts_window(&key, start, count).await? {
            if !window.is_empty() {
                return Ok(window);
            }
        }
        let reply = self
            .source
            .get_index_bars(category, market, code, start, count)
            .await?;
        self.store_ts(&key, &reply.list).await?;
        Ok(reply.list)
    }

    async fn store_ts<T: TimeSeriesItem>(&self, key: &str, items: &[T]) -> Result<()> {
        let mut conn = self.conn.clone();
        for (index, item) in items.iter().enumerate() {
            let encoded = rmp_serde::to_vec(item).map_err(|err| Error::Codec(err.to_string()))?;
            let payload = B64.encode(encoded);
            let _ = index;
            let score = item.ts_score();
            redis::cmd("ZADD")
                .arg(key)
                .arg(score)
                .arg(payload)
                .query_async::<()>(&mut conn)
                .await
                .map_err(|err| Error::Redis(err.to_string()))?;
        }
        if let Some(last) = items.last() {
            let score = last.ts_score();
            if let Some(value) = live_value(score, last) {
                let live_key = format!("{key}:live");
                redis::cmd("SET")
                    .arg(live_key)
                    .arg(value)
                    .arg("EX")
                    .arg(self.options.live_ttl.as_secs().max(1))
                    .query_async::<()>(&mut conn)
                    .await
                    .map_err(|err| Error::Redis(err.to_string()))?;
            }
        }
        Ok(())
    }

    async fn read_ts_window<T: TimeSeriesItem>(
        &self,
        key: &str,
        start: u16,
        count: u16,
    ) -> Result<Option<Vec<T>>> {
        let mut conn = self.conn.clone();
        let live_key = format!("{key}:live");
        let live: Option<String> = redis::cmd("GET")
            .arg(&live_key)
            .query_async(&mut conn)
            .await
            .ok()
            .flatten();
        let members: Vec<(String, f64)> = match redis::cmd("ZREVRANGEBYSCORE")
            .arg(key)
            .arg("+inf")
            .arg("-inf")
            .arg("WITHSCORES")
            .arg("LIMIT")
            .arg(0)
            .arg(i64::from(start) + i64::from(count) + 1)
            .query_async(&mut conn)
            .await
        {
            Ok(value) => value,
            Err(_) => return Ok(None),
        };
        let mut items: Vec<(i64, T)> = Vec::new();
        if let Some(live) = live {
            let mut parts = live.splitn(3, '|');
            let score = parts
                .next()
                .and_then(|value| value.parse::<i64>().ok())
                .unwrap_or(0);
            let _updated = parts.next();
            if let Some(payload) = parts.next() {
                if let Some(value) = decode_item::<T>(payload) {
                    items.push((score, value));
                }
            }
        }
        for (payload, score) in members {
            if let Some(value) = decode_item::<T>(&payload) {
                items.push((score as i64, value));
            }
        }
        if items.is_empty() {
            return Ok(None);
        }
        items.sort_by_key(|(score, _)| *score);
        items.dedup_by_key(|(score, _)| *score);
        let start = usize::from(start);
        if start >= items.len() {
            return Ok(None);
        }
        let end = (start + usize::from(count)).min(items.len());
        let window = items[start..end]
            .iter()
            .map(|(_, value)| value.clone())
            .collect::<Vec<_>>();
        Ok(Some(window))
    }

    /// Go-compatible stats accessor.
    #[allow(non_snake_case)]
    pub fn Stats(&self) -> StatsSnapshot {
        self.stats()
    }

    /// Stores time-series items by their score.
    pub async fn kline_store<T: TimeSeriesItem>(&self, zkey: &str, items: &[T]) -> Result<()> {
        self.store_ts(zkey, items).await
    }

    /// Go-compatible alias of [`CacheClient::kline_store`].
    #[allow(non_snake_case)]
    pub async fn KLineStore<T: TimeSeriesItem>(&self, zkey: &str, items: &[T]) -> Result<()> {
        self.kline_store(zkey, items).await
    }

    /// Upserts the live (unclosed) slot for a time-series key.
    pub async fn kline_upsert_live<T: TimeSeriesItem>(&self, zkey: &str, item: &T) -> Result<bool> {
        let mut conn = self.conn.clone();
        let Some(value) = live_value(item.ts_score(), item) else {
            return Ok(false);
        };
        let live_key = format!("{zkey}:live");
        redis::cmd("SET")
            .arg(live_key)
            .arg(value)
            .arg("EX")
            .arg(self.options.live_ttl.as_secs().max(1))
            .query_async::<()>(&mut conn)
            .await
            .map_err(|err| Error::Redis(err.to_string()))?;
        Ok(true)
    }

    /// Go-compatible alias of [`CacheClient::kline_upsert_live`].
    #[allow(non_snake_case)]
    pub async fn KLineUpsertLive<T: TimeSeriesItem>(&self, zkey: &str, item: &T) -> Result<bool> {
        self.kline_upsert_live(zkey, item).await
    }

    /// Reads a time-series window.
    pub async fn kline_list<T: TimeSeriesItem>(
        &self,
        zkey: &str,
        start: u16,
        count: u16,
    ) -> Result<Vec<T>> {
        Ok(self
            .read_ts_window(zkey, start, count)
            .await?
            .unwrap_or_default())
    }

    /// Go-compatible alias of [`CacheClient::kline_list`].
    #[allow(non_snake_case)]
    pub async fn KLineList<T: TimeSeriesItem>(
        &self,
        zkey: &str,
        start: u16,
        count: u16,
    ) -> Result<Vec<T>> {
        self.kline_list(zkey, start, count).await
    }

    /// Cached Ex K-line query.
    pub async fn ex_kline(
        &self,
        category: u8,
        code: &str,
        period: u16,
        start: u32,
        count: u16,
        times: u16,
    ) -> Result<Vec<gotdx_client::proto::protocols::ExKLineItem>> {
        let key = ts_key(
            &self.options.key_prefix,
            &format!("ex_kline:{category}:{code}:{period}:{times}"),
        );
        if let Some(window) = self.read_ts_window(&key, start as u16, count).await? {
            if !window.is_empty() {
                return Ok(window);
            }
        }
        let items = self
            .source
            .ex_kline(category, code, period, start, count, times)
            .await?;
        self.store_ts(&key, &items).await?;
        Ok(items)
    }

    #[allow(non_snake_case)]
    pub async fn ExGetKLine(
        &self,
        category: u8,
        code: &str,
        period: u16,
        start: u32,
        count: u16,
        times: u16,
    ) -> Result<Vec<gotdx_client::proto::protocols::ExKLineItem>> {
        self.ex_kline(category, code, period, start, count, times)
            .await
    }

    pub async fn ex_kline2(
        &self,
        category: u8,
        code: &str,
        period: u16,
        start: u32,
        count: u32,
        times: u16,
    ) -> Result<Vec<gotdx_client::proto::protocols::ExKLineItem>> {
        let key = ts_key(
            &self.options.key_prefix,
            &format!("ex_kline2:{category}:{code}:{period}:{times}"),
        );
        if let Some(window) = self
            .read_ts_window(&key, start as u16, count as u16)
            .await?
        {
            if !window.is_empty() {
                return Ok(window);
            }
        }
        let items = self
            .source
            .ex_kline2(category, code, period, start, count, times)
            .await?;
        self.store_ts(&key, &items).await?;
        Ok(items)
    }

    #[allow(non_snake_case)]
    pub async fn ExGetKLine2(
        &self,
        category: u8,
        code: &str,
        period: u16,
        start: u32,
        count: u32,
        times: u16,
    ) -> Result<Vec<gotdx_client::proto::protocols::ExKLineItem>> {
        self.ex_kline2(category, code, period, start, count, times)
            .await
    }

    #[allow(non_snake_case)]
    pub async fn ExKLine(
        &self,
        category: u8,
        code: &str,
        period: u16,
        start: u32,
        count: u16,
        times: u16,
    ) -> Result<Vec<gotdx_client::proto::protocols::ExKLineItem>> {
        self.ex_kline(category, code, period, start, count, times)
            .await
    }

    /// Cached MAC symbol K-lines.
    #[allow(clippy::too_many_arguments)]
    pub async fn mac_symbol_bars(
        &self,
        market: u8,
        code: &str,
        period: u16,
        times: u16,
        start: u32,
        count: u32,
        adjust: u16,
    ) -> Result<Vec<gotdx_client::proto::protocols::MACSymbolBar>> {
        let key = ts_key(
            &self.options.key_prefix,
            &format!("mac_bars:{market}:{code}:{period}:{times}:{adjust}"),
        );
        if let Some(window) = self
            .read_ts_window(&key, start as u16, count as u16)
            .await?
        {
            if !window.is_empty() {
                return Ok(window);
            }
        }
        let items = self
            .source
            .mac_symbol_bars(market, code, period, times, start, count, adjust)
            .await?;
        self.store_ts(&key, &items).await?;
        Ok(items)
    }

    #[allow(non_snake_case)]
    #[allow(clippy::too_many_arguments)]
    pub async fn MACSymbolBars(
        &self,
        market: u8,
        code: &str,
        period: u16,
        times: u16,
        start: u32,
        count: u32,
        adjust: u16,
    ) -> Result<Vec<gotdx_client::proto::protocols::MACSymbolBar>> {
        self.mac_symbol_bars(market, code, period, times, start, count, adjust)
            .await
    }

    /// Cached parsed block file.
    pub async fn get_parsed_block_file(&self, filename: &str) -> Result<Vec<BlockFlatItem>> {
        let key = format!("{}:kv:block_flat:{filename}", self.options.key_prefix);
        let bytes = self
            .fetch_or_load(&key, || async {
                self.source.get_block_file(filename).await
            })
            .await?;
        parse_block_flat(&bytes).map_err(Error::Source)
    }

    #[allow(non_snake_case)]
    pub async fn GetParsedBlockFile(&self, filename: &str) -> Result<Vec<BlockFlatItem>> {
        self.get_parsed_block_file(filename).await
    }

    /// Cached grouped block file.
    pub async fn get_grouped_block_file(&self, filename: &str) -> Result<Vec<BlockGroup>> {
        let key = format!("{}:kv:block_group:{filename}", self.options.key_prefix);
        let bytes = self
            .fetch_or_load(&key, || async {
                self.source.get_block_file(filename).await
            })
            .await?;
        parse_block_groups(&bytes).map_err(Error::Source)
    }

    #[allow(non_snake_case)]
    pub async fn GetGroupedBlockFile(&self, filename: &str) -> Result<Vec<BlockGroup>> {
        self.get_grouped_block_file(filename).await
    }
}

impl TimeSeriesItem for gotdx_client::proto::protocols::SecurityBar {
    fn ts_score(&self) -> i64 {
        score_of(self.date_time)
    }
}

impl TimeSeriesItem for gotdx_client::proto::protocols::IndexBar {
    fn ts_score(&self) -> i64 {
        score_of(self.date_time)
    }
}

impl TimeSeriesItem for gotdx_client::proto::protocols::ExKLineItem {
    fn ts_score(&self) -> i64 {
        score_of(self.date_time)
    }
}

impl TimeSeriesItem for gotdx_client::proto::protocols::MACSymbolBar {
    fn ts_score(&self) -> i64 {
        score_of(self.date_time)
    }
}
