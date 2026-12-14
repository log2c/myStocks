//! Pure calculation for an absence summary; no UI, clocks, alert types, or I/O.
//!
//! Integration contract:
//! - On explicit global privacy hide, call `begin(&quotes, clock, alert_sequence)`.
//!   Repeated hides do not replace the original baseline.
//! - After merging quotes, call `observe` for changed snapshots (including indices),
//!   or `observe_quotes` with the complete watched/index map. Feed every accepted
//!   update to retain observed extrema; endpoint snapshots cannot recover a path.
//! - On explicit privacy restore, call `finish` with the complete current map.
//!   A temporary peek MUST NOT call `finish` (or start another baseline).
//! - For ordinary reading presence, begin when neither hover nor focus indicates
//!   reading, and finish on return. Publish that summary only when
//!   `meets_reading_threshold()` is true. Explicit privacy intervals need no minimum.
//!   While privacy is hidden, hover/focus/peek must not finish the interval.
//!
//! `AwayClock::monotonic` is a duration from a fixed caller-owned epoch (for example,
//! `Instant::elapsed`). Wall/source timestamps never determine absence duration.
//! The caller may supply a session generation, changed on any relevant session
//! rollover. Without a generation, a source UTC-date change conservatively breaks
//! comparison; timestamps alone cannot identify every exchange session transition.
//! Sequence values must be cumulative alert-event counters, not retained-list sizes.

use mystocks_domain::{QuoteSnapshot, SecurityId};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, time::Duration};

