//! Progressive market snapshots. Each independent source owns a cache slot, so a
//! slow turnover/pool endpoint cannot delay the breadth window's first frame.
use super::*;
use chrono::{Datelike, FixedOffset, NaiveDate};
use mystocks_domain::{HotRankItem, LimitDirection, MarketBreadthSnapshot};
use mystocks_infrastructure::ths::{HotPeriod, TurnoverData};
use mystocks_tdx::{BoardKind, RankMetric, SortOrder};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Overview,
    Distribution,
    Turnover,
    Sectors,
    Concepts,
    Hour,
    Day,
    LimitUp,
    LimitDown,
}
impl Part {
    const ALL: [Self; 9] = [
        Self::Overview,
        Self::Distribution,
        Self::Turnover,
        Self::Sectors,
        Self::Concepts,
        Self::Hour,
        Self::Day,
        Self::LimitUp,
        Self::LimitDown,
    ];
    fn index(self) -> usize {
        self as usize
    }
    fn label(self) -> &'static str {
        match self {
            Self::Overview => "市场宽度/历史",
            Self::Distribution => "涨跌分布",
            Self::Turnover => "成交额",
            Self::Sectors => "行业排行",
            Self::Concepts => "概念排行",
            Self::Hour => "小时人气",
            Self::Day => "日人气",
            Self::LimitUp => "涨停池",
            Self::LimitDown => "跌停池",
        }
    }
}

#[derive(Default)]
struct Slot {
    running: bool,
    sequence: u64,
    checked: Option<Instant>,
    success: bool,
    error: Option<String>,
}
impl Slot {
    fn invalidate(&mut self) {
        self.running = false;
        self.sequence = self.sequence.wrapping_add(1);
        self.checked = None;
        self.success = false;
        self.error = None;
    }
}

pub(super) struct MarketState {
    view: MarketView,
    calendar_date: NaiveDate,
    session_date: Option<NaiveDate>,
    summary_timestamp: Option<i64>,
    distribution_counts: Option<mystocks_domain::MarketBreadthCounts>,
    epoch: u64,
    refresh_needed: bool,
    slots: [Slot; 9],
}
impl Default for MarketState {
    fn default() -> Self {
        Self {
            view: MarketView::default(),
            calendar_date: china_today(),
            session_date: None,
            summary_timestamp: None,
            distribution_counts: None,
            epoch: 1,
            refresh_needed: false,
            slots: std::array::from_fn(|_| Slot::default()),
        }
    }
}
impl MarketState {
    pub(super) fn invalidate_rankings(&mut self) {
        for part in [Part::Sectors, Part::Concepts] {
            self.slots[part.index()].invalidate();
        }
    }
    fn reset_calendar(&mut self, date: NaiveDate) {
        if self.calendar_date == date {
            return;
        }
        let epoch = self.epoch.wrapping_add(1);
        *self = Self::default();
        self.calendar_date = date;
        self.epoch = epoch;
    }
    fn change_session(&mut self, date: NaiveDate, preserve_overview: bool) {
        if self.session_date == Some(date) {
            return;
        }
        self.session_date = Some(date);
        self.summary_timestamp = None;
        self.distribution_counts = None;
        self.epoch = self.epoch.wrapping_add(1);
        self.refresh_needed = true;
        self.view = MarketView::default();
        for part in Part::ALL {
            if part != Part::Overview || !preserve_overview {
                self.slots[part.index()].invalidate();
            }
        }
    }
    fn snapshot(&self) -> MarketView {
        let mut view = self.view.clone();
        view.loading = self.refresh_needed || self.slots.iter().any(|slot| slot.running);
        let errors: Vec<_> = Part::ALL
            .iter()
            .filter_map(|part| {
                self.slots[part.index()]
                    .error
                    .as_ref()
                    .map(|error| format!("{}：{error}", part.label()))
            })
            .collect();
        view.error = (!errors.is_empty()).then(|| errors.join("；"));
        view.sectors_error = self.slots[Part::Sectors.index()].error.clone();
        view.concepts_error = self.slots[Part::Concepts.index()].error.clone();
        view
    }
    fn reserve(
        &mut self,
        part: Part,
        generation: u64,
        force: bool,
        ttl: Duration,
    ) -> Option<Ticket> {
        let slot = &mut self.slots[part.index()];
        if slot.running
            || (!force
                && slot.checked.is_some_and(|at| {
                    at.elapsed()
                        < if slot.success {
                            ttl
                        } else {
                            Duration::from_secs(10)
                        }
                }))
        {
            return None;
        }
        slot.running = true;
        slot.sequence = slot.sequence.wrapping_add(1);
        Some(Ticket {
            part,
            generation,
            epoch: self.epoch,
            sequence: slot.sequence,
            calendar_date: self.calendar_date,
            session_date: self.session_date,
        })
    }
}

