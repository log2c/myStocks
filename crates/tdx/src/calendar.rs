//! Embedded gotdx futures calendar and trading-date to natural-date conversion.
//!
//! Source: gotdx/data/futures-trade-calendar.db (MIT), SHA-256 of the uncompressed
//! SQLite file: 04ad17113bdcc49c22ac0d4d32e487de23fb0d4a58d71fae1cbf0dea7907ca22.
//! The supplied five-exchange calendar ends on 2027-12-31. To update it, replace
//! data/futures-trade-calendar.db.gz with a deterministic gzip (mtime=0) of the
//! updated SDK database and rerun the calendar regressions. No user file is read
//! or created. Missing trading dates produce a data error; holidays are not guessed.
use std::{collections::BTreeMap, io::Read, sync::OnceLock};

use chrono::{NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use flate2::read::GzDecoder;
use rusqlite::Connection;

use crate::{
    Error, KlinePeriod, MarketFamily, RawKlines, Result, Symbol, TimelinePoint, TradePeriod,
};

const COMPRESSED_CALENDAR: &[u8] = include_bytes!("../data/futures-trade-calendar.db.gz");
const MAX_DATABASE_BYTES: u64 = 16 * 1024 * 1024;
/// Last calendar date included in the embedded SDK asset.
pub const CALENDAR_END: &str = "2027-12-31";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Exchange {
    Shfe,
    Ine,
    Dce,
    Czce,
    Cffex,
}
impl Exchange {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "SHFE" => Some(Self::Shfe),
            "INE" => Some(Self::Ine),
            "DCE" => Some(Self::Dce),
            "CZCE" => Some(Self::Czce),
            "CFFEX" => Some(Self::Cffex),
            _ => None,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Shfe => "SHFE",
            Self::Ine => "INE",
            Self::Dce => "DCE",
            Self::Czce => "CZCE",
            Self::Cffex => "CFFEX",
        }
    }
}

struct Calendar {
    previous: BTreeMap<(Exchange, NaiveDate), NaiveDate>,
}
static CALENDAR: OnceLock<std::result::Result<Calendar, String>> = OnceLock::new();
impl Calendar {
    fn load() -> std::result::Result<Self, String> {
        let mut bytes = Vec::new();
        GzDecoder::new(COMPRESSED_CALENDAR)
            .take(MAX_DATABASE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("embedded futures calendar decompression failed: {error}"))?;
        if bytes.len() > MAX_DATABASE_BYTES as usize || !bytes.starts_with(b"SQLite format 3\0") {
            return Err("embedded futures calendar is not a bounded SQLite database".into());
        }
        let mut database = Connection::open_in_memory()
            .map_err(|error| format!("open embedded futures calendar: {error}"))?;
        database
            .deserialize_read_exact(rusqlite::MAIN_DB, bytes.as_slice(), bytes.len(), true)
            .map_err(|error| format!("load embedded futures calendar: {error}"))?;
        let mut query = database.prepare("SELECT exchange, cal_date, pretrade_date FROM futures_trade_calendar WHERE is_open = 1 AND length(pretrade_date) = 8").map_err(|error| format!("read embedded futures calendar: {error}"))?;
        let mut rows = query
            .query([])
            .map_err(|error| format!("query embedded futures calendar: {error}"))?;
        let mut previous = BTreeMap::new();
        while let Some(row) = rows
            .next()
            .map_err(|error| format!("read futures calendar row: {error}"))?
        {
            let exchange: String = row.get(0).map_err(|error| error.to_string())?;
            let date: String = row.get(1).map_err(|error| error.to_string())?;
            let prior: String = row.get(2).map_err(|error| error.to_string())?;
            let Some(exchange) = Exchange::parse(&exchange) else {
                continue;
            };
            let date = NaiveDate::parse_from_str(&date, "%Y%m%d")
                .map_err(|_| "invalid date in futures calendar".to_owned())?;
            let prior = NaiveDate::parse_from_str(&prior, "%Y%m%d")
                .map_err(|_| "invalid previous trading date in futures calendar".to_owned())?;
            if prior >= date {
                return Err("futures calendar previous date does not precede trading date".into());
            }
            previous.insert((exchange, date), prior);
        }
        if previous.is_empty() {
            return Err("embedded futures calendar has no trading dates".into());
        }
        Ok(Self { previous })
    }
}

