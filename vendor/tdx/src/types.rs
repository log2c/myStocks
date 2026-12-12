//! Shared domain types for standard TDX market data.
//!
//! Prices and monetary amounts use thousandths of a yuan; volumes use lots
//! (one stock lot is 100 shares). Chinese market wall times are UTC+08:00,
//! independent of the host timezone. Wire/file decoders must apply those units
//! and attach the market offset when interpreting otherwise naive timestamps.

use std::fmt;

use chrono::{DateTime, FixedOffset, TimeZone};

use crate::error::{Error, Result};

/// A price or monetary amount in thousandths of a yuan (厘).
///
/// `Price(1000)` is one yuan. Use checked arithmetic when handling untrusted
/// values; no implicit floating-point or unit-changing arithmetic is provided.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Price(pub i64);

impl Price {
    /// Zero yuan.
    pub const ZERO: Self = Self(0);

    /// Converts yuan to thousandths, truncating toward zero like Go's `Yuan`.
    ///
    /// Binary floating-point input can lose a thousandth near a boundary; use
    /// `Price(raw)` for exact integer amounts.
    ///
    /// # Panics
    /// Panics for non-finite or out-of-range input. Use [`Self::try_from_yuan`]
    /// when converting untrusted data.
    pub fn from_yuan(yuan: f64) -> Self {
        Self::try_from_yuan(yuan).expect("yuan amount must fit in Price")
    }

    /// Fallible yuan conversion with the same truncation as [`Self::from_yuan`].
    pub fn try_from_yuan(yuan: f64) -> Result<Self> {
        let scaled = (yuan * 1000.0).trunc();
        // i64::MAX rounds up to 2^63 as f64, so the upper bound is exclusive.
        // The negative bound -2^63 is exactly representable and is allowed.
        if !scaled.is_finite() || scaled < i64::MIN as f64 || scaled >= -(i64::MIN as f64) {
            return Err(Error::InvalidData(format!(
                "yuan amount out of range: {yuan}"
            )));
        }
        Ok(Self(scaled as i64))
    }

    /// Returns the amount in yuan, subject to `f64` precision limits.
    pub fn to_yuan(self) -> f64 {
        self.0 as f64 / 1000.0
    }

    /// Returns the exact integer amount in thousandths of a yuan.
    pub const fn as_i64(self) -> i64 {
        self.0
    }

    /// Adds two amounts, returning `None` on overflow.
    pub fn checked_add(self, rhs: Self) -> Option<Self> {
        self.0.checked_add(rhs.0).map(Self)
    }

    /// Subtracts two amounts, returning `None` on overflow.
    pub fn checked_sub(self, rhs: Self) -> Option<Self> {
        self.0.checked_sub(rhs.0).map(Self)
    }

    /// Multiplies an amount by an integer scalar, returning `None` on overflow.
    pub fn checked_mul(self, rhs: i64) -> Option<Self> {
        self.0.checked_mul(rhs).map(Self)
    }

    /// Divides by an integer scalar, truncating toward zero.
    /// Returns `None` on division by zero or overflow.
    pub fn checked_div(self, rhs: i64) -> Option<Self> {
        self.0.checked_div(rhs).map(Self)
    }

    /// Negates an amount, returning `None` for `i64::MIN`.
    pub fn checked_neg(self) -> Option<Self> {
        self.0.checked_neg().map(Self)
    }
}

impl From<i64> for Price {
    fn from(thousandths: i64) -> Self {
        Self(thousandths)
    }
}

impl From<Price> for i64 {
    fn from(price: Price) -> Self {
        price.0
    }
}

/// Returns the fixed UTC+08:00 offset used for Chinese market timestamps.
/// This deliberately does not consult the host timezone or require a TZ database.
pub fn market_timezone() -> FixedOffset {
    FixedOffset::east_opt(8 * 60 * 60).expect("UTC+08:00 is a valid fixed offset")
}

/// One candlestick, with prices/amount in thousandths of a yuan and volume in lots.
///
/// `last` is the previous close, not the last trade. `close` is the latest price
/// for an unfinished candle. Zero `last`/`order` may indicate unavailable data.
/// Public fields permit decoders to populate records directly; callers should
/// retain the market offset rather than interpreting naive wall times as UTC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kline {
    /// Market timestamp; standard Chinese-market records use UTC+08:00.
    pub time: DateTime<FixedOffset>,
    /// Opening price.
    pub open: Price,
    /// Highest price.
    pub high: Price,
    /// Lowest price.
    pub low: Price,
    /// Closing or latest price.
    pub close: Price,
    /// Previous closing price; zero when unavailable.
    pub last: Price,
    /// Total turnover in thousandths of a yuan, not yuan or shares.
    pub amount: Price,
    /// Traded lots (100 shares per stock lot), not a raw file's share count.
    pub volume: i64,
    /// Number of executed orders, when supplied by the source.
    pub order: i64,
}