#[derive(Clone, Copy)]
struct Ticket {
    part: Part,
    generation: u64,
    epoch: u64,
    sequence: u64,
    calendar_date: NaiveDate,
    session_date: Option<NaiveDate>,
}

enum PartValue {
    Overview {
        snapshot: MarketBreadthSnapshot,
        warning: Option<String>,
    },
    Distribution(MarketBreadthSnapshot),
    Turnover(TurnoverData),
    Ranked(Vec<RankedRow>),
    Pool {
        date: NaiveDate,
        rows: Vec<LimitPoolRow>,
        summary: mystocks_domain::LimitPoolSummary,
    },
}

impl Services {
    pub(super) async fn fetch_market(&self, force: bool) -> ServiceResult<MarketView> {
        self.ensure_running()?;
        let network = self.network()?;
        let generation = self.generation();
        let config = self.config();
        let counts = lock(&self.inner.quotes)
            .breadth
            .as_ref()
            .filter(|value| value.fresh(Duration::from_secs(60)))
            .map(|value| value.value.clone());
        let tickets = {
            let mut state = lock(&self.inner.market);
            state.reset_calendar(china_today());
            if let Some(counts) = counts
                && let Some(date) = counts
                    .updated_at_ms
                    .and_then(china_date)
                    .filter(|date| *date <= state.calendar_date)
            {
                if state.session_date.is_none_or(|current| date > current) {
                    state.change_session(date, false);
                }
                if state.session_date == Some(date)
                    && summary_is_newer(counts.updated_at_ms, state.summary_timestamp)
                {
                    apply_counts(&mut state.view.summary, &mapping::breadth(&counts));
                    state.summary_timestamp = counts.updated_at_ms;
                }
            }
            let mut tickets = Vec::new();
            for part in Part::ALL {
                let ttl = match part {
                    Part::Overview => Duration::from_secs(
                        config.refresh.market_breadth_refresh_secs.clamp(10, 3600) as u64,
                    ),
                    Part::Sectors | Part::Concepts | Part::Hour | Part::Day => {
                        Duration::from_secs(config.refresh.hot_rank_poll_secs.clamp(10, 3600) as u64)
                    }
                    _ => Duration::from_secs(30),
                };
                if let Some(ticket) = state.reserve(part, generation, force, ttl) {
                    tickets.push(ticket);
                }
            }
            state.refresh_needed = false;
            tickets
        };
        for ticket in tickets {
            let services = self.clone();
            let network = network.clone();
            self.track(tokio::spawn(async move {
                let result = services.refresh_market_part(ticket, force, &network).await;
                services.commit_market_part(ticket, result);
            }));
        }
        // Existing data is immediately useful. On a cold start give local/fast
        // sources a short budget, then the runtime polls loading snapshots.
        let ready = {
            let state = lock(&self.inner.market);
            state.view.summary.up.is_some() || !state.view.timeline.is_empty()
        };
        if !ready {
            let _ = tokio::time::timeout(
                Duration::from_millis(180),
                self.inner.market_changed.notified(),
            )
            .await;
        }
        self.ensure_generation(generation)?;
        let mut view = lock(&self.inner.market).snapshot();
        let quotes = lock(&self.inner.quotes);
        view.indexes = quotes
            .values
            .values()
            .filter(|value| {
                super::quotes::MARKET_INDEX_PRESETS
                    .iter()
                    .any(|(code, _)| *code == value.security.canonical())
            })
            .map(mapping::index_row)
            .collect();
        Ok(view)
    }