fn calendar() -> Result<&'static Calendar> {
    CALENDAR
        .get_or_init(Calendar::load)
        .as_ref()
        .map_err(|message| Error::Data(message.clone()))
}

/// Mainland futures families whose MAC records carry a trading date. Restricting
/// this by market keeps Hong Kong stocks and foreign symbols out of the calendar.
pub fn is_domestic_future(symbol: &Symbol) -> bool {
    symbol.family == MarketFamily::Extended && matches!(symbol.market, 28 | 29 | 30 | 47 | 60)
}

fn contract_root(code: &str) -> &str {
    // L8 is the verified TDX main-continuous suffix. Remove it before the numeric
    // expiry: trimming digits first would incorrectly turn AGL8 into AGL.
    let code = code.strip_suffix("L8").unwrap_or(code);
    code.trim_end_matches(|character: char| character.is_ascii_digit())
}
fn exchange(symbol: &Symbol) -> Result<Exchange> {
    let root = contract_root(&symbol.code);
    let exchange = match root {
        "AL" | "AO" | "AG" | "AU" | "BR" | "BU" | "CU" | "FU" | "HC" | "NI" | "PB" | "RB"
        | "RU" | "SN" | "SP" | "SS" | "WR" | "ZN" => Exchange::Shfe,
        "BC" | "EC" | "LU" | "NR" | "SC" => Exchange::Ine,
        "A" | "B" | "C" | "CS" | "EB" | "EG" | "FB" | "I" | "J" | "JD" | "JM" | "L" | "LH"
        | "M" | "P" | "PG" | "PP" | "RR" | "V" | "Y" => Exchange::Dce,
        "AP" | "CF" | "CJ" | "CY" | "FG" | "JR" | "MA" | "OI" | "PF" | "PK" | "PM" | "PR"
        | "RM" | "RS" | "SA" | "SF" | "SM" | "SR" | "TA" | "UR" | "WH" | "ZC" => Exchange::Czce,
        "IC" | "IF" | "IH" | "IM" | "T" | "TF" | "TL" | "TS" => Exchange::Cffex,
        _ => {
            return Err(Error::Data(format!(
                "unknown futures calendar exchange for {} (contract root {root})",
                symbol.canonical()
            )));
        }
    };
    Ok(exchange)
}

/// Return the actual previous exchange trading date, including weekends and long
/// holidays. An absent/closed date is an error rather than a weekday fallback.
pub fn previous_trade_date(symbol: &Symbol, trade_date: NaiveDate) -> Result<NaiveDate> {
    if !is_domestic_future(symbol) {
        return Err(Error::InvalidRequest(
            "a mainland futures symbol is required for the futures calendar".into(),
        ));
    }
    let exchange = exchange(symbol)?;
    calendar()?.previous.get(&(exchange, trade_date)).copied().ok_or_else(|| Error::Data(format!("futures calendar has no open {} trading date {trade_date}; embedded coverage ends {CALENDAR_END}", exchange.name())))
}

fn night_time(time: NaiveTime) -> bool {
    let seconds = time.num_seconds_from_midnight();
    seconds >= 21 * 3600 || seconds <= 5 * 3600
}

/// Resolve a MAC futures timestamp in China local time. Its evening belongs to
/// the previous trading date and its after-midnight part to the following natural
/// day, which can be a Saturday. Daytime stays on the server trading date.
pub fn timeline_datetime(
    symbol: &Symbol,
    trade_date: NaiveDate,
    time: NaiveTime,
) -> Result<NaiveDateTime> {
    if !is_domestic_future(symbol) || symbol.market == 47 || !night_time(time) {
        return Ok(trade_date.and_time(time));
    }
    let previous = previous_trade_date(symbol, trade_date)?;
    let natural_date = if time.hour() >= 21 {
        previous
    } else {
        previous
            .succ_opt()
            .ok_or_else(|| Error::Data("futures previous trading date overflows".into()))?
    };
    Ok(natural_date.and_time(time))
}

