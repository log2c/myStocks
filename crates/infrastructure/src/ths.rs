//! 同花顺 HTTP 服务。分页只有完整通过验证才发布，失败不缓存、不返回半份结果。

use crate::{Error, Result, http::HttpClient};
use chrono::{FixedOffset, NaiveDate, Utc};
use mystocks_domain::{
    HotRankItem, LimitDirection, LimitPoolSnapshot, LimitPoolStock, LimitPoolSummary, LimitPoolTag,
    MarketBreadthDistributionItem, MarketBreadthSnapshot, MarketBreadthTimelinePoint, SecurityId,
};
use reqwest::{RequestBuilder, Url};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

pub const NETWORK_CACHE_TTL: Duration = Duration::from_secs(30);
const MAX_POOL_STOCKS: usize = 10_000;
const POOL_PAGE_SIZE: usize = 200;

#[derive(Clone, Debug)]
pub struct ThsEndpoints {
    pub overview: Url,
    pub distribution: Url,
    pub turnover: Url,
    pub hot_stocks: Url,
    pub limit_up: Url,
    pub limit_down: Url,
}
impl Default for ThsEndpoints {
    fn default() -> Self {
        Self {
            overview: Url::parse("https://dq.10jqka.com.cn/fuyao/market_analysis_api/chart/v1/get_chart_data?chart_key=limit_up_minute").unwrap(),
            distribution: Url::parse("https://dq.10jqka.com.cn/fuyao/up_down_distribution/distribution/v2/realtime").unwrap(),
            turnover: Url::parse("https://dq.10jqka.com.cn/fuyao/market_analysis_api/chart/v1/get_chart_data?chart_key=turnover_minute").unwrap(),
            hot_stocks: Url::parse("https://dq.10jqka.com.cn/fuyao/hot_list_data/out/hot_list/v1/stock").unwrap(),
            limit_up: Url::parse("https://data.10jqka.com.cn/dataapi/limit_up/limit_up_pool").unwrap(),
            limit_down: Url::parse("https://data.10jqka.com.cn/dataapi/limit_up/lower_limit_pool").unwrap(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum HotPeriod {
    Hour,
    Day,
}
impl HotPeriod {
    fn parameter(self) -> &'static str {
        match self {
            Self::Hour => "hour",
            Self::Day => "day",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TurnoverData {
    pub turnover: Option<f64>,
    pub turnover_pre: Option<f64>,
    pub turnover_change: Option<f64>,
    pub turnover_forecast: Option<f64>,
}
impl TurnoverData {
    pub fn apply_to(&self, snapshot: &mut MarketBreadthSnapshot) {
        snapshot.turnover = self.turnover;
        snapshot.turnover_pre = self.turnover_pre;
        snapshot.turnover_change = self.turnover_change;
        snapshot.turnover_forecast = self.turnover_forecast;
        snapshot.turnover_valid = self.turnover.is_some()
            && self.turnover_pre.is_some()
            && self.turnover_change.is_some();
    }
}

struct Cache<T> {
    value: T,
    expires: Instant,
}
impl<T: Clone> Cache<T> {
    fn fresh(&self) -> Option<T> {
        (Instant::now() < self.expires).then(|| self.value.clone())
    }
}
#[derive(Default)]
struct Caches {
    heat: HashMap<(HotPeriod, usize), Cache<Vec<HotRankItem>>>,
    pools: HashMap<(LimitDirection, Option<NaiveDate>, NaiveDate), Cache<LimitPoolSnapshot>>,
    overview: Option<Cache<MarketBreadthSnapshot>>,
    distribution: Option<Cache<MarketBreadthSnapshot>>,
    turnover: Option<Cache<TurnoverData>>,
}

#[derive(Clone)]
pub struct ThsClient {
    http: HttpClient,
    endpoints: ThsEndpoints,
    caches: Arc<Mutex<Caches>>,
    // 每一类服务串行合并并发请求；互不相关的成交额/概览/分布可并行。
    overview_gate: Arc<Mutex<()>>,
    distribution_gate: Arc<Mutex<()>>,
    turnover_gate: Arc<Mutex<()>>,
    heat_gate: Arc<Mutex<()>>,
    pool_up_gate: Arc<Mutex<()>>,
    pool_down_gate: Arc<Mutex<()>>,
}
impl std::fmt::Debug for ThsClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThsClient")
            .field("http", &self.http)
            .finish_non_exhaustive()
    }
}
impl ThsClient {
    pub fn new(http: HttpClient) -> Self {
        Self::with_endpoints(http, ThsEndpoints::default())
    }
    pub fn with_endpoints(http: HttpClient, endpoints: ThsEndpoints) -> Self {
        Self {
            http,
            endpoints,
            caches: Arc::new(Mutex::new(Caches::default())),
            overview_gate: Arc::default(),
            distribution_gate: Arc::default(),
            turnover_gate: Arc::default(),
            heat_gate: Arc::default(),
            pool_up_gate: Arc::default(),
            pool_down_gate: Arc::default(),
        }
    }
    pub async fn clear_cache(&self) {
        *self.caches.lock().await = Caches::default();
    }

    pub async fn overview(
        &self,
        force: bool,
        cancel: &CancellationToken,
    ) -> Result<MarketBreadthSnapshot> {
        let _guard = tokio::select! { biased; _ = cancel.cancelled() => return Err(Error::Canceled), guard = self.overview_gate.lock() => guard };
        if !force
            && let Some(cached) = self
                .caches
                .lock()
                .await
                .overview
                .as_ref()
                .and_then(Cache::fresh)
        {
            return Ok(cached);
        }
        let payload: Value = self
            .http
            .json(
                self.common(self.endpoints.overview.clone()),
                "THS 概览",
                cancel,
            )
            .await?;
        let value = parse_overview_payload(&payload)?;
        self.caches.lock().await.overview = Some(cache(value.clone()));
        Ok(value)
    }
    pub async fn distribution(
        &self,
        force: bool,
        cancel: &CancellationToken,
    ) -> Result<MarketBreadthSnapshot> {
        let _guard = tokio::select! { biased; _ = cancel.cancelled() => return Err(Error::Canceled), guard = self.distribution_gate.lock() => guard };
        if !force
            && let Some(cached) = self
                .caches
                .lock()
                .await
                .distribution
                .as_ref()
                .and_then(Cache::fresh)
        {
            return Ok(cached);
        }
        let payload: Value = self
            .http
            .json(
                self.common(self.endpoints.distribution.clone()),
                "THS 涨跌分布",
                cancel,
            )
            .await?;
        let value = parse_distribution_payload(&payload)?;
        self.caches.lock().await.distribution = Some(cache(value.clone()));
        Ok(value)
    }
    pub async fn turnover(&self, force: bool, cancel: &CancellationToken) -> Result<TurnoverData> {
        let _guard = tokio::select! { biased; _ = cancel.cancelled() => return Err(Error::Canceled), guard = self.turnover_gate.lock() => guard };
        if !force
            && let Some(cached) = self
                .caches
                .lock()
                .await
                .turnover
                .as_ref()
                .and_then(Cache::fresh)
        {
            return Ok(cached);
        }
        let builder = self
            .common(self.endpoints.turnover.clone())
            .header("Cache-Control", "no-cache")
            .header("Pragma", "no-cache")
            .header("Sec-Fetch-Dest", "empty")
            .header("Sec-Fetch-Mode", "cors")
            .header("Sec-Fetch-Site", "cross-site")
            .header(
                "sec-ch-ua",
                "\"Chromium\";v=\"154\", \"Google Chrome\";v=\"154\", \"Not A(Brand\";v=\"99\"",
            )
            .header("sec-ch-ua-mobile", "?0")
            .header("sec-ch-ua-platform", "\"macOS\"");
        let payload: Value = self.http.json(builder, "THS 成交额", cancel).await?;
        let value = parse_turnover_payload(&payload)?;
        self.caches.lock().await.turnover = Some(cache(value.clone()));
        Ok(value)
    }
    pub async fn hot_stocks(
        &self,
        period: HotPeriod,
        limit: usize,
        force: bool,
        cancel: &CancellationToken,
    ) -> Result<Vec<HotRankItem>> {
        let limit = limit.clamp(1, 100);
        let key = (period, limit);
        let _guard = tokio::select! { biased; _ = cancel.cancelled() => return Err(Error::Canceled), guard = self.heat_gate.lock() => guard };
        if !force
            && let Some(cached) = self
                .caches
                .lock()
                .await
                .heat
                .get(&key)
                .and_then(Cache::fresh)
        {
            return Ok(cached);
        }
        let mut url = self.endpoints.hot_stocks.clone();
        url.query_pairs_mut()
            .append_pair("stock_type", "a")
            .append_pair("type", period.parameter())
            .append_pair("list_type", "normal");
        let payload: Value = self
            .http
            .json(self.common(url), "THS 人气榜", cancel)
            .await?;
        let value = parse_hot_stocks_payload(&payload, limit)?;
        let mut caches = self.caches.lock().await;
        caches
            .heat
            .retain(|_, value| value.expires > Instant::now());
        caches.heat.insert(key, cache(value.clone()));
        Ok(value)
    }

    pub async fn limit_pool(
        &self,
        direction: LimitDirection,
        trade_date: Option<NaiveDate>,
        force: bool,
        cancel: &CancellationToken,
    ) -> Result<LimitPoolSnapshot> {
        self.limit_pool_at(direction, trade_date, china_today(), force, cancel)
            .await
    }
    /// 显式传入中国日历日期，便于回放与完全离线的日期一致性测试。
    pub async fn limit_pool_at(
        &self,
        direction: LimitDirection,
        trade_date: Option<NaiveDate>,
        calendar_date: NaiveDate,
        force: bool,
        cancel: &CancellationToken,
    ) -> Result<LimitPoolSnapshot> {
        if trade_date.is_some_and(|date| date > calendar_date) {
            return Err(Error::payload("THS 涨跌停池", "交易日期在未来"));
        }
        let gate = match direction {
            LimitDirection::Up => &self.pool_up_gate,
            LimitDirection::Down => &self.pool_down_gate,
        };
        let _guard = tokio::select! { biased; _ = cancel.cancelled() => return Err(Error::Canceled), guard = gate.lock() => guard };
        let key = (direction, trade_date, calendar_date);
        if !force
            && let Some(cached) = self
                .caches
                .lock()
                .await
                .pools
                .get(&key)
                .and_then(Cache::fresh)
        {
            return Ok(cached);
        }
        let mut pagination = PoolPagination::new(trade_date, calendar_date);
        loop {
            let mut url = match direction {
                LimitDirection::Up => self.endpoints.limit_up.clone(),
                LimitDirection::Down => self.endpoints.limit_down.clone(),
            };
            {
                let mut query = url.query_pairs_mut();
                query
                    .append_pair("page", &pagination.page.to_string())
                    .append_pair("limit", &pagination.page_size.to_string())
                    // 199112=涨跌幅，10=现价，19=成交额；其余列由解析层按需读取。
                    .append_pair("field", "199112,10,19");
                if let Some(date) = pagination.snapshot.trade_date.or(trade_date) {
                    query.append_pair("date", &date.format("%Y%m%d").to_string());
                }
            }
            let payload: Value = self
                .http
                .json(
                    self.http
                        .get(url)
                        .header("Referer", "https://data.10jqka.com.cn/")
                        .header("Accept", "application/json"),
                    "THS 涨跌停池",
                    cancel,
                )
                .await?;
            if pagination.accept(&payload)? {
                break;
            }
        }
        let snapshot = pagination.snapshot;
        let mut caches = self.caches.lock().await;
        caches
            .pools
            .retain(|(_, _, date), value| *date == calendar_date && value.expires > Instant::now());
        caches.pools.insert(key, cache(snapshot.clone()));
        Ok(snapshot)
    }

    /// TDX 概要/历史可先展示，再调用此接口补 HTTP 成交额；不会替换其时间戳和历史。
    pub async fn enrich_breadth(
        &self,
        mut snapshot: MarketBreadthSnapshot,
        force: bool,
        cancel: &CancellationToken,
    ) -> BreadthEnrichment {
        let (distribution, turnover) = tokio::join!(
            self.distribution(force, cancel),
            self.turnover(force, cancel)
        );
        let mut errors = Vec::new();
        match distribution {
            Ok(value) => merge_distribution(&mut snapshot, &value),
            Err(error) => errors.push(error),
        }
        match turnover {
            Ok(value) => value.apply_to(&mut snapshot),
            Err(error) => errors.push(error),
        }
        BreadthEnrichment { snapshot, errors }
    }
    fn common(&self, url: Url) -> RequestBuilder {
        self.http
            .get(url)
            .header("Accept", "*/*")
            .header("Origin", "https://52etf.site")
            .header("Referer", "https://52etf.site/")
            .header("Content-Type", "application/json; charset=UTF-8")
    }
}

#[derive(Debug)]
pub struct BreadthEnrichment {
    pub snapshot: MarketBreadthSnapshot,
    pub errors: Vec<Error>,
}

/// 主组装层可在 THS 返回 Err 时调用 TDX distribution_tdx；此函数只合并成功的字段。
pub fn merge_distribution(
    snapshot: &mut MarketBreadthSnapshot,
    distribution: &MarketBreadthSnapshot,
) {
    if !snapshot.overview_valid {
        if distribution.up_count.is_some() {
            snapshot.up_count = distribution.up_count;
        }
        if distribution.down_count.is_some() {
            snapshot.down_count = distribution.down_count;
        }
    }
    if distribution.flat_count.is_some() {
        snapshot.flat_count = distribution.flat_count;
    }
    if snapshot.limit_up_count.is_none() || snapshot.limit_up_count == Some(0) {
        snapshot.limit_up_count = distribution.limit_up_count.or(snapshot.limit_up_count);
    }
    if snapshot.limit_down_count.is_none() || snapshot.limit_down_count == Some(0) {
        snapshot.limit_down_count = distribution.limit_down_count.or(snapshot.limit_down_count);
    }
    if distribution.distribution_valid {
        snapshot.distribution = distribution.distribution.clone();
        snapshot.distribution_valid = true;
    }
    snapshot.breadth_valid = snapshot.counts().is_valid();
}
fn cache<T>(value: T) -> Cache<T> {
    Cache {
        value,
        expires: Instant::now() + NETWORK_CACHE_TTL,
    }
}
pub fn china_today() -> NaiveDate {
    Utc::now()
        .with_timezone(&FixedOffset::east_opt(8 * 3600).unwrap())
        .date_naive()
}

fn data<'a>(payload: &'a Value, operation: &str) -> Result<&'a serde_json::Map<String, Value>> {
    if payload.get("status_code").and_then(Value::as_i64) != Some(0) {
        return Err(Error::payload(operation, "服务状态不是成功"));
    }
    payload
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::payload(operation, "缺少 data 对象"))
}
fn numeric(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())
        .filter(|v| v.is_finite())
}
/// 解析涨跌停池的日汇总：`today.num/history_num/open_num` 与 `yesterday.num`。
/// 两个方向各自独立失败，缺哪项就留 None，界面显示 —。
fn parse_pool_summary(data: &serde_json::Map<String, Value>) -> LimitPoolSummary {
    let pick = |key: &str, day: &str, field: &str| {
        data.get(key)
            .and_then(|block| block.get(day))
            .and_then(|day| day.get(field))
            .and_then(|value| count(Some(value)))
    };
    LimitPoolSummary {
        up: pick("limit_up_count", "today", "num"),
        up_open: pick("limit_up_count", "today", "open_num"),
        up_previous: pick("limit_up_count", "yesterday", "num"),
        down: pick("limit_down_count", "today", "num"),
        down_open: pick("limit_down_count", "today", "open_num"),
        down_previous: pick("limit_down_count", "yesterday", "num"),
    }
}

