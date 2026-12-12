//! Core standard TDX request/response wire models.
//!
//! This module is intentionally independent of the network client. Request values
//! build [`Frame`]s; decoders consume the uncompressed body in [`Response::data`].
//! A `TradeContext`, `KlineContext`, or quote timestamp supplies information that
//! is not present in the corresponding response payload.

use chrono::{DateTime, NaiveDate, TimeZone};
use encoding_rs::GBK;

use crate::{
    error::{Error, Result},
    protocol::frame::{Frame, Response},
    types::{decode_code, is_index, market_timezone, Exchange, Kline, Period, Price},
};

pub const TYPE_CONNECT: u16 = 0x000d;
pub const TYPE_HEART: u16 = 0x0004;
pub const TYPE_GBBQ: u16 = 0x000f;
pub const TYPE_COUNT: u16 = 0x044e;
pub const TYPE_CODE: u16 = 0x0450;
pub const TYPE_QUOTE: u16 = 0x053e;
pub const TYPE_MINUTE: u16 = 0x051d;
pub const TYPE_CALL_AUCTION: u16 = 0x056a;
pub const TYPE_TRADE: u16 = 0x0fc5;
pub const TYPE_HISTORY_MINUTE: u16 = 0x0fb4;
pub const TYPE_HISTORY_TRADE: u16 = 0x0fb5;
pub const TYPE_KLINE: u16 = 0x052d;
const CONTROL_01: u8 = 1;
const MAX_VARINT_BYTES: usize = 5;

/// Standard request models. Fields carry the context needed to decode their replies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Connect,
    Heartbeat,
    Count {
        exchange: Exchange,
    },
    Codes {
        exchange: Exchange,
        start: u16,
    },
    Quotes {
        codes: Vec<String>,
        as_of: DateTime<chrono::FixedOffset>,
    },
    Minute {
        code: String,
    },
    HistoryMinute {
        date: NaiveDate,
        code: String,
    },
    Trade {
        context: TradeContext,
        start: u16,
        count: u16,
    },
    HistoryTrade {
        context: TradeContext,
        start: u16,
        count: u16,
    },
    CallAuction {
        date: NaiveDate,
        code: String,
    },
    Kline {
        context: KlineContext,
        start: u16,
        count: u16,
    },
    Gbbq {
        code: String,
    },
}

/// Required date and security-code context for intraday trade decoders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TradeContext {
    pub date: NaiveDate,
    pub code: String,
}

impl TradeContext {
    pub fn new(date: NaiveDate, code: impl Into<String>) -> Self {
        Self {
            date,
            code: code.into(),
        }
    }
}

/// Required period and code used to interpret standard Kline response fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KlineContext {
    pub period: Period,
    pub code: String,
}

impl KlineContext {
    pub fn new(period: Period, code: impl Into<String>) -> Self {
        Self {
            period,
            code: code.into(),
        }
    }
}

/// Decoded standard response body.
#[derive(Debug, Clone, PartialEq)]
pub enum ResponseBody {
    Connect(ConnectResp),
    Heartbeat,
    Count(CountResp),
    Codes(CodeResp),
    Quotes(Vec<Quote>),
    Minute(MinuteResp),
    HistoryMinute(MinuteResp),
    Trade(TradeResp),
    HistoryTrade(TradeResp),
    CallAuction(CallAuctionResp),
    Kline(KlineResp),
    Gbbq(GbbqResp),
}

