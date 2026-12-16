use super::*;
use mystocks_tdx::{
    BoardMembersRequest, Field, FieldBitmap, MarketFamily, PushRequest, PushTarget, RequestOptions,
};
use std::collections::{BTreeSet, HashSet};

/// 旧版大盘底部固定指数清单。单独加入行情请求，不写入用户的 watch/indexes 配置。
pub(super) const MARKET_INDEX_PRESETS: [(&str, &str); 13] = [
    ("tdx:main:1:000001", "上证指数"),
    ("tdx:main:0:399001", "深证成指"),
    ("tdx:main:0:399006", "创业板指"),
    ("tdx:main:1:000680", "科创综指"),
    ("tdx:ex:27:HSI", "恒生指数"),
    ("tdx:ex:27:HZ5017", "恒生科技"),
    ("tdx:ex:10:USDCNH", "美元/人民币"),
    ("tdx:ex:12:A_IXIC", "纳斯达克综合"),
    ("tdx:ex:74:DJIA", "道琼斯BuyWrite"),
    ("tdx:main:1:880003", "平均股价"),
    ("tdx:ex:30:AUL8", "黄金主连"),
    ("tdx:ex:12:CNY0", "富时A50期指连续"),
    ("tdx:ex:17:BZ00W", "布油金融主连"),
];

