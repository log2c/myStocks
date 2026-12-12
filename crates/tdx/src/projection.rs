//! Domain projections kept above the binary codecs, with no UI or domain-crate dependency.
use chrono::{Datelike, FixedOffset, NaiveDateTime, TimeZone, Timelike, Weekday};

use crate::{
    Error, Result,
    dto::*,
    map::{date_time, finite},
};

pub fn china_now() -> NaiveDateTime {
    (chrono::Utc::now() + chrono::Duration::hours(8)).naive_utc()
}
pub fn china_timestamp(value: NaiveDateTime) -> i64 {
    FixedOffset::east_opt(8 * 3600)
        .unwrap()
        .from_local_datetime(&value)
        .single()
        .unwrap()
        .timestamp_millis()
}
pub fn quote(raw: &RawQuote, now: NaiveDateTime) -> Quote {
    let mut price = raw.value(Field::Close);
    let previous_close = raw.value(Field::PreClose).filter(|v| *v > 0.0);
    let mut rise_speed = raw.value(Field::SpeedPercent);
    let server_date = raw.unsigned(Field::ServerDate);
    let server_time = raw.unsigned(Field::ServerTime);
    let updated_at = server_date
        .zip(server_time)
        .and_then(|(date, clock)| date_time(date, clock));
    let unopened = raw.symbol.family == MarketFamily::Main
        && raw.value(Field::Open) == Some(0.0)
        && raw.value(Field::Volume) == Some(0.0);
    let minute = now.hour() * 60 + now.minute();
    let auction_window =
        !matches!(now.weekday(), Weekday::Sat | Weekday::Sun) && (555..570).contains(&minute);
    let date_raw = now.year() as u32 * 10000 + now.month() * 100 + now.day();
    let auction_stamp = (server_date.is_none() && server_time.is_none())
        || server_date.is_some_and(|d| d == date_raw)
        || server_time.is_some_and(|t| (91500..93000).contains(&t));
    let auction = unopened && !raw.symbol.is_mainland_lots() && auction_window && auction_stamp;
    let reset_data = price == Some(0.0) || (unopened && !auction);
    if reset_data {
        price = previous_close;
        rise_speed = None;
    } else if auction {
        rise_speed = None;
    }
    let change = if reset_data {
        None
    } else {
        price
            .zip(previous_close)
            .and_then(|(price, previous)| finite(price - previous))
    };
    let percent = change
        .zip(previous_close)
        .and_then(|(change, previous)| finite(change / previous * 100.0));
    Quote {
        symbol: raw.symbol.clone(),
        name: raw.name.clone(),
        price,
        previous_close,
        change,
        percent,
        rise_speed,
        reset_data,
        updated_at,
    }
}
/// Keep API instrument identities separate from code/canonical-ID placeholders.
/// Names do not depend on snapshot trading dates, timestamps, or price validity.
pub fn instrument_name(symbol: &Symbol, name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty()
        || name.eq_ignore_ascii_case(&symbol.code)
        || name
            .split_once(':')
            .is_some_and(|(prefix, _)| prefix.eq_ignore_ascii_case("tdx"))
    {
        None
    } else {
        Some(name.to_owned())
    }
}

fn timeline_snapshot(raw: &RawTimeline, selected_date: chrono::NaiveDate) -> Option<&RawSnapshot> {
    let snapshot = raw.snapshot.as_ref()?;
    let updated_at = snapshot.updated_at?;
    let matches_date = if crate::calendar::is_domestic_future(&raw.symbol) {
        crate::calendar::timeline_datetime(&raw.symbol, selected_date, updated_at.time())
            .is_ok_and(|mapped| mapped == updated_at)
    } else {
        updated_at.date() == selected_date
    };
    matches_date.then_some(snapshot)
}

fn timeline_snapshot_extrema(snapshot: Option<&RawSnapshot>) -> (Option<f64>, Option<f64>) {
    let Some(snapshot) = snapshot else {
        return (None, None);
    };
    let high = snapshot
        .high
        .filter(|value| value.is_finite() && *value > 0.0);
    let low = snapshot
        .low
        .filter(|value| value.is_finite() && *value > 0.0);
    if high.zip(low).is_some_and(|(high, low)| high < low) {
        return (None, None);
    }
    (high, low)
}