impl Request {
    /// Encode this standard request as the crate's shared wire frame.
    pub fn frame(&self) -> Result<Frame> {
        let (r#type, data) = match self {
            Self::Connect => (TYPE_CONNECT, vec![1]),
            Self::Heartbeat => (TYPE_HEART, Vec::new()),
            Self::Count { exchange } => (
                TYPE_COUNT,
                vec![exchange.market_code(), 0, 0x75, 0xc7, 0x33, 1],
            ),
            Self::Codes { exchange, start } => {
                let mut data = vec![exchange.market_code(), 0];
                data.extend_from_slice(&start.to_le_bytes());
                (TYPE_CODE, data)
            }
            Self::Quotes { codes, .. } => {
                let count = u16::try_from(codes.len())
                    .map_err(|_| invalid_data("too many quote codes for u16 count"))?;
                let mut data = vec![5, 0, 0, 0, 0, 0, 0, 0];
                data.extend_from_slice(&count.to_le_bytes());
                for code in codes {
                    let (exchange, digits) = decode_code(code)?;
                    data.push(exchange.market_code());
                    data.extend_from_slice(digits.as_bytes());
                }
                (TYPE_QUOTE, data)
            }
            Self::Minute { code } => {
                let (exchange, digits) = decode_code(code)?;
                let mut data = vec![exchange.market_code(), 0];
                data.extend_from_slice(digits.as_bytes());
                data.extend_from_slice(&[0; 4]);
                (TYPE_MINUTE, data)
            }
            Self::HistoryMinute { date, code } => {
                let (exchange, digits) = decode_code(code)?;
                let mut data = date_number(*date).to_le_bytes().to_vec();
                data.push(exchange.market_code());
                data.extend_from_slice(digits.as_bytes());
                (TYPE_HISTORY_MINUTE, data)
            }
            Self::Trade {
                context,
                start,
                count,
            } => trade_request_data(&context.code, *start, *count, None)?,
            Self::HistoryTrade {
                context,
                start,
                count,
            } => trade_request_data(&context.code, *start, *count, Some(context.date))?,
            Self::CallAuction { code, .. } => {
                let (exchange, digits) = decode_code(code)?;
                let mut data = vec![exchange.market_code(), 0];
                data.extend_from_slice(digits.as_bytes());
                data.extend_from_slice(&[
                    0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xf4, 1, 0, 0,
                ]);
                (TYPE_CALL_AUCTION, data)
            }
            Self::Kline {
                context,
                start,
                count,
            } => {
                if *count > 800 {
                    return Err(invalid_data("Kline request count cannot exceed 800"));
                }
                let (exchange, digits) = decode_code(&context.code)?;
                let mut data = vec![exchange.market_code(), 0];
                data.extend_from_slice(digits.as_bytes());
                data.extend_from_slice(&[context.period.wire_id(), 0, 1, 0]);
                data.extend_from_slice(&start.to_le_bytes());
                data.extend_from_slice(&count.to_le_bytes());
                data.extend_from_slice(&[0; 10]);
                (TYPE_KLINE, data)
            }
            Self::Gbbq { code } => {
                let (exchange, digits) = decode_code(code)?;
                let mut data = vec![1, 0, exchange.market_code()];
                data.extend_from_slice(digits.as_bytes());
                (TYPE_GBBQ, data)
            }
        };
        Ok(Frame {
            control: CONTROL_01,
            r#type,
            data,
            ..Frame::default()
        })
    }

    /// Decode a response body using the request's saved context.
    pub fn decode_response(&self, response: &Response) -> Result<ResponseBody> {
        if response.r#type != self.frame_type() {
            return Err(Error::InvalidFrame(format!(
                "response type {:#06x} does not match request type {:#06x}",
                response.r#type,
                self.frame_type()
            )));
        }
        let body = &response.data;
        match self {
            Self::Connect => Ok(ResponseBody::Connect(decode_connect(body)?)),
            Self::Heartbeat => Ok(ResponseBody::Heartbeat),
            Self::Count { .. } => Ok(ResponseBody::Count(decode_count(body)?)),
            Self::Codes { .. } => Ok(ResponseBody::Codes(decode_codes(body)?)),
            Self::Quotes { as_of, .. } => Ok(ResponseBody::Quotes(decode_quotes(body, *as_of)?)),
            Self::Minute { .. } => Ok(ResponseBody::Minute(decode_minute(body)?)),
            Self::HistoryMinute { .. } => {
                Ok(ResponseBody::HistoryMinute(decode_history_minute(body)?))
            }
            Self::Trade { context, .. } => Ok(ResponseBody::Trade(decode_trade(body, context)?)),
            Self::HistoryTrade { context, .. } => Ok(ResponseBody::HistoryTrade(
                decode_history_trade(body, context)?,
            )),
            Self::CallAuction { date, .. } => {
                Ok(ResponseBody::CallAuction(decode_call_auction(body, *date)?))
            }
            Self::Kline { context, .. } => Ok(ResponseBody::Kline(decode_kline(body, context)?)),
            Self::Gbbq { .. } => Ok(ResponseBody::Gbbq(decode_gbbq(body)?)),
        }
    }

    fn frame_type(&self) -> u16 {
        match self {
            Self::Connect => TYPE_CONNECT,
            Self::Heartbeat => TYPE_HEART,
            Self::Count { .. } => TYPE_COUNT,
            Self::Codes { .. } => TYPE_CODE,
            Self::Quotes { .. } => TYPE_QUOTE,
            Self::Minute { .. } => TYPE_MINUTE,
            Self::HistoryMinute { .. } => TYPE_HISTORY_MINUTE,
            Self::Trade { .. } => TYPE_TRADE,
            Self::HistoryTrade { .. } => TYPE_HISTORY_TRADE,
            Self::CallAuction { .. } => TYPE_CALL_AUCTION,
            Self::Kline { .. } => TYPE_KLINE,
            Self::Gbbq { .. } => TYPE_GBBQ,
        }
    }
}

