use crate::{SecurityId, finite};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// 板块排行及个股热度的共用条目；百分比均使用百分数值，例如 3 表示 3%。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotRankItem {
    pub code: String,
    pub name: String,
    pub detail_fs: String,
    pub watch_code: Option<SecurityId>,
    pub pct: Option<f64>,
    pub change: Option<f64>,
    pub main_net_inflow: Option<f64>,
    pub year_pct: Option<f64>,
    pub heat: Option<f64>,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotRankDetailItem {
    pub code: String,
    pub watch_code: Option<SecurityId>,
    pub name: String,
    pub price: Option<f64>,
    pub pct: Option<f64>,
    pub market_cap: Option<f64>,
    pub turnover: Option<f64>,
    pub year_pct: Option<f64>,
}
pub type Constituent = HotRankDetailItem;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IndexQuoteItem {
    pub security: SecurityId,
    pub display_name: String,
    pub price: Option<f64>,
    pub change: Option<f64>,
    pub pct: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MarketBreadthDistributionItem {
    pub bucket: String,
    pub value: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MarketBreadthTimelinePoint {
    pub timestamp_ms: i64,
    pub rise_count: Option<u32>,
    pub fall_count: Option<u32>,
    /// 平盘家数。同花顺趋势与通达信 880005 都不提供逐分钟平盘，
    /// None 表示该来源没有这一列，界面显示 — 而不是按总数相减伪造。
    pub flat_count: Option<u32>,
    pub limit_up_count: Option<u32>,
    pub limit_down_count: Option<u32>,
}

/// 缺失计数为 None，真实零值为 Some(0)；不再借用 -1 作为哨兵。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MarketBreadthCounts {
    pub up_count: Option<u32>,
    pub flat_count: Option<u32>,
    pub down_count: Option<u32>,
    pub limit_up_count: Option<u32>,
    pub limit_down_count: Option<u32>,
    pub last_updated_at_ms: Option<i64>,
}
impl MarketBreadthCounts {
    pub fn total(&self) -> Option<u32> {
        self.up_count?
            .checked_add(self.flat_count?)?
            .checked_add(self.down_count?)
    }
    pub fn is_valid(&self) -> bool {
        self.total()
            .is_some_and(|total| total > 0 && total <= i32::MAX as u32)
    }
    pub fn from_legacy(
        up_count: i32,
        flat_count: i32,
        down_count: i32,
        limit_up_count: i32,
        limit_down_count: i32,
        updated_at: i64,
    ) -> Self {
        Self {
            up_count: u32::try_from(up_count).ok(),
            flat_count: u32::try_from(flat_count).ok(),
            down_count: u32::try_from(down_count).ok(),
            limit_up_count: u32::try_from(limit_up_count).ok(),
            limit_down_count: u32::try_from(limit_down_count).ok(),
            last_updated_at_ms: (updated_at > 0).then_some(updated_at),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MarketBreadthSnapshot {
    pub up_count: Option<u32>,
    pub flat_count: Option<u32>,
    pub down_count: Option<u32>,
    pub limit_up_count: Option<u32>,
    pub limit_down_count: Option<u32>,
    pub last_updated_at_ms: Option<i64>,
    pub overview_valid: bool,
    pub breadth_valid: bool,
    pub distribution: Vec<MarketBreadthDistributionItem>,
    pub distribution_valid: bool,
    pub overview_timeline: Vec<MarketBreadthTimelinePoint>,
    pub turnover: Option<f64>,
    pub turnover_pre: Option<f64>,
    pub turnover_change: Option<f64>,
    pub turnover_forecast: Option<f64>,
    pub turnover_valid: bool,
}
impl MarketBreadthSnapshot {
    pub fn counts(&self) -> MarketBreadthCounts {
        MarketBreadthCounts {
            up_count: self.up_count,
            flat_count: self.flat_count,
            down_count: self.down_count,
            limit_up_count: self.limit_up_count,
            limit_down_count: self.limit_down_count,
            last_updated_at_ms: self.last_updated_at_ms,
        }
    }
    /// 浮窗仅合并概要，保留宽度窗口持有的分布、历史和成交额。
    pub fn apply_counts(&mut self, counts: &MarketBreadthCounts) {
        self.up_count = counts.up_count;
        self.flat_count = counts.flat_count;
        self.down_count = counts.down_count;
        self.limit_up_count = counts.limit_up_count;
        self.limit_down_count = counts.limit_down_count;
        if counts.last_updated_at_ms.is_some_and(|time| time > 0) {
            self.last_updated_at_ms = counts.last_updated_at_ms;
        }
        self.breadth_valid = counts.is_valid();
    }
    pub fn total(&self) -> Option<u32> {
        self.counts().total()
    }
    pub fn normalize(&mut self) {
        self.breadth_valid &= self.counts().is_valid();
        self.turnover = finite(self.turnover);
        self.turnover_pre = finite(self.turnover_pre);
        self.turnover_change = finite(self.turnover_change);
        self.turnover_forecast = finite(self.turnover_forecast);
        self.turnover_valid &= self.turnover.is_some_and(|value| value >= 0.0);
        self.overview_timeline
            .sort_by_key(|point| point.timestamp_ms);
        self.overview_timeline
            .dedup_by_key(|point| point.timestamp_ms);
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LimitPoolStock {
    pub security: SecurityId,
    pub name: String,
    pub change_rate: Option<f64>,
    /// 现价，字段 10。
    #[serde(default)]
    pub latest: Option<f64>,
    /// 成交额（元），字段 19。
    #[serde(default)]
    pub turnover: Option<f64>,
    /// 首板 / 连板 / 回封等，来自 `change_tag`。
    #[serde(default)]
    pub tag: Option<LimitPoolTag>,
    /// `is_again_limit`：当天是否曾开板后重新封板。
    #[serde(default)]
    pub reopened: Option<bool>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitPoolTag {
    /// FIRST_LIMIT：当日首次封板。
    First,
    /// LIMIT_BACK：开板后回封。
    Rebound,
    /// LIMIT_DOWN：跌停池。
    LimitDown,
}
impl LimitPoolTag {
    /// 只有当天的封板形态已知并在榜上时才有含义；未知日期一律不展示。
    pub fn label(self) -> &'static str {
        match self {
            Self::First => "首板",
            Self::Rebound => "回封",
            Self::LimitDown => "跌停",
        }
    }
}
/// 涨跌停池的当日汇总。`open` 是曾开板家数，`previous` 是上一交易日同向家数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LimitPoolSummary {
    pub up: Option<u32>,
    pub up_open: Option<u32>,
    pub up_previous: Option<u32>,
    pub down: Option<u32>,
    pub down_open: Option<u32>,
    pub down_previous: Option<u32>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LimitPoolSnapshot {
    pub trade_date: Option<NaiveDate>,
    pub stocks: Vec<LimitPoolStock>,
    pub summary: LimitPoolSummary,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LimitDirection {
    Up,
    Down,
}
impl LimitPoolSnapshot {
    /// 多页结果按证券稳定去重，缺失涨跌幅不伪造为零。
    pub fn merge_page(&mut self, page: &Self) {
        if self.trade_date.is_some()
            && page.trade_date.is_some()
            && self.trade_date != page.trade_date
        {
            return;
        }
        if self.trade_date.is_none() {
            self.trade_date = page.trade_date;
        }
        for item in &page.stocks {
            if let Some(index) = self
                .stocks
                .iter()
                .position(|existing| existing.security == item.security)
            {
                // 重复证券保留信息更完整的一行，不把已解析出的现价/成交额丢掉。
                if self.stocks[index].latest.is_none() && item.latest.is_some() {
                    self.stocks[index] = item.clone();
                }
                continue;
            }
            let mut item = item.clone();
            item.change_rate = finite(item.change_rate);
            item.latest = finite(item.latest);
            item.turnover = finite(item.turnover);
            self.stocks.push(item);
        }
        if self.summary == LimitPoolSummary::default() {
            self.summary = page.summary;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HotRankKind {
    Sector,
    Concept,
    HourHeat,
    DayHeat,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HotRankSnapshot {
    pub kind: HotRankKind,
    pub items: Vec<HotRankItem>,
    pub updated_at_ms: Option<i64>,
}

/// 排序缺失值固定放末尾；相同数值保持服务端原始顺序。
pub fn sort_hot_rank(items: &mut [HotRankItem], field: &str, order: &str) {
    let pct = crate::normalize_hot_rank_sort_field(field) == "pct";
    let ascending = crate::normalize_hot_rank_sort_order(order) == "asc";
    items.sort_by(|a, b| {
        let a = finite(if pct { a.pct } else { a.main_net_inflow });
        let b = finite(if pct { b.pct } else { b.main_net_inflow });
        match (a, b) {
            (Some(a), Some(b)) => {
                if ascending {
                    a.total_cmp(&b)
                } else {
                    b.total_cmp(&a)
                }
            }
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        }
    });
}