pub fn timeline(raw: &RawTimeline) -> Result<Timeline> {
    let day = raw
        .days
        .iter()
        .filter(|day| day.date.is_some() && !day.ticks.is_empty())
        .max_by_key(|day| day.date)
        .ok_or(Error::NoData("timeline"))?;
    let date = day.date.ok_or(Error::NoData("timeline date"))?;
    let mut points = Vec::new();
    for tick in &day.ticks {
        let (Some(time), Some(price)) = (tick.time, tick.price.filter(|value| *value > 0.0)) else {
            continue;
        };
        points.push(TimelinePoint {
            time: crate::calendar::timeline_datetime(&raw.symbol, date, time)?,
            price,
            average: tick.average.filter(|value| *value > 0.0),
            volume: tick.volume,
        });
    }
    points.sort_by_key(|point| point.time);
    points.dedup_by_key(|point| point.time);
    if points.is_empty() {
        return Err(Error::NoData("timeline points"));
    }
    let trade_periods = if crate::calendar::is_domestic_future(&raw.symbol) {
        crate::calendar::observed_periods(&points)
    } else {
        Vec::new()
    };
    let snapshot = timeline_snapshot(raw, date);
    let (high, low) = timeline_snapshot_extrema(snapshot);
    Ok(Timeline {
        symbol: raw.symbol.clone(),
        name: raw
            .snapshot
            .as_ref()
            .and_then(|snapshot| instrument_name(&raw.symbol, &snapshot.name)),
        date,
        updated_at: snapshot.and_then(|snapshot| snapshot.updated_at),
        previous_close: day.previous_close.filter(|v| *v > 0.0),
        high,
        low,
        points,
        trade_periods,
    })
}
/// Project the latest 1..=5 usable server trading dates, oldest first.
/// Merge duplicate date entries; the last valid previous close and the first
/// valid tick at each time win. Only NoData is skipped; calendar errors propagate.
/// An entirely empty/unusable reply returns an empty vector.
pub fn timeline_days(raw: &RawTimeline, max_days: usize) -> Result<Vec<Timeline>> {
    if !(1..=5).contains(&max_days) {
        return Err(Error::InvalidRequest("timeline days must be 1..=5".into()));
    }
    let mut days = std::collections::BTreeMap::<chrono::NaiveDate, RawTimelineDay>::new();
    for day in &raw.days {
        let Some(date) = day.date else {
            continue;
        };
        let merged = days.entry(date).or_insert_with(|| RawTimelineDay {
            date: Some(date),
            previous_close: None,
            ticks: Vec::new(),
        });
        if let Some(previous) = day.previous_close.filter(|v| v.is_finite() && *v > 0.0) {
            merged.previous_close = Some(previous);
        }
        merged.ticks.extend(
            day.ticks
                .iter()
                .filter(|tick| tick.price.is_some_and(|v| v.is_finite() && v > 0.0))
                .cloned(),
        );
    }
    let mut single = RawTimeline {
        symbol: raw.symbol.clone(),
        page_size: raw.page_size,
        total: raw.total,
        days: Vec::new(),
        snapshot: raw.snapshot.clone(),
    };
    let mut timelines = Vec::new();
    for day in days.into_values() {
        single.days.clear();
        single.days.push(day);
        match timeline(&single) {
            Ok(projected) => timelines.push(projected),
            Err(Error::NoData(_)) => continue,
            Err(error) => return Err(error),
        }
    }
    let excess = timelines.len().saturating_sub(max_days);
    timelines.drain(..excess);
    Ok(timelines)
}