impl Kline {
    /// Creates a zero-valued candle at the given instant, normalized to UTC+08:00.
    pub fn new(time: DateTime<FixedOffset>) -> Self {
        Self {
            time: time.with_timezone(&market_timezone()),
            open: Price::ZERO,
            high: Price::ZERO,
            low: Price::ZERO,
            close: Price::ZERO,
            last: Price::ZERO,
            amount: Price::ZERO,
            volume: 0,
            order: 0,
        }
    }
}

impl Default for Kline {
    /// A zero candle at Unix epoch (1970-01-01 08:00:00+08:00), never host-local now.
    fn default() -> Self {
        Self::new(
            market_timezone()
                .timestamp_opt(0, 0)
                .single()
                .expect("Unix epoch is a valid timestamp"),
        )
    }
}

/// Standard market identifiers, preserving other byte-sized wire market codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Exchange {
    /// Shanghai, wire market 1.
    SH,
    /// Shenzhen, wire market 0.
    SZ,
    /// Beijing, wire market 2.
    BJ,
    /// A market not modeled here. Construct via [`Self::from_market_code`] to
    /// canonicalize the known codes 0, 1, and 2.
    Unknown(u8),
}

impl Exchange {
    /// Decodes a wire market byte without discarding unknown market numbers.
    pub const fn from_market_code(code: u8) -> Self {
        match code {
            0 => Self::SZ,
            1 => Self::SH,
            2 => Self::BJ,
            other => Self::Unknown(other),
        }
    }

    /// Returns the original wire market byte.
    pub const fn market_code(self) -> u8 {
        match self {
            Self::SZ => 0,
            Self::SH => 1,
            Self::BJ => 2,
            Self::Unknown(code) => code,
        }
    }

    /// Returns the lowercase security-code prefix, if this market is known.
    pub const fn prefix(self) -> Option<&'static str> {
        match self {
            Self::SH => Some("sh"),
            Self::SZ => Some("sz"),
            Self::BJ => Some("bj"),
            Self::Unknown(_) => None,
        }
    }
}

impl From<u8> for Exchange {
    fn from(code: u8) -> Self {
        Self::from_market_code(code)
    }
}

impl From<Exchange> for u8 {
    fn from(exchange: Exchange) -> Self {
        exchange.market_code()
    }
}

impl fmt::Display for Exchange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.prefix() {
            Some(prefix) => f.write_str(prefix),
            None => write!(f, "unknown({})", self.market_code()),
        }
    }
}

/// Validates an A-share-family code and returns its market and six-digit body.
///
/// Accepts case-insensitive `sh`/`sz`/`bj` prefixes and surrounding whitespace.
/// Explicit prefixes take precedence over numeric inference, matching Go's
/// `DecodeCode`; validation is syntactic, not a check that the security exists.
/// Bare codes follow Go's `AddPrefix` rules for stocks, ETFs, indices, sector
/// indices and convertible bonds. In particular, bare `000001` is **SZ**;
/// use `sh000001` for the Shanghai Composite. Unsupported bare ranges are errors.
/// This intentionally does not support extended-market symbols or dot suffixes.
pub fn decode_code(code: &str) -> Result<(Exchange, String)> {
    let code = code.trim();
    let (exchange, number) = if code.len() == 8 {
        let prefix = code.get(..2).ok_or_else(|| invalid_code(code))?;
        let exchange = if prefix.eq_ignore_ascii_case("sh") {
            Exchange::SH
        } else if prefix.eq_ignore_ascii_case("sz") {
            Exchange::SZ
        } else if prefix.eq_ignore_ascii_case("bj") {
            Exchange::BJ
        } else {
            return Err(invalid_code(code));
        };
        (Some(exchange), &code[2..])
    } else {
        (None, code)
    };

    if number.len() != 6 || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid_code(code));
    }

    let exchange = match exchange {
        Some(exchange) => exchange,
        None => infer_exchange(number).ok_or_else(|| invalid_code(code))?,
    };
    Ok((exchange, number.to_owned()))
}

fn invalid_code(code: &str) -> Error {
    Error::InvalidCode(code.to_owned())
}

// Called only after validating six ASCII digits, so byte slicing is safe.
fn infer_exchange(number: &str) -> Option<Exchange> {
    if number.starts_with('6') {
        Some(Exchange::SH)
    } else if number.starts_with('0') || number.starts_with("30") {
        Some(Exchange::SZ)
    } else if number.starts_with("92") {
        Some(Exchange::BJ)
    } else if matches!(&number[..2], "50" | "51" | "52" | "53" | "56" | "58") {
        Some(Exchange::SH)
    } else if matches!(&number[..2], "15" | "16") || number.starts_with("399") {
        Some(Exchange::SZ)
    } else if number.starts_with("899") {
        Some(Exchange::BJ)
    } else if number == "999999"
        || matches!(&number[..3], "880" | "881" | "110" | "111" | "113" | "118")
    {
        Some(Exchange::SH)
    } else if matches!(&number[..3], "123" | "125" | "126" | "127" | "128") {
        Some(Exchange::SZ)
    } else {
        None
    }
}

