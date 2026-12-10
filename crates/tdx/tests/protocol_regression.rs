use std::collections::BTreeMap;

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use mystocks_tdx::{market::*, projection, push, *};

fn symbol(code: &str) -> Symbol {
    Symbol::main(1, code).unwrap()
}

fn datetime(value: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S").unwrap()
}

fn raw_quote(code: &str, values: &[(Field, RawValue)]) -> RawQuote {
    RawQuote {
        symbol: symbol(code),
        name: String::new(),
        fields: values
            .iter()
            .map(|(field, value)| (*field as u8, value.clone()))
            .collect(),
    }
}

fn timeline(
    code: &str,
    date: u32,
    ticks: impl IntoIterator<Item = (u16, f32, f32, u32)>,
) -> RawTimeline {
    let ticks: Vec<_> = ticks
        .into_iter()
        .map(|(minute, price, average, volume)| RawTick {
            minute,
            time: NaiveTime::from_hms_opt((minute / 60) as u32 % 24, (minute % 60) as u32, 0),
            price: Some(f64::from(price)),
            average: Some(f64::from(average)),
            volume,
        })
        .collect();
    RawTimeline {
        symbol: symbol(code),
        page_size: 240,
        total: ticks.len() as u16,
        days: vec![RawTimelineDay {
            date: NaiveDate::from_ymd_opt((date / 10000) as i32, date / 100 % 100, date % 100),
            previous_close: Some(100.0),
            ticks,
        }],
        snapshot: None,
    }
}

fn timeline_snapshot(updated_at: Option<&str>, high: Option<f64>, low: Option<f64>) -> RawSnapshot {
    RawSnapshot {
        name: String::new(),
        decimals: 2,
        category: 0,
        volume_unit: None,
        updated_at: updated_at.map(datetime),
        previous_close: None,
        open: None,
        high,
        low,
        close: None,
        volume: 0,
        amount: None,
        turnover: None,
        average: None,
        industry: 0,
    }
}

fn raw_klines(symbol: Symbol) -> RawKlines {
    RawKlines {
        symbol,
        period: KlinePeriod::Daily as u8,
        start: 0,
        snapshot: None,
        bars: vec![RawBar {
            date: 20260824,
            seconds: 0,
            time: Some(datetime("2026-08-24 00:00:00")),
            open: Some(100.0),
            high: Some(102.0),
            low: Some(99.0),
            close: Some(101.0),
            amount: Some(1000.0),
            volume: Some(100.0),
            float_shares: None,
            previous_close: Some(100.0),
        }],
    }
}

#[test]
fn chart_names_are_snapshot_identity_independent_of_dates_timestamps_and_extrema() {
    for symbol in [
        symbol("600519"),
        Symbol::extended(31, "00700").unwrap(),
        Symbol::extended(30, "AGL8").unwrap(),
        Symbol::extended(30, "UNKNOWNL8").unwrap(),
    ] {
        let mut raw = timeline("600519", 20260824, [(570, 101.0, 100.0, 7)]);
        raw.symbol = symbol.clone();
        raw.days
            .extend(timeline("600519", 20260821, [(570, 99.0, 98.0, 3)]).days);
        let mut expected = projection::timeline_days(&raw, 5).unwrap();
        for day in &mut expected {
            day.name = Some("测试快照名称".into());
        }
        let mut bars = raw_klines(symbol);
        let mut expected_bars =
            projection::klines(bars.clone(), KlinePeriod::Daily, ShareCounts::default()).unwrap();
        expected_bars.name = Some("测试快照名称".into());
        for stamp in [None, Some("2026-08-18 21:00:00")] {
            // Neither a timestamp nor usable/coherent extrema are required for identity.
            let mut snapshot = timeline_snapshot(stamp, Some(80.0), Some(90.0));
            snapshot.name = " \t测试快照名称\u{3000}".into();
            raw.snapshot = Some(snapshot.clone());
            bars.snapshot = Some(snapshot);
            assert_eq!(projection::timeline(&raw).unwrap(), expected[1]);
            assert_eq!(projection::timeline_days(&raw, 5).unwrap(), expected);
            assert_eq!(
                projection::klines(bars.clone(), KlinePeriod::Daily, ShareCounts::default())
                    .unwrap(),
                expected_bars
            );
        }
    }
}