impl Services {
    pub(super) async fn fetch_quotes(
        &self,
        items: &[WatchItem],
        force: bool,
    ) -> ServiceResult<QuoteBatch> {
        self.ensure_running()?;
        let cancel = self.request_cancel();
        let _gate = tokio::select! { biased; _ = cancel.cancelled() => return Err(ServiceError::new("行情请求已取消")), gate = self.inner.quote_gate.lock() => gate };
        let generation = self.generation();
        let config = self.config();
        let mut originals = BTreeMap::new();
        for item in items.iter().filter(|item| item.security.is_supported()) {
            originals
                .entry(mapping::symbol(&item.security)?)
                .or_insert_with(|| item.clone());
        }
        // 大盘窗口使用旧版固定的 13 指数，不改变用户自选指数配置。
        for (code, name) in MARKET_INDEX_PRESETS {
            let security = SecurityId::parse(code)
                .map_err(|error| ServiceError::new(format!("大盘指数代码无效：{error}")))?;
            let symbol = mapping::symbol(&security)?;
            originals
                .entry(symbol)
                .or_insert_with(|| WatchItem::new(security, name));
        }
        let symbols: Vec<_> = originals.keys().cloned().collect();
        let include_breadth = config.chart.market_breadth_enabled;
        if symbols.is_empty() && !include_breadth {
            let mut state = lock(&self.inner.quotes);
            state.push = None;
            state.push_signature.clear();
            return Ok(QuoteBatch::default());
        }
        let max_age =
            Duration::from_millis((config.refresh.poll_ms.clamp(500, 10000) as u64 * 3).max(3000));
        let needs_full = {
            let state = lock(&self.inner.quotes);
            let healthy = state
                .push
                .as_ref()
                .map(|push| push.snapshot())
                .is_some_and(|snapshot| push_covers(&snapshot, &symbols, max_age));
            force
                || !healthy
                || state.full_signature != symbols
                || state.last_full.is_none_or(|at| {
                    at.elapsed()
                        >= Duration::from_secs(
                            config.refresh.quote_snapshot_secs.clamp(1, 300) as u64
                        )
                })
        };
        let mut result = QuoteBatch::default();
        if needs_full {
            let summary = tdx::Symbol::main(1, "880001").map_err(mapping::tdx_error)?;
            let mut requested = symbols.clone();
            if include_breadth && !requested.contains(&summary) {
                requested.push(summary.clone());
            }
            // Domain merge order must use the same clock as push reception. The
            // wire server timestamp is second-granularity and can precede a
            // previously received millisecond push even for a newer snapshot.
            let requested_at = lock(&self.inner.quotes)
                .values
                .values()
                .filter_map(|quote| quote.updated_at_ms)
                .max()
                .unwrap_or_default()
                .max(chrono::Utc::now().timestamp_millis());
            let reply = self
                .client(Duration::from_secs(30))
                .raw_quotes(&requested, mapping::quote_bitmap(include_breadth))
                .await
                .map_err(mapping::tdx_error)?;
            self.ensure_generation(generation)?;
            result
                .errors
                .extend(reply.failures.iter().map(|failure| failure.message.clone()));
            let failed: HashSet<_> = reply
                .failures
                .iter()
                .flat_map(|failure| failure.symbols.iter())
                .collect();
            let omitted: Vec<_> = reply
                .missing
                .iter()
                .filter(|symbol| !failed.contains(*symbol))
                .map(|symbol| symbol.canonical())
                .collect();
            if !omitted.is_empty() {
                result
                    .errors
                    .push(format!("通达信未返回 {}", omitted.join("、")));
            }
            for raw in &reply.items {
                if let Some(item) = originals.get(&raw.symbol) {
                    let mut patch = mapping::quote_patch(raw, item);
                    patch.updated_at_ms = Some(requested_at);
                    result.patches.push(patch);
                }
            }
            let counts = if include_breadth {
                match reply.items.iter().find(|raw| raw.symbol == summary) {
                    Some(raw) => {
                        match self
                            .client(Duration::from_secs(12))
                            .breadth_universe()
                            .await
                        {
                            Ok(total) => match tdx::market::project_breadth(raw, total) {
                                Ok(value) => Some(value),
                                Err(error) => {
                                    result.errors.push(format!("市场宽度：{error}"));
                                    None
                                }
                            },
                            Err(error) => {
                                result.errors.push(format!("市场证券总数：{error}"));
                                None
                            }
                        }
                    }
                    None => None,
                }
            } else {
                None
            };
            self.ensure_generation(generation)?;
            {
                let mut state = lock(&self.inner.quotes);
                for raw in &reply.items {
                    if let Some(decimals) = raw
                        .unsigned(Field::DecimalPoint)
                        .and_then(|value| u8::try_from(value).ok())
                        .filter(|value| *value <= 8)
                    {
                        state.precision.insert(raw.symbol.clone(), decimals);
                    }
                }
                for patch in &result.patches {
                    let snapshot = state
                        .values
                        .entry(patch.security.clone())
                        .or_insert_with(|| QuoteSnapshot::new(patch.security.clone()));
                    snapshot.apply_patch(patch);
                }
                if reply
                    .missing
                    .iter()
                    .all(|symbol| !originals.contains_key(symbol))
                {
                    state.last_full = Some(Instant::now());
                    state.full_signature = symbols.clone();
                }
                if let Some(counts) = counts {
                    state.breadth = Some(Timed::new(counts));
                }
            }
        }
        self.ensure_push(&symbols, generation).await;
        self.ensure_generation(generation)?;
        {
            let mut state = lock(&self.inner.quotes);
            if let Some(snapshot) = state
                .push
                .as_ref()
                .map(|push| push.snapshot())
                .filter(|snapshot| snapshot.running && snapshot.connected)
            {
                let now = chrono::Utc::now().timestamp_millis();
                for quote in snapshot.quotes.iter().filter(|quote| {
                    originals.contains_key(&quote.symbol)
                        && fresh_push_time(quote.updated_at_ms, now, max_age)
                }) {
                    if let Ok(patch) = mapping::push_patch(quote) {
                        let cached = state
                            .values
                            .entry(patch.security.clone())
                            .or_insert_with(|| QuoteSnapshot::new(patch.security.clone()));
                        if !newer_push(cached, &patch) {
                            continue;
                        }
                        let outcome = cached.apply_patch(&patch);
                        if !outcome.ignored {
                            result.patches.push(patch);
                        }
                    }
                }
            }
            if include_breadth {
                result.breadth = state
                    .breadth
                    .as_ref()
                    .filter(|value| value.fresh(Duration::from_secs(60)))
                    .map(|value| mapping::breadth(&value.value));
            }
        }
        if result.patches.is_empty()
            && needs_full
            && !symbols.is_empty()
            && result.errors.is_empty()
        {
            result.errors.push("通达信没有返回可用行情".into());
        }
        Ok(result)
    }