/// Reports whether an explicitly prefixed code is an index, like Go's `IsIndex`.
///
/// Shanghai: `000xxx`, `999999`, `880xxx`, `881xxx`; Shenzhen: `399xxx`;
/// Beijing: `899xxx` (including `bj899050`). Bare codes return false to avoid
/// confusing Shenzhen `000xxx` stocks with Shanghai indices. Invalid codes
/// also return false. Prefixes are case-insensitive.
pub fn is_index(code: &str) -> bool {
    let code = code.trim();
    if code.len() != 8 {
        return false;
    }
    match decode_code(code) {
        Ok((Exchange::SH, number)) => {
            number.starts_with("000")
                || number == "999999"
                || number.starts_with("880")
                || number.starts_with("881")
        }
        Ok((Exchange::SZ, number)) => number.starts_with("399"),
        Ok((Exchange::BJ, number)) => number.starts_with("899"),
        _ => false,
    }
}

/// Canonical standard-quotation Kline wire periods, verified against Go
/// `protocol/types.go`. These are **not** extended-quotation category IDs.
///
/// Alternate Go IDs 4 (`Day2`, different scaling) and 8 (`Minute2`, unclear
/// semantics) are deliberately not aliases for the canonical Day/Minute values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Period {
    /// Five minutes, wire ID 0.
    Minute5 = 0,
    /// Fifteen minutes, wire ID 1.
    Minute15 = 1,
    /// Thirty minutes, wire ID 2.
    Minute30 = 2,
    /// Sixty minutes, wire ID 3.
    Minute60 = 3,
    /// One week, wire ID 5.
    Week = 5,
    /// One month, wire ID 6.
    Month = 6,
    /// One minute, wire ID 7.
    Minute = 7,
    /// One day, canonical standard-quotation wire ID 9 (not 4).
    Day = 9,
    /// One quarter, wire ID 10.
    Quarter = 10,
    /// One year, wire ID 11.
    Year = 11,
}

impl Period {
    /// Returns the standard-quotation wire category ID.
    pub const fn wire_id(self) -> u8 {
        self as u8
    }
}

impl From<Period> for u8 {
    fn from(period: Period) -> Self {
        period.wire_id()
    }
}

impl TryFrom<u8> for Period {
    type Error = Error;