    async fn refresh_market_part(
        &self,
        ticket: Ticket,
        force: bool,
        network: &NetworkServices,
    ) -> ServiceResult<PartValue> {
        self.ensure_generation(ticket.generation)?;
        let cancel = self.request_cancel();
        match ticket.part {
            Part::Overview => self.market_overview(force, network, &cancel).await,
            Part::Distribution => match network.ths.distribution(force, &cancel).await {
                Ok(value) => Ok(PartValue::Distribution(value)),
                Err(error) => {
                    self.ensure_generation(ticket.generation)?;
                    tracing::warn!(%error, "THS distribution failed; requesting TDX distribution");
                    let distribution = self
                        .client(Duration::from_secs(90))
                        .distribution_tdx()
                        .await
                        .map_err(|fallback| {
                            ServiceError::new(format!(
                                "THS 分布：{error}；TDX 后备分布：{fallback}"
                            ))
                        })?;
                    Ok(PartValue::Distribution(tdx_distribution_snapshot(
                        distribution,
                    )?))
                }
            },
            Part::Turnover => network
                .ths
                .turnover(force, &cancel)
                .await
                .map(PartValue::Turnover)
                .map_err(mapping::infrastructure_error),
            Part::Sectors | Part::Concepts => {
                // 大盘与旧悬浮窗的可见性、条数和排序配置独立，沿用 Qt 的 TDX 榜单。
                let (kind, count) = if ticket.part == Part::Sectors {
                    (BoardKind::Industry, 2000)
                } else {
                    (BoardKind::Concept, 100)
                };
                let values = self
                    .client(Duration::from_secs(60))
                    .hot_boards(kind, RankMetric::Percent, SortOrder::Descending, count)
                    .await
                    .map_err(mapping::tdx_error)?;
                Ok(PartValue::Ranked(
                    values.into_iter().map(mapping::ranked).collect(),
                ))
            }
            Part::Hour | Part::Day => {
                let period = if ticket.part == Part::Hour {
                    HotPeriod::Hour
                } else {
                    HotPeriod::Day
                };
                let values = network
                    .ths
                    .hot_stocks(period, 100, force, &cancel)
                    .await
                    .map_err(mapping::infrastructure_error)?;
                Ok(PartValue::Ranked(
                    values.into_iter().map(heat_row).collect(),
                ))
            }
            Part::LimitUp | Part::LimitDown => {
                let direction = if ticket.part == Part::LimitUp {
                    LimitDirection::Up
                } else {
                    LimitDirection::Down
                };
                let pool = network
                    .ths
                    .limit_pool(direction, ticket.session_date, force, &cancel)
                    .await
                    .map_err(mapping::infrastructure_error)?;
                let date = pool
                    .trade_date
                    .ok_or_else(|| ServiceError::new("涨跌停池缺少交易日期"))?;
                if ticket.session_date.is_some_and(|expected| expected != date) {
                    return Err(ServiceError::new("涨跌停池与市场宽度交易日期不同"));
                }
                let rows = pool
                    .stocks
                    .into_iter()
                    .map(|value| LimitPoolRow {
                        code: value.security.canonical(),
                        name: value.name,
                        pct: value.change_rate,
                        price: value.latest,
                        turnover: value.turnover,
                        streak: value
                            .tag
                            .map(|tag| {
                                // 跌停池只展示“跌停”；涨停池区分首板与回封。
                                if tag == mystocks_domain::LimitPoolTag::Rebound
                                    && value.reopened == Some(true)
                                {
                                    "回封"
                                } else {
                                    tag.label()
                                }
                                .to_string()
                            })
                            .unwrap_or_default(),
                        reopened: value.reopened.unwrap_or(false),
                        ..Default::default()
                    })
                    .collect();
                Ok(PartValue::Pool {
                    date,
                    rows,
                    summary: pool.summary,
                })
            }
        }
    }