pub const READING_ABSENCE_THRESHOLD: Duration = Duration::from_secs(60);
pub const DEFAULT_AWAY_ROW_LIMIT: usize = 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AwayClock {
    pub monotonic: Duration,
    pub wall_time_ms: Option<i64>,
    /// Caller-owned session generation; never a wall-clock timestamp.
    pub session_id: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AwayOptions {
    /// Rows are ranked by absolute baseline movement, then by SecurityId.
    /// Counts always cover the entire starting universe, before truncation.
    pub row_limit: usize,
    /// Used for wall/source age and gaps between source observations.
    pub stale_after: Duration,
}

impl Default for AwayOptions {
    fn default() -> Self {
        Self {
            row_limit: DEFAULT_AWAY_ROW_LIMIT,
            stale_after: Duration::from_secs(60),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AwayRowFlags {
    pub baseline_unavailable: bool,
    pub current_unavailable: bool,
    /// Missing/invalid observations, unknown timestamps, stale observations,
    /// source gaps, or discontinuities. Extrema are observations, not market highs.
    pub has_gaps: bool,
    pub stale: bool,
    pub missing_timestamp: bool,
    pub missing_pre_close: bool,
    pub out_of_order: bool,
    /// A source timestamp is in the future relative to a supplied wall clock.
    pub clock_skew: bool,
    pub reset_observed: bool,
    pub previous_close_changed: bool,
    pub session_changed: bool,
}

/// Price values are per security. Cost is metadata, never aggregated across rows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AwayStockRow {
    pub security: SecurityId,
    pub name: String,
    pub cost: Option<f64>,
    pub baseline_price: Option<f64>,
    pub current_price: Option<f64>,
    /// Percent relative to this row's price at begin, NOT relative to previous close.
    pub baseline_move_pct: Option<f64>,
    pub baseline_day_pct: Option<f64>,
    pub current_day_pct: Option<f64>,
    /// Includes the valid starting price and all valid observations in the interval.
    /// All extrema are suppressed after a reset or continuity break.
    pub observed_high: Option<f64>,
    pub observed_low: Option<f64>,
    pub observed_high_at_ms: Option<i64>,
    pub observed_low_at_ms: Option<i64>,
    pub baseline_quote_at_ms: Option<i64>,
    pub current_quote_at_ms: Option<i64>,
    /// Quote ages use the supplied wall time, independently of monotonic duration.
    pub baseline_age: Option<Duration>,
    pub current_age: Option<Duration>,
    pub max_source_gap: Duration,
    pub flags: AwayRowFlags,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AwaySummary {
    pub elapsed: Duration,
    pub started_at_ms: Option<i64>,
    pub finished_at_ms: Option<i64>,
    pub alert_sequence_at_start: u64,
    pub alert_sequence_at_finish: u64,
    pub alerts_during_away: u64,
    /// Reset/rollover of the counter cannot be reconstructed from two sequences.
    pub alert_sequence_regressed: bool,
    pub monotonic_regressed: bool,
    pub wall_clock_regressed: bool,
    pub total_stocks: usize,
    pub up_count: usize,
    pub down_count: usize,
    pub unchanged_count: usize,
    pub unavailable_count: usize,
    pub stale_count: usize,
    pub has_gaps: bool,
    pub omitted_rows: usize,
    pub rows: Vec<AwayStockRow>,
}

impl AwaySummary {
    pub fn meets_reading_threshold(&self) -> bool {
        self.elapsed >= READING_ABSENCE_THRESHOLD
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AwayTracker {
    options: AwayOptions,
    active: Option<AwayPeriod>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct AwayPeriod {
    started: AwayClock,
    last_monotonic: Duration,
    last_wall_time_ms: Option<i64>,
    monotonic_regressed: bool,
    wall_clock_regressed: bool,
    alert_sequence: u64,
    stocks: BTreeMap<SecurityId, TrackedQuote>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct TrackedQuote {
    baseline: QuoteSnapshot,
    current: Option<QuoteSnapshot>,
    previous_close: Option<f64>,
    latest_source_ms: Option<i64>,
    high: Option<(f64, Option<i64>)>,
    low: Option<(f64, Option<i64>)>,
    max_source_gap: Duration,
    flags: AwayRowFlags,
}

impl AwayTracker {
    pub fn new(options: AwayOptions) -> Self {
        Self {
            options,
            active: None,
        }
    }

    pub fn is_away(&self) -> bool {
        self.active.is_some()
    }

    /// Returns false if already away; an active baseline is never overwritten.
    /// Only securities present in this map can appear in the finished summary.
    pub fn begin(
        &mut self,
        quotes: &BTreeMap<SecurityId, QuoteSnapshot>,
        now: AwayClock,
        alert_sequence: u64,
    ) -> bool {
        if self.is_away() {
            return false;
        }
        let stocks = quotes
            .iter()
            .map(|(security, quote)| {
                let mut tracked = TrackedQuote::new(quote.clone());
                // Defend against an inconsistent map key without assigning another
                // security's price to this baseline.
                if security != &quote.security {
                    tracked.baseline.price = None;
                    tracked.baseline.reset_data = true;
                    tracked.current = None;
                    tracked.high = None;
                    tracked.low = None;
                    tracked.flags.baseline_unavailable = true;
                    tracked.flags.reset_observed = true;
                    tracked.flags.has_gaps = true;
                } else {
                    tracked.observe(quote, now, now, &self.options);
                }
                (security.clone(), tracked)
            })
            .collect();
        self.active = Some(AwayPeriod {
            started: now,
            last_monotonic: now.monotonic,
            last_wall_time_ms: now.wall_time_ms,
            monotonic_regressed: false,
            wall_clock_regressed: false,
            alert_sequence,
            stocks,
        });
        true
    }

    /// Accept a post-merge snapshot; never pass unmerged partial quote patches.
    /// Returns false when inactive or when this security was absent at begin.
    /// Older source timestamps are flagged and ignored, never made current.
    pub fn observe(&mut self, quote: &QuoteSnapshot, now: AwayClock) -> bool {
        let Some(period) = self.active.as_mut() else {
            return false;
        };
        period.note_clock(now);
        let Some(tracked) = period.stocks.get_mut(&quote.security) else {
            return false;
        };
        tracked.observe(quote, period.started, now, &self.options);
        true
    }

    /// The map must be complete. An absent starting security is marked unavailable;
    /// new securities are ignored. Use `observe` for a partial batch instead.
    pub fn observe_quotes(&mut self, quotes: &BTreeMap<SecurityId, QuoteSnapshot>, now: AwayClock) {
        let Some(period) = self.active.as_mut() else {
            return;
        };
        period.note_clock(now);
        for (security, tracked) in &mut period.stocks {
            match quotes
                .get(security)
                .filter(|quote| &quote.security == security)
            {
                Some(quote) => tracked.observe(quote, period.started, now, &self.options),
                None => {
                    tracked.current = None;
                    tracked.flags.has_gaps = true;
                    tracked.note_session(period.started, now);
                }
            }
        }
    }

    /// Ends an interval exactly once, incorporating the current complete quote map.
    /// An empty map reports missing rows, rather than reusing their last prices.
    pub fn finish(
        &mut self,
        quotes: &BTreeMap<SecurityId, QuoteSnapshot>,
        now: AwayClock,
        alert_sequence: u64,
    ) -> Option<AwaySummary> {
        self.observe_quotes(quotes, now);
        let period = self.active.take()?;
        let mut summary = AwaySummary {
            // Keep the monotonic high-water mark if a caller accidentally regresses.
            elapsed: period
                .last_monotonic
                .saturating_sub(period.started.monotonic),
            started_at_ms: period.started.wall_time_ms,
            finished_at_ms: now.wall_time_ms,
            alert_sequence_at_start: period.alert_sequence,
            alert_sequence_at_finish: alert_sequence,
            alerts_during_away: alert_sequence.saturating_sub(period.alert_sequence),
            alert_sequence_regressed: alert_sequence < period.alert_sequence,
            monotonic_regressed: period.monotonic_regressed,
            wall_clock_regressed: period.wall_clock_regressed,
            total_stocks: period.stocks.len(),
            ..AwaySummary::default()
        };
        for (security, tracked) in period.stocks {
            let row = tracked.into_row(security, period.started, now, &self.options);
            match row.baseline_move_pct {
                Some(value) if value > 0.0 => summary.up_count += 1,
                Some(value) if value < 0.0 => summary.down_count += 1,
                Some(_) => summary.unchanged_count += 1,
                None => summary.unavailable_count += 1,
            }
            summary.stale_count += usize::from(row.flags.stale);
            summary.has_gaps |= row.flags.has_gaps;
            summary.rows.push(row);
        }
        summary.has_gaps |= summary.alert_sequence_regressed
            || summary.monotonic_regressed
            || summary.wall_clock_regressed;
        summary.rows.sort_by(|a, b| {
            // Comparable movement first, greatest absolute move first, stable ties.
            match (a.baseline_move_pct, b.baseline_move_pct) {
                (Some(a_pct), Some(b_pct)) => b_pct.abs().total_cmp(&a_pct.abs()),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            }
            .then_with(|| a.security.cmp(&b.security))
        });
        summary.omitted_rows = summary.rows.len().saturating_sub(self.options.row_limit);
        summary.rows.truncate(self.options.row_limit);
        Some(summary)
    }
}

impl AwayPeriod {
    fn note_clock(&mut self, now: AwayClock) {
        self.monotonic_regressed |= now.monotonic < self.last_monotonic;
        self.last_monotonic = self.last_monotonic.max(now.monotonic);
        if let (Some(previous), Some(current)) = (self.last_wall_time_ms, now.wall_time_ms) {
            self.wall_clock_regressed |= current < previous;
        }
        if now.wall_time_ms.is_some() {
            self.last_wall_time_ms = now.wall_time_ms;
        }
    }
}

impl TrackedQuote {
    fn new(baseline: QuoteSnapshot) -> Self {
        let price = valid_price(&baseline);
        let flags = AwayRowFlags {
            baseline_unavailable: price.is_none(),
            has_gaps: price.is_none(),
            ..AwayRowFlags::default()
        };
        let sample = price.map(|price| (price, baseline.updated_at_ms));
        Self {
            previous_close: positive(baseline.pre_close),
            latest_source_ms: baseline.updated_at_ms,
            current: Some(baseline.clone()),
            high: sample,
            low: sample,
            max_source_gap: Duration::ZERO,
            flags,
            baseline,
        }
    }

    fn note_session(&mut self, start: AwayClock, now: AwayClock) {
        // A disappearing/appearing session token is also unknown continuity.
        self.flags.session_changed |= start.session_id != now.session_id;
    }

    fn observe(
        &mut self,
        quote: &QuoteSnapshot,
        start: AwayClock,
        now: AwayClock,
        options: &AwayOptions,
    ) {
        self.note_session(start, now);
        self.flags.reset_observed |= quote.reset_data;
        self.flags.missing_timestamp |= quote.updated_at_ms.is_none();
        if let Some(age) = quote_age(now.wall_time_ms, quote.updated_at_ms) {
            self.flags.has_gaps |= age >= options.stale_after;
        }
        self.flags.clock_skew |= matches!((now.wall_time_ms, quote.updated_at_ms),
            (Some(wall), Some(source)) if source > wall);
        if let (Some(previous), Some(incoming)) = (self.latest_source_ms, quote.updated_at_ms) {
            if incoming < previous {
                self.flags.out_of_order = true;
                self.flags.has_gaps = true;
                return;
            }
            let gap = timestamp_distance(incoming, previous);
            self.max_source_gap = self.max_source_gap.max(gap);
            self.flags.has_gaps |= gap >= options.stale_after;
        }
        if start.session_id.is_none()
            && now.session_id.is_none()
            && let (Some(baseline), Some(current)) =
                (self.baseline.updated_at_ms, quote.updated_at_ms)
        {
            self.flags.session_changed |=
                baseline.div_euclid(86_400_000) != current.div_euclid(86_400_000);
        }
        let previous_close = positive(quote.pre_close);
        self.flags.missing_pre_close |= previous_close.is_none();
        // A missing previous close is a gap; it never overwrites a known reference.
        // A later known reference must still agree with the last known one.
        if let Some(value) = previous_close {
            self.flags.previous_close_changed |=
                self.previous_close.is_some_and(|old| old != value);
            self.previous_close = Some(value);
        }
        self.latest_source_ms = quote.updated_at_ms.or(self.latest_source_ms);
        self.current = Some(quote.clone());
        let price = valid_price(quote);
        self.flags.has_gaps |= price.is_none()
            || self.flags.missing_timestamp
            || self.flags.clock_skew
            || self.flags.missing_pre_close
            || self.discontinuous();
        if let Some(price) = price {
            if self.high.is_none_or(|(high, _)| price > high) {
                self.high = Some((price, quote.updated_at_ms));
            }
            if self.low.is_none_or(|(low, _)| price < low) {
                self.low = Some((price, quote.updated_at_ms));
            }
        }
    }

    fn discontinuous(&self) -> bool {
        self.flags.reset_observed || self.flags.previous_close_changed || self.flags.session_changed
    }

    fn into_row(
        mut self,
        security: SecurityId,
        start: AwayClock,
        now: AwayClock,
        options: &AwayOptions,
    ) -> AwayStockRow {
        let baseline_price = valid_price(&self.baseline);
        let current_price = self.current.as_ref().and_then(valid_price);
        let baseline_age = quote_age(start.wall_time_ms, self.baseline.updated_at_ms);
        let current_quote_at_ms = self.current.as_ref().and_then(|quote| quote.updated_at_ms);
        let current_age = quote_age(now.wall_time_ms, current_quote_at_ms);
        self.flags.current_unavailable = current_price.is_none();
        self.flags.stale = current_age.is_some_and(|age| age >= options.stale_after);
        self.flags.has_gaps |=
            self.flags.current_unavailable || self.flags.stale || self.discontinuous();
        let baseline_move_pct = if self.discontinuous() {
            None
        } else {
            percent(current_price, baseline_price)
        };
        let (high, low) = if self.discontinuous() {
            (None, None)
        } else {
            (self.high, self.low)
        };
        let metadata = self.current.as_ref().unwrap_or(&self.baseline);
        AwayStockRow {
            security,
            name: metadata.name.clone(),
            cost: positive(metadata.cost),
            baseline_price,
            current_price,
            baseline_move_pct,
            baseline_day_pct: day_pct(&self.baseline),
            current_day_pct: self.current.as_ref().and_then(day_pct),
            observed_high: high.map(|(value, _)| value),
            observed_low: low.map(|(value, _)| value),
            observed_high_at_ms: high.and_then(|(_, timestamp)| timestamp),
            observed_low_at_ms: low.and_then(|(_, timestamp)| timestamp),
            baseline_quote_at_ms: self.baseline.updated_at_ms,
            current_quote_at_ms,
            baseline_age,
            current_age,
            max_source_gap: self.max_source_gap,
            flags: self.flags,
        }
    }
}

fn positive(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite() && *value > 0.0)
}

fn valid_price(quote: &QuoteSnapshot) -> Option<f64> {
    if quote.reset_data {
        None
    } else {
        positive(quote.price)
    }
}

fn percent(price: Option<f64>, reference: Option<f64>) -> Option<f64> {
    let value = (positive(price)? - positive(reference)?) / positive(reference)? * 100.0;
    value.is_finite().then_some(value)
}

fn day_pct(quote: &QuoteSnapshot) -> Option<f64> {
    percent(valid_price(quote), quote.pre_close)
}

fn quote_age(wall: Option<i64>, source: Option<i64>) -> Option<Duration> {
    Some(timestamp_distance(wall?, source?))
}

fn timestamp_distance(later: i64, earlier: i64) -> Duration {
    // i128 avoids overflow for the full i64 timestamp range; its difference fits u64.
    Duration::from_millis((i128::from(later) - i128::from(earlier)).max(0) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clock(seconds: u64) -> AwayClock {
        AwayClock {
            monotonic: Duration::from_secs(seconds),
            wall_time_ms: Some(seconds as i64 * 1_000),
            session_id: Some(1),
        }
    }

    fn quote(code: &str, price: f64, seconds: i64) -> QuoteSnapshot {
        let mut quote = QuoteSnapshot::new(SecurityId::parse(code).unwrap());
        quote.name = code.to_owned();
        quote.price = Some(price);
        quote.pre_close = Some(100.0);
        quote.updated_at_ms = Some(seconds * 1_000);
        quote
    }

    fn map(quotes: &[QuoteSnapshot]) -> BTreeMap<SecurityId, QuoteSnapshot> {
        quotes
            .iter()
            .map(|quote| (quote.security.clone(), quote.clone()))
            .collect()
    }

    fn near(actual: Option<f64>, expected: f64) {
        assert!(
            (actual.unwrap() - expected).abs() < 1e-9,
            "{actual:?} != {expected}"
        );
    }

    #[test]
    fn captures_path_and_separates_baseline_from_day_change() {
        let baseline = quote("SH600519", 110.0, 10);
        let mut tracker = AwayTracker::default();
        assert!(tracker.begin(&map(&[baseline]), clock(10), 7));
        tracker.observe(&quote("SH600519", 125.0, 20), clock(20));
        tracker.observe(&quote("SH600519", 105.0, 30), clock(30));
        let summary = tracker
            .finish(&map(&[quote("SH600519", 121.0, 40)]), clock(40), 10)
            .unwrap();
        let row = &summary.rows[0];
        near(row.baseline_move_pct, 10.0);
        near(row.baseline_day_pct, 10.0);
        near(row.current_day_pct, 21.0);
        assert_eq!(
            (row.observed_high, row.observed_low),
            (Some(125.0), Some(105.0))
        );
        assert_eq!(
            (row.observed_high_at_ms, row.observed_low_at_ms),
            (Some(20_000), Some(30_000))
        );
        assert_eq!(
            (row.baseline_quote_at_ms, row.current_quote_at_ms),
            (Some(10_000), Some(40_000))
        );
        assert_eq!((summary.up_count, summary.alerts_during_away), (1, 3));
        assert_eq!(summary.elapsed, Duration::from_secs(30));
        assert!(!summary.has_gaps);
        assert!(!tracker.is_away());
        assert!(tracker.finish(&BTreeMap::new(), clock(50), 10).is_none());
    }

    #[test]
    fn privacy_reentry_and_peek_keep_original_baseline() {
        let mut tracker = AwayTracker::default();
        let start = map(&[quote("SH600519", 100.0, 0)]);
        assert!(tracker.begin(&start, clock(0), 2));
        // Peek reads current quotes but performs no finish; updates still accumulate.
        tracker.observe(&quote("SH600519", 115.0, 5), clock(5));
        assert!(tracker.is_away());
        assert!(!tracker.begin(&map(&[quote("SH600519", 115.0, 5)]), clock(5), 3));
        let summary = tracker
            .finish(&map(&[quote("SH600519", 110.0, 10)]), clock(10), 4)
            .unwrap();
        assert_eq!(summary.rows[0].baseline_price, Some(100.0));
        assert_eq!(summary.rows[0].observed_high, Some(115.0));
        assert_eq!(summary.alerts_during_away, 2);
        // Explicit restore can publish even a brief privacy interval.
        assert!(!summary.meets_reading_threshold());
    }

    #[test]
    fn reading_threshold_uses_monotonic_time_despite_wall_regression() {
        for seconds in [59, 60] {
            let mut tracker = AwayTracker::default();
            let quotes = map(&[quote("SH600519", 100.0, 100)]);
            tracker.begin(&quotes, clock(100), 5);
            let now = AwayClock {
                wall_time_ms: Some(1_000),
                ..clock(100 + seconds)
            };
            let summary = tracker.finish(&quotes, now, 2).unwrap();
            assert_eq!(summary.meets_reading_threshold(), seconds >= 60);
            assert!(summary.wall_clock_regressed);
            assert!(summary.rows[0].flags.clock_skew);
            assert!(summary.alert_sequence_regressed);
            assert_eq!(summary.alerts_during_away, 0);
        }
    }

    #[test]
    fn bounded_rows_include_indices_and_counts_cover_all_starting_securities() {
        let mut tracker = AwayTracker::new(AwayOptions {
            row_limit: 2,
            ..AwayOptions::default()
        });
        let start = map(&[
            quote("SH600519", 100.0, 0),
            quote("SZ000001", 100.0, 0),
            quote("HSI", 100.0, 0),
            quote("SH000001", 100.0, 0),
        ]);
        tracker.begin(&start, clock(0), 0);
        assert!(!tracker.observe(&quote("HK00700", 900.0, 10), clock(10)));
        let end = map(&[
            quote("SH600519", 110.0, 10),
            quote("SZ000001", 90.0, 10),
            quote("HSI", 100.0, 10),
            quote("SH000001", 120.0, 10),
            quote("HK00700", 900.0, 10),
        ]);
        let summary = tracker.finish(&end, clock(10), 0).unwrap();
        assert_eq!((summary.total_stocks, summary.omitted_rows), (4, 2));
        assert_eq!(
            (
                summary.up_count,
                summary.down_count,
                summary.unchanged_count
            ),
            (2, 1, 1)
        );
        assert_eq!(
            summary.rows[0].security,
            SecurityId::parse("SH000001").unwrap()
        );
        // Equal absolute movements use SecurityId order, independent of input order.
        assert_eq!(
            summary.rows[1].security,
            SecurityId::parse("SZ000001").unwrap()
        );
    }

    #[test]
    fn missing_invalid_and_late_added_prices_never_create_baselines() {
        for price in [
            None,
            Some(0.0),
            Some(-1.0),
            Some(f64::NAN),
            Some(f64::INFINITY),
        ] {
            let mut invalid = quote("SH600519", 100.0, 0);
            invalid.price = price;
            let mut tracker = AwayTracker::default();
            tracker.begin(&map(&[invalid]), clock(0), 0);
            let summary = tracker
                .finish(&map(&[quote("SH600519", 110.0, 10)]), clock(10), 0)
                .unwrap();
            assert_eq!(summary.unavailable_count, 1);
            assert!(summary.rows[0].flags.baseline_unavailable);
            assert_eq!(summary.rows[0].baseline_move_pct, None);
        }
        let mut tracker = AwayTracker::default();
        tracker.begin(&map(&[quote("SH600519", 100.0, 0)]), clock(0), 0);
        let summary = tracker
            .finish(&map(&[quote("HK00700", 100.0, 10)]), clock(10), 0)
            .unwrap();
        assert_eq!((summary.total_stocks, summary.unavailable_count), (1, 1));
        assert!(summary.rows[0].flags.current_unavailable);
        assert_eq!(summary.rows[0].current_price, None);
    }

    #[test]
    fn gaps_do_not_erase_observed_extrema_and_invalid_end_is_unavailable() {
        let mut tracker = AwayTracker::default();
        tracker.begin(&map(&[quote("SH600519", 100.0, 0)]), clock(0), 0);
        tracker.observe(&quote("SH600519", 120.0, 10), clock(10));
        tracker.observe_quotes(&BTreeMap::new(), clock(20));
        let mut invalid = quote("SH600519", 0.0, 30);
        invalid.pct = Some(99.0); // Never trust provider pct as an absence movement.
        let summary = tracker.finish(&map(&[invalid]), clock(30), 0).unwrap();
        assert_eq!(summary.rows[0].observed_high, Some(120.0));
        assert!(summary.rows[0].flags.has_gaps);
        assert_eq!(summary.rows[0].current_day_pct, None);
        assert_eq!((summary.up_count, summary.unavailable_count), (0, 1));
    }

    #[test]
    fn reset_previous_close_and_session_changes_break_comparison_permanently() {
        for mode in 0..4 {
            let mut tracker = AwayTracker::default();
            tracker.begin(&map(&[quote("SH600519", 100.0, 0)]), clock(0), 0);
            let mut changed = quote("SH600519", 50.0, 10);
            let mut now = clock(10);
            match mode {
                0 => changed.reset_data = true,
                1 => changed.pre_close = Some(50.0),
                2 => now.session_id = Some(2),
                _ => changed.pre_close = Some(100.0 + 1e-8),
            }
            tracker.observe(&changed, now);
            let summary = tracker
                .finish(&map(&[quote("SH600519", 110.0, 20)]), clock(20), 0)
                .unwrap();
            let row = &summary.rows[0];
            assert_eq!(row.baseline_move_pct, None, "mode {mode}");
            assert_eq!((row.observed_high, row.observed_low), (None, None));
            assert!(
                row.flags.reset_observed
                    || row.flags.previous_close_changed
                    || row.flags.session_changed
            );
            assert_eq!(summary.unavailable_count, 1);
        }
    }

    #[test]
    fn missing_pre_close_retains_known_reference_for_later_change_detection() {
        let mut tracker = AwayTracker::default();
        tracker.begin(&map(&[quote("SH600519", 100.0, 0)]), clock(0), 0);
        let mut missing = quote("SH600519", 105.0, 10);
        missing.pre_close = None;
        tracker.observe(&missing, clock(10));
        let mut changed = quote("SH600519", 110.0, 20);
        changed.pre_close = Some(105.0);
        let summary = tracker.finish(&map(&[changed]), clock(20), 0).unwrap();
        assert!(summary.rows[0].flags.missing_pre_close);
        assert!(summary.rows[0].flags.previous_close_changed);
        assert_eq!(summary.rows[0].baseline_move_pct, None);
    }

    #[test]
    fn source_date_rollover_is_conservative_without_session_token() {
        let mut tracker = AwayTracker::default();
        let start = AwayClock {
            session_id: None,
            ..clock(86_399)
        };
        tracker.begin(&map(&[quote("HSI", 100.0, 86_399)]), start, 0);
        let end = AwayClock {
            session_id: None,
            ..clock(86_401)
        };
        let summary = tracker
            .finish(&map(&[quote("HSI", 101.0, 86_401)]), end, 0)
            .unwrap();
        assert!(summary.rows[0].flags.session_changed);
        assert_eq!(summary.rows[0].baseline_move_pct, None);
    }

    #[test]
    fn stale_age_source_gap_missing_timestamp_and_older_quotes_are_reported() {
        let mut tracker = AwayTracker::default();
        tracker.begin(&map(&[quote("SH600519", 100.0, 0)]), clock(0), 0);
        tracker.observe(&quote("SH600519", 110.0, 70), clock(70));
        tracker.observe(&quote("SH600519", 999.0, 50), clock(80));
        let summary = tracker
            .finish(&map(&[quote("SH600519", 888.0, 60)]), clock(140), 0)
            .unwrap();
        let row = &summary.rows[0];
        assert_eq!(row.current_price, Some(110.0));
        assert_eq!(row.observed_high, Some(110.0));
        assert_eq!(row.max_source_gap, Duration::from_secs(70));
        assert_eq!(row.current_age, Some(Duration::from_secs(70)));
        assert!(row.flags.out_of_order && row.flags.stale && row.flags.has_gaps);
        assert_eq!(summary.stale_count, 1);
        let mut unknown = quote("SH600519", 100.0, 0);
        unknown.updated_at_ms = None;
        tracker.begin(&map(&[unknown.clone()]), clock(0), 0);
        let summary = tracker.finish(&map(&[unknown]), clock(10), 0).unwrap();
        assert!(summary.rows[0].flags.missing_timestamp);
        assert_eq!(summary.rows[0].current_age, None);
    }

    #[test]
    fn monotonic_regression_counter_extremes_and_zero_limit_are_safe() {
        let mut tracker = AwayTracker::new(AwayOptions {
            row_limit: 0,
            ..AwayOptions::default()
        });
        let quotes = map(&[quote("SH600519", 100.0, 0)]);
        tracker.begin(&quotes, clock(10), 0);
        tracker.observe_quotes(&quotes, clock(80));
        let summary = tracker.finish(&quotes, clock(20), u64::MAX).unwrap();
        assert!(summary.monotonic_regressed);
        assert_eq!(summary.elapsed, Duration::from_secs(70));
        assert_eq!(summary.alerts_during_away, u64::MAX);
        assert_eq!(
            (
                summary.rows.len(),
                summary.total_stocks,
                summary.omitted_rows
            ),
            (0, 1, 1)
        );
        assert_eq!(
            timestamp_distance(i64::MAX, i64::MIN),
            Duration::from_millis(u64::MAX)
        );
    }

    #[test]
    fn invalid_map_keys_and_overflowing_percentage_are_unavailable() {
        let mut tracker = AwayTracker::default();
        let bad = BTreeMap::from([(
            SecurityId::parse("SH600519").unwrap(),
            quote("HK00700", 100.0, 0),
        )]);
        tracker.begin(&bad, clock(0), 0);
        let summary = tracker.finish(&bad, clock(10), 0).unwrap();
        assert_eq!(summary.unavailable_count, 1);
        assert!(summary.rows[0].flags.baseline_unavailable);
        assert_eq!(percent(Some(f64::MAX), Some(f64::MIN_POSITIVE)), None);
        assert!(!tracker.observe(&quote("SH600519", 1.0, 0), clock(0)));
        tracker.begin(&BTreeMap::new(), clock(0), 0);
        let summary = tracker
            .finish(&map(&[quote("HK00700", 100.0, 10)]), clock(10), 0)
            .unwrap();
        assert_eq!(summary.total_stocks, 0);
    }
}