/// 同花顺用 0/1 数字而不是布尔值表示 `is_again_limit`，两种形状都接受。
fn flag(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(value) => Some(*value),
        other => numeric(other).map(|number| number != 0.),
    }
}
/// 封板形态标签。未知取值保持 None，界面只显示已知形态。
fn limit_pool_tag(value: &str) -> Option<LimitPoolTag> {
    match value {
        "FIRST_LIMIT" => Some(LimitPoolTag::First),
        "LIMIT_BACK" => Some(LimitPoolTag::Rebound),
        "LIMIT_DOWN" => Some(LimitPoolTag::LimitDown),
        _ => None,
    }
}
fn count(value: Option<&Value>) -> Option<u32> {
    let number = numeric(value?)?;
    if number < 0. || number > i32::MAX as f64 {
        None
    } else {
        Some(number.round() as u32)
    }
}
fn timestamp(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str()?.parse::<i64>().ok())
        .filter(|v| *v > 0)
}

pub fn parse_overview_payload(payload: &Value) -> Result<MarketBreadthSnapshot> {
    let operation = "THS 概览";
    let data = data(payload, operation)?;
    let charts = data
        .get("charts")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::payload(operation, "缺少 charts"))?;
    let header = charts
        .get("header")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::payload(operation, "缺少 header"))?;
    let points = charts
        .get("point_list")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::payload(operation, "缺少 point_list"))?;
    let mut snapshot = MarketBreadthSnapshot::default();
    for item in header {
        let Some(key) = item.get("key").and_then(Value::as_str) else {
            continue;
        };
        let value = count(item.get("val"));
        match key {
            "rise" => snapshot.up_count = value,
            "fall" => snapshot.down_count = value,
            "limit_up" => snapshot.limit_up_count = value,
            "limit_down" => snapshot.limit_down_count = value,
            _ => {}
        }
    }
    if (snapshot.up_count.is_none() || snapshot.down_count.is_none())
        && let Some(last) = points
            .last()
            .and_then(Value::as_array)
            .filter(|row| row.len() >= 3)
    {
        snapshot.up_count = count(last.get(1)).or(snapshot.up_count);
        snapshot.down_count = count(last.get(2)).or(snapshot.down_count);
        snapshot.limit_up_count = count(last.get(3)).or(snapshot.limit_up_count);
        snapshot.limit_down_count = count(last.get(4)).or(snapshot.limit_down_count);
    }
    if snapshot.up_count.is_none() || snapshot.down_count.is_none() {
        return Err(Error::payload(operation, "缺少有效的上涨/下跌数量"));
    }
    for row in points {
        let Some(row) = row.as_array().filter(|row| row.len() >= 5) else {
            continue;
        };
        let (Some(timestamp_ms), Some(rise), Some(fall), Some(up), Some(down)) = (
            timestamp(&row[0]),
            count(row.get(1)),
            count(row.get(2)),
            count(row.get(3)),
            count(row.get(4)),
        ) else {
            continue;
        };
        snapshot.overview_timeline.push(MarketBreadthTimelinePoint {
            timestamp_ms,
            rise_count: Some(rise),
            fall_count: Some(fall),
            // 同花顺趋势只有时间/上涨/下跌/涨停/跌停五列，没有逐分钟平盘；
            // 上涨+下跌各分钟相差最多 171 家，不能用总数相减推算。
            flat_count: None,
            limit_up_count: Some(up),
            limit_down_count: Some(down),
        });
    }
    snapshot.overview_timeline.sort_by_key(|p| p.timestamp_ms);
    snapshot.overview_timeline.dedup_by_key(|p| p.timestamp_ms);
    snapshot.overview_valid = true;
    snapshot.breadth_valid = snapshot
        .up_count
        .zip(snapshot.down_count)
        .is_some_and(|(up, down)| up.saturating_add(down) > 0);
    snapshot.last_updated_at_ms = Some(Utc::now().timestamp_millis());
    Ok(snapshot)
}
pub fn parse_distribution_payload(payload: &Value) -> Result<MarketBreadthSnapshot> {
    let operation = "THS 涨跌分布";
    let data = data(payload, operation)?;
    // 与旧 Go bridge/TDX 回退保持同一固定顺序。THS 首档实际是下跌尾部，
    // 线上却一直误标为 >10%；只有该位置允许此已知错误，不能按 key 去重或排序。
    const KEYS: [&str; 11] = [
        "<-10%", "10~7", "7~5", "5~3", "3~0", "0", "0~3", "3~5", "5~7", "7~10", ">10%",
    ];
    const LABELS: [&str; 11] = [
        "<-10%", "-10~-7%", "-7~-5%", "-5~-3%", "-3~0%", "0%", "0~3%", "3~5%", "5~7%", "7~10%",
        ">10%",
    ];
    const FLAT_INDEX: usize = 5;
    let nonnegative_count = |value: Option<&Value>| -> Result<u32> {
        let number = value
            .and_then(numeric)
            .filter(|value| *value >= 0. && *value <= i32::MAX as f64 && value.fract() == 0.)
            .ok_or_else(|| Error::payload(operation, "分布数量必须是非负整数"))?;
        Ok(number as u32)
    };
    let up = nonnegative_count(data.get("up"))?;
    let flat = nonnegative_count(data.get("flat"))?;
    let down = nonnegative_count(data.get("down"))?;
    let table = data
        .get("table")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::payload(operation, "缺少分布表"))?;
    if table.len() != LABELS.len() {
        return Err(Error::payload(operation, "分布表必须包含完整的 11 档"));
    }
    let wire_order = table
        .iter()
        .zip(KEYS)
        .enumerate()
        .all(|(index, (row, key))| {
            row.get("key").and_then(Value::as_str) == Some(key)
                || (index == 0 && row.get("key").and_then(Value::as_str) == Some(">10%"))
        });
    let normalized_order = table
        .iter()
        .zip(LABELS)
        .all(|(row, label)| row.get("key").and_then(Value::as_str) == Some(label));
    if !wire_order && !normalized_order {
        return Err(Error::payload(operation, "分布区间顺序或标签无效"));
    }
    let mut distribution = Vec::with_capacity(LABELS.len());
    let mut total = 0u64;
    for (index, row) in table.iter().enumerate() {
        let value = nonnegative_count(row.get("value"))?;
        if index == FLAT_INDEX && value != flat {
            return Err(Error::payload(operation, "中心平盘档与 flat 数量不一致"));
        }
        total += u64::from(value);
        distribution.push(MarketBreadthDistributionItem {
            bucket: LABELS[index].into(),
            value,
        });
    }
    // 停牌 suspend 不属于涨/平/跌的 11 档，不能加入数量校验。
    if total != u64::from(up) + u64::from(flat) + u64::from(down) {
        return Err(Error::payload(operation, "分布档位之和与涨平跌总数不一致"));
    }
    let mut snapshot = MarketBreadthSnapshot {
        up_count: Some(up),
        flat_count: Some(flat),
        down_count: Some(down),
        limit_up_count: count(data.get("limit_up")),
        limit_down_count: count(data.get("limit_down")),
        distribution,
        distribution_valid: true,
        ..Default::default()
    };
    snapshot.breadth_valid = snapshot.counts().is_valid();
    snapshot.last_updated_at_ms = Some(Utc::now().timestamp_millis());
    Ok(snapshot)
}
pub fn parse_turnover_payload(payload: &Value) -> Result<TurnoverData> {
    let operation = "THS 成交额";
    let data = data(payload, operation)?;
    let header = data
        .get("charts")
        .and_then(|v| v.get("header"))
        .and_then(Value::as_array)
        .ok_or_else(|| Error::payload(operation, "缺少成交额 header"))?;
    let mut turnover = TurnoverData::default();
    for item in header {
        let value = item.get("val").and_then(numeric);
        match item.get("key").and_then(Value::as_str) {
            Some("turnover") => turnover.turnover = value.filter(|v| *v >= 0.),
            Some("turnover_pre") => turnover.turnover_pre = value.filter(|v| *v >= 0.),
            Some("turnover_change") => turnover.turnover_change = value,
            Some("predict_turnover") => turnover.turnover_forecast = value.filter(|v| *v >= 0.),
            _ => {}
        }
    }
    if turnover.turnover.is_none()
        || turnover.turnover_pre.is_none()
        || turnover.turnover_change.is_none()
    {
        return Err(Error::payload(operation, "成交额 header 不完整"));
    }
    Ok(turnover)
}
pub fn parse_hot_stocks_payload(payload: &Value, limit: usize) -> Result<Vec<HotRankItem>> {
    let operation = "THS 人气榜";
    let data = data(payload, operation)?;
    let rows = data
        .get("stock_list")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::payload(operation, "缺少 stock_list"))?;
    let mut items = Vec::new();
    let mut seen = BTreeSet::new();
    for row in rows {
        let Some(code) = row
            .get("code")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            continue;
        };
        let Some(name) = row
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            continue;
        };
        if !seen.insert(code.to_owned()) {
            continue;
        }
        let mut tags = Vec::new();
        if let Some(concepts) = row
            .get("tag")
            .and_then(|v| v.get("concept_tag"))
            .and_then(Value::as_array)
        {
            for tag in concepts
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                if !tags.iter().any(|existing| existing == tag) {
                    tags.push(tag.into());
                }
            }
        }
        if let Some(tag) = row
            .get("tag")
            .and_then(|v| v.get("popularity_tag"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            && !tags.iter().any(|existing| existing == tag)
        {
            tags.push(tag.into());
        }
        items.push(HotRankItem {
            code: code.into(),
            name: name.into(),
            watch_code: SecurityId::parse(code).ok(),
            pct: row.get("rise_and_fall").and_then(numeric),
            heat: row.get("rate").and_then(numeric),
            tags,
            ..Default::default()
        });
        if items.len() >= limit.clamp(1, 100) {
            break;
        }
    }
    Ok(items)
}