#[test]
fn chart_names_trim_api_names_and_reject_code_or_tdx_placeholders() {
    for symbol in [
        symbol("600519"),
        Symbol::extended(31, "00700").unwrap(),
        Symbol::extended(30, "AGL8").unwrap(),
    ] {
        let mut raw = timeline("600519", 20260824, [(570, 101.0, 100.0, 7)]);
        raw.symbol = symbol.clone();
        let mut bars = raw_klines(symbol.clone());
        for (name, expected) in [
            (String::new(), None),
            (" \t\u{3000}".into(), None),
            (format!(" {} ", symbol.code), None),
            (symbol.code.to_ascii_lowercase(), None),
            (symbol.canonical(), None),
            (
                format!(" {} ", symbol.canonical().to_ascii_uppercase()),
                None,
            ),
            ("tdx:unknown-placeholder".into(), None),
            ("  测试API名称  ".into(), Some("测试API名称")),
        ] {
            let mut snapshot = timeline_snapshot(None, None, None);
            snapshot.name = name.clone();
            raw.snapshot = Some(snapshot.clone());
            bars.snapshot = Some(snapshot);
            assert_eq!(
                projection::timeline(&raw).unwrap().name.as_deref(),
                expected,
                "{symbol}: {name:?}"
            );
            assert_eq!(
                projection::klines(bars.clone(), KlinePeriod::Daily, ShareCounts::default())
                    .unwrap()
                    .name
                    .as_deref(),
                expected,
                "{symbol}: {name:?}"
            );
        }
        raw.snapshot = None;
        bars.snapshot = None;
        assert_eq!(projection::timeline(&raw).unwrap().name, None);
        assert_eq!(
            projection::klines(bars, KlinePeriod::Daily, ShareCounts::default())
                .unwrap()
                .name,
            None
        );
    }
}

#[test]
fn timeline_extrema_follow_latest_populated_server_date_for_stocks_and_hk() {
    for symbol in [symbol("600519"), Symbol::extended(31, "00700").unwrap()] {
        let mut raw = timeline("600519", 20260821, [(570, 101.0, 100.0, 7)]);
        raw.symbol = symbol;
        raw.days
            .extend(timeline("600519", 20260820, [(570, 99.0, 98.0, 3)]).days);
        // An empty Sunday session must not displace the latest populated Friday.
        raw.days.extend(timeline("600519", 20260823, []).days);
        let mut expected = projection::timeline(&raw).unwrap();
        assert_eq!(expected.date, datetime("2026-08-21 00:00:00").date());
        assert_eq!((expected.high, expected.low), (None, None));
        for (stamp, matches) in [
            (Some("2026-08-21 15:00:00"), true),
            (Some("2026-08-20 15:00:00"), false),
            (Some("2026-08-22 12:00:00"), false),
            (Some("2026-08-24 09:30:00"), false),
            (None, false),
        ] {
            raw.snapshot = Some(timeline_snapshot(stamp, Some(110.0), Some(90.0)));
            expected.high = matches.then_some(110.0);
            expected.low = matches.then_some(90.0);
            expected.updated_at = stamp.filter(|_| matches).map(datetime);
            assert_eq!(projection::timeline(&raw).unwrap(), expected, "{stamp:?}");
        }
    }
}