fn trade_request_data(
    code: &str,
    start: u16,
    count: u16,
    date: Option<NaiveDate>,
) -> Result<(u16, Vec<u8>)> {
    let (exchange, digits) = decode_code(code)?;
    let mut data = Vec::new();
    let (r#type, exchange_offset) = if let Some(date) = date {
        data.extend_from_slice(&date_number(date).to_le_bytes());
        data.push(exchange.market_code());
        data.push(0);
        (TYPE_HISTORY_TRADE, true)
    } else {
        data.push(exchange.market_code());
        data.push(0);
        (TYPE_TRADE, false)
    };
    data.extend_from_slice(digits.as_bytes());
    data.extend_from_slice(&start.to_le_bytes());
    data.extend_from_slice(&count.to_le_bytes());
    let _ = exchange_offset;
    Ok((r#type, data))
}

fn date_number(date: NaiveDate) -> u32 {
    (date.year() as u32) * 10_000 + date.month() * 100 + date.day()
}

/// Connection response, with the vendor's 68-byte opaque prefix omitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectResp {
    pub info: String,
}

/// Security count for an exchange.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CountResp {
    pub count: u16,
}

/// One security entry from the standard security directory.
#[derive(Debug, Clone, PartialEq)]
pub struct Code {
    pub code: String,
    pub multiple: u16,
    pub name: String,
    pub decimal: i8,
    /// Directory price value as floating-point yuan, following the Go model.
    pub last_price_yuan: f64,
}

/// A paged security directory response.
#[derive(Debug, Clone, PartialEq)]
pub struct CodeResp {
    pub count: u16,
    pub list: Vec<Code>,
}

/// One bid/ask level; quantities are lots.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PriceLevel {
    pub buy: bool,
    pub price: Price,
    pub number: i64,
}

/// Five bid/ask levels, ordered best-to-worst as in the Go model.
pub type PriceLevels = [PriceLevel; 5];

/// Standard realtime quote snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct Quote {
    pub exchange: Exchange,
    pub code: String,
    pub active1: u16,
    pub kline: Kline,
    pub server_time: i64,
    pub reversed_bytes1: i64,
    pub intuition: i64,
    pub inside_dish: i64,
    pub outer_disc: i64,
    pub reversed_bytes2: i64,
    pub reversed_bytes3: i64,
    pub buy_level: PriceLevels,
    pub sell_level: PriceLevels,
    pub reversed_bytes4: u16,
    pub reversed_bytes5: i64,
    pub reversed_bytes6: i64,
    pub reversed_bytes7: i64,
    pub reversed_bytes8: i64,
    pub reversed_bytes9: u16,
    pub rate: f64,
    pub active2: u16,
}

/// A count and records returned by the minute-series endpoints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinuteResp {
    pub count: u16,
    pub list: Vec<PriceNumber>,
}

/// Minute time, last price and trade volume in lots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriceNumber {
    pub time: String,
    pub price: Price,
    pub number: i64,
}

/// One time-and-sales record. Volumes are lots; prices and amounts use厘.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trade {
    pub time: DateTime<chrono::FixedOffset>,
    pub price: Price,
    pub volume: i64,
    pub status: i64,
    /// Historical endpoint does not provide this value and leaves it zero.
    pub number: i64,
}

impl Trade {
    pub fn amount(&self) -> Result<Price> {
        self.price
            .checked_mul(
                self.volume
                    .checked_mul(100)
                    .ok_or_else(|| invalid_data("trade amount overflow"))?,
            )
            .ok_or_else(|| invalid_data("trade amount overflow"))
    }

    pub fn is_buy(&self) -> bool {
        self.status == 0
    }

    pub fn is_sell(&self) -> bool {
        self.status == 1
    }
}

/// Time-and-sales response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TradeResp {
    pub count: u16,
    pub list: Vec<Trade>,
}