    async fn market_overview(
        &self,
        force: bool,
        network: &NetworkServices,
        cancel: &CancellationToken,
    ) -> ServiceResult<PartValue> {
        let overview = match network.ths.overview(force, cancel).await {
            Ok(mut value) => match normalize_overview(&mut value) {
                Ok(()) => Some(value),
                Err(error) => {
                    tracing::warn!(message=%error, "THS overview is incomplete; requesting TDX history");
                    None
                }
            },
            Err(error) => {
                tracing::warn!(%error, "THS overview failed; requesting TDX history");
                None
            }
        };
        if let Some(mut snapshot) = overview {
            let cached = lock(&self.inner.quotes)
                .breadth
                .as_ref()
                .filter(|value| value.fresh(Duration::from_secs(30)))
                .map(|value| value.value.clone());
            let warning = if snapshot.flat_count.is_none() {
                let breadth = match cached {
                    Some(value) => Ok(value),
                    None => self.client(Duration::from_secs(15)).breadth(force).await,
                };
                match breadth {
                    Ok(value) => {
                        let counts = mapping::breadth(&value);
                        replace_complete_counts(&mut snapshot, &counts)
                            .err()
                            .map(|error| error.message)
                    }
                    Err(error) => Some(format!("完整市场计数不可用：{error}")),
                }
            } else {
                None
            };
            return Ok(PartValue::Overview { snapshot, warning });
        }
        if cancel.is_cancelled() {
            return Err(ServiceError::new("市场宽度请求已取消"));
        }
        let cached = lock(&self.inner.quotes)
            .breadth
            .as_ref()
            .filter(|value| value.fresh(Duration::from_secs(30)))
            .map(|value| value.value.clone());
        let client = self.client(Duration::from_secs(45));
        let breadth = match cached {
            Some(value) => value,
            None => client.breadth(force).await.map_err(mapping::tdx_error)?,
        };
        let mut snapshot = MarketBreadthSnapshot::default();
        snapshot.apply_counts(&mapping::breadth(&breadth));
        let timeline = client.market_timeline(&breadth).await;
        let warning = match timeline {
            Ok(history) => {
                snapshot.overview_timeline = history
                    .points
                    .into_iter()
                    .map(|point| mystocks_domain::MarketBreadthTimelinePoint {
                        timestamp_ms: point.timestamp_ms,
                        rise_count: Some(point.rise_count),
                        fall_count: Some(point.fall_count),
                        // 880005 分时只有上涨/下跌两列价格，没有平盘列。
                        flat_count: None,
                        limit_up_count: point.limit_up_count,
                        limit_down_count: point.limit_down_count,
                    })
                    .collect();
                snapshot.overview_valid = !snapshot.overview_timeline.is_empty();
                (!history.warnings.is_empty()).then(|| history.warnings.join("；"))
            }
            Err(error) => Some(format!("历史数据不可用：{error}")),
        };
        Ok(PartValue::Overview { snapshot, warning })
    }

