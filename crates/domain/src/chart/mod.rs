//! 分时和 K 线的中立模型与纯计算。

mod indicators;
mod sessions;
mod view;
mod volume;

pub use indicators::*;
pub use sessions::*;
pub use view::*;
pub use volume::*;

use crate::{SecurityId, finite};
use chrono::{DateTime, FixedOffset, NaiveDate};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimelinePoint {
    pub time: DateTime<FixedOffset>,
    pub price: Option<f64>,
    pub avg_price: Option<f64>,
    /// 单分钟成交量；不是累计成交量。
    pub volume: Option<f64>,
    pub amount: Option<f64>,
}
impl TimelinePoint {
    pub fn new(time: DateTime<FixedOffset>) -> Self {
        Self {
            time,
            price: None,
            avg_price: None,
            volume: None,
            amount: None,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TradePeriod {
    pub begin: DateTime<FixedOffset>,
    pub end: DateTime<FixedOffset>,
}
impl TradePeriod {
    pub fn is_valid(&self) -> bool {
        self.end > self.begin
    }
    pub fn contains(&self, time: DateTime<FixedOffset>) -> bool {
        time >= self.begin && time <= self.end
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    pub security: SecurityId,
    pub points: Vec<TimelinePoint>,
    pub pre_close: Option<f64>,
    pub trade_periods: Vec<TradePeriod>,
    pub trade_date: Option<NaiveDate>,
}
impl Timeline {
    pub fn new(security: SecurityId) -> Self {
        Self {
            security,
            points: Vec::new(),
            pre_close: None,
            trade_periods: Vec::new(),
            trade_date: None,
        }
    }
    /// 同一时刻最后一条数据获胜；先排序再去重，不依赖网络返回顺序。
    pub fn normalize(&mut self) {
        self.pre_close = crate::positive(self.pre_close);
        for point in &mut self.points {
            point.price = finite(point.price);
            point.avg_price = finite(point.avg_price);
            point.volume = finite(point.volume).filter(|v| *v >= 0.0);
            point.amount = finite(point.amount).filter(|v| *v >= 0.0);
        }
        self.points.sort_by_key(|point| point.time);
        self.points.reverse();
        self.points.dedup_by_key(|point| point.time);
        self.points.reverse();
        self.trade_periods.retain(TradePeriod::is_valid);
        self.trade_periods.sort_by_key(|period| period.begin);
    }
    /// 不猜节假日：选择服务端实际返回的最后交易日期。
    pub fn retain_latest_trade_date(&mut self) {
        self.normalize();
        let Some(date) = self
            .points
            .iter()
            .map(|point| point.time.with_timezone(&china_offset()).date_naive())
            .max()
        else {
            return;
        };
        self.points
            .retain(|point| point.time.with_timezone(&china_offset()).date_naive() == date);
        self.trade_date = Some(date);
    }
}

/// 协议周期编号保留旧约定，None 表示分时模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u16)]
pub enum KlinePeriod {
    #[default]
    None = 0,
    Daily = 4,
    Weekly = 5,
    Monthly = 6,
}
impl KlinePeriod {
    pub const fn protocol_id(self) -> u16 {
        self as u16
    }
    pub const fn from_protocol_id(id: u16) -> Option<Self> {
        match id {
            0 => Some(Self::None),
            4 => Some(Self::Daily),
            5 => Some(Self::Weekly),
            6 => Some(Self::Monthly),
            _ => None,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bar {
    pub time: DateTime<FixedOffset>,
    pub open: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub close: Option<f64>,
    pub volume: Option<f64>,
    pub amount: Option<f64>,
    pub turnover: Option<f64>,
    pub pre_close: Option<f64>,
}
impl Bar {
    pub fn new(time: DateTime<FixedOffset>) -> Self {
        Self {
            time,
            open: None,
            high: None,
            low: None,
            close: None,
            volume: None,
            amount: None,
            turnover: None,
            pre_close: None,
        }
    }
    pub fn amplitude_pct(&self) -> Option<f64> {
        amplitude_pct(self.high, self.low, self.pre_close)
    }
    pub fn has_valid_ohlc(&self) -> bool {
        match (
            finite(self.open),
            finite(self.high),
            finite(self.low),
            finite(self.close),
        ) {
            (Some(open), Some(high), Some(low), Some(close)) => {
                low <= high && low <= open && open <= high && low <= close && close <= high
            }
            _ => false,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KlineSeries {
    pub security: SecurityId,
    pub period: KlinePeriod,
    pub bars: Vec<Bar>,
    /// 总股本/流通股本使用万股，兼容既有行情字段。
    pub total_shares: Option<f64>,
    pub float_shares: Option<f64>,
}
impl KlineSeries {
    pub fn new(security: SecurityId, period: KlinePeriod) -> Self {
        Self {
            security,
            period,
            bars: Vec::new(),
            total_shares: None,
            float_shares: None,
        }
    }
    pub fn normalize(&mut self) {
        self.bars.sort_by_key(|bar| bar.time);
        self.bars.reverse();
        self.bars.dedup_by_key(|bar| bar.time);
        self.bars.reverse();
        self.total_shares = crate::positive(self.total_shares);
        self.float_shares = crate::positive(self.float_shares);
        for bar in &mut self.bars {
            bar.open = finite(bar.open);
            bar.high = finite(bar.high);
            bar.low = finite(bar.low);
            bar.close = finite(bar.close);
            bar.volume = finite(bar.volume).filter(|value| *value >= 0.0);
            bar.amount = finite(bar.amount).filter(|value| *value >= 0.0);
            bar.turnover = finite(bar.turnover);
            bar.pre_close = crate::positive(bar.pre_close);
        }
    }
}