/// One call-auction sample; unmatched volume is absolute and direction is `flag`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallAuction {
    pub time: DateTime<chrono::FixedOffset>,
    pub price: Price,
    pub matched: i64,
    pub unmatched: i64,
    /// `1` means bid-side unmatched volume, `-1` ask-side.
    pub flag: i8,
}

/// Call-auction response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallAuctionResp {
    pub count: u16,
    pub list: Vec<CallAuction>,
}

/// Standard Kline response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KlineResp {
    pub count: u16,
    pub list: Vec<Kline>,
    /// Index breadth fields exist only for index Klines.
    pub breadth: Vec<(i64, i64)>,
}

/// One corporate action / share-capital change record.
#[derive(Debug, Clone, PartialEq)]
pub struct Gbbq {
    pub code: String,
    pub time: DateTime<chrono::FixedOffset>,
    pub category: u8,
    pub c1: f64,
    pub c2: f64,
    pub c3: f64,
    pub c4: f64,
}

/// Corporate-action response.
#[derive(Debug, Clone, PartialEq)]
pub struct GbbqResp {
    pub count: u16,
    pub list: Vec<Gbbq>,
}

/// Decode a connect response.
pub fn decode_connect(data: &[u8]) -> Result<ConnectResp> {
    if data.len() < 68 {
        return Err(invalid_data("connect response is shorter than 68 bytes"));
    }
    Ok(ConnectResp {
        info: decode_gbk(&data[68..]),
    })
}

pub fn decode_count(data: &[u8]) -> Result<CountResp> {
    let mut cursor = Cursor::new(data);
    Ok(CountResp {
        count: cursor.u16()?,
    })
}

pub fn decode_codes(data: &[u8]) -> Result<CodeResp> {
    let mut cursor = Cursor::new(data);
    let count = cursor.u16()?;
    let mut list = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let code = ascii(cursor.take(6)?);
        let multiple = cursor.u16()?;
        let name = decode_gbk(cursor.take(8)?);
        cursor.skip(4)?;
        let decimal = cursor.u8()? as i8;
        let last_price_yuan = f32::from_bits(cursor.u32()?) as f64;
        cursor.skip(4)?; // Opaque directory metadata.
        list.push(Code {
            code,
            multiple,
            name,
            decimal,
            last_price_yuan,
        });
    }
    Ok(CodeResp { count, list })
}

pub fn decode_quotes(data: &[u8], as_of: DateTime<chrono::FixedOffset>) -> Result<Vec<Quote>> {
    let mut cursor = Cursor::new(data);
    cursor.skip(2)?;
    let count = cursor.u16()?;
    let mut quotes = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let exchange = Exchange::from_market_code(cursor.u8()?);
        let code = ascii(cursor.take(6)?);
        let active1 = cursor.u16()?;
        let close_delta = cursor.price()?;
        let last_delta = cursor.price()?;
        let open_delta = cursor.price()?;
        let high_delta = cursor.price()?;
        let low_delta = cursor.price()?;
        let close = scale_price(close_delta, 10)?;
        let last = scale_price(add_price(close_delta, last_delta)?, 10)?;
        let open = scale_price(add_price(close_delta, open_delta)?, 10)?;
        let high = scale_price(add_price(close_delta, high_delta)?, 10)?;
        let low = scale_price(add_price(close_delta, low_delta)?, 10)?;
        let server_time = cursor.varint()?;
        let reversed_bytes1 = cursor.varint()?;
        let volume = cursor.varint()?;
        let intuition = cursor.varint()?;
        let amount = float_yuan_to_price(f32::from_bits(cursor.u32()?) as f64)?;
        let inside_dish = cursor.varint()?;
        let outer_disc = cursor.varint()?;
        let reversed_bytes2 = cursor.varint()?;
        let reversed_bytes3 = cursor.varint()?;
        let mut buy_level = [PriceLevel::default(); 5];
        let mut sell_level = [PriceLevel::default(); 5];
        for i in 0..5 {
            buy_level[i] = PriceLevel {
                buy: true,
                price: add_price(scale_price(cursor.price()?, 10)?, close)?,
                number: cursor.varint()?,
            };
            sell_level[i] = PriceLevel {
                buy: false,
                price: add_price(scale_price(cursor.price()?, 10)?, close)?,
                number: cursor.varint()?,
            };
        }
        let reversed_bytes4 = cursor.u16()?;
        let reversed_bytes5 = cursor.varint()?;
        let reversed_bytes6 = cursor.varint()?;
        let reversed_bytes7 = cursor.varint()?;
        let reversed_bytes8 = cursor.varint()?;
        let reversed_bytes9 = cursor.u16()?;
        let active2 = cursor.u16()?;
        let mut kline = Kline::new(as_of);
        kline.last = last;
        kline.open = open;
        kline.high = high;
        kline.low = low;
        kline.close = close;
        kline.volume = volume;
        kline.amount = amount;
        quotes.push(Quote {
            exchange,
            code,
            active1,
            kline,
            server_time,
            reversed_bytes1,
            intuition,
            inside_dish,
            outer_disc,
            reversed_bytes2,
            reversed_bytes3,
            buy_level,
            sell_level,
            reversed_bytes4,
            reversed_bytes5,
            reversed_bytes6,
            reversed_bytes7,
            reversed_bytes8,
            reversed_bytes9,
            rate: f64::from(reversed_bytes9) / 100.0,
            active2,
        });
    }
    Ok(quotes)
}

