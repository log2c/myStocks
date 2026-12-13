use crate::{SecurityId, WatchItem, finite, positive};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 已合并的单证券行情。None 表示缺失；成本来自自选，行情不能把它隐式擦掉。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuoteSnapshot {
    pub security: SecurityId,
    pub name: String,
    pub price: Option<f64>,
    pub pct: Option<f64>,
    pub change: Option<f64>,
    pub cost: Option<f64>,
    pub rise_speed: Option<f64>,
    pub pre_close: Option<f64>,
    /// 开盘前重置：显示昨收，涨跌、指示器和涨速留空。
    pub reset_data: bool,
    pub updated_at_ms: Option<i64>,
}
impl QuoteSnapshot {
    pub fn new(security: SecurityId) -> Self {
        Self {
            security,
            name: String::new(),
            price: None,
            pct: None,
            change: None,
            cost: None,
            rise_speed: None,
            pre_close: None,
            reset_data: false,
            updated_at_ms: None,
        }
    }
    pub fn from_watch_item(item: &WatchItem) -> Self {
        Self {
            name: item.name.clone(),
            cost: positive(item.cost),
            ..Self::new(item.security.clone())
        }
    }
    pub fn cost_return_pct(&self) -> Option<f64> {
        cost_return_pct(self.price, self.cost)
    }
    pub fn breakeven_gain_pct(&self) -> Option<f64> {
        breakeven_gain_pct(self.price, self.cost)
    }
    pub fn indicator(&self) -> Indicator {
        if self.reset_data {
            Indicator::Missing
        } else {
            indicator(&self.security, self.pct)
        }
    }
    pub fn visible_rise_speed(&self) -> Option<f64> {
        if self.reset_data || self.security.is_predefined_index() {
            None
        } else {
            finite(self.rise_speed)
        }
    }
    /// 从价格与昨收重算涨跌，重置行继续保持空值。
    pub fn recalculate_change(&mut self) {
        let metrics = if self.reset_data {
            None
        } else {
            price_change(self.price, self.pre_close)
        };
        self.change = metrics.map(|(change, _)| change);
        self.pct = metrics.map(|(_, pct)| pct);
    }
    /// 价格推送仅修改实际携带的数值；完整快照刷新行情缺失值与慢速元数据。
    pub fn apply_patch(&mut self, patch: &QuotePatch) -> QuoteMergeOutcome {
        self.apply_patch_inner(patch, false)
    }
    fn apply_patch_inner(&mut self, patch: &QuotePatch, reset_batch: bool) -> QuoteMergeOutcome {
        if self.security != patch.security
            || matches!((patch.updated_at_ms, self.updated_at_ms), (Some(incoming), Some(current)) if incoming < current)
        {
            return QuoteMergeOutcome {
                ignored: true,
                ..QuoteMergeOutcome::default()
            };
        }
        let before = self.clone();
        let old_indicator = self.indicator();
        if !patch.partial
            && let Some(name) = patch.name.as_ref().filter(|name| !name.trim().is_empty())
        {
            self.name = name.clone();
        }
        if let Some(cost) = positive(patch.cost) {
            self.cost = Some(cost);
        }
        if !patch.partial || finite(patch.pre_close).is_some() {
            self.pre_close = positive(patch.pre_close);
        }
        let sentinel = finite(patch.pct).is_some_and(|pct| pct <= -99.0);
        let reset = reset_batch || sentinel || patch.reset_data.unwrap_or(false);
        if !patch.partial || finite(patch.price).is_some() {
            self.price = finite(patch.price);
        }
        if !patch.partial || finite(patch.pct).is_some() {
            self.pct = finite(patch.pct);
        }
        if !patch.partial || finite(patch.change).is_some() {
            self.change = finite(patch.change);
        }
        if !patch.partial {
            self.rise_speed = finite(patch.rise_speed);
        }
        if reset {
            self.price = positive(patch.pre_close)
                .or(positive(self.pre_close))
                .or_else(|| {
                    if patch.price == Some(0.0) {
                        finite(patch.change)
                            .filter(|change| *change < 0.0)
                            .map(|change| -change)
                    } else {
                        positive(patch.price)
                    }
                });
            self.pct = None;
            self.change = None;
            self.rise_speed = None;
        }
        self.reset_data =
            if patch.partial && patch.reset_data.is_none() && patch.price.is_none() && !reset {
                self.reset_data
            } else {
                reset
            };
        if let Some(time) = patch.updated_at_ms {
            self.updated_at_ms = Some(time);
        }
        let new_indicator = self.indicator();
        QuoteMergeOutcome {
            changed: *self != before,
            indicator_changed: !self.reset_data
                && old_indicator != Indicator::Missing
                && new_indicator != Indicator::Missing
                && old_indicator != new_indicator,
            reset: self.reset_data,
            ignored: false,
        }
    }
}