#[test]
fn timeline_extrema_validate_each_side_and_reject_inverted_pairs() {
    let mut raw = timeline("600519", 20260821, [(570, 101.0, 100.0, 7)]);
    let mut expected = projection::timeline(&raw).unwrap();
    assert_eq!(expected.updated_at, None);
    expected.updated_at = Some(datetime("2026-08-21 15:00:00"));
    for (high, low, extrema) in [
        (Some(110.0), None, (Some(110.0), None)),
        (None, Some(90.0), (None, Some(90.0))),
        (Some(0.0), Some(90.0), (None, Some(90.0))),
        (Some(110.0), Some(-1.0), (Some(110.0), None)),
        (Some(f64::NAN), Some(90.0), (None, Some(90.0))),
        (Some(110.0), Some(f64::INFINITY), (Some(110.0), None)),
        (Some(80.0), Some(90.0), (None, None)),
        (Some(100.0), Some(100.0), (Some(100.0), Some(100.0))),
        (None, None, (None, None)),
    ] {
        raw.snapshot = Some(timeline_snapshot(Some("2026-08-21 15:00:00"), high, low));
        (expected.high, expected.low) = extrema;
        assert_eq!(
            projection::timeline(&raw).unwrap(),
            expected,
            "{high:?}/{low:?}"
        );
    }
}

#[test]
fn futures_timeline_extrema_require_proven_natural_dates_for_overnight_stamps() {
    let mut raw = timeline(
        "600519",
        20260824,
        [1260, 0, 540].map(|m| (m, 101.0, 100.0, 7)),
    );
    raw.symbol = Symbol::extended(30, "AGL8").unwrap();
    let mut expected = projection::timeline(&raw).unwrap();
    assert!(!expected.trade_periods.is_empty());
    for (stamp, matches) in [
        (Some("2026-08-21 21:00:00"), true),
        (Some("2026-08-22 01:00:00"), true),
        (Some("2026-08-24 09:00:00"), true),
        // A trading-date label on a night clock does not prove its natural date.
        (Some("2026-08-24 21:00:00"), false),
        (Some("2026-08-24 01:00:00"), false),
        (Some("2026-08-23 01:00:00"), false),
        (Some("2026-08-21 09:00:00"), false),
        (None, false),
    ] {
        raw.snapshot = Some(timeline_snapshot(stamp, Some(110.0), Some(90.0)));
        expected.high = matches.then_some(110.0);
        expected.low = matches.then_some(90.0);
        expected.updated_at = stamp.filter(|_| matches).map(datetime);
        assert_eq!(projection::timeline(&raw).unwrap(), expected, "{stamp:?}");
        raw.snapshot = Some(timeline_snapshot(stamp, None, None));
        assert_eq!(
            projection::timeline(&raw).unwrap().updated_at,
            expected.updated_at,
            "{stamp:?} without extrema"
        );
    }
    // Daytime points remain usable even when the snapshot's night mapping fails.
    for (code, date) in [("UNKNOWNL8", 20260824), ("AGL8", 20280103)] {
        let mut unknown = timeline("600519", date, [(540, 101.0, 100.0, 7)]);
        unknown.symbol = Symbol::extended(30, code).unwrap();
        let expected = projection::timeline(&unknown).unwrap();
        assert_eq!(expected.updated_at, None);
        unknown.snapshot = Some(timeline_snapshot(
            Some("2026-08-21 21:00:00"),
            Some(110.0),
            Some(90.0),
        ));
        assert_eq!(projection::timeline(&unknown).unwrap(), expected);
    }
}

#[test]
fn timeline_days_select_recent_five_sorted_and_preserve_daily_projection() {
    let mut raw = timeline("600519", 20260821, []);
    raw.days.clear();
    for date in [20260820, 20260814, 20260821, 20260817, 20260819, 20260818] {
        let mut day = timeline("600519", date, [(570, 101.0, 100.0, 7)])
            .days
            .remove(0);
        day.previous_close = Some(f64::from(date % 100));
        raw.days.push(day);
    }
    raw.snapshot = Some(timeline_snapshot(
        Some("2026-08-21 15:00:00"),
        Some(110.0),
        Some(90.0),
    ));
    let result = projection::timeline_days(&raw, 5).unwrap();
    assert_eq!(result.len(), 5);
    assert_eq!(result[0].date, datetime("2026-08-17 00:00:00").date());
    assert!(result.windows(2).all(|days| days[0].date < days[1].date));
    for projected in &result {
        let mut single = raw.clone();
        single.days.retain(|day| day.date == Some(projected.date));
        assert_eq!(*projected, projection::timeline(&single).unwrap());
    }
    assert_eq!(result[0].previous_close, Some(17.0));
    assert_eq!((result[0].high, result[0].low), (None, None));
    assert_eq!((result[4].high, result[4].low), (Some(110.0), Some(90.0)));
    assert_eq!(projection::timeline_days(&raw, 1).unwrap(), result[4..]);
    assert_eq!(projection::timeline(&raw).unwrap(), result[4]);
}

