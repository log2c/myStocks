use chrono::DateTime;
use mystocks_domain::*;
fn id(raw: &str) -> SecurityId {
    SecurityId::parse(raw).unwrap()
}
fn row(raw: &str) -> QuoteSnapshot {
    QuoteSnapshot::new(id(raw))
}
fn at(raw: &str) -> chrono::DateTime<chrono::FixedOffset> {
    DateTime::parse_from_rfc3339(raw).unwrap()
}
fn close(a: Option<f64>, b: f64) {
    assert!((a.unwrap() - b).abs() < 1e-9);
}

#[test]
fn partial_price_patch_preserves_metadata_and_cost() {
    let mut snapshot = row("600519");
    snapshot.name = "Moutai".into();
    snapshot.price = Some(10.0);
    snapshot.pre_close = Some(9.0);
    snapshot.pct = Some(2.0);
    snapshot.rise_speed = Some(-0.25);
    snapshot.cost = Some(8.0);
    let mut patch = QuotePatch::price_only(snapshot.security.clone(), Some(11.0));
    patch.name = Some("must not replace".into());
    patch.rise_speed = Some(100.0);
    let outcome = snapshot.apply_patch(&patch);
    assert!(outcome.changed);
    assert_eq!(snapshot.name, "Moutai");
    assert_eq!(snapshot.rise_speed, Some(-0.25));
    assert_eq!(snapshot.pre_close, Some(9.0));
    assert_eq!(snapshot.price, Some(11.0));
    assert_eq!(snapshot.cost, Some(8.0));
    let mut full = QuotePatch::new(snapshot.security.clone());
    full.price = Some(12.0);
    full.rise_speed = Some(0.0);
    snapshot.apply_patch(&full);
    assert_eq!(snapshot.rise_speed, Some(0.0));
    assert_eq!(snapshot.cost, Some(8.0));
    full.rise_speed = None;
    snapshot.apply_patch(&full);
    assert_eq!(snapshot.rise_speed, None);
}

#[test]
fn reset_batch_uses_previous_close_and_mixed_markets_recover() {
    let mut stock = row("600519");
    stock.cost = Some(20.0);
    let hk = row("116.00700");
    let mut rows = vec![stock, hk];
    let mut reset = QuotePatch::new(rows[0].security.clone());
    reset.price = Some(0.0);
    reset.pre_close = Some(18.5);
    reset.pct = Some(-100.0);
    reset.change = Some(-18.5);
    reset.rise_speed = Some(-100.0);
    let mut live = QuotePatch::new(rows[1].security.clone());
    live.price = Some(532.5);
    live.pct = Some(2.0);
    let result = merge_quote_batch(&mut rows, &[reset.clone(), live]);
    assert!(!result.reset_batch);
    assert_eq!(result.changed_indices, vec![0, 1]);
    assert_eq!(rows[0].price, Some(18.5));
    assert!(rows[0].reset_data);
    assert_eq!(rows[0].pct, None);
    assert_eq!(rows[0].change, None);
    assert_eq!(rows[0].rise_speed, None);
    close(rows[0].cost_return_pct(), -7.5);
    assert_eq!(rows[1].pct, Some(2.0));
    reset.reset_data = Some(true);
    reset.price = Some(18.5);
    reset.pct = None;
    reset.change = None;
    rows[0].apply_patch(&reset);
    assert_eq!(rows[0].price, Some(18.5));
    reset.price = Some(0.0);
    reset.pre_close = None;
    rows[0].apply_patch(&reset);
    assert_eq!(rows[0].price, None);
    assert_eq!(rows[0].cost_return_pct(), None);
    reset.reset_data = Some(false);
    reset.price = Some(21.0);
    reset.pct = Some(5.0);
    reset.change = Some(1.0);
    reset.rise_speed = Some(0.1);
    rows[0].apply_patch(&reset);
    assert!(!rows[0].reset_data);
    assert_eq!(rows[0].pct, Some(5.0));
    reset.pct = Some(-100.0);
    reset.price = Some(0.0);
    reset.change = Some(-10.0);
    assert!(is_market_reset_batch(&[reset.clone()]));
    rows[0].apply_patch(&reset);
    assert_eq!(rows[0].price, Some(10.0));
}