/// Ordering position within one futures trading day. Midnight is internal to a
/// night session; the next evening after the day close starts the next trade day.
pub(crate) fn timeline_minute_position(symbol: &Symbol, minute: u16) -> u16 {
    if is_domestic_future(symbol) && symbol.market != 47 {
        (minute % 1440 + 1440 - 1260) % 1440
    } else {
        minute
    }
}

/// Normalize non-midnight futures bars without changing their raw date/seconds.
/// Daily/weekly/monthly bars stamped 00:00 represent a trading-date label, not a
/// midnight tick, and must not be shifted onto the preceding Saturday.
pub fn normalize_klines(raw: &mut RawKlines, period: KlinePeriod) -> Result<()> {
    if !is_domestic_future(&raw.symbol) {
        return Ok(());
    }
    for bar in &mut raw.bars {
        if bar.seconds == 0
            && matches!(
                period,
                KlinePeriod::Daily | KlinePeriod::Weekly | KlinePeriod::Monthly
            )
        {
            continue;
        }
        if bar.seconds >= 86400 {
            return Err(Error::Data(
                "futures bar time is outside a natural day".into(),
            ));
        }
        let date = NaiveDate::from_ymd_opt(
            (bar.date / 10000) as i32,
            bar.date / 100 % 100,
            bar.date % 100,
        )
        .ok_or_else(|| Error::Data("futures bar has an invalid trading date".into()))?;
        let time = NaiveTime::from_num_seconds_from_midnight_opt(bar.seconds, 0)
            .ok_or_else(|| Error::Data("futures bar has an invalid time".into()))?;
        bar.time = Some(timeline_datetime(&raw.symbol, date, time)?);
    }
    Ok(())
}

/// Observed trading intervals preserve the complete received session and remove
/// only gaps proven by its minute sequence. No unverified future close is added.
pub fn observed_periods(points: &[TimelinePoint]) -> Vec<TradePeriod> {
    let mut periods: Vec<TradePeriod> = Vec::new();
    for point in points {
        let Some(end) = point.time.checked_add_signed(chrono::Duration::minutes(1)) else {
            continue;
        };
        match periods.last_mut() {
            Some(period) if point.time <= period.end => period.end = period.end.max(end),
            _ => periods.push(TradePeriod {
                begin: point.time,
                end,
            }),
        }
    }
    periods
}

#[cfg(test)]
mod tests {
    use super::*;
    fn date(value: &str) -> NaiveDate {
        NaiveDate::parse_from_str(value, "%Y-%m-%d").unwrap()
    }
    fn time(value: &str) -> NaiveTime {
        NaiveTime::parse_from_str(value, "%H:%M:%S").unwrap()
    }
    fn future(code: &str) -> Symbol {
        Symbol::extended(30, code).unwrap()
    }