pub fn volume_in_shares(volume: f64, period: KlinePeriod, lots: bool) -> Option<f64> {
    let scale = if period == KlinePeriod::Daily {
        1.0
    } else {
        100.0
    } * if lots { 100.0 } else { 1.0 };
    finite(volume * scale)
}
pub fn turnover(
    volume: Option<f64>,
    period: KlinePeriod,
    lots: bool,
    float_shares_wan: Option<f64>,
) -> Option<f64> {
    let shares = volume_in_shares(volume?, period, lots)?;
    let float = float_shares_wan.filter(|v| *v > 0.0 && v.is_normal())?;
    (shares > 0.0)
        .then(|| shares / (float * 100.0))
        .and_then(finite)
}
pub fn klines(
    mut raw: RawKlines,
    period: KlinePeriod,
    mut shares: ShareCounts,
) -> Result<KlineSeries> {
    crate::calendar::normalize_klines(&mut raw, period)?;
    let index = raw.symbol.is_mainland_lots();
    let lots = index || raw.symbol.is_hong_kong();
    let mut bars: Vec<_> = raw
        .bars
        .iter()
        .filter_map(|bar| {
            let turnover = if index || shares.float.is_some() {
                turnover(bar.volume, period, lots, shares.float)
            } else {
                bar.volume
                    .zip(bar.float_shares.filter(|v| *v > 0.0 && v.is_normal()))
                    .and_then(|(volume, float)| {
                        if volume > 0.0 {
                            finite(volume / (float * 100.0))
                        } else {
                            None
                        }
                    })
            };
            Some(Bar {
                time: bar.time?,
                open: bar.open,
                high: bar.high,
                low: bar.low,
                close: bar.close,
                volume: bar.volume,
                amount: bar.amount,
                turnover,
                previous_close: bar.previous_close,
            })
        })
        .collect();
    bars.sort_by_key(|bar| bar.time);
    bars.dedup_by_key(|bar| bar.time);
    if bars.is_empty() {
        return Err(Error::NoData("K-line bars"));
    }
    if index {
        shares.total = shares
            .market_cap
            .zip(bars.last().and_then(|b| b.close))
            .and_then(|(cap, close)| {
                if cap > 0.0 && close > 0.0 {
                    finite(cap / close / 10000.0)
                } else {
                    None
                }
            });
        shares.float = None;
    }
    let name = raw
        .snapshot
        .as_ref()
        .and_then(|snapshot| instrument_name(&raw.symbol, &snapshot.name));
    Ok(KlineSeries {
        symbol: raw.symbol,
        name,
        period,
        bars,
        shares,
    })
}
pub fn rank(raw: RawQuote) -> RankItem {
    let price = raw.value(Field::Close);
    let previous = raw.value(Field::PreClose).filter(|v| *v > 0.0);
    let change = price.zip(previous).and_then(|(p, v)| finite(p - v));
    let percent = change
        .zip(previous)
        .and_then(|(c, v)| finite(c / v * 100.0));
    RankItem {
        price,
        change,
        percent,
        main_net_inflow: raw.value(Field::MainNetAmount),
        year_percent: raw.value(Field::YearToDatePercent),
        market_cap: raw.value(Field::TotalMarketCap),
        turnover: raw.value(Field::Turnover),
        symbol: raw.symbol,
        name: raw.name,
    }
}
pub fn rank_items(items: &mut [RankItem], metric: RankMetric, order: SortOrder) {
    let value = |item: &RankItem| match metric {
        RankMetric::Percent => item.percent,
        RankMetric::MainNetInflow => item.main_net_inflow,
        RankMetric::YearPercent => item.year_percent,
        RankMetric::MarketCap => item.market_cap,
        RankMetric::Turnover => item.turnover,
    };
    items.sort_by(|a, b| match (value(a), value(b)) {
        (Some(a), Some(b)) => {
            if order == SortOrder::Ascending {
                a.total_cmp(&b)
            } else {
                b.total_cmp(&a)
            }
        }
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.symbol.cmp(&b.symbol),
    });
}

#[cfg(test)]
mod calendar_regression {
    use super::*;
    use chrono::{NaiveDate, NaiveTime};

    fn date(value: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt((value / 10000) as i32, value / 100 % 100, value % 100).unwrap()
    }
    fn raw_timeline(symbol: &Symbol, dates: &[u32], minutes: &[u16]) -> RawTimeline {
        let mut date_array = [0u32; 5];
        date_array[..dates.len()].copy_from_slice(dates);
        let reply = tdx::protocol::mac::MacTickChartsReply {
            market: symbol.market,
            code: symbol.code.clone(),
            server_sessions: dates.len() as u16,
            dates: date_array,
            previous_closes: [100.0; 5],
            page_size: 240,
            total: minutes.len() as u16,
            ticks: minutes
                .iter()
                .enumerate()
                .map(|(index, minute)| tdx::protocol::mac::MacTick {
                    minute: *minute,
                    price: 101.0 + index as f64,
                    average: 100.0,
                    volume: u32::MAX,
                })
                .collect(),
            snapshot: None,
        };
        crate::map::timeline(symbol, &reply).unwrap()
    }
    #[test]
    fn futures_midnight_stays_in_one_trade_day_and_next_evening_starts_next() {
        let symbol = Symbol::extended(30, "AGL8").unwrap();
        let minutes = [
            1260, 1261, 1439, 0, 1, 150, 540, 615, 630, 690, 810, 900, 1260, 1261, 1439, 0, 1, 150,
            540, 615, 630, 690, 810, 900,
        ];
        let raw = raw_timeline(&symbol, &[20260821, 20260824], &minutes);
        assert_eq!(raw.days.len(), 2);
        assert_eq!(raw.days[0].ticks.len(), 12);
        assert_eq!(raw.days[1].ticks.len(), 12);
        let result = timeline(&raw).unwrap();
        assert_eq!(result.date, date(20260824));
        assert_eq!(result.points.len(), 12);
        assert_eq!(
            result.points[0].time,
            date(20260821).and_hms_opt(21, 0, 0).unwrap()
        );
        assert_eq!(
            result.points[3].time,
            date(20260822).and_hms_opt(0, 0, 0).unwrap()
        );
        assert_eq!(
            result.points[6].time,
            date(20260824).and_hms_opt(9, 0, 0).unwrap()
        );
        assert!(
            result
                .points
                .windows(2)
                .all(|pair| pair[0].time < pair[1].time)
        );
        assert!(result.trade_periods.len() > 1);
        assert!(
            result
                .trade_periods
                .iter()
                .any(|period| period.begin.date() == date(20260821))
        );
        assert!(
            result
                .trade_periods
                .iter()
                .any(|period| period.begin.date() == date(20260822))
        );
        assert_eq!(result.points[0].volume, u32::MAX);
    }
    #[test]
    fn futures_extended_minutes_and_wrapped_minutes_have_identical_natural_times() {
        let symbol = Symbol::extended(30, "AGL8").unwrap();
        let wrapped = [1260, 1439, 0, 150, 540, 900];
        let extended = [1260, 1439, 1440, 1590, 1980, 2340];
        let a = raw_timeline(&symbol, &[20260824], &wrapped);
        let b = raw_timeline(&symbol, &[20260824], &extended);
        let a = timeline(&a).unwrap();
        let b = timeline(&b).unwrap();
        assert_eq!(a.points, b.points);
        assert_eq!(a.trade_periods, b.trade_periods);
    }

