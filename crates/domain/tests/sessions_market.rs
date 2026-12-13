use chrono::{DateTime, NaiveDate, NaiveTime};
use mystocks_domain::*;
fn at(raw: &str) -> chrono::DateTime<chrono::FixedOffset> {
    DateTime::parse_from_rfc3339(raw).unwrap()
}
fn time(hour: u32, minute: u32) -> NaiveTime {
    NaiveTime::from_hms_opt(hour, minute, 0).unwrap()
}

#[test]
fn market_sessions_include_auction_and_lunch_break_and_respect_weekends() {
    for (clock, auction, trading) in [
        ("09:14:59", false, false),
        ("09:15:00", true, true),
        ("09:25:00", true, true),
        ("09:29:59", true, true),
        ("09:30:00", false, true),
        ("11:30:00", false, true),
        ("12:00:00", false, false),
        ("13:00:00", false, true),
        ("15:00:00", false, true),
        ("15:00:01", false, false),
    ] {
        let now = at(&format!("2026-05-27T{clock}+08:00"));
        assert_eq!(mainland_opening_auction(now), auction, "{clock}");
        assert_eq!(is_ashare_trading_time(now), trading, "{clock}");
    }
    assert!(!mainland_opening_auction(at("2026-05-30T09:20:00+08:00")));
    assert!(!is_ashare_trading_time(at("2026-05-30T10:00:00+08:00")));
    assert!(is_ashare_trading_time(at("2026-05-27T01:20:00+00:00")));
    let hk = at("2026-05-27T15:30:00+08:00");
    assert!(is_hong_kong_trading_time(hk, None));
    assert!(!is_hong_kong_trading_time(hk, Some(hk.date_naive())));
    assert!(!is_hong_kong_trading_time(
        at("2026-05-27T12:30:00+08:00"),
        None
    ));
}

#[test]
fn session_axis_removes_lunch_and_server_periods_support_overnight() {
    let session = TradingSchedule::for_market(TimelineMarket::Ashare, false);
    assert_eq!(session.total_minutes(), 240);
    assert_eq!(session.minute_position(time(9, 30)), Some(0.0));
    assert_eq!(session.minute_position(time(11, 30)), Some(120.0));
    assert_eq!(session.minute_position(time(12, 0)), Some(120.0));
    assert_eq!(session.minute_position(time(13, 0)), Some(120.0));
    assert_eq!(session.minute_position(time(15, 0)), Some(240.0));
    let periods = [TradePeriod {
        begin: at("2026-05-27T21:00:00+08:00"),
        end: at("2026-05-28T02:30:00+08:00"),
    }];
    assert_eq!(
        trade_period_position(&periods, at("2026-05-28T01:00:00+08:00")),
        Some(240.0)
    );
    assert_eq!(
        trade_period_position(&periods, at("2026-05-28T03:00:00+08:00")),
        Some(330.0)
    );
    assert_eq!(trade_period_position(&[], periods[0].begin), None);
}

#[test]
fn auction_accepts_today_or_auction_time_but_rejects_last_session_stamp() {
    let now = at("2026-05-27T09:20:00+08:00");
    assert!(snapshot_from_auction(QuoteServerStamp::default(), now));
    assert!(snapshot_from_auction(
        QuoteServerStamp {
            date: Some(20260527),
            time: Some(150000)
        },
        now
    ));
    assert!(snapshot_from_auction(
        QuoteServerStamp {
            date: Some(20260526),
            time: Some(92000)
        },
        now
    ));
    assert!(!snapshot_from_auction(
        QuoteServerStamp {
            date: Some(20260526),
            time: Some(150000)
        },
        now
    ));
    assert!(!snapshot_from_auction(
        QuoteServerStamp {
            date: Some(0),
            time: Some(0)
        },
        now
    ));
}