    async fn ensure_push(&self, symbols: &[tdx::Symbol], generation: u64) {
        let targets: Vec<_> = {
            let state = lock(&self.inner.quotes);
            symbols
                .iter()
                .map(|symbol| PushTarget {
                    symbol: symbol.clone(),
                    decimals: state.precision.get(symbol).copied(),
                })
                .collect()
        };
        let (targets, _, _) = tdx::push::select_targets(&targets);
        let signature: Vec<_> = targets.iter().map(|target| target.symbol.clone()).collect();
        {
            let mut state = lock(&self.inner.quotes);
            if signature.is_empty() {
                state.push = None;
                state.push_signature.clear();
                return;
            }
            if state.push_signature == signature
                && state
                    .push
                    .as_ref()
                    .is_some_and(|subscription| subscription.snapshot().running)
            {
                return;
            }
            if state.push_signature == signature
                && state.push_retry_at.is_some_and(|at| Instant::now() < at)
            {
                return;
            }
            state.push = None;
            state.push_signature = signature;
        }
        let result = self
            .client(Duration::from_secs(12))
            .subscribe(PushRequest {
                targets,
                refresh_interval: Some(Duration::from_millis(
                    self.config().refresh.poll_ms.clamp(500, 10000) as u64,
                )),
            })
            .await;
        if self.ensure_generation(generation).is_err() {
            return;
        }
        let mut state = lock(&self.inner.quotes);
        match result {
            Ok(subscription) => {
                state.push = Some(subscription);
                state.push_retry_at = None;
            }
            Err(error) => {
                state.push_retry_at = Some(Instant::now() + Duration::from_secs(5));
                tracing::debug!(%error, "push unavailable; snapshot polling continues");
            }
        }
    }

    pub(super) async fn fetch_chart(
        &self,
        item: &WatchItem,
        period: ChartPeriod,
        adjustment: tdx::Adjustment,
        cancel: CancellationToken,
    ) -> ServiceResult<ChartData> {
        self.ensure_running()?;
        if cancel.is_cancelled() {
            return Err(ServiceError::new("图表请求已取消"));
        }
        let symbol = mapping::symbol(&item.security)?;
        let config = self.config();
        let cache_ttl = chart_cache_ttl(period, &config);
        let key = (item.security.clone(), period, adjustment);
        if let Some(cached) = cache_ttl.and_then(|ttl| {
            lock(&self.inner.chart_cache)
                .get(&key)
                .filter(|cached| cached.fresh(ttl))
                .cloned()
        }) {
            return Ok(cached.value);
        }
        let generation = self.generation();
        let network_cancel = self.request_cancel();
        let client = self.inner.tdx.with_request_options(RequestOptions {
            cancellation: cancel.clone(),
            timeout: Some(Duration::from_secs(35)),
        });
        let request = async {
            match period {
                ChartPeriod::Timeline => {
                    let timeline = client.timeline(&symbol).await.map_err(mapping::tdx_error)?;
                    Ok(mapping::timeline(timeline))
                }
                ChartPeriod::FiveDay => {
                    // 五日分时有独立 API；不能走协议值为 5 的 Weekly K 线。
                    let days = client
                        .timeline_days(&symbol, 5u16)
                        .await
                        .map_err(mapping::tdx_error)?;
                    Ok(mapping::timeline_days(days))
                }
                ChartPeriod::Day | ChartPeriod::Week | ChartPeriod::Month => {
                    let series = client
                        .klines(
                            &symbol,
                            tdx::KlineRequest {
                                period: mapping::kline_period(period),
                                count: 1049,
                                adjustment,
                                ..Default::default()
                            },
                        )
                        .await
                        .map_err(mapping::tdx_error)?;
                    mapping::klines(series)
                }
            }
        };
        let data = tokio::select! { biased;
            _ = cancel.cancelled() => return Err(ServiceError::new("图表请求已取消")),
            _ = network_cancel.cancelled() => return Err(ServiceError::retryable("网络设置已改变，图表请求已取消")),
            result = request => result?,
        };
        self.ensure_generation(generation)?;
        if cache_ttl.is_some() {
            let mut cache = lock(&self.inner.chart_cache);
            if cache.len() >= 32
                && !cache.contains_key(&key)
                && let Some(oldest) = cache
                    .iter()
                    .min_by_key(|(_, value)| value.at)
                    .map(|(key, _)| key.clone())
            {
                cache.remove(&oldest);
            }
            cache.insert(key, Timed::new(data.clone()));
        }
        Ok(data)
    }

