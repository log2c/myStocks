//! Futures trade-calendar correction for MAC K-lines.

use chrono::{Datelike, NaiveDate, NaiveDateTime};
use rusqlite::Connection;

use crate::error::{Error, Result};

const EXCHANGE_SHFE: &[&str] = &[
    "AD", "AG", "AL", "AO", "AU", "BR", "BU", "CU", "FU", "HC", "NI", "OP", "PB", "RB", "RU", "SN",
    "SP", "SS", "WR", "ZN",
];
const EXCHANGE_INE: &[&str] = &["BC", "EC", "LU", "NR", "SC"];
const EXCHANGE_DCE: &[&str] = &[
    "A", "B", "BB", "BZ", "C", "CS", "EB", "EG", "FB", "I", "J", "JD", "JM", "L", "LG", "LH", "M",
    "P", "PG", "PP", "RR", "V", "Y",
];
const EXCHANGE_CZCE: &[&str] = &[
    "AP", "CF", "CJ", "CY", "FG", "JR", "MA", "OI", "PF", "PK", "PL", "PM", "PR", "PX", "RM", "RS",
    "SA", "SF", "SH", "SM", "SR", "TA", "UR", "WH", "ZC",
];
const EXCHANGE_CFFEX: &[&str] = &["IC", "IF", "IH", "IM", "T", "TF", "TL", "TS"];
const EXCHANGE_GFEX: &[&str] = &["LC", "PD", "PS", "PT", "SI"];

/// Maps a futures contract code to a calendar exchange code.
pub fn futures_exchange(code: &str) -> Option<&'static str> {
    let symbol = code.trim().to_ascii_uppercase();
    let trimmed = symbol.trim_end_matches(|ch: char| ch.is_ascii_digit());
    if let Some(exchange) = exchange_by_prefix(trimmed) {
        return Some(exchange);
    }
    if symbol.len() >= 3 {
        let bytes = symbol.as_bytes();
        if bytes[symbol.len() - 2] == b'L' && bytes[symbol.len() - 1].is_ascii_digit() {
            let base = symbol[..symbol.len() - 2].trim_end_matches("-F");
            return exchange_by_prefix(base);
        }
    }
    None
}

fn exchange_by_prefix(prefix: &str) -> Option<&'static str> {
    if EXCHANGE_SHFE.contains(&prefix) {
        return Some("SHFE");
    }
    if EXCHANGE_INE.contains(&prefix) {
        return Some("INE");
    }
    if EXCHANGE_DCE.contains(&prefix) {
        return Some("DCE");
    }
    if EXCHANGE_CZCE.contains(&prefix) {
        return Some("CZCE");
    }
    if EXCHANGE_CFFEX.contains(&prefix) {
        return Some("CFFEX");
    }
    if EXCHANGE_GFEX.contains(&prefix) {
        return Some("SHFE");
    }
    None
}

/// True for night-session seconds (>=21:00 or <=05:00).
pub fn is_mac_night_session(seconds: u32) -> bool {
    seconds >= 21 * 60 * 60 || seconds <= 5 * 60 * 60
}

fn parse_calendar_date(value: &str) -> Result<NaiveDate> {
    if value.len() != 8 {
        return Err(Error::InvalidInput(format!(
            "invalid calendar date {value:?}"
        )));
    }
    let year = value[..4]
        .parse::<i32>()
        .map_err(|_| Error::InvalidInput(format!("invalid calendar date {value:?}")))?;
    let month = value[4..6]
        .parse::<u32>()
        .map_err(|_| Error::InvalidInput(format!("invalid calendar date {value:?}")))?;
    let day = value[6..]
        .parse::<u32>()
        .map_err(|_| Error::InvalidInput(format!("invalid calendar date {value:?}")))?;
    NaiveDate::from_ymd_opt(year, month, day)
        .ok_or_else(|| Error::InvalidInput(format!("invalid calendar date {value:?}")))
}

fn pre_trade_date(conn: &Connection, exchange: &str, trade_date: u32) -> Result<NaiveDate> {
    let value: String = conn
        .query_row(
            "SELECT pretrade_date FROM futures_trade_calendar \
             WHERE exchange = ?1 AND cal_date = ?2 AND is_open = 1",
            rusqlite::params![exchange, format!("{trade_date:08}")],
            |row| row.get(0),
        )
        .map_err(|err| {
            Error::InvalidInput(format!(
                "find {exchange} pretrade_date for {trade_date:08}: {err}"
            ))
        })?;
    parse_calendar_date(&value)
}

fn combine(date: NaiveDate, seconds: u32) -> Option<NaiveDateTime> {
    date.and_hms_opt(seconds / 3600, (seconds % 3600) / 60, seconds % 60)
}

/// Applies the futures calendar to MAC K-line items in place.
pub fn resolve_mac_futures_date_times(
    items: &mut [gotdx_proto::protocols::MACSymbolBar],
    code: &str,
    calendar_path: &str,
) -> Result<()> {
    let Some(exchange) = futures_exchange(code) else {
        return Ok(());
    };
    if calendar_path.is_empty() {
        return Ok(());
    }
    let conn = Connection::open(calendar_path)
        .map_err(|err| Error::InvalidInput(format!("open futures trade calendar: {err}")))?;
    let mut cache = std::collections::HashMap::new();
    for item in items.iter_mut() {
        if !is_mac_night_session(item.raw_seconds) {
            continue;
        }
        let pre = if let Some(date) = cache.get(&item.raw_ymd) {
            *date
        } else {
            let date = pre_trade_date(&conn, exchange, item.raw_ymd)?;
            cache.insert(item.raw_ymd, date);
            date
        };
        let date = if item.raw_seconds >= 21 * 60 * 60 {
            pre
        } else {
            pre + chrono::Duration::days(1)
        };
        if let Some(dt) = combine(date, item.raw_seconds) {
            item.date_time = dt;
        }
    }
    Ok(())
}

#[allow(dead_code)]
fn _day(date: NaiveDateTime) -> i32 {
    date.day() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exchange_mapping() {
        assert_eq!(futures_exchange("RB2610"), Some("SHFE"));
        assert_eq!(futures_exchange("RBL8"), Some("SHFE"));
        assert_eq!(futures_exchange("IF2609"), Some("CFFEX"));
        assert_eq!(futures_exchange("LC2609"), Some("SHFE"));
        assert_eq!(futures_exchange("UNKNOWN"), None);
    }

    #[test]
    fn night_sessions() {
        assert!(is_mac_night_session(21 * 3600));
        assert!(is_mac_night_session(5 * 3600));
        assert!(!is_mac_night_session(5 * 3600 + 1));
        assert!(!is_mac_night_session(15 * 3600));
    }
}