/// 可离线逐页喂入。状态只在整页验证后推进，任何错误都不能产生“完整池”。
pub struct PoolPagination {
    requested_date: Option<NaiveDate>,
    calendar_date: NaiveDate,
    pub page: usize,
    pub page_size: usize,
    total: Option<usize>,
    pub snapshot: LimitPoolSnapshot,
    codes: BTreeSet<SecurityId>,
    complete: bool,
}
impl PoolPagination {
    pub fn new(requested_date: Option<NaiveDate>, calendar_date: NaiveDate) -> Self {
        Self {
            requested_date,
            calendar_date,
            page: 1,
            page_size: POOL_PAGE_SIZE,
            total: None,
            snapshot: LimitPoolSnapshot::default(),
            codes: BTreeSet::new(),
            complete: false,
        }
    }
    pub fn accept(&mut self, payload: &Value) -> Result<bool> {
        let operation = "THS 涨跌停池";
        if self.complete {
            return Err(Error::payload(operation, "分页已完成"));
        }
        let data = data(payload, operation)?;
        let date = data
            .get("date")
            .and_then(Value::as_str)
            .and_then(|s| NaiveDate::parse_from_str(s, "%Y%m%d").ok())
            .ok_or_else(|| Error::payload(operation, "交易日期无效"))?;
        if date > self.calendar_date
            || self
                .requested_date
                .is_some_and(|requested| date != requested)
            || self
                .snapshot
                .trade_date
                .is_some_and(|previous| date != previous)
        {
            return Err(Error::payload(operation, "交易日期不一致"));
        }
        let page = data
            .get("page")
            .and_then(Value::as_object)
            .ok_or_else(|| Error::payload(operation, "缺少分页信息"))?;
        let read_usize = |key: &str| {
            page.get(key)
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
        };
        let (Some(number), Some(total), Some(page_size)) =
            (read_usize("page"), read_usize("total"), read_usize("limit"))
        else {
            return Err(Error::payload(operation, "分页字段无效"));
        };
        if number != self.page
            || total > MAX_POOL_STOCKS
            || !(1..=POOL_PAGE_SIZE).contains(&page_size)
            || self
                .total
                .is_some_and(|previous| previous != total || self.page_size != page_size)
        {
            return Err(Error::payload(operation, "分页数量或页码不一致"));
        }
        let rows = data
            .get("info")
            .and_then(Value::as_array)
            .ok_or_else(|| Error::payload(operation, "缺少 info 数组"))?;
        let offset = (number - 1)
            .checked_mul(page_size)
            .ok_or_else(|| Error::payload(operation, "分页溢出"))?;
        if offset > total || rows.len() != page_size.min(total - offset) {
            return Err(Error::payload(operation, "页内数量与声明总数不一致"));
        }
        let mut validated = Vec::with_capacity(rows.len());
        let mut codes = self.codes.clone();
        for row in rows {
            let code = row
                .get("code")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| Error::payload(operation, "证券代码为空"))?;
            let name = row
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| Error::payload(operation, "证券名称为空"))?;
            let security = SecurityId::parse(code)
                .map_err(|_| Error::payload(operation, "证券代码格式无效"))?;
            if !codes.insert(security.clone()) {
                return Err(Error::payload(operation, "分页中出现重复证券"));
            }
            validated.push(LimitPoolStock {
                security,
                name: name.into(),
                change_rate: row.get("change_rate").and_then(numeric),
                latest: row.get("latest").and_then(numeric),
                turnover: row.get("turnover").and_then(numeric),
                tag: row
                    .get("change_tag")
                    .and_then(Value::as_str)
                    .and_then(limit_pool_tag),
                reopened: row.get("is_again_limit").and_then(flag),
            });
        }
        self.snapshot.trade_date = Some(date);
        // 每页都带同一份日汇总；只取首次成功解析的值，分页内容不会互相覆盖。
        if self.snapshot.summary == LimitPoolSummary::default() {
            self.snapshot.summary = parse_pool_summary(data);
        }
        self.snapshot.stocks.extend(validated);
        self.codes = codes;
        self.total = Some(total);
        self.page_size = page_size;
        if self.snapshot.stocks.len() > total
            || (rows.is_empty() && self.snapshot.stocks.len() < total)
        {
            return Err(Error::payload(operation, "分页结果不完整"));
        }
        self.complete = self.snapshot.stocks.len() == total;
        if !self.complete {
            self.page += 1;
        }
        Ok(self.complete)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    // 只读采集的 2026-12-08 收盘后真实形状；首尾都写 >10%，下跌半区也未带负号。
    const CAPTURED_DISTRIBUTION: &str = r#"{"status_code":0,"status_msg":"success","data":{"last_update_time":"2026-12-08 16:59:46","suspend":4,"up":5235,"flat":32,"down":312,"limit_up":110,"limit_down":10,"table":[{"value":7,"key":">10%"},{"value":22,"key":"10~7"},{"value":13,"key":"7~5"},{"value":24,"key":"5~3"},{"value":246,"key":"3~0"},{"value":32,"key":"0"},{"value":1986,"key":"0~3"},{"value":2006,"key":"3~5"},{"value":850,"key":"5~7"},{"value":282,"key":"7~10"},{"value":111,"key":">10%"}]}}"#;

    fn captured_distribution() -> Value {
        serde_json::from_str(CAPTURED_DISTRIBUTION).unwrap()
    }

    #[test]
    fn real_eleven_band_distribution_uses_position_and_preserves_flat_count() {
        let parsed = parse_distribution_payload(&captured_distribution()).unwrap();
        assert_eq!(parsed.up_count, Some(5235));
        assert_eq!(parsed.flat_count, Some(32));
        assert_eq!(parsed.down_count, Some(312));
        assert_eq!(parsed.limit_up_count, Some(110));
        assert_eq!(parsed.limit_down_count, Some(10));
        assert!(parsed.distribution_valid && parsed.breadth_valid);
        assert_eq!(
            parsed
                .distribution
                .iter()
                .map(|item| item.bucket.as_str())
                .collect::<Vec<_>>(),
            [
                "<-10%", "-10~-7%", "-7~-5%", "-5~-3%", "-3~0%", "0%", "0~3%", "3~5%", "5~7%",
                "7~10%", ">10%"
            ]
        );
        assert_eq!(
            parsed
                .distribution
                .iter()
                .map(|item| item.value)
                .collect::<Vec<_>>(),
            [7, 22, 13, 24, 246, 32, 1986, 2006, 850, 282, 111]
        );
        assert_eq!(
            parsed
                .distribution
                .iter()
                .map(|item| item.value)
                .sum::<u32>(),
            5579
        );
        let mut correct_first = captured_distribution();
        correct_first["data"]["table"][0]["key"] = json!("<-10%");
        assert_eq!(
            parse_distribution_payload(&correct_first)
                .unwrap()
                .distribution,
            parsed.distribution
        );
        let mut normalized = captured_distribution();
        for (row, item) in normalized["data"]["table"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .zip(&parsed.distribution)
        {
            row["key"] = json!(item.bucket);
        }
        assert_eq!(
            parse_distribution_payload(&normalized)
                .unwrap()
                .distribution,
            parsed.distribution
        );
    }

    #[test]
    fn distribution_rejects_unknown_duplicates_reordering_counts_and_incomplete_bands() {
        let reject = |payload: Value| assert!(parse_distribution_payload(&payload).is_err());
        let mut payload = captured_distribution();
        payload["data"]["table"].as_array_mut().unwrap().pop();
        reject(payload);
        let mut payload = captured_distribution();
        payload["data"]["table"][5]["key"] = json!("0~3");
        reject(payload);
        let mut payload = captured_distribution();
        payload["data"]["table"][1]["key"] = json!(">10%");
        reject(payload);
        let mut payload = captured_distribution();
        payload["data"]["table"].as_array_mut().unwrap().swap(1, 2);
        reject(payload);
        let mut payload = captured_distribution();
        payload["data"]["table"][2]["key"] = json!("-7~-5%");
        reject(payload);
        for value in [
            json!(-1),
            json!(0.5),
            json!(null),
            json!("N/A"),
            json!(2147483648u64),
        ] {
            let mut payload = captured_distribution();
            payload["data"]["table"][0]["value"] = value;
            reject(payload);
        }
        let mut payload = captured_distribution();
        payload["data"]["up"] = json!(5236);
        reject(payload);
        let mut payload = captured_distribution();
        payload["data"]["flat"] = json!(33);
        payload["data"]["up"] = json!(5234);
        reject(payload);
        for key in ["up", "flat", "down"] {
            let mut payload = captured_distribution();
            payload["data"].as_object_mut().unwrap().remove(key);
            reject(payload);
            let mut payload = captured_distribution();
            payload["data"][key] = json!(-1);
            reject(payload);
        }
    }

    fn page(date: &str, number: usize, total: usize, limit: usize, rows: Value) -> Value {
        json!({"status_code":0,"data":{"date":date,"page":{"page":number,"total":total,"limit":limit},"info":rows}})
    }

    #[test]
    fn pool_rows_keep_price_turnover_and_board_shape() {
        // 2026-12-11 线上抓取的真实行形状：is_again_limit 是 0/1 数字。
        let date = NaiveDate::from_ymd_opt(2026, 12, 11).unwrap();
        let payload = json!({"status_code":0,"status_msg":"success","data":{
            "page":{"limit":5,"total":4,"count":4,"page":1},
            "info":[
                {"code":"603166","is_new":0,"name":"福达股份","high_days_value":null,"market_id":17,
                 "change_tag":"FIRST_LIMIT","turnover":760124190.0,"is_again_limit":0,
                 "change_rate":9.9753,"market_type":"HS","latest":13.34},
                {"code":"000409","is_new":0,"name":"云鼎科技","high_days_value":null,"market_id":33,
                 "change_tag":"LIMIT_BACK","is_again_limit":1,"change_rate":10.0,"market_type":"HS","latest":10.32},
                {"code":"001255","is_new":0,"name":"博菲电气","high_days_value":null,"market_id":33,
                 "change_tag":"LIMIT_DOWN","turnover":72740360.0,"is_again_limit":0,"change_rate":-9.9928,"market_type":"HS","latest":24.86},
                {"code":"002612","is_new":0,"name":"朗姿股份","high_days_value":null,"market_id":33,
                 "is_again_limit":null,"change_rate":10.0063,"market_type":"HS","latest":17.59}
            ],
            "limit_up_count":{"today":{"num":57,"history_num":72,"rate":0.79,"open_num":15},
                              "yesterday":{"num":59,"history_num":87,"rate":0.68,"open_num":28}},
            "limit_down_count":{"today":{"num":6,"history_num":14,"rate":0.43,"open_num":8},
                                "yesterday":{"num":1,"history_num":6,"rate":0.17,"open_num":5}},
            "date":"20261211","msg":null,
            "trade_status":{"id":"non_trading_day","name":"非交易日","start_time":"00:00","end_time":"23:59:59.999"}
        },"status_msg":"success"});
        let mut pages = PoolPagination::new(Some(date), date);
        assert!(pages.accept(&payload).unwrap());
        let snapshot = pages.snapshot;
        assert_eq!(snapshot.trade_date, Some(date));
        assert_eq!(snapshot.stocks.len(), 4);
        let first = &snapshot.stocks[0];
        assert_eq!(first.latest, Some(13.34));
        assert_eq!(first.turnover, Some(760124190.0));
        assert_eq!(first.tag, Some(LimitPoolTag::First));
        assert_eq!(first.reopened, Some(false));
        let rebound = &snapshot.stocks[1];
        assert_eq!(rebound.tag, Some(LimitPoolTag::Rebound));
        assert_eq!(rebound.reopened, Some(true));
        assert_eq!(rebound.latest, Some(10.32));
        assert_eq!(rebound.turnover, None, "missing turnover must stay unknown");
        assert_eq!(snapshot.stocks[2].tag, Some(LimitPoolTag::LimitDown));
        assert_eq!(snapshot.stocks[2].change_rate, Some(-9.9928));
        // 未知形态与缺失的 is_again_limit 都不能伪造成首板。
        assert_eq!(snapshot.stocks[3].tag, None);
        assert_eq!(snapshot.stocks[3].reopened, None);
        assert_eq!(snapshot.summary.up, Some(57));
        assert_eq!(snapshot.summary.up_open, Some(15));
        assert_eq!(snapshot.summary.up_previous, Some(59));
        assert_eq!(snapshot.summary.down, Some(6));
        assert_eq!(snapshot.summary.down_open, Some(8));
        assert_eq!(snapshot.summary.down_previous, Some(1));
    }

    #[test]
    fn pool_without_summary_block_leaves_counts_unknown() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 11).unwrap();
        let mut pages = PoolPagination::new(Some(date), date);
        assert!(
            pages
                .accept(&page(
                    "20261211",
                    1,
                    1,
                    1,
                    json!([
            {"code":"603166","name":"福达股份","change_rate":9.9753}])
                ))
                .unwrap()
        );
        assert_eq!(pages.snapshot.summary, LimitPoolSummary::default());
        assert_eq!(pages.snapshot.stocks[0].latest, None);
    }
    #[test]
    fn pagination_preserves_percent_units_zero_and_missing() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
        let mut pages = PoolPagination::new(Some(date), date);
        assert!(!pages.accept(&page("20261208",1,3,2,json!([
            {"code":"000001","name":"一","change_rate":10.0158},{"code":"000002","name":"二","change_rate":0.0}]))).unwrap());
        assert_eq!(pages.page, 2);
        assert_eq!(pages.page_size, 2);
        assert!(
            pages
                .accept(&page(
                    "20261208",
                    2,
                    3,
                    2,
                    json!([{"code":"000003","name":"三","change_rate":null}])
                ))
                .unwrap()
        );
        assert_eq!(pages.snapshot.stocks[0].change_rate, Some(10.0158));
        assert_eq!(pages.snapshot.stocks[1].change_rate, Some(0.));
        assert_eq!(pages.snapshot.stocks[2].change_rate, None);
        assert_eq!(pages.snapshot.trade_date, Some(date));
    }
    #[test]
    fn malformed_duplicate_incomplete_or_wrong_day_pages_rejected() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
        for payload in [
            page("20261207", 1, 0, 200, json!([])),
            page("20261209", 1, 0, 200, json!([])),
            page("20261208", 2, 0, 200, json!([])),
            page("20261208", 1, 3, 200, json!([])),
            page("20261208", 1, 10001, 200, json!([])),
            page(
                "20261208",
                1,
                2,
                2,
                json!([{"code":"000001","name":"一"},{"code":"000001","name":"重复"}]),
            ),
        ] {
            assert!(
                PoolPagination::new(Some(date), date)
                    .accept(&payload)
                    .is_err()
            );
        }
        let mut pages = PoolPagination::new(None, date);
        assert!(
            !pages
                .accept(&page(
                    "20261207",
                    1,
                    3,
                    2,
                    json!([{"code":"000001","name":"一"},{"code":"000002","name":"二"}])
                ))
                .unwrap()
        );
        assert!(
            pages
                .accept(&page(
                    "20261208",
                    2,
                    3,
                    2,
                    json!([{"code":"000003","name":"三"}])
                ))
                .is_err()
        );
        assert_eq!(pages.snapshot.stocks.len(), 2);
        let mut empty = PoolPagination::new(None, date);
        assert!(
            empty
                .accept(&page("20261207", 1, 0, 200, json!([])))
                .unwrap()
        );
    }
    #[test]
    fn distribution_turnover_and_heat_use_real_zero_and_missing() {
        let mut payload = captured_distribution();
        payload["data"]["flat"] = json!(0);
        payload["data"]["up"] = json!(5267);
        payload["data"]["table"][5]["value"] = json!(0);
        payload["data"]["table"][6]["value"] = json!("2018");
        let distribution = parse_distribution_payload(&payload).unwrap();
        assert_eq!(distribution.flat_count, Some(0));
        assert!(distribution.breadth_valid);
        assert!(distribution.distribution_valid);
        let mut empty = captured_distribution();
        for key in ["up", "flat", "down"] {
            empty["data"][key] = json!(0);
        }
        for row in empty["data"]["table"].as_array_mut().unwrap() {
            row["value"] = json!(0);
        }
        let empty = parse_distribution_payload(&empty).unwrap();
        assert_eq!(empty.flat_count, Some(0));
        assert!(empty.distribution_valid);
        assert!(!empty.breadth_valid);
        assert!(
            parse_distribution_payload(
                &json!({"status_code":0,"data":{"table":[{"key":"A","value":-1}]}})
            )
            .is_err()
        );
        let turnover = parse_turnover_payload(&json!({"status_code":0,"data":{"charts":{"header":[
            {"key":"turnover","val":100.0},{"key":"turnover_pre","val":"90"},{"key":"turnover_change","val":-2.0}]}}})).unwrap();
        assert_eq!(turnover.turnover_change, Some(-2.));
        let hot = parse_hot_stocks_payload(&json!({"status_code":0,"data":{"stock_list":[{"code":"600519","name":"贵州茅台","rate":"12.5","rise_and_fall":0,
            "tag":{"concept_tag":["白酒","白酒"],"popularity_tag":"热门"}}]}}),10).unwrap();
        assert_eq!(hot[0].pct, Some(0.));
        assert_eq!(hot[0].heat, Some(12.5));
        assert_eq!(hot[0].tags, ["白酒", "热门"]);
    }
}