    #[test]
    fn real_calendar_monday_and_midnight_use_friday_and_saturday() {
        let symbol = future("AGL8");
        assert_eq!(
            previous_trade_date(&symbol, date("2026-08-24")).unwrap(),
            date("2026-08-21")
        );
        assert_eq!(
            timeline_datetime(&symbol, date("2026-08-24"), time("21:30:00")).unwrap(),
            date("2026-08-21").and_time(time("21:30:00"))
        );
        assert_eq!(
            timeline_datetime(&symbol, date("2026-08-24"), time("00:00:00")).unwrap(),
            date("2026-08-22").and_time(time("00:00:00"))
        );
        assert_eq!(
            timeline_datetime(&symbol, date("2026-08-24"), time("02:00:00")).unwrap(),
            date("2026-08-22").and_time(time("02:00:00"))
        );
        assert_eq!(
            timeline_datetime(&symbol, date("2026-08-24"), time("09:01:00")).unwrap(),
            date("2026-08-24").and_time(time("09:01:00"))
        );
    }
    #[test]
    fn long_holiday_uses_sql_previous_trade_date_not_yesterday() {
        let symbol = future("AG2610");
        let reopening = date("2026-02-24");
        assert_eq!(
            previous_trade_date(&symbol, reopening).unwrap(),
            date("2026-02-13")
        );
        assert_eq!(
            timeline_datetime(&symbol, reopening, time("21:00:00"))
                .unwrap()
                .date(),
            date("2026-02-13")
        );
        assert_eq!(
            timeline_datetime(&symbol, reopening, time("01:00:00"))
                .unwrap()
                .date(),
            date("2026-02-14")
        );
        assert_eq!(
            previous_trade_date(&future("SC2610"), date("2026-05-06")).unwrap(),
            date("2026-04-30")
        );
    }
    #[test]
    fn all_sdk_exchanges_and_main_continuous_roots_resolve() {
        for (market, code, expected) in [
            (30, "AGL8", Exchange::Shfe),
            (30, "AUL8", Exchange::Shfe),
            (30, "SCL8", Exchange::Ine),
            (29, "IL8", Exchange::Dce),
            (28, "SRL8", Exchange::Czce),
            (47, "IFL8", Exchange::Cffex),
        ] {
            let symbol = Symbol::extended(market, code).unwrap();
            assert_eq!(exchange(&symbol).unwrap(), expected);
            assert_eq!(
                previous_trade_date(&symbol, date("2026-08-24")).unwrap(),
                date("2026-08-21")
            );
        }
    }
    #[test]
    fn missing_closed_or_unknown_calendar_records_are_errors() {
        let symbol = future("AGL8");
        for date in [date("2028-01-03"), date("2026-08-23")] {
            assert!(
                previous_trade_date(&symbol, date)
                    .unwrap_err()
                    .to_string()
                    .contains("no open")
            );
        }
        assert!(
            timeline_datetime(&future("UNKNOWNL8"), date("2026-08-24"), time("21:00:00")).is_err()
        );
        let stock = Symbol::extended(31, "00700").unwrap();
        assert_eq!(
            timeline_datetime(&stock, date("2026-08-24"), time("00:00:00"))
                .unwrap()
                .date(),
            date("2026-08-24")
        );
    }
    #[test]
    fn overnight_order_keeps_midnight_in_one_trade_day() {
        let symbol = future("AGL8");
        let positions: Vec<_> = [1260, 1439, 0, 150, 540, 900]
            .into_iter()
            .map(|minute| timeline_minute_position(&symbol, minute))
            .collect();
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(timeline_minute_position(&symbol, 1260) < timeline_minute_position(&symbol, 900));
        assert!(night_time(time("05:00:00")));
        assert!(!night_time(time("05:00:01")));
        assert!(!night_time(time("20:59:59")));
        assert!(night_time(time("21:00:00")));
    }