    pub(super) async fn fetch_constituents(
        &self,
        code: &str,
        name: &str,
    ) -> ServiceResult<ConstituentView> {
        self.ensure_running()?;
        let security =
            SecurityId::parse(code).map_err(|error| ServiceError::new(error.to_string()))?;
        if !security.is_sector() {
            return Err(ServiceError::new(format!(
                "当前证券没有可查询的板块成分：{security}"
            )));
        }
        // 东方财富榜单返回 BK 板块代码（Legacy/90），成分也走东方财富接口；
        // 通达信 88xxxx 板块继续使用原有 ranked_members 路径。
        if !security.is_supported() {
            return self.fetch_eastmoney_members(&security, name).await;
        }
        let generation = self.generation();
        let rows = self
            .client(Duration::from_secs(45))
            .ranked_members(
                &mapping::symbol(&security)?,
                BoardMembersRequest {
                    count: 10000,
                    ..Default::default()
                },
            )
            .await
            .map_err(mapping::tdx_error)?;
        self.ensure_generation(generation)?;
        Ok(ConstituentView {
            code: security.canonical(),
            name: name.into(),
            rows: rows.into_iter().map(mapping::ranked).collect(),
            loading: false,
            error: None,
        })
    }

    async fn fetch_eastmoney_members(
        &self,
        security: &SecurityId,
        name: &str,
    ) -> ServiceResult<ConstituentView> {
        let network = self.network()?;
        let cancel = self.request_cancel();
        let generation = self.generation();
        let rows = mystocks_infrastructure::eastmoney::members(
            &network.http,
            &network.eastmoney,
            security.symbol(),
            &cancel,
        )
        .await
        .map_err(mapping::infrastructure_error)?;
        self.ensure_generation(generation)?;
        Ok(ConstituentView {
            code: security.canonical(),
            name: name.into(),
            rows: rows.into_iter().map(mapping::eastmoney_member).collect(),
            loading: false,
            error: None,
        })
    }

    pub(super) async fn search_entries(&self, query: &str) -> ServiceResult<Vec<WatchEntry>> {
        self.ensure_running()?;
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let generation = self.generation();
        // An exact identifier needs only a quote, so it never waits for the full
        // extended directory to provide a useful search result.
        let exact = SecurityId::parse(query)
            .ok()
            .filter(SecurityId::is_supported);
        let mut rows = Vec::new();
        if let Some(id) = exact {
            let symbol = mapping::symbol(&id)?;
            match self
                .client(Duration::from_secs(8))
                .raw_quotes(
                    std::slice::from_ref(&symbol),
                    FieldBitmap::new(&[Field::Close]),
                )
                .await
            {
                Ok(reply) => {
                    if let Some(raw) = reply
                        .items
                        .first()
                        .filter(|raw| !raw.name.trim().is_empty())
                    {
                        rows.push(WatchEntry {
                            code: id.canonical(),
                            name: raw.name.clone(),
                            cost: None,
                        });
                    }
                }
                Err(error) => tracing::debug!(%error, "exact identifier search failed"),
            }
        }
        let lookup = self
            .client(Duration::from_secs(if rows.is_empty() { 125 } else { 3 }))
            .search(query, 50)
            .await;
        let mut incomplete_search = false;
        match lookup {
            Ok(result) => {
                incomplete_search = !result.warnings.is_empty();
                for warning in result.warnings {
                    tracing::debug!(message=%warning, "security search source failed");
                }
                let mut seen: BTreeSet<_> = rows.iter().map(|row| row.code.clone()).collect();
                for item in result.items {
                    if mapping::security(&item.symbol).is_err() {
                        continue;
                    }
                    let code = item.symbol.canonical();
                    if seen.insert(code.clone()) {
                        rows.push(WatchEntry {
                            code,
                            name: item.name,
                            cost: None,
                        });
                    }
                }
            }
            Err(error) if rows.is_empty() => return Err(mapping::tdx_error(error)),
            Err(_) => {}
        }
        self.ensure_generation(generation)?;
        if rows.is_empty() && incomplete_search {
            return Err(ServiceError::new(
                "证券目录部分数据源不可用，未能确认搜索结果，请稍后重试。",
            ));
        }
        rows.truncate(50);
        Ok(rows)
    }