pub fn decode_minute(data: &[u8]) -> Result<MinuteResp> {
    let mut cursor = Cursor::new(data);
    let count = cursor.u16()?;
    cursor.skip(4)?;
    let mut list = Vec::with_capacity(usize::from(count));
    for i in 0..count {
        let price = cursor.price()?;
        let _opaque = cursor.varint()?;
        let number = cursor.varint()?;
        let minute = 9 * 60 + i64::from(i) + if i >= 120 { 120 } else { 0 };
        list.push(PriceNumber {
            time: format_minute(minute),
            price,
            number,
        });
    }
    Ok(MinuteResp { count, list })
}

pub fn decode_history_minute(data: &[u8]) -> Result<MinuteResp> {
    let mut cursor = Cursor::new(data);
    let count = cursor.u16()?;
    cursor.skip(4)?;
    let mut list = Vec::with_capacity(usize::from(count));
    let mut last_price = Price::ZERO;
    for i in 0..count {
        last_price = last_price
            .checked_add(cursor.price()?)
            .ok_or_else(|| invalid_data("historical minute price overflow"))?;
        let _opaque = cursor.price()?;
        let number = cursor.varint()?;
        let minute = 9 * 60 + 30 + i64::from(i) + 1 + if i >= 120 { 90 } else { 0 };
        list.push(PriceNumber {
            time: format_minute(minute),
            price: scale_price(last_price, 10)?,
            number,
        });
    }
    Ok(MinuteResp { count, list })
}

pub fn decode_trade(data: &[u8], context: &TradeContext) -> Result<TradeResp> {
    decode_trades(data, context, false)
}

pub fn decode_history_trade(data: &[u8], context: &TradeContext) -> Result<TradeResp> {
    decode_trades(data, context, true)
}

fn decode_trades(data: &[u8], context: &TradeContext, historical: bool) -> Result<TradeResp> {
    let mut cursor = Cursor::new(data);
    let count = cursor.u16()?;
    if historical {
        cursor.skip(4)?;
    }
    let base = trade_base_price(&context.code)?;
    let mut last_price = Price::ZERO;
    let mut list = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let minute = i64::from(cursor.u16()?);
        let delta = cursor.price()?;
        last_price = last_price
            .checked_add(scale_price(delta, 10)?)
            .ok_or_else(|| invalid_data("trade price delta overflow"))?;
        let price = Price(last_price.0 / base);
        let volume = cursor.varint()?;
        let (number, status) = if historical {
            (0, cursor.varint()?)
        } else {
            (cursor.varint()?, cursor.varint()?)
        };
        let _reserved = cursor.varint()?;
        let time = market_datetime(context.date, minute)?;
        list.push(Trade {
            time,
            price,
            volume,
            status,
            number,
        });
    }
    Ok(TradeResp { count, list })
}