/// 一次网络更新。`partial=true` 专用于价格帧：不触碰名称与涨速元数据。
/// None 在价格帧中表示未携带；完整快照的行情 None 表示本次数据缺失。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuotePatch {
    pub security: SecurityId,
    pub name: Option<String>,
    pub price: Option<f64>,
    pub pct: Option<f64>,
    pub change: Option<f64>,
    pub cost: Option<f64>,
    pub rise_speed: Option<f64>,
    pub pre_close: Option<f64>,
    pub reset_data: Option<bool>,
    pub updated_at_ms: Option<i64>,
    pub partial: bool,
}
impl QuotePatch {
    pub fn new(security: SecurityId) -> Self {
        Self {
            security,
            name: None,
            price: None,
            pct: None,
            change: None,
            cost: None,
            rise_speed: None,
            pre_close: None,
            reset_data: None,
            updated_at_ms: None,
            partial: false,
        }
    }
    pub fn price_only(security: SecurityId, price: Option<f64>) -> Self {
        Self {
            partial: true,
            price: finite(price),
            ..Self::new(security)
        }
    }
    pub fn from_snapshot(snapshot: &QuoteSnapshot) -> Self {
        Self {
            security: snapshot.security.clone(),
            name: Some(snapshot.name.clone()),
            price: snapshot.price,
            pct: snapshot.pct,
            change: snapshot.change,
            cost: snapshot.cost,
            rise_speed: snapshot.rise_speed,
            pre_close: snapshot.pre_close,
            reset_data: Some(snapshot.reset_data),
            updated_at_ms: snapshot.updated_at_ms,
            partial: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QuoteMergeOutcome {
    pub changed: bool,
    pub indicator_changed: bool,
    pub reset: bool,
    pub ignored: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuoteBatchMerge {
    pub changed_indices: Vec<usize>,
    pub indicator_changed_indices: Vec<usize>,
    pub ignored_count: usize,
    pub reset_batch: bool,
}
impl QuoteBatchMerge {
    pub fn changed_range(&self) -> Option<std::ops::RangeInclusive<usize>> {
        Some(*self.changed_indices.first()?..=*self.changed_indices.last()?)
    }
}

pub fn is_market_reset_batch(patches: &[QuotePatch]) -> bool {
    !patches.is_empty()
        && patches
            .iter()
            .all(|patch| finite(patch.pct).is_some_and(|pct| pct <= -99.0))
}

/// 只合并已有自选，忽略未订阅证券；一次批处理返回稳定有序的脏行索引。
pub fn merge_quote_batch(rows: &mut [QuoteSnapshot], patches: &[QuotePatch]) -> QuoteBatchMerge {
    let indices: BTreeMap<_, _> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| (row.security.clone(), index))
        .collect();
    let mut report = QuoteBatchMerge {
        reset_batch: is_market_reset_batch(patches),
        ..QuoteBatchMerge::default()
    };
    for patch in patches {
        let Some(&index) = indices.get(&patch.security) else {
            report.ignored_count += 1;
            continue;
        };
        let outcome = rows[index].apply_patch_inner(patch, report.reset_batch);
        if outcome.ignored {
            report.ignored_count += 1;
        }
        if outcome.changed {
            report.changed_indices.push(index);
        }
        if outcome.indicator_changed {
            report.indicator_changed_indices.push(index);
        }
    }
    report.changed_indices.sort_unstable();
    report.changed_indices.dedup();
    report.indicator_changed_indices.sort_unstable();
    report.indicator_changed_indices.dedup();
    report
}

/// 当前价相对成本的收益率，价格或成本无效时不显示。
pub fn cost_return_pct(price: Option<f64>, cost: Option<f64>) -> Option<f64> {
    let price = positive(price)?;
    let cost = positive(cost)?;
    finite(Some((price - cost) / cost * 100.0))
}
/// 仅亏损时显示回本还需要的涨幅；它与亏损率不是同一分母。
pub fn breakeven_gain_pct(price: Option<f64>, cost: Option<f64>) -> Option<f64> {
    let price = positive(price)?;
    let cost = positive(cost)?;
    if price >= cost {
        None
    } else {
        finite(Some((cost / price - 1.0) * 100.0))
    }
}
pub fn price_change(price: Option<f64>, pre_close: Option<f64>) -> Option<(f64, f64)> {
    let price = finite(price)?;
    let pre_close = positive(pre_close)?;
    let change = finite(Some(price - pre_close))?;
    Some((change, finite(Some(change / pre_close * 100.0))?))
}

/// 方向与强度。它是显示规则，不能代替交易所的实际涨跌停价判断。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Indicator {
    Missing,
    Flat,
    Up(u8),
    Down(u8),
}
impl Indicator {
    pub const fn level(self) -> i8 {
        match self {
            Self::Missing | Self::Flat => 0,
            Self::Up(level) => level as i8,
            Self::Down(level) => -(level as i8),
        }
    }
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Missing => "--",
            Self::Flat => "-",
            Self::Up(1) => "▲",
            Self::Up(2) => "▲▲",
            Self::Up(_) => "▲▲▲",
            Self::Down(1) => "▼",
            Self::Down(2) => "▼▼",
            Self::Down(_) => "▼▼▼",
        }
    }
}
pub fn indicator(security: &SecurityId, pct: Option<f64>) -> Indicator {
    let Some(pct) = finite(pct) else {
        return Indicator::Missing;
    };
    if pct == 0.0 {
        return Indicator::Flat;
    }
    let strong = if security.is_high_limit() { 10.0 } else { 9.9 };
    let strength = if pct.abs() >= strong {
        3
    } else if pct.abs() >= 3.0 {
        2
    } else {
        1
    };
    if pct > 0.0 {
        Indicator::Up(strength)
    } else {
        Indicator::Down(strength)
    }
}
pub fn indicator_symbol(security: &SecurityId, pct: Option<f64>) -> &'static str {
    indicator(security, pct).symbol()
}
pub fn indicator_level(security: &SecurityId, pct: Option<f64>) -> i8 {
    indicator(security, pct).level()
}