#[test]
fn batch_ignores_unknown_and_stale_updates_and_reports_indicator_changes_once() {
    let mut snapshot = row("600519");
    snapshot.updated_at_ms = Some(100);
    snapshot.pct = Some(1.0);
    let mut incoming = QuotePatch::new(snapshot.security.clone());
    incoming.updated_at_ms = Some(99);
    incoming.pct = Some(4.0);
    assert!(snapshot.apply_patch(&incoming).ignored);
    assert_eq!(snapshot.pct, Some(1.0));
    incoming.updated_at_ms = Some(101);
    let unknown = QuotePatch::new(id("000001"));
    let mut rows = [snapshot];
    let result = merge_quote_batch(&mut rows, &[incoming.clone(), unknown, incoming]);
    assert_eq!(result.ignored_count, 1);
    assert_eq!(result.changed_indices, vec![0]);
    assert_eq!(result.indicator_changed_indices, vec![0]);
    assert_eq!(result.changed_range(), Some(0..=0));
}

#[test]
fn return_breakeven_and_indicator_rules_handle_missing_and_boundaries() {
    close(cost_return_pct(Some(8.0), Some(10.0)), -20.0);
    close(breakeven_gain_pct(Some(8.0), Some(10.0)), 25.0);
    assert_eq!(breakeven_gain_pct(Some(10.0), Some(10.0)), None);
    assert_eq!(cost_return_pct(Some(0.0), Some(10.0)), None);
    assert_eq!(cost_return_pct(Some(f64::INFINITY), Some(10.0)), None);
    let normal = id("600519");
    let high = id("300750");
    assert_eq!(indicator_symbol(&normal, None), "--");
    assert_eq!(indicator_level(&normal, Some(0.0)), 0);
    for (pct, level) in [
        (0.01, 1),
        (3.0, 2),
        (9.9, 3),
        (-0.01, -1),
        (-3.0, -2),
        (-9.9, -3),
    ] {
        assert_eq!(indicator_level(&normal, Some(pct)), level);
    }
    assert_eq!(indicator_level(&high, Some(9.9)), 2);
    assert_eq!(indicator_level(&high, Some(10.0)), 3);
    let mut index = row("1.000680");
    index.rise_speed = Some(1.5);
    assert_eq!(index.visible_rise_speed(), None);
}

#[test]
fn unopened_mainland_resets_but_live_auction_uses_matched_price() {
    let mut quote = row("600519");
    quote.price = Some(10.5);
    quote.pre_close = Some(10.0);
    quote.rise_speed = Some(1.0);
    normalize_quote_trading_state(
        &mut quote,
        Some(0.0),
        Some(0.0),
        QuoteServerStamp::default(),
        at("2026-05-27T10:00:00+08:00"),
    );
    assert!(quote.reset_data);
    assert_eq!(quote.price, Some(10.0));
    assert_eq!(quote.pct, None);
    quote.price = Some(10.5);
    quote.rise_speed = Some(1.0);
    normalize_quote_trading_state(
        &mut quote,
        Some(0.0),
        Some(0.0),
        QuoteServerStamp::default(),
        at("2026-05-27T09:20:00+08:00"),
    );
    assert!(!quote.reset_data);
    assert_eq!(quote.price, Some(10.5));
    close(quote.pct, 5.0);
    assert_eq!(quote.rise_speed, None);
    quote.price = Some(10.5);
    normalize_quote_trading_state(
        &mut quote,
        Some(0.0),
        Some(0.0),
        QuoteServerStamp {
            date: Some(20260526),
            time: Some(150000),
        },
        at("2026-05-27T09:20:00+08:00"),
    );
    assert!(quote.reset_data);
    assert_eq!(quote.price, Some(10.0));
}

#[test]
fn calculated_indexes_and_boards_do_not_auction_and_extended_quotes_do_not_reset() {
    for raw in ["1.000001", "tdx:main:1:880001", "1.000680"] {
        let mut quote = row(raw);
        quote.price = Some(10.5);
        quote.pre_close = Some(10.0);
        normalize_quote_trading_state(
            &mut quote,
            Some(0.0),
            Some(0.0),
            QuoteServerStamp::default(),
            at("2026-05-27T09:20:00+08:00"),
        );
        assert!(quote.reset_data, "{raw}");
        assert_eq!(quote.price, Some(10.0));
    }
    let mut quote = row("116.00700");
    quote.price = Some(10.5);
    quote.pre_close = Some(10.0);
    normalize_quote_trading_state(
        &mut quote,
        Some(0.0),
        Some(0.0),
        QuoteServerStamp::default(),
        at("2026-05-27T09:20:00+08:00"),
    );
    assert!(!quote.reset_data);
    close(quote.pct, 5.0);
}