pub fn decode_call_auction(data: &[u8], date: NaiveDate) -> Result<CallAuctionResp> {
    let mut cursor = Cursor::new(data);
    let count = cursor.u16()?;
    let mut list = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let minute = i64::from(cursor.u16()?);
        let price = float_to_price(f32::from_bits(cursor.u32()?) as f64)?;
        let matched = i64::from(cursor.u32()?);
        let unmatched_raw = cursor.i32()?;
        cursor.skip(1)?;
        let second = cursor.u8()?;
        let flag = if unmatched_raw < 0 { -1 } else { 1 };
        let unmatched = i64::from(unmatched_raw)
            .checked_abs()
            .ok_or_else(|| invalid_data("call-auction unmatched amount overflow"))?;
        let hour = minute / 60;
        let minute_of_hour = minute % 60;
        if hour > 23 || minute_of_hour > 59 || second > 59 {
            return Err(invalid_data("invalid call-auction timestamp"));
        }
        let local = date
            .and_hms_opt(hour as u32, minute_of_hour as u32, u32::from(second))
            .ok_or_else(|| invalid_data("invalid call-auction timestamp"))?;
        list.push(CallAuction {
            time: market_timezone()
                .from_local_datetime(&local)
                .single()
                .ok_or_else(|| invalid_data("invalid market timestamp"))?,
            price,
            matched,
            unmatched,
            flag,
        });
    }
    Ok(CallAuctionResp { count, list })
}

pub fn decode_kline(data: &[u8], context: &KlineContext) -> Result<KlineResp> {
    let mut cursor = Cursor::new(data);
    let count = cursor.u16()?;
    let indexed = is_index(&context.code);
    let normalize_volume = matches!(
        context.period,
        Period::Minute5 | Period::Minute15 | Period::Minute30 | Period::Minute60 | Period::Minute
    ) && !is_convertible_bond(&context.code);
    let mut previous_close = Price::ZERO;
    let mut list = Vec::with_capacity(usize::from(count));
    let mut breadth = Vec::with_capacity(if indexed { usize::from(count) } else { 0 });
    for _ in 0..count {
        let timestamp = cursor.take(4)?;
        let time = decode_kline_time(timestamp, context.period)?;
        let open_delta = cursor.price()?;
        let close_delta = cursor.price()?;
        let high_delta = cursor.price()?;
        let low_delta = cursor.price()?;
        let open = add_price(previous_close, open_delta)?;
        let close = add_price(open, close_delta)?;
        let high = add_price(open, high_delta)?;
        let low = add_price(open, low_delta)?;
        previous_close = close;
        let raw_volume = float_to_i64(f32::from_bits(cursor.u32()?) as f64, "Kline volume")?;
        let amount = float_yuan_to_price(f32::from_bits(cursor.u32()?) as f64)?;
        let mut volume = if normalize_volume {
            raw_volume / 100
        } else {
            raw_volume
        };
        if indexed {
            volume = volume
                .checked_mul(100)
                .ok_or_else(|| invalid_data("index Kline volume overflow"))?;
            let up = i64::from(cursor.u16()?.swap_bytes());
            let down = i64::from(cursor.u16()?.swap_bytes());
            breadth.push((up, down));
        }
        let previous = list.last().map_or(Price::ZERO, |k: &Kline| k.close);
        list.push(Kline {
            time,
            open,
            high,
            low,
            close,
            last: previous,
            amount,
            volume,
            order: 0,
        });
    }
    Ok(KlineResp {
        count,
        list,
        breadth,
    })
}

pub fn decode_gbbq(data: &[u8]) -> Result<GbbqResp> {
    if data.len() < 11 {
        return Err(invalid_data(
            "GBBQ response header is shorter than 11 bytes",
        ));
    }
    let count = u16::from_le_bytes([data[9], data[10]]);
    let mut cursor = Cursor::at(data, 11);
    let mut list = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let exchange = Exchange::from_market_code(cursor.u8()?);
        let digits = ascii(cursor.take(6)?);
        cursor.skip(1)?;
        let date_value = cursor.u32()?;
        let category = cursor.u8()?;
        let date = date_from_number(date_value)?;
        let local = date
            .and_hms_opt(15, 0, 0)
            .ok_or_else(|| invalid_data("invalid GBBQ timestamp"))?;
        let time = market_timezone()
            .from_local_datetime(&local)
            .single()
            .ok_or_else(|| invalid_data("invalid market timestamp"))?;
        let fields = [cursor.f32()?, cursor.f32()?, cursor.f32()?, cursor.f32()?];
        let (c1, c2, c3, c4) = match category {
            1 => (
                f64::from(fields[0]),
                f64::from(fields[1]),
                f64::from(fields[2]),
                f64::from(fields[3]),
            ),
            11 | 12 => (0.0, 0.0, f64::from(fields[2]), 0.0),
            13 | 14 => (f64::from(fields[0]), 0.0, f64::from(fields[2]), 0.0),
            _ => (
                f64::from(fields[0]) * 1e4,
                f64::from(fields[1]) * 1e4,
                f64::from(fields[2]) * 1e4,
                f64::from(fields[3]) * 1e4,
            ),
        };
        list.push(Gbbq {
            code: format!("{}{}", exchange.prefix().unwrap_or("unknown"), digits),
            time,
            category,
            c1,
            c2,
            c3,
            c4,
        });
    }
    Ok(GbbqResp { count, list })
}