#[test]
fn timeline_days_keep_snapshot_time_only_on_its_day_without_extrema() {
    for symbol in [symbol("600519"), Symbol::extended(31, "00700").unwrap()] {
        let mut raw = timeline("600519", 20260821, [(570, 101.0, 100.0, 7)]);
        raw.symbol = symbol;
        raw.days
            .extend(timeline("600519", 20260820, [(570, 99.0, 98.0, 3)]).days);
        for stamp in ["2026-08-20 14:59:37", "2026-08-21 14:59:37"] {
            let updated_at = datetime(stamp);
            raw.snapshot = Some(timeline_snapshot(Some(stamp), None, None));
            let result = projection::timeline_days(&raw, 5).unwrap();
            assert_eq!(result.len(), 2);
            for day in &result {
                assert_eq!(
                    day.updated_at,
                    (day.date == updated_at.date()).then_some(updated_at)
                );
                assert_eq!((day.high, day.low), (None, None));
            }
            assert_eq!(projection::timeline(&raw).unwrap(), result[1]);
        }
    }
}

#[test]
fn timeline_days_merge_duplicates_and_skip_empty_or_unusable_dates() {
    let mut raw = timeline("600519", 20260821, [(571, 102.0, 101.0, 8)]);
    raw.days
        .extend(timeline("600519", 20260820, [(570, 99.0, 98.0, 3)]).days);
    let duplicates = [(570, 101.0, 100.0, 7), (571, 999.0, 999.0, 99)];
    raw.days
        .extend(timeline("600519", 20260821, duplicates).days);
    raw.days.last_mut().unwrap().previous_close = None;
    raw.days.extend(timeline("600519", 20260824, []).days);
    let invalid = [
        (570, 0.0, 0.0, 0),
        (571, f32::NAN, 0.0, 0),
        (572, f32::INFINITY, 0.0, 0),
        (573, 101.0, 100.0, 0),
    ];
    raw.days.extend(timeline("600519", 20260825, invalid).days);
    raw.days.last_mut().unwrap().ticks.last_mut().unwrap().time = None;
    raw.days
        .extend(timeline("600519", 0, [(570, 200.0, 100.0, 7)]).days);
    let result = projection::timeline_days(&raw, 5).unwrap();
    assert_eq!(result.len(), 2);
    assert_eq!(result[0].date, datetime("2026-08-20 00:00:00").date());
    assert_eq!(result[1].points.len(), 2);
    assert_eq!(result[1].previous_close, Some(100.0));
    assert_eq!(
        (result[1].points[0].price, result[1].points[1].price),
        (101.0, 102.0)
    );
    assert_eq!(result[1].points[1].volume, 8);
    raw.days
        .retain(|day| !result.iter().any(|value| Some(value.date) == day.date));
    assert!(projection::timeline_days(&raw, 5).unwrap().is_empty());
    raw.days.clear();
    assert!(projection::timeline_days(&raw, 5).unwrap().is_empty());
}