    fn try_from(value: u8) -> Result<Self> {
        match value {
            0 => Ok(Self::Minute5),
            1 => Ok(Self::Minute15),
            2 => Ok(Self::Minute30),
            3 => Ok(Self::Minute60),
            5 => Ok(Self::Week),
            6 => Ok(Self::Month),
            7 => Ok(Self::Minute),
            9 => Ok(Self::Day),
            10 => Ok(Self::Quarter),
            11 => Ok(Self::Year),
            other => Err(Error::Unsupported(format!("standard Kline period {other}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn price_units_and_go_compatible_truncation() {
        assert_eq!(Price::from_yuan(12.345).as_i64(), 12345);
        assert_eq!(Price::from_yuan(-1.2349), Price(-1234));
        assert_eq!(Price::from_yuan(0.0009), Price::ZERO);
        assert_eq!(Price::from_yuan(-0.0009), Price::ZERO);
        assert_eq!(Price(12345).to_yuan(), 12.345);
        assert_eq!(i64::from(Price::from(12345)), 12345);
        assert_eq!(Price::default(), Price::ZERO);
    }

    #[test]
    fn price_rejects_nonfinite_and_out_of_range_amounts() {
        for value in [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MAX,
            i64::MAX as f64 / 1000.0,
            -1.0e16,
        ] {
            assert!(matches!(
                Price::try_from_yuan(value),
                Err(Error::InvalidData(_))
            ));
        }
    }

    #[test]
    fn price_checked_arithmetic_never_wraps() {
        assert_eq!(Price(123).checked_add(Price(456)), Some(Price(579)));
        assert_eq!(Price(123).checked_sub(Price(456)), Some(Price(-333)));
        assert_eq!(Price(123).checked_mul(2), Some(Price(246)));
        assert_eq!(Price(-123).checked_div(2), Some(Price(-61)));
        assert_eq!(Price(123).checked_neg(), Some(Price(-123)));
        assert_eq!(Price(i64::MAX).checked_add(Price(1)), None);
        assert_eq!(Price(i64::MIN).checked_sub(Price(1)), None);
        assert_eq!(Price(i64::MAX).checked_mul(2), None);
        assert_eq!(Price(1).checked_div(0), None);
        assert_eq!(Price(i64::MIN).checked_div(-1), None);
        assert_eq!(Price(i64::MIN).checked_neg(), None);
    }

    #[test]
    fn exchange_market_codes_round_trip_including_unknowns() {
        assert_eq!(Exchange::SZ.market_code(), 0);
        assert_eq!(Exchange::SH.market_code(), 1);
        assert_eq!(Exchange::BJ.market_code(), 2);
        assert_eq!(Exchange::SH.prefix(), Some("sh"));
        assert_eq!(Exchange::BJ.to_string(), "bj");
        for code in 0..=u8::MAX {
            assert_eq!(u8::from(Exchange::from(code)), code);
        }
        assert_eq!(Exchange::from(44), Exchange::Unknown(44));
        assert_eq!(Exchange::Unknown(44).prefix(), None);
    }

    #[test]
    fn decode_codes_matches_go_inference_and_explicit_prefixes() {
        for (input, market, body) in [
            ("000001", Exchange::SZ, "000001"),
            ("sh000001", Exchange::SH, "000001"),
            (" SH600000 ", Exchange::SH, "600000"),
            ("300750", Exchange::SZ, "300750"),
            ("920001", Exchange::BJ, "920001"),
            ("bj430047", Exchange::BJ, "430047"),
            ("899050", Exchange::BJ, "899050"),
            ("399001", Exchange::SZ, "399001"),
            ("999999", Exchange::SH, "999999"),
            ("880741", Exchange::SH, "880741"),
            ("881001", Exchange::SH, "881001"),
            ("510300", Exchange::SH, "510300"),
            ("159915", Exchange::SZ, "159915"),
            ("113001", Exchange::SH, "113001"),
            ("123001", Exchange::SZ, "123001"),
        ] {
            assert_eq!(
                decode_code(input).unwrap(),
                (market, body.to_owned()),
                "{input}"
            );
        }
    }

    #[test]
    fn rejects_invalid_or_uninferrable_codes_without_panicking() {
        for input in [
            "",
            "sh",
            "00001",
            "0000001",
            "sh00001",
            "sz00000x",
            "hk000001",
            "000001.SZ",
            "12 345",
            "１２３４５６",
            "🙂0000",
            "430047",
            "550001",
            "777777",
        ] {
            assert!(
                matches!(decode_code(input), Err(Error::InvalidCode(_))),
                "{input}"
            );
            assert!(!is_index(input), "{input}");
        }
    }

    #[test]
    fn index_classification_is_market_specific_and_requires_prefix() {
        for input in [
            "sh000001", "SH000300", "sh999999", "sz399001", "bj899050", "BJ899100", "sh880741",
            "sh881001",
        ] {
            assert!(is_index(input), "{input}");
        }
        for input in [
            "000001", "399001", "880741", "sz000001", "sh600000", "bj920001", "sz880741",
            "bj881001", "sh399001", "sh00000x",
        ] {
            assert!(!is_index(input), "{input}");
        }
    }

    #[test]
    fn kline_defaults_are_zero_and_use_market_timezone() {
        let candle = Kline::default();
        assert_eq!(candle.time.timestamp(), 0);
        assert_eq!(candle.time.offset().local_minus_utc(), 8 * 60 * 60);
        assert_eq!(candle.open, Price::ZERO);
        assert_eq!(candle.high, Price::ZERO);
        assert_eq!(candle.low, Price::ZERO);
        assert_eq!(candle.close, Price::ZERO);
        assert_eq!(candle.last, Price::ZERO);
        assert_eq!(candle.amount, Price::ZERO);
        assert_eq!(candle.volume, 0);
        assert_eq!(candle.order, 0);
        let utc = FixedOffset::east_opt(0)
            .unwrap()
            .timestamp_opt(12345, 0)
            .unwrap();
        let normalized = Kline::new(utc);
        assert_eq!(normalized.time.timestamp(), 12345);
        assert_eq!(normalized.time.offset(), &market_timezone());
    }

    #[test]
    fn canonical_period_ids_match_go_and_ambiguous_ids_are_rejected() {
        for (period, id) in [
            (Period::Minute5, 0),
            (Period::Minute15, 1),
            (Period::Minute30, 2),
            (Period::Minute60, 3),
            (Period::Week, 5),
            (Period::Month, 6),
            (Period::Minute, 7),
            (Period::Day, 9),
            (Period::Quarter, 10),
            (Period::Year, 11),
        ] {
            assert_eq!(period.wire_id(), id);
            assert_eq!(Period::try_from(id).unwrap(), period);
        }
        for id in [4, 8, 12, 255] {
            assert!(matches!(Period::try_from(id), Err(Error::Unsupported(_))));
        }
    }
}