fn trade_base_price(code: &str) -> Result<i64> {
    let (exchange, digits) = decode_code(code)?;
    let etf = match exchange {
        Exchange::SH => matches!(&digits[..2], "50" | "51" | "52" | "53" | "56" | "58"),
        Exchange::SZ => matches!(&digits[..2], "15" | "16"),
        _ => false,
    };
    Ok(if etf { 10 } else { 1 })
}

fn is_convertible_bond(code: &str) -> bool {
    let Ok((exchange, digits)) = decode_code(code) else {
        return false;
    };
    match exchange {
        Exchange::SH => ["110", "111", "113", "118"]
            .iter()
            .any(|p| digits.starts_with(p)),
        Exchange::SZ => ["123", "125", "126", "127", "128"]
            .iter()
            .any(|p| digits.starts_with(p)),
        _ => false,
    }
}

fn decode_kline_time(bytes: &[u8], period: Period) -> Result<DateTime<chrono::FixedOffset>> {
    let (date, minute) = match period {
        Period::Minute
        | Period::Minute5
        | Period::Minute15
        | Period::Minute30
        | Period::Minute60 => {
            let ym = u16::from_le_bytes([bytes[0], bytes[1]]);
            let hm = u16::from_le_bytes([bytes[2], bytes[3]]);
            let year = i32::from(ym >> 11) + 2004;
            let packed = ym % 2048;
            let month = u32::from(packed / 100);
            let day = u32::from(packed % 100);
            let minute = i64::from(hm);
            if minute >= 24 * 60 {
                return Err(invalid_data("invalid Kline minute-of-day"));
            }
            (
                NaiveDate::from_ymd_opt(year, month, day)
                    .ok_or_else(|| invalid_data("invalid Kline date"))?,
                minute,
            )
        }
        Period::Week | Period::Month | Period::Day | Period::Quarter | Period::Year => {
            let value = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            (date_from_number(value)?, 15 * 60)
        }
    };
    market_datetime(date, minute)
}

fn date_from_number(value: u32) -> Result<NaiveDate> {
    let year = (value / 10_000) as i32;
    let month = value / 100 % 100;
    let day = value % 100;
    NaiveDate::from_ymd_opt(year, month, day).ok_or_else(|| invalid_data("invalid YYYYMMDD date"))
}

fn market_datetime(date: NaiveDate, minute: i64) -> Result<DateTime<chrono::FixedOffset>> {
    if !(0..24 * 60).contains(&minute) {
        return Err(invalid_data("minute-of-day is outside 00:00..23:59"));
    }
    let local = date
        .and_hms_opt((minute / 60) as u32, (minute % 60) as u32, 0)
        .ok_or_else(|| invalid_data("invalid market timestamp"))?;
    market_timezone()
        .from_local_datetime(&local)
        .single()
        .ok_or_else(|| invalid_data("invalid market timestamp"))
}

fn format_minute(value: i64) -> String {
    format!("{:02}:{:02}", value / 60, value % 60)
}

fn scale_price(value: Price, multiplier: i64) -> Result<Price> {
    value
        .checked_mul(multiplier)
        .ok_or_else(|| invalid_data("price scaling overflow"))
}

fn add_price(left: Price, right: Price) -> Result<Price> {
    left.checked_add(right)
        .ok_or_else(|| invalid_data("price delta overflow"))
}

fn float_yuan_to_price(yuan: f64) -> Result<Price> {
    float_to_scaled_price(yuan, 1000.0)
}

fn float_to_price(yuan: f64) -> Result<Price> {
    float_yuan_to_price(yuan)
}

fn float_to_scaled_price(value: f64, scale: f64) -> Result<Price> {
    let scaled = (value * scale).trunc();
    if !scaled.is_finite() || scaled < i64::MIN as f64 || scaled >= -(i64::MIN as f64) {
        return Err(invalid_data("wire floating-point price is out of range"));
    }
    Ok(Price(scaled as i64))
}

fn float_to_i64(value: f64, label: &str) -> Result<i64> {
    let value = value.trunc();
    if !value.is_finite() || value < i64::MIN as f64 || value >= -(i64::MIN as f64) {
        return Err(invalid_data(format!("{label} is out of range")));
    }
    Ok(value as i64)
}