#[test]
fn timeline_days_futures_keep_per_day_overnight_points_and_periods() {
    let ticks = [1260, 0, 540].map(|m| (m, 101.0, 100.0, 7));
    let mut raw = timeline("600519", 20260824, ticks);
    raw.symbol = Symbol::extended(30, "AGL8").unwrap();
    let prior = [1260, 0, 540].map(|m| (m, 99.0, 98.0, 3));
    raw.days.extend(timeline("600519", 20260821, prior).days);
    raw.days[1].previous_close = Some(98.0);
    raw.snapshot = Some(timeline_snapshot(
        Some("2026-08-21 21:00:00"),
        Some(110.0),
        Some(90.0),
    ));
    let result = projection::timeline_days(&raw, 5).unwrap();
    assert_eq!(result.len(), 2);
    for projected in &result {
        let mut single = raw.clone();
        single.days.retain(|day| day.date == Some(projected.date));
        assert_eq!(*projected, projection::timeline(&single).unwrap());
        assert_eq!(projected.points.len(), 3);
        assert!(!projected.trade_periods.is_empty());
    }
    assert_eq!(result[0].previous_close, Some(98.0));
    assert_eq!(result[1].points[0].time, datetime("2026-08-21 21:00:00"));
    assert_eq!(result[1].points[1].time, datetime("2026-08-22 00:00:00"));
    assert_eq!(result[1].points[2].time, datetime("2026-08-24 09:00:00"));
    assert_eq!((result[0].high, result[1].high), (None, Some(110.0)));
    assert_eq!(result[0].updated_at, None);
    assert_eq!(result[1].updated_at, Some(datetime("2026-08-21 21:00:00")));
}

#[test]
fn timeline_days_propagate_calendar_errors() {
    for (code, date) in [("UNKNOWNL8", 20260824), ("AGL8", 20280103)] {
        let mut raw = timeline("600519", date, [(1260, 101.0, 100.0, 7)]);
        raw.symbol = Symbol::extended(30, code).unwrap();
        assert!(matches!(
            projection::timeline_days(&raw, 5),
            Err(Error::Data(_))
        ));
    }
}

#[tokio::test]
async fn timeline_days_public_request_view_validates_range_and_honors_cancellation() {
    let cancellation = CancellationToken::new();
    cancellation.cancel();
    let client = TdxClient::new(Config::default())
        .unwrap()
        .with_request_options(RequestOptions {
            cancellation,
            timeout: Some(std::time::Duration::from_millis(1)),
        });
    let raw = timeline("600519", 20260821, []);
    for days in [0u16, 6, u16::MAX] {
        assert!(matches!(
            client.timeline_days(&raw.symbol, days).await,
            Err(Error::InvalidRequest(_))
        ));
        assert!(matches!(
            projection::timeline_days(&raw, usize::from(days)),
            Err(Error::InvalidRequest(_))
        ));
    }
    assert!(matches!(
        projection::timeline_days(&raw, usize::MAX),
        Err(Error::InvalidRequest(_))
    ));
    for days in [1u16, 5u16] {
        let result: Result<Vec<Timeline>> = client.timeline_days(&raw.symbol, days).await;
        assert!(matches!(result, Err(Error::Cancelled)));
    }
}

#[test]
fn legacy_timeline_json_defaults_missing_extrema_and_updated_at_to_unknown() {
    let old_json = serde_json::json!({
        "symbol": symbol("600519"),
        "date": "2026-08-21",
        "previous_close": 100.0,
        "points": []
    });
    let result: Timeline = serde_json::from_value(old_json).unwrap();
    assert_eq!((result.high, result.low), (None, None));
    assert_eq!(result.updated_at, None);
    assert_eq!(result.name, None);
    assert!(result.trade_periods.is_empty());
}

#[test]
fn chart_dto_names_default_to_unknown_and_round_trip_when_present() {
    let timeline_json = serde_json::json!({
        "symbol": symbol("600519"),
        "date": "2026-08-21",
        "previous_close": 100.0,
        "points": []
    });
    let klines_json = serde_json::json!({
        "symbol": symbol("600519"),
        "period": KlinePeriod::Daily,
        "bars": [],
        "shares": ShareCounts::default()
    });
    let old_bars: KlineSeries = serde_json::from_value(klines_json.clone()).unwrap();
    assert_eq!(old_bars.name, None);
    for name in [None, Some("测试DTO名称")] {
        let mut timeline_json = timeline_json.clone();
        let mut klines_json = klines_json.clone();
        timeline_json["name"] = serde_json::json!(name);
        klines_json["name"] = serde_json::json!(name);
        let timeline: Timeline = serde_json::from_value(timeline_json).unwrap();
        let bars: KlineSeries = serde_json::from_value(klines_json).unwrap();
        assert_eq!(timeline.name.as_deref(), name);
        assert_eq!(bars.name.as_deref(), name);
        assert_eq!(
            serde_json::from_value::<Timeline>(serde_json::to_value(&timeline).unwrap()).unwrap(),
            timeline
        );
        assert_eq!(
            serde_json::from_value::<KlineSeries>(serde_json::to_value(&bars).unwrap()).unwrap(),
            bars
        );
    }
}