#[test]
fn timeline_uses_latest_returned_trading_day_and_last_duplicate_wins() {
    let mut timeline = Timeline::new(SecurityId::parse("600519").unwrap());
    for (date_time, price) in [
        ("2026-05-26T15:00:00+08:00", 10.0),
        ("2026-05-27T09:31:00+08:00", 12.0),
        ("2026-05-27T09:30:00+08:00", 11.0),
        ("2026-05-27T09:31:00+08:00", 13.0),
    ] {
        let mut point = TimelinePoint::new(at(date_time));
        point.price = Some(price);
        timeline.points.push(point);
    }
    timeline.retain_latest_trade_date();
    assert_eq!(timeline.trade_date, NaiveDate::from_ymd_opt(2026, 5, 27));
    assert_eq!(timeline.points.len(), 2);
    assert_eq!(timeline.points[1].price, Some(13.0));
}

#[test]
fn breadth_distinguishes_zero_missing_and_overflow_and_preserves_details_on_count_update() {
    assert!(!MarketBreadthCounts::default().is_valid());
    assert!(!MarketBreadthCounts::from_legacy(0, 0, 0, 0, 0, 0).is_valid());
    assert!(!MarketBreadthCounts::from_legacy(-1, 100, 2000, 0, 0, 0).is_valid());
    let counts = MarketBreadthCounts::from_legacy(3000, 100, 2000, 50, 2, 1000);
    assert!(counts.is_valid());
    assert_eq!(counts.total(), Some(5100));
    let mut snapshot = MarketBreadthSnapshot {
        turnover: Some(1e12),
        turnover_valid: true,
        distribution: vec![MarketBreadthDistributionItem {
            bucket: ">10%".into(),
            value: 50,
        }],
        ..MarketBreadthSnapshot::default()
    };
    snapshot.apply_counts(&counts);
    assert!(snapshot.breadth_valid);
    assert_eq!(snapshot.turnover, Some(1e12));
    assert_eq!(snapshot.distribution.len(), 1);
    assert_eq!(snapshot.last_updated_at_ms, Some(1000));
    let counts = MarketBreadthCounts {
        up_count: Some(u32::MAX),
        flat_count: Some(1),
        down_count: Some(1),
        ..MarketBreadthCounts::default()
    };
    assert_eq!(counts.total(), None);
    assert!(!counts.is_valid());
}

#[test]
fn rank_sorting_keeps_missing_last_and_equal_values_stable() {
    let item = |name: &str, value| HotRankItem {
        name: name.into(),
        main_net_inflow: value,
        ..HotRankItem::default()
    };
    let mut items = vec![
        item("missing", None),
        item("equal1", Some(10.0)),
        item("high", Some(20.0)),
        item("equal2", Some(10.0)),
        item("invalid", Some(f64::NAN)),
    ];
    sort_hot_rank(&mut items, "mainnetinflow", "desc");
    assert_eq!(
        items
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        vec!["high", "equal1", "equal2", "missing", "invalid"]
    );
    sort_hot_rank(&mut items, "mainnetinflow", "asc");
    assert_eq!(items[0].name, "equal1");
    assert_eq!(items[1].name, "equal2");
}

#[test]
fn limit_pool_pages_deduplicate_and_do_not_mix_trade_dates() {
    let date = NaiveDate::from_ymd_opt(2026, 5, 27);
    let stock = LimitPoolStock {
        security: SecurityId::parse("600519").unwrap(),
        name: "Moutai".into(),
        change_rate: None,
        latest: None,
        turnover: None,
        tag: None,
        reopened: None,
    };
    let page = LimitPoolSnapshot {
        trade_date: date,
        stocks: vec![stock.clone(), stock],
        ..Default::default()
    };
    let mut combined = LimitPoolSnapshot::default();
    combined.merge_page(&page);
    combined.merge_page(&page);
    assert_eq!(combined.stocks.len(), 1);
    assert_eq!(combined.trade_date, date);
    assert_eq!(combined.stocks[0].change_rate, None);
    let other = LimitPoolSnapshot {
        trade_date: NaiveDate::from_ymd_opt(2026, 5, 28),
        stocks: vec![LimitPoolStock {
            security: SecurityId::parse("000001").unwrap(),
            name: "Bank".into(),
            change_rate: Some(10.0),
            latest: None,
            turnover: None,
            tag: None,
            reopened: None,
        }],
        ..Default::default()
    };
    combined.merge_page(&other);
    assert_eq!(combined.stocks.len(), 1);
}
