use mystocks_domain::*;

fn rule(condition: AlertCondition) -> AlertRule {
    AlertRule {
        id: 1,
        security: SecurityId::parse("600519").unwrap(),
        condition,
        threshold: 10.,
        enabled: true,
        one_shot: false,
        cooldown_secs: 60,
    }
}
fn quote(time: i64, price: f64) -> QuoteSnapshot {
    let mut quote = QuoteSnapshot::new(SecurityId::parse("600519").unwrap());
    quote.price = Some(price);
    quote.pct = Some(price - 10.);
    quote.cost = Some(10.);
    quote.pre_close = Some(10.);
    quote.updated_at_ms = Some(time);
    quote
}
fn feed(engine: &mut AlertEvaluator, time: i64, price: f64) -> usize {
    engine.evaluate(&quote(time, price), time).len()
}
#[test]
fn crossings_rearm_and_cooldown_does_not_defer_or_repeat() {
    let mut engine = AlertEvaluator::default();
    engine.sync_rules(&[rule(AlertCondition::PriceAbove)]);
    assert_eq!(
        feed(&mut engine, 1, 11.),
        0,
        "first quote is only a baseline"
    );
    assert_eq!(feed(&mut engine, 2, 9.), 0);
    assert_eq!(feed(&mut engine, 3, 11.), 1);
    assert_eq!(feed(&mut engine, 4, 12.), 0);
    assert_eq!(feed(&mut engine, 5, 9.), 0);
    assert_eq!(
        feed(&mut engine, 6, 11.),
        0,
        "cooldown consumes the crossing"
    );
    assert_eq!(feed(&mut engine, 60_004, 11.), 0, "no deferred reminder");
    assert_eq!(feed(&mut engine, 60_005, 10.), 0, "equality rearms");
    assert_eq!(feed(&mut engine, 60_006, 11.), 1);
}
#[test]
fn all_six_conditions_have_strict_crossing_semantics() {
    for condition in AlertCondition::ALL {
        let mut engine = AlertEvaluator::default();
        let mut r = rule(condition);
        if matches!(
            condition,
            AlertCondition::DayPctAbove | AlertCondition::DayPctBelow
        ) {
            r.threshold = 0.;
        }
        engine.sync_rules(&[r]);
        let below = matches!(
            condition,
            AlertCondition::PriceBelow
                | AlertCondition::DayPctBelow
                | AlertCondition::CrossCostDown
        );
        assert_eq!(feed(&mut engine, 1, if below { 11. } else { 9. }), 0);
        assert_eq!(
            feed(&mut engine, 2, if below { 9. } else { 11. }),
            1,
            "{condition:?}"
        );
    }
}
#[test]
fn invalid_duplicate_stale_and_reset_quotes_do_not_trigger() {
    let mut engine = AlertEvaluator::default();
    engine.sync_rules(&[rule(AlertCondition::PriceAbove)]);
    feed(&mut engine, 10, 9.);
    assert_eq!(feed(&mut engine, 10, 11.), 0);
    assert_eq!(feed(&mut engine, 9, 11.), 0);
    for value in [None, Some(f64::NAN), Some(f64::INFINITY), Some(0.)] {
        let mut invalid = quote(11, 11.);
        invalid.price = value;
        assert!(engine.evaluate(&invalid, 11).is_empty());
    }
    let mut reset = quote(12, 11.);
    reset.reset_data = true;
    assert!(engine.evaluate(&reset, 12).is_empty());
    assert_eq!(feed(&mut engine, 13, 11.), 0);
    assert_eq!(feed(&mut engine, 14, 9.), 0);
    assert_eq!(feed(&mut engine, 15, 11.), 1);
}
#[test]
fn rule_edits_only_reset_affected_rules_and_one_shot_is_exhausted() {
    let mut a = rule(AlertCondition::PriceAbove);
    a.one_shot = true;
    let mut b = a.clone();
    b.id = 2;
    let mut engine = AlertEvaluator::default();
    engine.sync_rules(&[a.clone(), b.clone()]);
    feed(&mut engine, 1, 9.);
    assert_eq!(feed(&mut engine, 2, 11.), 2);
    feed(&mut engine, 60_003, 9.);
    assert_eq!(feed(&mut engine, 60_004, 11.), 0);
    a.threshold = 12.;
    engine.sync_rules(&[a, b]);
    assert_eq!(feed(&mut engine, 60_005, 11.), 0);
    assert_eq!(feed(&mut engine, 60_006, 13.), 1);
    assert_eq!(engine.events().last().unwrap().rule_id, 1);
}
#[test]
fn cost_reference_day_and_connection_gaps_rebuild_baselines() {
    let mut engine = AlertEvaluator::default();
    engine.sync_rules(&[rule(AlertCondition::CrossCostUp)]);
    feed(&mut engine, 1, 9.);
    let mut q = quote(2, 11.);
    q.cost = Some(12.);
    assert!(engine.evaluate(&q, 2).is_empty());
    q.price = Some(13.);
    q.updated_at_ms = Some(3);
    assert_eq!(engine.evaluate(&q, 3).len(), 1);
    let mut engine = AlertEvaluator::default();
    engine.sync_rules(&[rule(AlertCondition::PriceAbove)]);
    feed(&mut engine, 1, 9.);
    let mut q = quote(2, 11.);
    q.pre_close = Some(9.);
    assert!(engine.evaluate(&q, 2).is_empty());
    feed(&mut engine, 3, 9.);
    assert_eq!(feed(&mut engine, 400_000, 11.), 0);
    feed(&mut engine, 57_599_999, 9.);
    assert_eq!(feed(&mut engine, 57_600_001, 11.), 0, "new market date");
}
#[test]
fn history_is_bounded_and_sequence_survives_clear() {
    let mut engine = AlertEvaluator::default();
    let mut r = rule(AlertCondition::PriceAbove);
    r.cooldown_secs = 0;
    engine.sync_rules(&[r]);
    for i in 0..120 {
        feed(&mut engine, i * 2 + 1, 9.);
        feed(&mut engine, i * 2 + 2, 11.);
    }
    assert_eq!(engine.events().count(), ALERT_EVENT_LIMIT);
    assert_eq!(engine.events().next().unwrap().sequence, 21);
    engine.clear_events();
    assert_eq!(engine.sequence(), 120);
    feed(&mut engine, 241, 9.);
    feed(&mut engine, 242, 11.);
    assert_eq!(engine.sequence(), 121);
}