fn decode_gbk(bytes: &[u8]) -> String {
    let (text, _, _) = GBK.decode(bytes);
    text.trim_end_matches('\0').to_owned()
}

fn ascii(bytes: &[u8]) -> String {
    bytes
        .iter()
        .take_while(|b| **b != 0)
        .map(|b| char::from(*b))
        .collect()
}

fn invalid_data(message: impl Into<String>) -> Error {
    Error::InvalidData(message.into())
}

struct Cursor<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }
    fn at(data: &'a [u8], position: usize) -> Self {
        Self { data, position }
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8]> {
        let end = self
            .position
            .checked_add(length)
            .ok_or_else(|| invalid_data("response offset overflow"))?;
        let value = self
            .data
            .get(self.position..end)
            .ok_or_else(|| invalid_data("response body is truncated"))?;
        self.position = end;
        Ok(value)
    }

    fn skip(&mut self, length: usize) -> Result<()> {
        self.take(length).map(|_| ())
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn i32(&mut self) -> Result<i32> {
        let b = self.take(4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_bits(self.u32()?))
    }
    fn price(&mut self) -> Result<Price> {
        Ok(Price(self.varint()?))
    }

    /// TDX signed-magnitude base-64/128 integer, with a strict five-byte bound.
    fn varint(&mut self) -> Result<i64> {
        let mut magnitude = 0u64;
        for index in 0..MAX_VARINT_BYTES {
            let byte = self.u8()?;
            let shift = if index == 0 { 0 } else { 6 + (index - 1) * 7 };
            let payload = u64::from(byte & if index == 0 { 0x3f } else { 0x7f });
            if shift >= 32 || payload > (u32::MAX as u64 >> shift) {
                return Err(invalid_data("TDX variable integer exceeds 32-bit range"));
            }
            magnitude |= payload << shift;
            if byte & 0x80 == 0 {
                if byte_at_first(self.data, self.position, index)? & 0x40 != 0 {
                    return Ok(-(magnitude as i64));
                }
                return Ok(magnitude as i64);
            }
        }
        Err(invalid_data("unterminated TDX variable integer"))
    }
}

fn byte_at_first(data: &[u8], position: usize, length_index: usize) -> Result<u8> {
    let start = position
        .checked_sub(length_index + 1)
        .ok_or_else(|| invalid_data("invalid variable integer cursor"))?;
    data.get(start)
        .copied()
        .ok_or_else(|| invalid_data("invalid variable integer cursor"))
}

use chrono::Datelike;

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn request_frames_match_standard_wire_layouts() {
        let count = Request::Count {
            exchange: Exchange::SZ,
        }
        .frame()
        .unwrap();
        assert_eq!(count.r#type, TYPE_COUNT);
        assert_eq!(count.data, [0, 0, 0x75, 0xc7, 0x33, 1]);
        let kline = Request::Kline {
            context: KlineContext::new(Period::Day, "sz000001"),
            start: 0,
            count: 10,
        }
        .frame()
        .unwrap();
        assert_eq!(
            kline.data,
            [
                0, 0, b'0', b'0', b'0', b'0', b'0', b'1', 9, 0, 1, 0, 0, 0, 10, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0
            ]
        );
    }

    #[test]
    fn variable_integer_is_bounded_and_signed() {
        assert_eq!(Cursor::new(&[0x01]).varint().unwrap(), 1);
        assert_eq!(Cursor::new(&[0x41]).varint().unwrap(), -1);
        assert!(Cursor::new(&[0x80; 6]).varint().is_err());
    }

    #[test]
    fn trade_times_use_china_fixed_offset() {
        let data = [1, 0, 0x6e, 0x02, 0, 1, 1, 0, 0];
        let result =
            decode_trade(&data, &TradeContext::new(date(2026, 10, 12), "sh600519")).unwrap();
        assert_eq!(
            result.list[0]
                .time
                .format("%Y-%m-%dT%H:%M:%S%:z")
                .to_string(),
            "2026-10-12T10:22:00+08:00"
        );
    }

    #[test]
    fn malformed_record_counts_fail_without_panicking() {
        assert!(decode_codes(&[1, 0]).is_err());
        assert!(decode_minute(&[1, 0, 0, 0, 0, 0]).is_err());
        assert!(decode_gbbq(&[0; 10]).is_err());
    }
}