    #[tokio::test]
    #[ignore = "explicit live TDX futures verification; requires network"]
    async fn live_futures_timeline_uses_calendar_and_observed_periods() {
        let client = crate::TdxClient::new(crate::Config::default()).unwrap();
        let result = async {
            let prepared = client.prepare_servers(MarketFamily::Extended).await?;
            println!("live futures server {}", prepared.probe.server.address());
            for code in ["AGL8", "AUL8"] {
                let symbol = Symbol::extended(30, code)?;
                let raw = client
                    .raw_timeline(&symbol, crate::TimelineRequest::default())
                    .await?;
                println!(
                    "{code}: raw sessions {:?}",
                    raw.days
                        .iter()
                        .map(|day| (
                            day.date,
                            day.ticks.len(),
                            day.ticks.first().map(|tick| tick.minute),
                            day.ticks.last().map(|tick| tick.minute)
                        ))
                        .collect::<Vec<_>>()
                );
                for day in raw.days.iter().filter(|day| !day.ticks.is_empty()) {
                    let one = crate::RawTimeline {
                        days: vec![day.clone()],
                        ..raw.clone()
                    };
                    let complete = crate::projection::timeline(&one)?;
                    assert!(
                        complete
                            .points
                            .windows(2)
                            .all(|pair| pair[0].time < pair[1].time)
                    );
                    println!(
                        "{code}: session={} points={} first={} last={} intervals={}",
                        complete.date,
                        complete.points.len(),
                        complete.points.first().unwrap().time,
                        complete.points.last().unwrap().time,
                        complete.trade_periods.len()
                    );
                }
                let projected = crate::projection::timeline(&raw)?;
                assert!(!projected.points.is_empty());
                assert!(!projected.trade_periods.is_empty());
                assert!(
                    projected
                        .points
                        .windows(2)
                        .all(|pair| pair[0].time < pair[1].time)
                );
                let previous = previous_trade_date(&symbol, projected.date)?;
                for point in &projected.points {
                    let expected = if point.time.hour() >= 21 {
                        previous
                    } else if point.time.num_seconds_from_midnight() <= 5 * 3600 {
                        previous.succ_opt().unwrap()
                    } else {
                        projected.date
                    };
                    assert_eq!(point.time.date(), expected);
                }
                println!(
                    "{code}: trade_date={} points={} first={} last={} periods={:?}",
                    projected.date,
                    projected.points.len(),
                    projected.points.first().unwrap().time,
                    projected.points.last().unwrap().time,
                    projected.trade_periods
                );
                for period in [
                    KlinePeriod::Daily,
                    KlinePeriod::Weekly,
                    KlinePeriod::Monthly,
                ] {
                    let bars = client
                        .klines(
                            &symbol,
                            crate::KlineRequest {
                                period,
                                count: 5,
                                ..Default::default()
                            },
                        )
                        .await?;
                    assert_eq!(bars.period, period);
                    assert!(!bars.bars.is_empty());
                    println!(
                        "{code}: {period:?} bars={} first={} last={}",
                        bars.bars.len(),
                        bars.bars.first().unwrap().time,
                        bars.bars.last().unwrap().time
                    );
                }
            }
            Ok::<(), crate::Error>(())
        }
        .await;
        client.shutdown().await;
        result.unwrap();
    }

    /// 对比三种复权方式返回的日 K：除权过的股票（如贵州茅台）前复权与
    /// 后复权的旧收盘价应不同，且都不与不复权相同，才能确认服务端认这个参数。
    #[tokio::test]
    #[ignore = "explicit live TDX adjustment verification; requires network"]
    async fn live_adjustment_changes_historical_closes() {
        let client = crate::TdxClient::new(crate::Config::default()).unwrap();
        let result = async {
            client.prepare_servers(MarketFamily::Main).await?;
            for (code, market) in [("600519", 1u16), ("000001", 0u16)] {
                let symbol = Symbol::main(market, code)?;
                let mut closes = Vec::new();
                for adjustment in [
                    crate::Adjustment::None,
                    crate::Adjustment::Forward,
                    crate::Adjustment::Backward,
                ] {
                    let series = client
                        .klines(
                            &symbol,
                            crate::KlineRequest {
                                period: KlinePeriod::Daily,
                                count: 1049,
                                adjustment,
                                ..Default::default()
                            },
                        )
                        .await?;
                    let oldest = series.bars.first().map(|bar| bar.close);
                    let newest = series.bars.last().map(|bar| bar.close);
                    println!(
                        "{code} {adjustment:?}: bars={} oldest={oldest:?} newest={newest:?}",
                        series.bars.len()
                    );
                    closes.push((oldest, newest));
                }
                assert_ne!(closes[0], closes[1], "{code} forward adjustment ignored");
                assert_ne!(closes[0], closes[2], "{code} backward adjustment ignored");
                // 前复权只改历史，最新一根保持真实成交价。
                assert_eq!(closes[0].1, closes[1].1, "{code} newest close moved");
            }
            Ok::<(), crate::Error>(())
        }
        .await;
        client.shutdown().await;
        result.unwrap();
    }
}
