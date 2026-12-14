//! Pure crossing evaluation. Callers supply committed rules, accepted quotes and time.
use crate::{QuoteSnapshot, SecurityId, finite, positive};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub const ALERT_EVENT_LIMIT: usize = 100;
pub const ALERT_RULE_LIMIT: usize = 256;
pub const ALERT_MAX_COOLDOWN_SECS: u64 = 86400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertCondition {
    PriceAbove,
    PriceBelow,
    DayPctAbove,
    DayPctBelow,
    CrossCostUp,
    CrossCostDown,
}
impl AlertCondition {
    pub const ALL: [Self; 6] = [
        Self::PriceAbove,
        Self::PriceBelow,
        Self::DayPctAbove,
        Self::DayPctBelow,
        Self::CrossCostUp,
        Self::CrossCostDown,
    ];
    pub fn uses_cost(self) -> bool {
        matches!(self, Self::CrossCostUp | Self::CrossCostDown)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::PriceAbove => "价格高于",
            Self::PriceBelow => "价格低于",
            Self::DayPctAbove => "日涨幅高于 (%)",
            Self::DayPctBelow => "日涨幅低于 (%)",
            Self::CrossCostUp => "向上穿越成本",
            Self::CrossCostDown => "向下穿越成本",
        }
    }
}
fn default_cooldown() -> u64 {
    60
}
fn enabled() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AlertRule {
    pub id: u64,
    pub security: SecurityId,
    pub condition: AlertCondition,
    #[serde(default)]
    pub threshold: f64,
    #[serde(default = "enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub one_shot: bool,
    #[serde(default = "default_cooldown")]
    pub cooldown_secs: u64,
}
impl AlertRule {
    pub fn validate(&self) -> Result<(), String> {
        if self.id == 0 {
            return Err("提醒 ID 无效".into());
        }
        if !self.threshold.is_finite()
            || (matches!(
                self.condition,
                AlertCondition::PriceAbove | AlertCondition::PriceBelow
            ) && self.threshold <= 0.)
        {
            return Err("价格阈值必须为正数，涨幅阈值必须为有效数字".into());
        }
        if self.cooldown_secs > ALERT_MAX_COOLDOWN_SECS {
            return Err("冷却时间范围为 0–86400 秒".into());
        }
        Ok(())
    }
    fn reading(&self, quote: &QuoteSnapshot) -> Option<(f64, f64, bool)> {
        use AlertCondition::*;
        positive(quote.price)?;
        let (value, threshold) = match self.condition {
            PriceAbove | PriceBelow => (positive(quote.price)?, self.threshold),
            DayPctAbove | DayPctBelow => (finite(quote.pct)?, self.threshold),
            CrossCostUp | CrossCostDown => (positive(quote.price)?, positive(quote.cost)?),
        };
        let active = match self.condition {
            PriceAbove | DayPctAbove | CrossCostUp => value > threshold,
            PriceBelow | DayPctBelow | CrossCostDown => value < threshold,
        };
        Some((value, threshold, active))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AlertEvent {
    pub sequence: u64,
    pub rule_id: u64,
    pub security: SecurityId,
    pub name: String,
    pub condition: AlertCondition,
    pub value: f64,
    pub threshold: f64,
    pub triggered_at_ms: i64,
    pub quote_updated_at_ms: i64,
}

#[derive(Clone, Debug, Default)]
struct RuleState {
    previous: Option<bool>,
    updated_at_ms: Option<i64>,
    cost: Option<f64>,
    pre_close: Option<f64>,
    last_trigger_ms: Option<i64>,
    fired: bool,
}

/// Events are session-local; sequence remains monotonic even after clearing history.
#[derive(Default)]
pub struct AlertEvaluator {
    rules: BTreeMap<u64, AlertRule>,
    states: BTreeMap<u64, RuleState>,
    events: VecDeque<AlertEvent>,
    sequence: u64,
}
impl AlertEvaluator {
    /// Only edited/removed rules lose their baseline, cooldown and one-shot state.
    pub fn sync_rules(&mut self, rules: &[AlertRule]) {
        let next: BTreeMap<_, _> = rules
            .iter()
            .filter(|rule| rule.validate().is_ok())
            .cloned()
            .map(|rule| (rule.id, rule))
            .collect();
        self.states
            .retain(|id, _| self.rules.get(id) == next.get(id));
        self.rules = next;
    }
    pub fn reset_baselines(&mut self) {
        for state in self.states.values_mut() {
            state.previous = None;
            state.updated_at_ms = None;
        }
    }
    pub fn retain_securities(&mut self, securities: &BTreeSet<SecurityId>) {
        self.states.retain(|id, _| {
            self.rules
                .get(id)
                .is_some_and(|r| securities.contains(&r.security))
        });
    }
    /// Feed only accepted market updates, never metadata-only updates. Missing or invalid
    /// readings do not rearm. A market reset invalidates the baseline until the next quote.
    pub fn evaluate(&mut self, quote: &QuoteSnapshot, now_ms: i64) -> Vec<AlertEvent> {
        let mut emitted = Vec::new();
        for rule in self
            .rules
            .values()
            .filter(|r| r.enabled && r.security == quote.security)
        {
            let state = self.states.entry(rule.id).or_default();
            let Some(updated) = quote.updated_at_ms else {
                continue;
            };
            if state.updated_at_ms.is_some_and(|last| updated <= last) {
                continue;
            }
            // A new China-market day, changed reference price or disconnected feed starts a baseline.
            if state.updated_at_ms.is_some_and(|last| {
                updated.saturating_sub(last) > 300_000
                    || updated.saturating_add(28_800_000).div_euclid(86_400_000)
                        != last.saturating_add(28_800_000).div_euclid(86_400_000)
            }) || state.pre_close != quote.pre_close
            {
                state.previous = None;
            }
            state.pre_close = quote.pre_close;
            state.updated_at_ms = Some(updated);
            if quote.reset_data {
                state.previous = None;
                state.updated_at_ms = Some(updated);
                continue;
            }
            let Some((value, threshold, active)) = rule.reading(quote) else {
                continue;
            };
            if rule.condition.uses_cost() && state.cost != quote.cost {
                state.previous = None;
                state.cost = quote.cost;
            }
            let crossing = state.previous == Some(false) && active;
            state.previous = Some(active);
            state.updated_at_ms = Some(updated);
            if !crossing
                || (rule.one_shot && state.fired)
                || state.last_trigger_ms.is_some_and(|last| {
                    now_ms.saturating_sub(last) < (rule.cooldown_secs * 1000) as i64
                })
            {
                continue;
            }
            state.last_trigger_ms = Some(now_ms);
            state.fired = true;
            self.sequence = self.sequence.saturating_add(1);
            let event = AlertEvent {
                sequence: self.sequence,
                rule_id: rule.id,
                security: quote.security.clone(),
                name: quote.name.clone(),
                condition: rule.condition,
                value,
                threshold,
                triggered_at_ms: now_ms,
                quote_updated_at_ms: updated,
            };
            self.events.push_back(event.clone());
            if self.events.len() > ALERT_EVENT_LIMIT {
                self.events.pop_front();
            }
            emitted.push(event);
        }
        emitted
    }
    pub fn events(&self) -> impl Iterator<Item = &AlertEvent> {
        self.events.iter()
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
    pub fn clear_events(&mut self) {
        self.events.clear();
    }
}

pub fn normalize_alert_rules(rules: &mut Vec<AlertRule>) {
    let mut ids = BTreeSet::new();
    rules.retain(|rule| rule.validate().is_ok() && ids.insert(rule.id));
    rules.truncate(ALERT_RULE_LIMIT);
}