    pub(super) async fn probe(&self, extended: bool) -> ServiceResult<Vec<RankedRow>> {
        self.ensure_running()?;
        let generation = self.generation();
        let results = self
            .client(Duration::from_secs(45))
            .probe_servers(
                if extended {
                    MarketFamily::Extended
                } else {
                    MarketFamily::Main
                },
                true,
            )
            .await
            .map_err(mapping::tdx_error)?;
        self.ensure_generation(generation)?;
        Ok(results
            .into_iter()
            .map(|probe| {
                let mut tags = Vec::new();
                if probe.protocol_verified {
                    tags.push("协议已验证".into());
                }
                if let Some(error) = probe.error {
                    tags.push(error);
                }
                RankedRow {
                    code: probe.server.address(),
                    name: if probe.server.name.is_empty() {
                        probe.server.address()
                    } else {
                        probe.server.name
                    },
                    price: probe.latency_ms,
                    tags,
                    ..RankedRow::default()
                }
            })
            .collect())
    }

    pub(super) async fn probe_trading_day(&self, hong_kong: bool) -> ServiceResult<bool> {
        self.ensure_running()?;
        let now = tdx::projection::china_now();
        use chrono::Datelike;
        if now.weekday().number_from_monday() > 5 {
            return Ok(false);
        }
        let benchmark = if hong_kong {
            tdx::Symbol::extended(27, "HSI")
        } else {
            tdx::Symbol::main(1, "000001")
        }
        .map_err(mapping::tdx_error)?;
        let reply = self
            .client(Duration::from_secs(12))
            .raw_quotes(
                &[benchmark],
                FieldBitmap::new(&[Field::ServerDate, Field::ServerTime]),
            )
            .await
            .map_err(mapping::tdx_error)?;
        let raw = reply.items.first().ok_or_else(|| {
            ServiceError::retryable(
                reply
                    .failures
                    .first()
                    .map(|failure| failure.message.clone())
                    .unwrap_or_else(|| "交易日探测未返回行情时间".into()),
            )
        })?;
        let date = raw
            .unsigned(Field::ServerDate)
            .ok_or_else(|| ServiceError::retryable("交易日探测缺少服务器日期"))?;
        let today = now.year() as u32 * 10000 + now.month() * 100 + now.day();
        if date > today {
            return Err(ServiceError::new("行情服务器日期在未来，无法判断交易日"));
        }
        Ok(date == today)
    }
}

fn newer_push(current: &QuoteSnapshot, incoming: &mystocks_domain::QuotePatch) -> bool {
    // Full snapshots alone determine reset/auction metadata. A frame received
    // before (or in the same millisecond as) that snapshot cannot clear it or
    // replace the authoritative snapshot price.
    !current.reset_data
        && incoming.updated_at_ms.is_some_and(|incoming| {
            current
                .updated_at_ms
                .is_none_or(|current| incoming > current)
        })
}

fn chart_cache_ttl(period: ChartPeriod, config: &Config) -> Option<Duration> {
    // 分时/5日分时由 runtime 按配置刷新间隔主动调度；再套同周期 TTL 会让
    // 请求耗时加到下一次缓存有效期上，定时刷新可能命中旧缓存，导致实际约 2 倍延迟。
    if period.is_timeline() {
        None
    } else {
        Some(Duration::from_secs(
            config.refresh.daily_kline_refresh_secs.clamp(1, 300) as u64,
        ))
    }
}