#[test]
fn preopen_reset_and_auction_use_server_stamps_per_instrument() {
    let raw = raw_quote(
        "600519",
        &[
            (Field::Close, RawValue::Float(Some(1392.05))),
            (Field::PreClose, RawValue::Float(Some(1354.0))),
            (Field::Open, RawValue::Float(Some(0.0))),
            (Field::Volume, RawValue::Unsigned(0)),
            (Field::SpeedPercent, RawValue::Float(Some(2.0))),
            (Field::ServerDate, RawValue::Unsigned(20261015)),
            (Field::ServerTime, RawValue::Unsigned(92000)),
        ],
    );
    let auction = projection::quote(&raw, datetime("2026-10-15 09:20:00"));
    assert_eq!(auction.price, Some(1392.05));
    assert!(!auction.reset_data);
    assert!(auction.percent.is_some());
    assert_eq!(auction.rise_speed, None);
    let reset = projection::quote(&raw, datetime("2026-10-15 09:10:00"));
    assert_eq!(reset.price, Some(1354.0));
    assert!(reset.reset_data);
    assert_eq!(reset.percent, None);
    let mut stale = raw.clone();
    stale
        .fields
        .insert(Field::ServerDate as u8, RawValue::Unsigned(20261014));
    stale
        .fields
        .insert(Field::ServerTime as u8, RawValue::Unsigned(150000));
    assert!(projection::quote(&stale, datetime("2026-10-15 09:20:00")).reset_data);
    let mut index = raw.clone();
    index.symbol = symbol("000001");
    assert!(projection::quote(&index, datetime("2026-10-15 09:20:00")).reset_data);
    let mut hk = raw;
    hk.symbol = Symbol::extended(31, "00700").unwrap();
    assert!(!projection::quote(&hk, datetime("2026-10-15 09:10:00")).reset_data);
}

#[test]
fn breadth_full_session_alignment_close_and_unknown_limits() {
    let ticks: Vec<_> = (0..240)
        .map(|index| {
            (
                570 + index + if index >= 120 { 90 } else { 0 },
                430.0,
                5108.0,
                0,
            )
        })
        .collect();
    let rise = timeline("880005", 20261015, ticks.clone());
    let limits = timeline(
        "880006",
        20261015,
        ticks.iter().map(|(time, _, _, _)| (*time, 36.0, 0.0, 0)),
    );
    let mut points =
        project_market_timeline(&rise, Some(&limits), datetime("2026-10-15 18:00:00"), 5600)
            .unwrap();
    assert_eq!(points.len(), 240);
    assert_eq!(
        points[0].timestamp_ms,
        projection::china_timestamp(datetime("2026-10-15 09:30:00"))
    );
    assert_eq!(
        points[120].timestamp_ms,
        projection::china_timestamp(datetime("2026-10-15 13:00:00"))
    );
    assert_eq!(points[239].limit_down_count, Some(0));
    let breadth = Breadth {
        total: 5600,
        up: 431,
        down: 5107,
        flat: 62,
        limit_up: Some(37),
        limit_down: Some(26),
        updated_at_ms: None,
    };
    append_breadth_close(&mut points, datetime("2026-10-15 18:00:00"), &breadth);
    append_breadth_close(&mut points, datetime("2026-10-15 18:01:00"), &breadth);
    assert_eq!(points.len(), 241);
    assert_eq!(points[240].rise_count, 431);
    append_breadth_close(&mut points, datetime("2026-10-17 18:00:00"), &breadth);
    assert_eq!(points.len(), 241);
    let intraday =
        project_market_timeline(&rise, None, datetime("2026-10-15 09:32:00"), 5600).unwrap();
    assert_eq!(intraday.len(), 3);
    assert_eq!(intraday[0].limit_up_count, None);
    let summary = raw_quote(
        "880001",
        &[
            (Field::UpCount, RawValue::Unsigned(893)),
            (Field::DownCount, RawValue::Unsigned(4602)),
            (Field::LimitUpCount, RawValue::Unsigned(49)),
            (Field::LimitDownCount, RawValue::Unsigned(86)),
        ],
    );
    assert_eq!(project_breadth(&summary, 5580).unwrap().flat, 85);
    assert!(project_breadth(&summary, 10).is_err());
    assert_eq!(distribution_bin(-10.0), Some(0));
    assert_eq!(distribution_bin(-7.0), Some(1));
    assert_eq!(distribution_bin(0.0), Some(5));
    assert_eq!(distribution_bin(3.0), Some(7));
    assert_eq!(distribution_bin(10.0), Some(10));
    assert_eq!(distribution_bin(f64::NAN), None);
}

