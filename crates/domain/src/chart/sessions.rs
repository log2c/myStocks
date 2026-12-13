use super::TradePeriod;
use crate::{MarketFamily, QuoteSnapshot, SecurityId, finite, positive};
use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, NaiveTime, Timelike, Weekday};
use serde::{Deserialize, Serialize};

/// 中国和香港证券时段固定 UTC+8；无需读取系统时区或访问时区数据库。
pub fn china_offset() -> FixedOffset {
    FixedOffset::east_opt(8 * 3600).expect("固定 UTC+8 偏移合法")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimelineMarket {
    Unknown,
    Ashare,
    HongKong,
    Sector,
    Future,
}
pub fn timeline_market(security: &SecurityId) -> TimelineMarket {
    if security.is_hong_kong() {
        TimelineMarket::HongKong
    } else if security.is_sector() {
        TimelineMarket::Sector
    } else {
        match security.family() {
            MarketFamily::Main => TimelineMarket::Ashare,
            MarketFamily::Ex => TimelineMarket::Future,
            MarketFamily::Legacy => TimelineMarket::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRange {
    pub start: NaiveTime,
    pub end: NaiveTime,
}
impl SessionRange {
    pub fn contains(self, time: NaiveTime) -> bool {
        if self.end >= self.start {
            time >= self.start && time <= self.end
        } else {
            time >= self.start || time <= self.end
        }
    }
    pub fn minutes(self) -> u32 {
        let start = self.start.num_seconds_from_midnight();
        let end = self.end.num_seconds_from_midnight();
        (if end >= start {
            end - start
        } else {
            86400 - start + end
        }) / 60
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TradingSchedule {
    pub sessions: Vec<SessionRange>,
    pub opening_auction: bool,
}
impl TradingSchedule {
    pub fn for_market(market: TimelineMarket, half_day: bool) -> Self {
        let range = |start_hour, start_minute, end_hour, end_minute| SessionRange {
            start: NaiveTime::from_hms_opt(start_hour, start_minute, 0).expect("内置开始时刻合法"),
            end: NaiveTime::from_hms_opt(end_hour, end_minute, 0).expect("内置结束时刻合法"),
        };
        match market {
            TimelineMarket::Ashare | TimelineMarket::Sector => Self {
                sessions: vec![range(9, 30, 11, 30), range(13, 0, 15, 0)],
                opening_auction: true,
            },
            TimelineMarket::HongKong => Self {
                sessions: if half_day {
                    vec![range(9, 30, 12, 0)]
                } else {
                    vec![range(9, 30, 12, 0), range(13, 0, 16, 0)]
                },
                opening_auction: false,
            },
            _ => Self::default(),
        }
    }
    pub fn total_minutes(&self) -> u32 {
        self.sessions.iter().map(|session| session.minutes()).sum()
    }
    /// 移除午休后的横轴分钟数；午休内坐标停在上午收盘处。
    pub fn minute_position(&self, time: NaiveTime) -> Option<f64> {
        let mut elapsed = 0.0;
        for session in &self.sessions {
            if session.end < session.start {
                return None;
            }
            if time < session.start {
                return Some(elapsed);
            }
            if time <= session.end {
                return Some(
                    elapsed
                        + f64::from(
                            time.num_seconds_from_midnight()
                                - session.start.num_seconds_from_midnight(),
                        ) / 60.0,
                );
            }
            elapsed += f64::from(session.minutes());
        }
        (!self.sessions.is_empty()).then_some(elapsed)
    }
    /// 仅检查工作日和时段。交易所节假日应由外层交易日历或服务端日期决定。
    pub fn is_trading_time(&self, now: DateTime<FixedOffset>, include_auction: bool) -> bool {
        let now = now.with_timezone(&china_offset());
        is_weekday(now.date_naive())
            && (self
                .sessions
                .iter()
                .any(|session| session.contains(now.time()))
                || (include_auction && self.opening_auction && mainland_opening_auction(now)))
    }
    pub fn periods_on(&self, date: NaiveDate) -> Vec<TradePeriod> {
        self.sessions
            .iter()
            .map(|session| {
                let end_date = if session.end < session.start {
                    date.succ_opt().unwrap_or(date)
                } else {
                    date
                };
                TradePeriod {
                    begin: date
                        .and_time(session.start)
                        .and_local_timezone(china_offset())
                        .single()
                        .expect("固定时区无歧义"),
                    end: end_date
                        .and_time(session.end)
                        .and_local_timezone(china_offset())
                        .single()
                        .expect("固定时区无歧义"),
                }
            })
            .collect()
    }
}

pub fn is_weekday(date: NaiveDate) -> bool {
    !matches!(date.weekday(), Weekday::Sat | Weekday::Sun)
}
/// 沿用旧行为：09:15 <= t < 09:30（包括 09:25 至连续交易前等待阶段）。
pub fn mainland_opening_auction(now: DateTime<FixedOffset>) -> bool {
    let now = now.with_timezone(&china_offset());
    let minute = now.hour() * 60 + now.minute();
    is_weekday(now.date_naive()) && (555..570).contains(&minute)
}
pub fn is_ashare_trading_time(now: DateTime<FixedOffset>) -> bool {
    TradingSchedule::for_market(TimelineMarket::Ashare, false).is_trading_time(now, true)
}
pub fn is_hong_kong_trading_time(
    now: DateTime<FixedOffset>,
    half_day_date: Option<NaiveDate>,
) -> bool {
    TradingSchedule::for_market(
        TimelineMarket::HongKong,
        half_day_date == Some(now.with_timezone(&china_offset()).date_naive()),
    )
    .is_trading_time(now, false)
}

/// 服务器日期 YYYYMMDD、时间 HHMMSS，可各自缺失。任一有效当日/竞价标记即可确认。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QuoteServerStamp {
    pub date: Option<u32>,
    pub time: Option<u32>,
}
pub fn snapshot_from_auction(stamp: QuoteServerStamp, now: DateTime<FixedOffset>) -> bool {
    if stamp.date.is_none() && stamp.time.is_none() {
        return true;
    }
    let date = now.with_timezone(&china_offset()).date_naive();
    let encoded = date.year() as u32 * 10000 + date.month() * 100 + date.day();
    stamp.date == Some(encoded)
        || stamp
            .time
            .is_some_and(|time| (91500..93000).contains(&time))
}

/// 将协议原始开盘/量字段用于单证券的盘前重置判断，不以整个市场时钟清空其他市场。
pub fn normalize_quote_trading_state(
    quote: &mut QuoteSnapshot,
    open: Option<f64>,
    volume: Option<f64>,
    stamp: QuoteServerStamp,
    now: DateTime<FixedOffset>,
) {
    quote.price = finite(quote.price);
    quote.pre_close = positive(quote.pre_close);
    quote.rise_speed = finite(quote.rise_speed);
    let unopened = quote.security.family() == MarketFamily::Main
        && finite(open) == Some(0.0)
        && finite(volume) == Some(0.0);
    let auction = unopened
        && quote.security.has_opening_auction()
        && mainland_opening_auction(now)
        && snapshot_from_auction(stamp, now);
    if quote.price == Some(0.0) || (unopened && !auction) {
        quote.reset_data = true;
        quote.price = quote.pre_close;
        quote.rise_speed = None;
    } else {
        quote.reset_data = false;
        if auction {
            quote.rise_speed = None;
        }
    }
    quote.recalculate_change();
}

/// 给扩展市场使用服务器提供的绝对时段，适用于跨午夜夜盘。
/// 非交易时段落在左右最近边界；没有有效时段时不伪造坐标。
pub fn trade_period_position(periods: &[TradePeriod], time: DateTime<FixedOffset>) -> Option<f64> {
    let mut periods: Vec<_> = periods.iter().filter(|period| period.is_valid()).collect();
    periods.sort_by_key(|period| period.begin);
    let mut elapsed = 0.0;
    for period in &periods {
        if time < period.begin {
            return Some(elapsed);
        }
        if time <= period.end {
            return Some(elapsed + (time - period.begin).num_milliseconds() as f64 / 60000.0);
        }
        elapsed += (period.end - period.begin).num_milliseconds() as f64 / 60000.0;
    }
    (!periods.is_empty()).then_some(elapsed)
}