    fn commit_market_part(&self, ticket: Ticket, result: ServiceResult<PartValue>) {
        if self.ensure_generation(ticket.generation).is_err() {
            return;
        }
        {
            let mut state = lock(&self.inner.market);
            if state.calendar_date != ticket.calendar_date
                || state.epoch != ticket.epoch
                || state.slots[ticket.part.index()].sequence != ticket.sequence
            {
                return;
            }
            let slot = &mut state.slots[ticket.part.index()];
            slot.running = false;
            slot.checked = Some(Instant::now());
            match result {
                Err(error) => {
                    slot.error = Some(error.message);
                    slot.success = false;
                }
                Ok(value) => {
                    slot.error = None;
                    slot.success = true;
                    match value {
                        PartValue::Overview { snapshot, warning } => {
                            let date = snapshot
                                .overview_timeline
                                .last()
                                .and_then(|point| china_date(point.timestamp_ms))
                                .or_else(|| snapshot.last_updated_at_ms.and_then(china_date));
                            if let Some(date) = date.filter(|date| *date <= state.calendar_date) {
                                if state.session_date.is_some_and(|current| date < current) {
                                    state.slots[Part::Overview.index()].success = false;
                                    state.slots[Part::Overview.index()].error =
                                        Some("历史来源交易日落后于当前行情，保留较新宽度".into());
                                    self.inner.market_changed.notify_waiters();
                                    return;
                                }
                                state.change_session(date, true);
                            }
                            state.slots[Part::Overview.index()].error = warning;
                            if summary_is_newer(
                                snapshot.last_updated_at_ms,
                                state.summary_timestamp,
                            ) {
                                if snapshot.up_count.is_some() {
                                    state.view.summary.up = snapshot.up_count;
                                }
                                if snapshot.down_count.is_some() {
                                    state.view.summary.down = snapshot.down_count;
                                }
                                if snapshot.flat_count.is_some() {
                                    state.view.summary.flat = snapshot.flat_count;
                                }
                                state.view.summary.limit_up = snapshot.limit_up_count;
                                state.view.summary.limit_down = snapshot.limit_down_count;
                                state.view.summary.updated_at = snapshot
                                    .last_updated_at_ms
                                    .map(display_stamp)
                                    .unwrap_or_default();
                                state.summary_timestamp = snapshot.last_updated_at_ms;
                            }
                            if let Some(counts) = state.distribution_counts.clone() {
                                apply_counts(&mut state.view.summary, &counts);
                            }
                            if !snapshot.overview_timeline.is_empty() {
                                state.view.timeline = snapshot
                                    .overview_timeline
                                    .into_iter()
                                    .map(|point| BreadthPoint {
                                        timestamp: point.timestamp_ms,
                                        up: point.rise_count,
                                        down: point.fall_count,
                                        flat: point.flat_count,
                                        limit_up: point.limit_up_count,
                                        limit_down: point.limit_down_count,
                                    })
                                    .collect();
                            }
                        }
                        PartValue::Distribution(snapshot) => {
                            let counts = snapshot.counts();
                            if counts.is_valid() {
                                apply_counts(&mut state.view.summary, &counts);
                                if counts.last_updated_at_ms.is_some() {
                                    state.summary_timestamp = counts.last_updated_at_ms;
                                }
                                state.distribution_counts = Some(counts);
                            }
                            state.view.distribution = snapshot
                                .distribution
                                .into_iter()
                                .map(|bucket| DistributionBucket {
                                    label: bucket.bucket,
                                    count: bucket.value,
                                })
                                .collect();
                        }
                        PartValue::Turnover(value) => {
                            state.view.summary.turnover = value.turnover;
                            state.view.summary.previous_turnover = value.turnover_pre;
                            state.view.summary.turnover_change = value.turnover_change;
                            state.view.summary.forecast = value.turnover_forecast;
                        }
                        PartValue::Ranked(values) => match ticket.part {
                            Part::Sectors => state.view.sectors = values,
                            Part::Concepts => state.view.concepts = values,
                            Part::Hour => state.view.hot_hour = values,
                            Part::Day => state.view.hot_day = values,
                            _ => {}
                        },
                        PartValue::Pool {
                            date,
                            rows,
                            summary,
                        } => {
                            state.view.limit_pool_summary =
                                mystocks_application::ui::LimitPoolSummaryView {
                                    up: summary.up,
                                    up_open: summary.up_open,
                                    up_previous: summary.up_previous,
                                    down: summary.down,
                                    down_open: summary.down_open,
                                    down_previous: summary.down_previous,
                                };
                            if state.session_date.is_none_or(|expected| expected == date) {
                                if ticket.part == Part::LimitUp {
                                    state.view.limit_up = rows;
                                } else {
                                    state.view.limit_down = rows;
                                }
                            } else {
                                state.slots[ticket.part.index()].error =
                                    Some("交易日期与宽度数据不一致".into());
                            }
                        }
                    }
                }
            }
        }
        self.inner.market_changed.notify_waiters();
    }
}

fn summary_is_newer(incoming: Option<i64>, current: Option<i64>) -> bool {
    match (incoming, current) {
        (Some(incoming), Some(current)) => incoming >= current,
        (_, None) => true,
        (None, Some(_)) => false,
    }
}