const PUSH_ONE: &str = concat!(
    "929392a5a3a3a6a2aaf682166c834ea84abe179150ae39c691931b8f043b9421b4408565dc19",
    "46911e40979317356b80d1939192d69290927a9290919255919799984891969292c594db21939386bb67d4566c",
    "83566c839393566c83566c839393566c83566c839393566c83566c839393566c83566c839393566c83566c8393",
    "93566c83566c839393"
);
const PUSH_TWO: &str = concat!(
    "919392a5a3a3a6a2aaf682166c834ea84abe179150ae39c691931b8f043b9421b4408565dc1946911e40979317356b80",
    "d1939192d69290927a9290919255919799984891969292c594db21939386bb67d4566c83566c839393566c83566c8393",
    "93566c83566c839393566c83566c839393566c83566c839393566c83566c83939393a3a3a3a3a3a2e0811f81d9d890cb",
    "49c591933b3c95265b70923f1a977ed993dc1614f12352129293090431929392108a08a6d29101f51ab2d19039c1331f",
    "91d09727ac057891d79616e723019245923a879193939393935f815f8193935f815f8193935f815f8193935f815f8193",
    "935f815f8193935f815f819393"
);

fn unhex(value: &str) -> Vec<u8> {
    value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

#[test]
fn captured_push_quotes_match_verified_mac_snapshot() {
    let targets = [
        PushTarget {
            symbol: symbol("600519"),
            decimals: Some(2),
        },
        PushTarget {
            symbol: Symbol::main(0, "000001").unwrap(),
            decimals: Some(2),
        },
    ];
    let one = push::decode_push(&unhex(PUSH_ONE), &targets, 1).unwrap();
    assert_eq!(one.len(), 1);
    assert!((one[0].price - 1392.05).abs() < 1e-9);
    assert_eq!(one[0].previous_close, Some(1354.0));
    let two = push::decode_push(&unhex(PUSH_TWO), &targets, 1).unwrap();
    assert_eq!(two.len(), 2);
    assert!((two[1].price - 11.64).abs() < 1e-9);
    let unknown = [PushTarget {
        symbol: symbol("600519"),
        decimals: None,
    }];
    assert!(
        push::decode_push(&unhex(PUSH_ONE), &unknown, 1)
            .unwrap()
            .is_empty()
    );
    let unrequested = [PushTarget {
        symbol: symbol("600000"),
        decimals: Some(2),
    }];
    assert!(
        push::decode_push(&unhex(PUSH_ONE), &unrequested, 1)
            .unwrap()
            .is_empty()
    );
    for (encoded, expected) in [
        (vec![0], 0),
        (vec![63], 63),
        (vec![0x80, 1], 64),
        (vec![0x41], -1),
        (vec![0x7f], -63),
    ] {
        let mut offset = 0;
        assert_eq!(
            push::decode_varint(&encoded, &mut offset).unwrap(),
            expected
        );
        assert_eq!(offset, encoded.len());
    }
    assert!(push::decode_varint(&[0x80; 11], &mut 0).is_err());
    let mut many: Vec<_> = (0..38)
        .map(|index| PushTarget {
            symbol: symbol(&format!("{:06}", 600000 + index)),
            decimals: Some(2),
        })
        .collect();
    many.push(targets[1].clone());
    many.push(PushTarget {
        symbol: Symbol::extended(31, "00700").unwrap(),
        decimals: Some(3),
    });
    let (selected, unsupported, over) = push::select_targets(&many);
    assert_eq!((selected.len(), unsupported.len(), over.len()), (30, 1, 9));
    assert_eq!(
        push::push_request(&selected).unwrap().payload.len(),
        2 + 30 * 11
    );
}

#[test]
fn configuration_redacts_credentials_and_rejects_unsafe_addresses() {
    let mut config = Config::default();
    config.network.proxy = Proxy::HttpConnect {
        host: "127.0.0.1".into(),
        port: 8080,
        credentials: Some(Credentials {
            username: SecretString::new("private-user"),
            password: SecretString::new("private-password"),
        }),
    };
    config.validate().unwrap();
    let debug = format!("{config:?}");
    let json = serde_json::to_string(&config).unwrap();
    for secret in ["private-user", "private-password"] {
        assert!(!debug.contains(secret));
        assert!(!json.contains(secret));
    }
    for bad in [
        "localhost:0",
        "http://host:7709",
        "user:password@host:7709",
        "host\r\nX:1",
        "host:70000",
        ":7709",
    ] {
        assert!(Server::parse(bad).is_err(), "{bad}");
    }
    assert_eq!(Server::parse("[::1]:7709").unwrap().address(), "[::1]:7709");
    assert_eq!(
        "tdx:ex:31:00700".parse::<Symbol>().unwrap().canonical(),
        "tdx:ex:31:00700"
    );
    assert!("tdx:main:1:abc/def".parse::<Symbol>().is_err());
}

#[test]
fn invalid_statistics_remain_unknown_and_duplicate_minutes_use_latest() {
    let day_date = NaiveDate::from_ymd_opt(2026, 10, 15).unwrap();
    let tick = |hour: u16, minute: u16, up, down| RawTick {
        minute: hour * 60 + minute,
        time: NaiveTime::from_hms_opt(hour as u32, minute as u32, 0),
        price: Some(up),
        average: Some(down),
        volume: 0,
    };
    let rise = RawTimeline {
        symbol: symbol("880005"),
        page_size: 240,
        total: 6,
        days: vec![RawTimelineDay {
            date: Some(day_date),
            previous_close: None,
            ticks: vec![
                tick(9, 30, 10.5, 20.0),
                tick(9, 31, -1.0, 20.0),
                tick(9, 32, 90.0, 20.0),
                tick(9, 33, 0.0, 100.0),
                tick(9, 33, 1.0, 99.0),
                tick(12, 0, 10.0, 20.0),
            ],
        }],
        snapshot: None,
    };
    let limits = RawTimeline {
        symbol: symbol("880006"),
        days: vec![RawTimelineDay {
            date: Some(day_date),
            previous_close: None,
            ticks: vec![tick(9, 33, 5.0, 2.0)],
        }],
        ..rise.clone()
    };
    let points =
        project_market_timeline(&rise, Some(&limits), datetime("2026-10-15 18:00:00"), 100)
            .unwrap();
    assert_eq!(points.len(), 1);
    assert_eq!(points[0].rise_count, 1);
    assert_eq!(points[0].limit_up_count, None);
    assert_eq!(points[0].limit_down_count, Some(2));
    assert_eq!(RawValue::Unknown([0; 4]).number(), None);
    assert_eq!(BTreeMap::<u8, RawValue>::new().len(), 0);
}