fn fresh_push_time(timestamp: i64, now: i64, maximum: Duration) -> bool {
    now.checked_sub(timestamp)
        .is_some_and(|age| age >= 0 && age <= maximum.as_millis() as i64)
}
fn push_covers(snapshot: &tdx::PushSnapshot, symbols: &[tdx::Symbol], maximum: Duration) -> bool {
    if !snapshot.running
        || !snapshot.connected
        || symbols.is_empty()
        || !snapshot.over_limit.is_empty()
        || !snapshot.unsupported.is_empty()
    {
        return false;
    }
    let now = chrono::Utc::now().timestamp_millis();
    if !snapshot
        .updated_at_ms
        .is_some_and(|timestamp| fresh_push_time(timestamp, now, maximum))
    {
        return false;
    }
    symbols.iter().all(|symbol| {
        snapshot.quotes.iter().any(|quote| {
            &quote.symbol == symbol && fresh_push_time(quote.updated_at_ms, now, maximum)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mystocks_domain::QuotePatch;
    #[test]
    fn timeline_chart_requests_bypass_duplicate_ttl_cache() {
        let config = Config::default();
        assert_eq!(chart_cache_ttl(ChartPeriod::Timeline, &config), None);
        assert_eq!(chart_cache_ttl(ChartPeriod::FiveDay, &config), None);
        assert_eq!(
            chart_cache_ttl(ChartPeriod::Day, &config),
            Some(Duration::from_secs(
                config.refresh.daily_kline_refresh_secs as u64
            ))
        );
    }

    #[test]
    fn kline_adjustment_maps_every_persisted_value() {
        assert_eq!(
            mapping::kline_adjustment("forward"),
            tdx::Adjustment::Forward
        );
        assert_eq!(mapping::kline_adjustment("none"), tdx::Adjustment::None);
        assert_eq!(
            mapping::kline_adjustment("backward"),
            tdx::Adjustment::Backward
        );
        // 未知值与前复权（本应用默认）保持一致。
        assert_eq!(mapping::kline_adjustment(""), tdx::Adjustment::Forward);
    }

    #[test]
    fn metadata_throttling_requires_every_requested_price_to_be_fresh() {
        let one = tdx::Symbol::main(1, "600519").unwrap();
        let two = tdx::Symbol::extended(27, "HSI").unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        let mut snapshot = tdx::PushSnapshot {
            connected: true,
            running: true,
            updated_at_ms: Some(now),
            quotes: vec![tdx::PushQuote {
                symbol: one.clone(),
                price: 100.0,
                previous_close: None,
                percent: None,
                change: None,
                updated_at_ms: now,
            }],
            ..Default::default()
        };
        let age = Duration::from_secs(3);
        assert!(push_covers(&snapshot, std::slice::from_ref(&one), age));
        assert!(!push_covers(&snapshot, &[one.clone(), two], age));
        snapshot.quotes[0].updated_at_ms = now - 5000;
        assert!(!push_covers(&snapshot, &[one], age));
    }

    #[test]
    fn full_metadata_advances_after_a_push_in_the_same_server_second() {
        let id = SecurityId::parse("sh600519").unwrap();
        let mut quote = QuoteSnapshot::new(id.clone());
        quote.name = "previous name".into();
        quote.rise_speed = Some(0.1);
        let mut previous_push = QuotePatch::price_only(id.clone(), Some(101.0));
        previous_push.updated_at_ms = Some(1_050);
        quote.apply_patch(&previous_push);
        let full = QuotePatch {
            name: Some("new name".into()),
            price: Some(102.0),
            rise_speed: Some(0.4),
            updated_at_ms: Some(1_080),
            ..QuotePatch::new(id.clone())
        };
        assert!(!quote.apply_patch(&full).ignored);
        let mut stale_push = QuotePatch::price_only(id.clone(), Some(99.0));
        stale_push.updated_at_ms = Some(1_080);
        assert!(!newer_push(&quote, &stale_push));
        let mut concurrent_push = QuotePatch::price_only(id, Some(103.0));
        concurrent_push.updated_at_ms = Some(1_090);
        assert!(newer_push(&quote, &concurrent_push));
        quote.apply_patch(&concurrent_push);
        assert_eq!(quote.name, "new name");
        assert_eq!(quote.rise_speed, Some(0.4));
        assert_eq!(quote.price, Some(103.0));
        quote.reset_data = true;
        concurrent_push.updated_at_ms = Some(1_100);
        assert!(!newer_push(&quote, &concurrent_push));
    }
}