fn heat_row(value: HotRankItem) -> RankedRow {
    RankedRow {
        code: value
            .watch_code
            .map(|id| id.canonical())
            .unwrap_or(value.code),
        name: value.name,
        pct: value.pct,
        net_inflow: value.main_net_inflow,
        year_pct: value.year_pct,
        heat: value.heat,
        tags: value.tags,
        ..RankedRow::default()
    }
}
fn china_today() -> NaiveDate {
    tdx::projection::china_now().date()
}
fn china_date(timestamp: i64) -> Option<NaiveDate> {
    chrono::DateTime::from_timestamp_millis(timestamp)
        .map(|value| {
            value
                .with_timezone(&FixedOffset::east_opt(8 * 3600).unwrap())
                .date_naive()
        })
        .filter(|date| date.year() >= 2000)
}
fn display_stamp(timestamp: i64) -> String {
    chrono::DateTime::from_timestamp_millis(timestamp)
        .map(|value| {
            value
                .with_timezone(&FixedOffset::east_opt(8 * 3600).unwrap())
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}
fn apply_counts(summary: &mut MarketSummary, counts: &mystocks_domain::MarketBreadthCounts) {
    summary.up = counts.up_count;
    summary.flat = counts.flat_count;
    summary.down = counts.down_count;
    summary.limit_up = counts.limit_up_count;
    summary.limit_down = counts.limit_down_count;
    summary.updated_at = counts
        .last_updated_at_ms
        .map(display_stamp)
        .unwrap_or_default();
}
fn tdx_distribution_snapshot(
    distribution: tdx::Distribution,
) -> ServiceResult<MarketBreadthSnapshot> {
    let flat = distribution
        .buckets
        .iter()
        .find(|bucket| bucket.bucket == "0%")
        .map(|bucket| bucket.value);
    let sum = |negative: bool| -> Option<u32> {
        distribution
            .buckets
            .iter()
            .filter(|bucket| {
                bucket.bucket != "0%" && bucket.bucket.starts_with(['-', '<']) == negative
            })
            .try_fold(0u32, |sum, bucket| sum.checked_add(bucket.value))
    };
    let counts = mystocks_domain::MarketBreadthCounts {
        up_count: sum(false),
        flat_count: flat,
        down_count: sum(true),
        ..Default::default()
    };
    let complete = distribution.unclassified == 0
        && counts.total() == Some(distribution.total)
        && counts.is_valid();
    if !complete {
        return Err(ServiceError::new(
            "TDX 后备分布存在未分类证券或计数总和不一致",
        ));
    }
    let mut snapshot = MarketBreadthSnapshot {
        distribution: distribution
            .buckets
            .into_iter()
            .map(|bucket| mystocks_domain::MarketBreadthDistributionItem {
                bucket: bucket.bucket,
                value: bucket.value,
            })
            .collect(),
        distribution_valid: true,
        ..Default::default()
    };
    replace_complete_counts(&mut snapshot, &counts)?;
    Ok(snapshot)
}

fn replace_complete_counts(
    snapshot: &mut MarketBreadthSnapshot,
    counts: &mystocks_domain::MarketBreadthCounts,
) -> ServiceResult<()> {
    if !counts.is_valid() {
        return Err(ServiceError::new(
            "市场计数必须包含同来源的上涨/平盘/下跌有效总数",
        ));
    }
    // Replace the complete source tuple. Never subtract THS counts from a TDX
    // universe: suspended securities differ between those data providers.
    snapshot.up_count = counts.up_count;
    snapshot.flat_count = counts.flat_count;
    snapshot.down_count = counts.down_count;
    snapshot.limit_up_count = counts.limit_up_count;
    snapshot.limit_down_count = counts.limit_down_count;
    snapshot.breadth_valid = true;
    Ok(())
}

fn normalize_overview(snapshot: &mut MarketBreadthSnapshot) -> ServiceResult<()> {
    let date = snapshot
        .overview_timeline
        .iter()
        .filter_map(|point| china_date(point.timestamp_ms))
        .filter(|date| *date <= china_today())
        .max()
        .ok_or_else(|| ServiceError::new("THS 未返回有效交易日历史"))?;
    snapshot.overview_timeline.retain(|point| {
        china_date(point.timestamp_ms) == Some(date)
            && point.rise_count.is_some()
            && point.fall_count.is_some()
    });
    snapshot
        .overview_timeline
        .sort_by_key(|point| point.timestamp_ms);
    snapshot
        .overview_timeline
        .dedup_by_key(|point| point.timestamp_ms);
    snapshot.last_updated_at_ms = snapshot
        .overview_timeline
        .last()
        .map(|point| point.timestamp_ms);
    if snapshot.overview_timeline.is_empty() {
        return Err(ServiceError::new("THS 未返回完整上涨/下跌历史"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::IsolatedDirectory;
    use super::*;

    #[tokio::test]
    async fn market_boards_ignore_legacy_floating_visibility_and_count() {
        let directory = IsolatedDirectory::new();
        let services = directory.services();
        let mut config = Config::default();
        config.watch.hot_sector_visible = false;
        config.watch.hot_concept_visible = false;
        config.watch.hot_sector_count = 1;
        config.watch.hot_concept_count = 1;
        services.configure(&config).await.unwrap();
        {
            let mut state = lock(&services.inner.market);
            state.view.summary.up = Some(100);
            state.view.sectors = vec![RankedRow {
                code: "tdx:main:1:880301".into(),
                name: "行业".into(),
                board: true,
                ..Default::default()
            }];
            state.view.concepts = vec![RankedRow {
                code: "tdx:main:1:880801".into(),
                name: "概念".into(),
                board: true,
                ..Default::default()
            }];
            for slot in &mut state.slots {
                slot.checked = Some(Instant::now());
                slot.success = true;
            }
            state.invalidate_rankings();
        }
        // 有缓存时 fetch 不让出执行权，可在任何网络任务运行前检查已排入的请求。
        let view = services.fetch_market(false).await.unwrap();
        assert_eq!(view.sectors[0].code, "tdx:main:1:880301");
        assert_eq!(view.concepts[0].code, "tdx:main:1:880801");
        {
            let state = lock(&services.inner.market);
            assert!(state.slots[Part::Sectors.index()].running);
            assert!(state.slots[Part::Concepts.index()].running);
        }
        services.shutdown().await;
    }

    #[tokio::test]
    #[ignore = "explicit live TDX board acceptance; requires network"]
    async fn live_market_boards_load_tdx_rankings_and_members() {
        let directory = IsolatedDirectory::new();
        let services = directory.services();
        let result: anyhow::Result<()> = async {
            let mut config = Config::default();
            config.watch.hot_sector_visible = false;
            config.watch.hot_concept_visible = false;
            services.configure(&config).await?;
            services.prepare(false).await?;
            let network = services.network()?;
            let tickets: Vec<_> = {
                let mut state = lock(&services.inner.market);
                [Part::Sectors, Part::Concepts]
                    .into_iter()
                    .map(|part| {
                        state
                            .reserve(part, services.generation(), true, Duration::ZERO)
                            .unwrap()
                    })
                    .collect()
            };
            for ticket in tickets {
                let PartValue::Ranked(rows) =
                    services.refresh_market_part(ticket, true, &network).await?
                else {
                    anyhow::bail!("not a board ranking");
                };
                println!(
                    "{}: count={} first={:?}",
                    ticket.part.label(),
                    rows.len(),
                    rows.first()
                );
                anyhow::ensure!(
                    rows.len() > 1,
                    "board ranking is empty or truncated to floating count"
                );
                anyhow::ensure!(
                    rows.iter()
                        .all(|row| row.board && row.code.starts_with("tdx:main:1:88")),
                    "non-TDX board identity"
                );
                let board = &rows[0];
                let members = services
                    .fetch_constituents(&board.code, &board.name)
                    .await?;
                println!("{} members: {}", board.name, members.rows.len());
                anyhow::ensure!(!members.rows.is_empty(), "board has no members");
                services.commit_market_part(ticket, Ok(PartValue::Ranked(rows)));
            }
            let view = lock(&services.inner.market).snapshot();
            anyhow::ensure!(!view.sectors.is_empty() && !view.concepts.is_empty());
            Ok(())
        }
        .await;
        services.shutdown().await;
        result.unwrap();
    }

    #[test]
    fn complete_source_counts_replace_overview_without_mixing_universes() {
        let mut snapshot = MarketBreadthSnapshot {
            up_count: Some(5235),
            down_count: Some(312),
            limit_up_count: Some(110),
            flat_count: None,
            ..Default::default()
        };
        let tdx = mystocks_domain::MarketBreadthCounts {
            up_count: Some(5220),
            flat_count: Some(55),
            down_count: Some(310),
            limit_up_count: Some(108),
            limit_down_count: Some(4),
            last_updated_at_ms: None,
        };
        replace_complete_counts(&mut snapshot, &tdx).unwrap();
        assert_eq!(snapshot.up_count, Some(5220));
        assert_eq!(snapshot.down_count, Some(310));
        assert_eq!(snapshot.flat_count, Some(55));
        assert_eq!(snapshot.counts().total(), Some(5585));
        assert!(snapshot.breadth_valid);
        let before = snapshot.clone();
        assert!(
            replace_complete_counts(
                &mut snapshot,
                &mystocks_domain::MarketBreadthCounts::default()
            )
            .is_err()
        );
        assert_eq!(snapshot, before);
        let ths = mystocks_domain::MarketBreadthCounts {
            up_count: Some(5235),
            flat_count: Some(32),
            down_count: Some(312),
            limit_up_count: Some(110),
            limit_down_count: Some(10),
            last_updated_at_ms: None,
        };
        replace_complete_counts(&mut snapshot, &ths).unwrap();
        assert_eq!(snapshot.counts().total(), Some(5579));
        assert_eq!(snapshot.flat_count, Some(32));
        assert_eq!(snapshot.up_count, Some(5235));
    }
    #[test]
    fn fallback_distribution_derives_flat_from_its_own_scan() {
        let buckets = tdx::market::DISTRIBUTION_LABELS
            .into_iter()
            .enumerate()
            .map(|(i, label)| tdx::DistributionBucket {
                bucket: label.into(),
                value: if i == 5 { 7 } else { 1 },
            })
            .collect();
        let distribution = tdx::Distribution {
            buckets,
            source: "tdx".into(),
            total: 17,
            unclassified: 0,
        };
        let snapshot = tdx_distribution_snapshot(distribution.clone()).unwrap();
        assert_eq!(
            (snapshot.up_count, snapshot.flat_count, snapshot.down_count),
            (Some(5), Some(7), Some(5))
        );
        assert!(snapshot.breadth_valid);
        assert!(
            tdx_distribution_snapshot(tdx::Distribution {
                unclassified: 1,
                ..distribution
            })
            .is_err()
        );
    }

    #[test]
    fn slower_history_never_overwrites_a_newer_quote_summary() {
        assert!(!summary_is_newer(Some(1_000), Some(2_000)));
        assert!(summary_is_newer(Some(2_000), Some(1_000)));
        assert!(!summary_is_newer(None, Some(2_000)));
        assert!(summary_is_newer(Some(1_000), None));
    }

    #[test]
    fn changing_session_discards_undated_enrichment_and_old_tasks() {
        let mut state = MarketState::default();
        state.view.summary.turnover = Some(12.0);
        state.view.distribution.push(DistributionBucket {
            label: "0%".into(),
            count: 10,
        });
        let ticket = state
            .reserve(Part::Turnover, 1, false, Duration::from_secs(30))
            .unwrap();
        state.change_session(NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(), false);
        assert!(state.snapshot().loading);
        assert!(!state.slots[Part::Overview.index()].running);
        assert_ne!(ticket.epoch, state.epoch);
        assert!(state.view.summary.turnover.is_none());
        assert!(state.view.distribution.is_empty());
        assert!(!state.slots[Part::Turnover.index()].running);
    }
    #[test]
    fn failed_sources_cool_down_while_other_sources_continue() {
        let mut state = MarketState::default();
        let _ = state
            .reserve(Part::Overview, 1, false, Duration::from_secs(10))
            .unwrap();
        assert!(
            state
                .reserve(Part::Overview, 1, true, Duration::ZERO)
                .is_none()
        );
        state.slots[0].running = false;
        state.slots[0].checked = Some(Instant::now());
        assert!(
            state
                .reserve(Part::Overview, 1, false, Duration::from_secs(10))
                .is_none()
        );
        assert!(
            state
                .reserve(Part::Turnover, 1, false, Duration::from_secs(30))
                .is_some()
        );
    }
}
