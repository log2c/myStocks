//! UI-independent wire DTOs and explicit projections. Prices and unknown data stay optional.
use std::{collections::BTreeMap, fmt, str::FromStr};

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use serde::{Deserialize, Serialize};

use crate::{Error, ErrorClass, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarketFamily {
    Main,
    Extended,
}
impl MarketFamily {
    pub(crate) fn index(self) -> usize {
        match self {
            Self::Main => 0,
            Self::Extended => 1,
        }
    }
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Extended => "extended",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Symbol {
    pub family: MarketFamily,
    pub market: u16,
    pub code: String,
}
impl Symbol {
    pub fn new(family: MarketFamily, market: u16, code: impl Into<String>) -> Result<Self> {
        let value = Self {
            family,
            market,
            code: code.into().trim().to_ascii_uppercase(),
        };
        value.validate()?;
        Ok(value)
    }
    pub fn main(market: u16, code: impl Into<String>) -> Result<Self> {
        Self::new(MarketFamily::Main, market, code)
    }
    pub fn extended(market: u16, code: impl Into<String>) -> Result<Self> {
        Self::new(MarketFamily::Extended, market, code)
    }
    pub fn validate(&self) -> Result<()> {
        if self.code.is_empty()
            || self.code.len() > 22
            || !self
                .code
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
        {
            return Err(Error::InvalidRequest(
                "symbol must contain 1..=22 ASCII code characters".into(),
            ));
        }
        Ok(())
    }
    pub fn canonical(&self) -> String {
        format!(
            "tdx:{}:{}:{}",
            if self.family == MarketFamily::Main {
                "main"
            } else {
                "ex"
            },
            self.market,
            self.code.to_ascii_uppercase()
        )
    }
    pub fn is_mainland_lots(&self) -> bool {
        self.family == MarketFamily::Main
            && (self.code.starts_with("88")
                || (self.market == 1 && self.code.starts_with("000"))
                || (self.market == 0 && self.code.starts_with("399")))
    }
    pub fn is_hong_kong(&self) -> bool {
        self.family == MarketFamily::Extended && matches!(self.market, 27 | 31)
    }
}
impl fmt::Display for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.canonical())
    }
}
impl FromStr for Symbol {
    type Err = Error;
    fn from_str(raw: &str) -> Result<Self> {
        let parts: Vec<_> = raw.trim().split(':').collect();
        if parts.len() != 4 || !parts[0].eq_ignore_ascii_case("tdx") {
            return Err(Error::InvalidRequest(
                "expected tdx:main|ex:market:symbol".into(),
            ));
        }
        let family = match parts[1].to_ascii_lowercase().as_str() {
            "main" => MarketFamily::Main,
            "ex" | "extended" => MarketFamily::Extended,
            _ => return Err(Error::InvalidRequest("unknown market family".into())),
        };
        let market = parts[2]
            .parse()
            .map_err(|_| Error::InvalidRequest("invalid TDX market".into()))?;
        Self::new(family, market, parts[3])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum Field {
    PreClose = 0,
    Open = 1,
    High = 2,
    Low = 3,
    Close = 4,
    Volume = 5,
    VolumeRatio = 6,
    Amount = 7,
    InsideVolume = 8,
    OutsideVolume = 9,
    TotalShares = 10,
    FloatShares = 11,
    TotalMarketCap = 15,
    ServerDate = 19,
    ServerTime = 20,
    BoardStrength = 22,
    Turnover = 27,
    DecimalPoint = 31,
    LimitUpPrice = 32,
    LimitDownPrice = 33,
    SpeedPercent = 37,
    AveragePrice = 38,
    MainNetAmount = 56,
    YearToDatePercent = 60,
    LimitUpCount = 93,
    LimitDownCount = 94,
    UpCount = 136,
    DownCount = 139,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(transparent)]
pub struct FieldBitmap(pub [u8; 20]);
impl FieldBitmap {
    pub fn new(fields: &[Field]) -> Self {
        Self::from_bits(fields.iter().map(|f| *f as u8))
    }
    pub fn from_tdx(bitmap: tdx::protocol::FieldBitmap) -> Self {
        Self(*bitmap.as_bytes())
    }
    pub fn from_bits(bits: impl IntoIterator<Item = u8>) -> Self {
        let mut bitmap = Self::default();
        for bit in bits {
            if bit < 160 {
                bitmap.0[bit as usize / 8] |= 1 << (bit % 8);
            }
        }
        bitmap
    }
    /// The same bitmap in the protocol crate's representation.
    pub fn tdx(&self) -> tdx::protocol::FieldBitmap {
        tdx::protocol::FieldBitmap::from_bytes(self.0)
    }
    pub fn bits(&self) -> impl Iterator<Item = u8> + '_ {
        (0..160).filter(|bit| self.0[*bit as usize / 8] & (1 << (*bit % 8)) != 0)
    }
    pub fn quotes() -> Self {
        Self::new(&[
            Field::PreClose,
            Field::Open,
            Field::Close,
            Field::Volume,
            Field::SpeedPercent,
            Field::ServerDate,
            Field::ServerTime,
        ])
    }
    pub fn ranking() -> Self {
        Self::new(&[
            Field::PreClose,
            Field::Close,
            Field::MainNetAmount,
            Field::YearToDatePercent,
            Field::TotalMarketCap,
            Field::Turnover,
        ])
    }
    pub fn breadth() -> Self {
        Self::new(&[
            Field::Close,
            Field::UpCount,
            Field::DownCount,
            Field::LimitUpCount,
            Field::LimitDownCount,
            Field::ServerDate,
            Field::ServerTime,
        ])
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum RawValue {
    Float(Option<f64>),
    Unsigned(u32),
    Signed(i32),
    /// Unmapped field bits preserve their bytes without assigning a meaning.
    Unknown([u8; 4]),
}
impl RawValue {
    pub fn number(&self) -> Option<f64> {
        match self {
            Self::Float(v) => *v,
            Self::Unsigned(v) => Some(*v as f64),
            Self::Signed(v) => Some(*v as f64),
            Self::Unknown(_) => None,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawQuote {
    pub symbol: Symbol,
    pub name: String,
    pub fields: BTreeMap<u8, RawValue>,
}
impl RawQuote {
    pub fn value(&self, field: Field) -> Option<f64> {
        self.fields.get(&(field as u8)).and_then(RawValue::number)
    }
    pub fn unsigned(&self, field: Field) -> Option<u32> {
        match self.fields.get(&(field as u8)) {
            Some(RawValue::Unsigned(value)) => Some(*value),
            _ => None,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawQuotePage {
    pub bitmap: FieldBitmap,
    pub total: u32,
    pub items: Vec<RawQuote>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestFailure {
    pub symbols: Vec<Symbol>,
    pub class: ErrorClass,
    pub message: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct RawQuoteBatch {
    pub items: Vec<RawQuote>,
    pub missing: Vec<Symbol>,
    pub failures: Vec<RequestFailure>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Quote {
    pub symbol: Symbol,
    pub name: String,
    pub price: Option<f64>,
    pub previous_close: Option<f64>,
    pub change: Option<f64>,
    pub percent: Option<f64>,
    pub rise_speed: Option<f64>,
    pub reset_data: bool,
    pub updated_at: Option<NaiveDateTime>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct QuoteBatch {
    pub items: Vec<Quote>,
    pub missing: Vec<Symbol>,
    pub failures: Vec<RequestFailure>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineRequest {
    /// YYYYMMDD; zero asks for the latest available sessions.
    pub date: u32,
    pub days: u16,
}
impl Default for TimelineRequest {
    fn default() -> Self {
        Self { date: 0, days: 2 }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawTick {
    pub minute: u16,
    pub time: Option<NaiveTime>,
    pub price: Option<f64>,
    pub average: Option<f64>,
    /// Full little-endian u32: low Vol | high Unknown << 16; never scaled.
    pub volume: u32,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawTimelineDay {
    pub date: Option<NaiveDate>,
    pub previous_close: Option<f64>,
    pub ticks: Vec<RawTick>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawSnapshot {
    pub name: String,
    pub decimals: u8,
    pub category: u16,
    pub volume_unit: Option<f64>,
    pub updated_at: Option<NaiveDateTime>,
    pub previous_close: Option<f64>,
    pub open: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub close: Option<f64>,
    pub volume: u32,
    pub amount: Option<f64>,
    pub turnover: Option<f64>,
    pub average: Option<f64>,
    pub industry: u32,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawTimeline {
    pub symbol: Symbol,
    pub page_size: u16,
    pub total: u16,
    pub days: Vec<RawTimelineDay>,
    pub snapshot: Option<RawSnapshot>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelinePoint {
    pub time: NaiveDateTime,
    pub price: f64,
    pub average: Option<f64>,
    pub volume: u32,
}
/// An absolute China-local trading interval, including its natural calendar day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TradePeriod {
    pub begin: NaiveDateTime,
    pub end: NaiveDateTime,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    pub symbol: Symbol,
    #[serde(default)]
    pub name: Option<String>,
    /// Server trading date; overnight point times may fall on earlier natural days.
    pub date: NaiveDate,
    #[serde(default)]
    pub updated_at: Option<NaiveDateTime>,
    pub previous_close: Option<f64>,
    #[serde(default)]
    pub high: Option<f64>,
    #[serde(default)]
    pub low: Option<f64>,
    pub points: Vec<TimelinePoint>,
    #[serde(default)]
    pub trade_periods: Vec<TradePeriod>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u16)]
pub enum KlinePeriod {
    Daily = 4,
    Weekly = 5,
    Monthly = 6,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[repr(u16)]
pub enum Adjustment {
    #[default]
    None = 0,
    Forward = 1,
    Backward = 2,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KlineRequest {
    pub period: KlinePeriod,
    pub start: u32,
    pub count: u32,
    pub adjustment: Adjustment,
}
impl Default for KlineRequest {
    fn default() -> Self {
        Self {
            period: KlinePeriod::Daily,
            start: 0,
            count: 240,
            adjustment: Adjustment::None,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawBar {
    pub date: u32,
    pub seconds: u32,
    pub time: Option<NaiveDateTime>,
    pub open: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub close: Option<f64>,
    pub amount: Option<f64>,
    pub volume: Option<f64>,
    pub float_shares: Option<f64>,
    pub previous_close: Option<f64>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawKlines {
    pub symbol: Symbol,
    pub period: u8,
    pub start: u32,
    pub bars: Vec<RawBar>,
    pub snapshot: Option<RawSnapshot>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bar {
    pub time: NaiveDateTime,
    pub open: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub close: Option<f64>,
    pub volume: Option<f64>,
    pub amount: Option<f64>,
    pub turnover: Option<f64>,
    pub previous_close: Option<f64>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ShareCounts {
    /// 10,000 shares, matching the MAC wire fields.
    pub total: Option<f64>,
    pub float: Option<f64>,
    pub market_cap: Option<f64>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KlineSeries {
    pub symbol: Symbol,
    #[serde(default)]
    pub name: Option<String>,
    pub period: KlinePeriod,
    pub bars: Vec<Bar>,
    pub shares: ShareCounts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u16)]
pub enum BoardKind {
    Industry = 0,
    IndustrySecondary = 1,
    Concept = 3,
    Style = 4,
    Region = 5,
    All = 255,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Board {
    pub symbol: Symbol,
    pub name: String,
    pub price: Option<f64>,
    pub rise_speed: Option<f64>,
    pub previous_close: Option<f64>,
    pub leader: Option<RawQuote>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardPage {
    pub total: u16,
    pub items: Vec<Board>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SortOrder {
    Ascending,
    #[default]
    Descending,
}
impl SortOrder {
    pub(crate) fn wire(self) -> u8 {
        match self {
            Self::Descending => 1,
            Self::Ascending => 2,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardMembersRequest {
    pub start: u32,
    pub count: u32,
    pub sort_field: u16,
    pub order: SortOrder,
    pub filter: u8,
}
impl Default for BoardMembersRequest {
    fn default() -> Self {
        Self {
            start: 0,
            count: 300,
            sort_field: 14,
            order: SortOrder::Descending,
            filter: 0,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub symbol: Symbol,
    pub name: String,
    pub kind: CatalogKind,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CatalogKind {
    Security,
    Board,
    Extended,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Security {
    pub symbol: Symbol,
    pub name: String,
    pub volume_unit: u16,
    pub decimals: Option<u8>,
    pub previous_close: Option<f64>,
    pub unknown: Vec<u8>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtendedCategory {
    pub goods_type: u8,
    pub code: u8,
    pub name: String,
    pub abbreviation: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtendedSecurity {
    pub symbol: Symbol,
    pub wire_market: u8,
    pub name: String,
    pub raw_metadata: Vec<u8>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchResult {
    pub items: Vec<CatalogEntry>,
    pub warnings: Vec<String>,
    pub loading_extended: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Breadth {
    pub total: u32,
    pub up: u32,
    pub down: u32,
    pub flat: u32,
    pub limit_up: Option<u32>,
    pub limit_down: Option<u32>,
    pub updated_at_ms: Option<i64>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DistributionBucket {
    pub bucket: String,
    pub value: u32,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Distribution {
    pub buckets: Vec<DistributionBucket>,
    pub source: String,
    pub total: u32,
    pub unclassified: u32,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BreadthPoint {
    pub timestamp_ms: i64,
    pub rise_count: u32,
    pub fall_count: u32,
    pub limit_up_count: Option<u32>,
    pub limit_down_count: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MarketTimeline {
    pub points: Vec<BreadthPoint>,
    pub warnings: Vec<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RankMetric {
    Percent,
    MainNetInflow,
    YearPercent,
    MarketCap,
    Turnover,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RankItem {
    pub symbol: Symbol,
    pub name: String,
    pub price: Option<f64>,
    pub percent: Option<f64>,
    pub change: Option<f64>,
    pub main_net_inflow: Option<f64>,
    pub year_percent: Option<f64>,
    pub market_cap: Option<f64>,
    pub turnover: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerProbe {
    pub server: crate::Server,
    pub reachable: bool,
    pub latency_ms: Option<f64>,
    pub protocol_verified: bool,
    pub error_class: Option<ErrorClass>,
    pub error: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreparedServer {
    pub probe: ServerProbe,
    pub previous: Option<crate::Server>,
    pub switched: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LaneKind {
    Hot,
    Bulk,
    Scan,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaneStatus {
    pub family: MarketFamily,
    pub lane: LaneKind,
    pub server: Option<crate::Server>,
    pub epoch: u64,
    pub busy: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PushTarget {
    pub symbol: Symbol,
    pub decimals: Option<u8>,
}
#[derive(Debug, Clone, Default)]
pub struct PushRequest {
    pub targets: Vec<PushTarget>,
    pub refresh_interval: Option<std::time::Duration>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PushQuote {
    pub symbol: Symbol,
    pub price: f64,
    pub previous_close: Option<f64>,
    pub change: Option<f64>,
    pub percent: Option<f64>,
    pub updated_at_ms: i64,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PushSnapshot {
    pub quotes: Vec<PushQuote>,
    pub connected: bool,
    pub running: bool,
    pub frames: u64,
    pub refreshes: u64,
    pub last_error: Option<String>,
    pub updated_at_ms: Option<i64>,
    pub unsupported: Vec<Symbol>,
    pub over_limit: Vec<Symbol>,
}