    #[test]
    fn holidays_and_missing_calendar_dates_are_explicit_in_timeline_projection() {
        let symbol = Symbol::extended(30, "AG2610").unwrap();
        let raw = raw_timeline(&symbol, &[20260224], &[1260, 1439, 0, 120, 540]);
        let result = timeline(&raw).unwrap();
        assert_eq!(result.points[0].time.date(), date(20260213));
        assert_eq!(result.points[2].time.date(), date(20260214));
        assert_eq!(result.points[4].time.date(), date(20260224));
        let missing = raw_timeline(&symbol, &[20280103], &[1260, 0, 540]);
        assert!(
            timeline(&missing)
                .unwrap_err()
                .to_string()
                .contains("2027-12-31")
        );
    }
    #[test]
    fn mainland_and_hong_kong_day_splits_keep_existing_behavior() {
        for (family, market, code) in [
            (MarketFamily::Main, 1, "600519"),
            (MarketFamily::Extended, 31, "00700"),
        ] {
            let symbol = Symbol::new(family, market, code).unwrap();
            let raw = raw_timeline(
                &symbol,
                &[20260821, 20260824],
                &[570, 571, 900, 570, 571, 900],
            );
            assert_eq!(raw.days[0].ticks.len(), 3);
            assert_eq!(raw.days[1].ticks.len(), 3);
            let result = timeline(&raw).unwrap();
            assert_eq!(result.date, date(20260824));
            assert_eq!(result.points.len(), 3);
            assert!(
                result
                    .points
                    .iter()
                    .all(|point| point.time.date() == date(20260824))
            );
            assert!(result.trade_periods.is_empty());
        }
    }
    fn raw_bars(seconds: &[u32]) -> RawKlines {
        let date = 20260824;
        RawKlines {
            symbol: Symbol::extended(30, "AGL8").unwrap(),
            period: 4,
            start: 0,
            snapshot: None,
            bars: seconds
                .iter()
                .map(|seconds| RawBar {
                    date,
                    seconds: *seconds,
                    time: Some(self::date(date).and_time(
                        NaiveTime::from_num_seconds_from_midnight_opt(*seconds, 0).unwrap(),
                    )),
                    open: Some(100.0),
                    high: Some(102.0),
                    low: Some(99.0),
                    close: Some(101.0),
                    amount: Some(1000.0),
                    volume: Some(100.0),
                    float_shares: None,
                    previous_close: Some(100.0),
                })
                .collect(),
        }
    }
    #[test]
    fn futures_night_bars_convert_but_daily_weekly_monthly_midnight_keep_trade_date() {
        for period in [
            KlinePeriod::Daily,
            KlinePeriod::Weekly,
            KlinePeriod::Monthly,
        ] {
            let mut raw = raw_bars(&[0, 21 * 3600, 3600, 9 * 3600]);
            raw.period = period as u8;
            let result = klines(raw, period, ShareCounts::default()).unwrap();
            assert_eq!(
                result.bars[0].time,
                date(20260821).and_hms_opt(21, 0, 0).unwrap()
            );
            assert_eq!(
                result.bars[1].time,
                date(20260822).and_hms_opt(1, 0, 0).unwrap()
            );
            assert_eq!(
                result.bars[2].time,
                date(20260824).and_hms_opt(0, 0, 0).unwrap()
            );
            assert_eq!(
                result.bars[3].time,
                date(20260824).and_hms_opt(9, 0, 0).unwrap()
            );
        }
    }
}
