//! Extended-market (ExHq, TCP 7727) request models and bounded body decoders.
//!
//! Ported from `go-upstream:protocol/model_ex.go` and its `GetTime` helper.
//! Pass an already framed/decompressed [`Response`]; these decoders validate its
//! type, not its transport lengths. Truncated headers/records are errors (unlike
//! Go's partial-success behavior). Unknown header, record and trailing bytes are
//! retained. No transport, symbol inference, timezone lookup or I/O occurs here.
//!
//! Float prices are widened to f64 then truncated into [`Price`], matching the
//! crate's yuan conversion. Here "yuan" means the instrument's quote currency,
//! not necessarily CNY. Original float bits remain in each record's `raw` bytes.
//! ExHq quantities and integer trade prices have unspecified market-dependent
//! units: they are deliberately not converted into standard-market lots/prices.

use chrono::{DateTime, FixedOffset, TimeZone};
use encoding_rs::GBK;

use super::{Frame, Response};
use crate::types::{market_timezone, Kline, Price};
use crate::{Error, Result};

/// ExHq request prefix (standard quotation uses 0x0c).
pub const EX_PREFIX: u8 = 0x01;
/// Setup request/response type.
pub const TYPE_EX_SETUP: u16 = 0x2454;
/// Category table request/response type.
///
/// Ported from Go's documented `0x23f4`; live servers answer `0x23f2`
/// instead, see [`TYPE_EX_CATEGORY_LIST`].
pub const TYPE_EX_MARKETS: u16 = 0x23f4;
/// Instrument count request/response type.
pub const TYPE_EX_COUNT: u16 = 0x23f0;
/// Instrument page request/response type.
pub const TYPE_EX_INSTRUMENT: u16 = 0x23f5;
/// Category (goods-type) table request/response type.
pub const TYPE_EX_CATEGORY_LIST: u16 = 0x23f2;
/// Single quote request/response type.
pub const TYPE_EX_QUOTE: u16 = 0x23fa;
/// Batch quotes request/response type.
pub const TYPE_EX_QUOTE_LIST: u16 = 0x2400;
/// Bars request/response type.
pub const TYPE_EX_BARS: u16 = 0x23ff;
/// Current minute data request/response type.
pub const TYPE_EX_MINUTE: u16 = 0x240b;
/// Historical minute data request/response type.
pub const TYPE_EX_HIST_MINUTE: u16 = 0x240c;
/// Current trades request/response type.
pub const TYPE_EX_TRADE: u16 = 0x23fc;
/// Historical trades request/response type.
pub const TYPE_EX_HIST_TRADE: u16 = 0x2406;
/// Bars by date range request/response type.
pub const TYPE_EX_BARS_RANGE: u16 = 0x240d;

/// Request context required to interpret the four-byte bar timestamp.
///
/// IDs 0, 1, 2, 3, 7 and 8 use packed intraday time. Every other ID uses
/// YYYYMMDD at 15:00, as in Go `GetTime`. Do not use standard `Period` to discard
/// alternate/unknown IDs (notably ExHq day ID 4 and minute ID 8).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExBarsCache {
    /// Unmodified request category.
    pub category: u8,
}

/// Request context required for Hong Kong trade direction decoding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExTradeCache {
    /// ExHq wire market; 31 and 48 use Hong Kong B/S rules.
    pub market: u8,
}

/// Request context required to select the batch-quote record layout.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExQuoteListCache {
    /// 2 = Hong Kong; 3 = futures. Other layouts are not known.
    pub category: u8,
}

/// A counted response with its otherwise undocumented envelope preserved.
#[derive(Clone, Debug, PartialEq)]
pub struct ExPage<T> {
    /// Full header, including its count field.
    pub header: Vec<u8>,
    /// Count advertised by the server (including skipped empty market slots).
    pub declared_count: u16,
    /// Decoded records, in wire order.
    pub items: Vec<T>,
    /// Bytes after the advertised records; no layout is assumed for them.
    pub trailing: Vec<u8>,
}

/// Setup acknowledgement. Go ignores this body; its layout is unknown.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExSetup {
    /// Uninterpreted acknowledgement bytes.
    pub raw: Vec<u8>,
}

/// Instrument count and the unknown bytes surrounding it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExCount {
    /// Total instrument count (not a page count).
    pub count: u32,
    /// The 19 bytes before the count.
    pub unknown: [u8; 19],
    /// Bytes following the count.
    pub trailing: Vec<u8>,
}

/// Extended market table entry. Market identifiers are not standard exchanges.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExMarket {
    /// Wire market ID, widened to match the Go model.
    pub market: u16,
    /// Unmodified instrument category.
    pub category: u8,
    /// NUL-terminated GBK market name.
    pub name: String,
    /// NUL-terminated GBK short name.
    pub short_name: String,
    /// Entire record, including 28 unknown bytes and original encoded strings.
    pub raw: [u8; 64],
}

/// Extended instrument table entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExInstrument {
    /// Unmodified wire category.
    pub category: u8,
    /// Unmodified wire market.
    pub market: u8,
    /// NUL-terminated GBK symbol (up to nine wire bytes).
    pub code: String,
    /// NUL-terminated GBK instrument name.
    pub name: String,
    /// NUL-terminated GBK description.
    pub desc: String,
    /// Entire record, including unused bytes at offsets 2..5 and 40..64.
    pub raw: [u8; 64],
}

/// Five-level book. `None` means the layout does not provide that field.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ExDepth {
    /// Bid prices in thousandths of the quote currency.
    pub bid: [Option<Price>; 5],
    /// Unscaled bid quantities.
    pub bid_volume: [Option<u32>; 5],
    /// Ask prices in thousandths of the quote currency.
    pub ask: [Option<Price>; 5],
    /// Unscaled ask quantities.
    pub ask_volume: [Option<u32>; 5],
}

/// Single-instrument quote with all five book levels.
#[derive(Clone, Debug, PartialEq)]
pub struct ExQuote {
    /// Wire market ID.
    pub market: u8,
    /// NUL-terminated GBK symbol.
    pub code: String,
    /// Previous closing/settlement price.
    pub pre_close: Price,
    /// Opening price.
    pub open: Price,
    /// High price.
    pub high: Price,
    /// Low price.
    pub low: Price,
    /// Current price.
    pub price: Price,
    /// KaiCang, raw opening-position quantity.
    pub kai_cang: u32,
    /// ZongLiang, raw total quantity.
    pub total_volume: u32,
    /// XianLiang, raw current quantity.
    pub current_volume: u32,
    /// NeiPan, raw inside quantity.
    pub inner: u32,
    /// WaiPan, raw outside quantity.
    pub outer: u32,
    /// ChiCang, raw open interest.
    pub open_interest: u32,
    /// Five-level book.
    pub depth: ExDepth,
    /// Full known record; unknown words are at 10, 38, 50 and 62.
    pub raw: [u8; 150],
    /// Bytes beyond the known record.
    pub trailing: Vec<u8>,
}

/// Batch quote in one of the two known category-dependent layouts.
#[derive(Clone, Debug, PartialEq)]
pub struct ExQuoteListItem {
    /// Context used for decoding; 2 = Hong Kong, 3 = futures.
    pub category: u8,
    /// Wire market ID.
    pub market: u8,
    /// NUL-terminated GBK symbol.
    pub code: String,
    /// Previous close/settlement price.
    pub pre_close: Price,
    /// Opening price.
    pub open: Price,
    /// High price.
    pub high: Price,
    /// Low price.
    pub low: Price,
    /// Current price (futures: Go labels this MaiChu).
    pub price: Price,
    /// Raw total traded quantity.
    pub total_volume: u32,
    /// Turnover in thousandths of its wire currency; no FX conversion.
    pub amount: Price,
    /// Raw inside quantity.
    pub inner: u32,
    /// Raw outside quantity.
    pub outer: u32,
    /// Futures open interest; absent in the Hong Kong layout.
    pub open_interest: Option<u32>,
    /// HK: five levels. Futures: only `ask[0]`/`ask_volume[0]`, as in Go.
    /// Go calls that futures price MaiRuJia but assigns it to Ask; not swapped here.
    pub depth: ExDepth,
    /// Entire 300-byte record, including all unknown/tail fields.
    pub raw: [u8; 300],
}

/// Extended-market bar. Quantities retain their wire units.
#[derive(Clone, Debug, PartialEq)]
pub struct ExKline {
    /// Timestamp decoded with the retained request category, fixed UTC+08:00.
    /// This follows the reference's wall-time convention, not an exchange TZ DB.
    pub time: DateTime<FixedOffset>,
    /// Opening price.
    pub open: Price,
    /// High price.
    pub high: Price,
    /// Low price.
    pub low: Price,
    /// Closing price.
    pub close: Price,
    /// Raw position/open-interest word.
    pub position: u32,
    /// Raw traded quantity; not assumed to be lots.
    pub trade: u32,
    /// Settlement price (Go `ExKline.Price`).
    pub settlement_price: Price,
    /// The *same bits* as `position`, interpreted as f32, as in Go.
    /// This is not independently known to be a currency amount; may be NaN/Inf.
    pub amount_raw: f32,
    /// Category used to interpret this timestamp.
    pub category: u8,
    /// Entire record, preserving float precision and the overlapping word.
    pub raw: [u8; 32],
}

impl ExKline {
    /// Builds a shared candle using caller-normalized volume (lots) and amount.
    /// No automatic assumption is made about ExHq trade/position word units.
    pub fn to_kline(&self, volume: i64, amount: Price) -> Kline {
        candle(
            self.time, self.open, self.high, self.low, self.close, volume, amount,
        )
    }
}

/// Extended historical-range bar, whose timestamp is always packed intraday.
#[derive(Clone, Debug, PartialEq)]
pub struct ExRangeKline {
    /// Wall time attached to fixed UTC+08:00, not an inferred exchange timezone.
    pub time: DateTime<FixedOffset>,
    /// Opening price.
    pub open: Price,
    /// High price.
    pub high: Price,
    /// Low price.
    pub low: Price,
    /// Closing price.
    pub close: Price,
    /// Raw position word.
    pub position: u32,
    /// Raw traded quantity.
    pub trade: u32,
    /// Settlement price.
    pub settlement_price: Price,
    /// Entire 32-byte record.
    pub raw: [u8; 32],
}

impl ExRangeKline {
    /// Builds a shared candle only with explicitly normalized volume and amount.
    pub fn to_kline(&self, volume: i64, amount: Price) -> Kline {
        candle(
            self.time, self.open, self.high, self.low, self.close, volume, amount,
        )
    }
}

/// Minute observation; no calendar date or timezone can be inferred from a row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExMinuteTick {
    /// Raw minutes from midnight; not constrained to a particular session.
    pub minutes: u16,
    /// `minutes / 60`, allowed to exceed 23 without inventing a rollover date.
    pub hour: u16,
    /// `minutes % 60`.
    pub minute: u16,
    /// Current price.
    pub price: Price,
    /// Average price.
    pub avg_price: Price,
    /// Unscaled traded quantity.
    pub volume: u32,
    /// Unscaled open interest.
    pub open_interest: u32,
    /// Entire 18-byte record.
    pub raw: [u8; 18],
}

/// Trade observation with raw price and market-dependent nature decoding.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExTradeTick {
    /// Request market, required for nature interpretation.
    pub market: u8,
    /// Raw minutes from midnight; no session/date assumptions.
    pub minutes: u16,
    /// `minutes / 60`.
    pub hour: u16,
    /// `minutes % 60`.
    pub minute: u16,
    /// Nature modulo 10000, reset to zero if greater than 59, as in Go.
    pub second: u16,
    /// Raw u32 price. The reference specifies no scale for this integer.
    pub price_raw: u32,
    /// Unscaled traded quantity.
    pub volume: u32,
    /// Signed open-interest change (ZengCang).
    pub zeng_cang: i32,
    /// Unmodified direction/nature word.
    pub nature: u16,
    /// Reference nature label; empty for unknown Hong Kong nature words.
    pub nature_name: &'static str,
    /// Reference direction: +1 buy, -1 sell, 0 neutral/unknown.
    pub direction: i8,
    /// Entire 16-byte record.
    pub raw: [u8; 16],
}

fn ex_frame(r#type: u16, control: u8, data: Vec<u8>) -> Frame {
    Frame {
        prefix: EX_PREFIX,
        control,
        r#type,
        data,
        ..Frame::default()
    }
}

fn symbol(market: u8, code: &str) -> Result<Vec<u8>> {
    // Do not silently truncate or apply A-share symbol/market inference.
    if code.len() > 9 || code.as_bytes().contains(&0) {
        return Err(Error::InvalidCode(
            "ExHq symbol must fit nine bytes without NUL".into(),
        ));
    }
    let mut data = vec![0; 10];
    data[0] = market;
    data[1..1 + code.len()].copy_from_slice(code.as_bytes());
    Ok(data)
}

/// Setup frame, containing the exact 80-byte Go handshake body.
pub fn frame_setup() -> Frame {
    let mut data = [0x1f, 0x32, 0xc6, 0xe5, 0xd5, 0x3d, 0xfb, 0x41].repeat(8);
    data.extend_from_slice(&[
        0xcc, 0xe1, 0x6d, 0xff, 0xd5, 0xba, 0x3f, 0xb8, 0xcb, 0xc5, 0x7a, 0x05, 0x4f, 0x77, 0x48,
        0xea,
    ]);
    ex_frame(TYPE_EX_SETUP, 1, data)
}

/// Market-table frame.
pub fn frame_markets() -> Frame {
    ex_frame(TYPE_EX_MARKETS, 1, Vec::new())
}

/// Total-instrument-count frame (also used as ExHq heartbeat by Go).
pub fn frame_count() -> Frame {
    ex_frame(TYPE_EX_COUNT, 1, Vec::new())
}

/// Instrument page frame. No undocumented server page-size cap is imposed.
pub fn frame_instrument(start: u32, count: u16) -> Frame {
    let mut data = start.to_le_bytes().to_vec();
    data.extend_from_slice(&count.to_le_bytes());
    ex_frame(TYPE_EX_INSTRUMENT, 1, data)
}

/// Single quote frame. Symbols are copied as supplied UTF-8 bytes and NUL padded.
/// Rejects >9 bytes or embedded NUL instead of Go's silent truncation.
pub fn frame_quote(market: u8, code: &str) -> Result<Frame> {
    Ok(ex_frame(TYPE_EX_QUOTE, 1, symbol(market, code)?))
}

/// Batch quote frame. Category must be retained separately in [`ExQuoteListCache`].
pub fn frame_quote_list(market: u8, start: u16, count: u16) -> Frame {
    let mut data = vec![market, 0, 0];
    data.extend_from_slice(&start.to_le_bytes());
    data.extend_from_slice(&count.to_le_bytes());
    data.extend_from_slice(&1u16.to_le_bytes());
    ex_frame(TYPE_EX_QUOTE_LIST, 2, data)
}

/// Bar page frame. Retain `category` in [`ExBarsCache`] for decoding.
/// The Go u16 start is widened to a four-byte wire word; the unknown flag is 1.
pub fn frame_bars(category: u8, market: u8, code: &str, start: u16, count: u16) -> Result<Frame> {
    let mut data = symbol(market, code)?;
    data.extend_from_slice(&u16::from(category).to_le_bytes());
    data.extend_from_slice(&1u16.to_le_bytes());
    data.extend_from_slice(&u32::from(start).to_le_bytes());
    data.extend_from_slice(&count.to_le_bytes());
    Ok(ex_frame(TYPE_EX_BARS, 1, data))
}

/// Current minute-data frame.
pub fn frame_minute(market: u8, code: &str) -> Result<Frame> {
    Ok(ex_frame(TYPE_EX_MINUTE, 1, symbol(market, code)?))
}

/// Historical minute-data frame. `date` is an unmodified YYYYMMDD wire word.
pub fn frame_hist_minute(market: u8, code: &str, date: u32) -> Result<Frame> {
    let mut data = date.to_le_bytes().to_vec();
    data.extend_from_slice(&symbol(market, code)?);
    Ok(ex_frame(TYPE_EX_HIST_MINUTE, 1, data))
}

/// Current trade page frame. Retain `market` in [`ExTradeCache`].
pub fn frame_trade(market: u8, code: &str, start: u16, count: u16) -> Result<Frame> {
    let mut data = symbol(market, code)?;
    data.extend_from_slice(&u32::from(start).to_le_bytes());
    data.extend_from_slice(&count.to_le_bytes());
    Ok(ex_frame(TYPE_EX_TRADE, 1, data))
}

/// Historical trade page frame, with the same u16-to-u32 start widening as Go.
pub fn frame_hist_trade(
    market: u8,
    code: &str,
    date: u32,
    start: u16,
    count: u16,
) -> Result<Frame> {
    let mut data = date.to_le_bytes().to_vec();
    data.extend_from_slice(&symbol(market, code)?);
    data.extend_from_slice(&u32::from(start).to_le_bytes());
    data.extend_from_slice(&count.to_le_bytes());
    Ok(ex_frame(TYPE_EX_HIST_TRADE, 1, data))
}

/// Historical bars-range frame, retaining Go's fixed category word 7.
/// Dates are copied as YYYYMMDD wire words without inferred range semantics.
pub fn frame_bars_range(market: u8, code: &str, date: u32, date2: u32) -> Result<Frame> {
    let mut data = symbol(market, code)?;
    data.extend_from_slice(&7u16.to_le_bytes());
    data.extend_from_slice(&date.to_le_bytes());
    data.extend_from_slice(&date2.to_le_bytes());
    Ok(ex_frame(TYPE_EX_BARS_RANGE, 1, data))
}

/// Validates the setup response type and preserves its uninterpreted body.
pub fn decode_setup(response: &Response) -> Result<ExSetup> {
    Ok(ExSetup {
        raw: body(response, TYPE_EX_SETUP)?.to_vec(),
    })
}

/// Decodes the market table, skipping category=0/market=0 placeholders like Go.
pub fn decode_markets(response: &Response) -> Result<ExPage<ExMarket>> {
    let mut page = records::<_, 64>(body(response, TYPE_EX_MARKETS)?, 2, |raw| {
        Ok(ExMarket {
            category: raw[0],
            market: u16::from(raw[33]),
            name: gbk(&raw[1..33]),
            short_name: gbk(&raw[34..36]),
            raw,
        })
    })?;
    page.items
        .retain(|item| item.category != 0 || item.market != 0);
    Ok(page)
}

/// Decodes the count at offset 19, rejecting short bodies instead of returning 0.
pub fn decode_count(response: &Response) -> Result<ExCount> {
    let mut r = Reader::new(body(response, TYPE_EX_COUNT)?);
    let unknown = r.array()?;
    let count = r.u32()?;
    Ok(ExCount {
        count,
        unknown,
        trailing: r.rest().to_vec(),
    })
}

/// One category (goods type) of the extended market.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExCategory {
    /// Goods type; it doubles as the wire market of the category.
    pub goods_type: u8,
    /// GBK category name.
    pub name: String,
    /// Vendor code for the category.
    pub code: u8,
    /// GBK short name.
    pub abbreviation: String,
    /// Entire record, including padding.
    pub raw: [u8; 64],
}

/// Category-table frame.
pub fn frame_category_list() -> Frame {
    ex_frame(TYPE_EX_CATEGORY_LIST, 1, Vec::new())
}

/// Decodes the category table: a `u16` count followed by 64-byte records.
pub fn decode_category_list(response: &Response) -> Result<ExPage<ExCategory>> {
    records::<_, 64>(body(response, TYPE_EX_CATEGORY_LIST)?, 2, |raw| {
        Ok(ExCategory {
            goods_type: raw[0],
            name: gbk(&raw[1..33]),
            code: raw[33],
            abbreviation: gbk(&raw[34..64]),
            raw,
        })
    })
}

/// Decodes 64-byte instrument rows after the six-byte header.
pub fn decode_instrument(response: &Response) -> Result<ExPage<ExInstrument>> {
    records::<_, 64>(body(response, TYPE_EX_INSTRUMENT)?, 6, |raw| {
        Ok(ExInstrument {
            category: raw[0],
            market: raw[1],
            code: gbk(&raw[5..14]),
            name: gbk(&raw[14..31]),
            desc: gbk(&raw[31..40]),
            raw,
        })
    })
}

/// Decodes the 150-byte single-quote record, retaining undocumented words.
pub fn decode_quote(response: &Response) -> Result<ExQuote> {
    let mut body = Reader::new(body(response, TYPE_EX_QUOTE)?);
    let raw: [u8; 150] = body.array()?;
    let mut r = Reader::new(&raw[14..]);
    let pre_close = r.price()?;
    let open = r.price()?;
    let high = r.price()?;
    let low = r.price()?;
    let price = r.price()?;
    let kai_cang = r.u32()?;
    r.take(4)?;
    let total_volume = r.u32()?;
    let current_volume = r.u32()?;
    r.take(4)?;
    let inner = r.u32()?;
    let outer = r.u32()?;
    r.take(4)?;
    let open_interest = r.u32()?;
    let depth = read_depth(&mut r)?;
    Ok(ExQuote {
        market: raw[0],
        code: gbk(&raw[1..10]),
        pre_close,
        open,
        high,
        low,
        price,
        kai_cang,
        total_volume,
        current_volume,
        inner,
        outer,
        open_interest,
        depth,
        raw,
        trailing: body.rest().to_vec(),
    })
}

/// Decodes Hong Kong (category 2) or futures (category 3) batch quotes.
/// Unknown layouts return `Unsupported`, even for a zero-record page.
pub fn decode_quote_list(
    response: &Response,
    cache: ExQuoteListCache,
) -> Result<ExPage<ExQuoteListItem>> {
    let data = body(response, TYPE_EX_QUOTE_LIST)?;
    if !matches!(cache.category, 2 | 3) {
        return Err(Error::Unsupported(format!(
            "ExHq quote-list category {}",
            cache.category
        )));
    }
    records::<_, 300>(data, 2, |raw| {
        let mut r = Reader::new(&raw[10..]);
        r.take(4)?;
        let pre_close = r.price()?;
        let open = r.price()?;
        let high = r.price()?;
        let low = r.price()?;
        let price = r.price()?;
        r.take(8)?;
        let total_volume = r.u32()?;
        r.take(4)?;
        let amount = r.price()?;
        let (inner, outer, open_interest, depth) = if cache.category == 2 {
            r.take(8)?;
            let inner = r.u32()?;
            let outer = r.u32()?;
            (inner, outer, None, read_depth(&mut r)?)
        } else {
            let inner = r.u32()?;
            let outer = r.u32()?;
            r.take(4)?;
            let open_interest = r.u32()?;
            let mut depth = ExDepth::default();
            depth.ask[0] = Some(r.price()?);
            r.take(16)?;
            depth.ask_volume[0] = Some(r.u32()?);
            (inner, outer, Some(open_interest), depth)
        };
        Ok(ExQuoteListItem {
            category: cache.category,
            market: raw[0],
            code: gbk(&raw[1..10]),
            pre_close,
            open,
            high,
            low,
            price,
            total_volume,
            amount,
            inner,
            outer,
            open_interest,
            depth,
            raw,
        })
    })
}

/// Decodes 32-byte bars after the 20-byte header using the request category.
pub fn decode_bars(response: &Response, cache: ExBarsCache) -> Result<ExPage<ExKline>> {
    records::<_, 32>(body(response, TYPE_EX_BARS)?, 20, |raw| {
        let mut r = Reader::new(&raw);
        let time = decode_bar_time(r.array()?, cache.category)?;
        let open = r.price()?;
        let high = r.price()?;
        let low = r.price()?;
        let close = r.price()?;
        let position = r.u32()?;
        let trade = r.u32()?;
        let settlement_price = r.price()?;
        Ok(ExKline {
            time,
            open,
            high,
            low,
            close,
            position,
            trade,
            settlement_price,
            amount_raw: f32::from_bits(position),
            category: cache.category,
            raw,
        })
    })
}

/// Decodes current minute data with a 12-byte header and 18-byte records.
pub fn decode_minute(response: &Response) -> Result<ExPage<ExMinuteTick>> {
    decode_minutes(body(response, TYPE_EX_MINUTE)?, 12)
}

/// Decodes historical minute data with a 20-byte header and 18-byte records.
pub fn decode_hist_minute(response: &Response) -> Result<ExPage<ExMinuteTick>> {
    decode_minutes(body(response, TYPE_EX_HIST_MINUTE)?, 20)
}

fn decode_minutes(data: &[u8], header_length: usize) -> Result<ExPage<ExMinuteTick>> {
    records::<_, 18>(data, header_length, |raw| {
        let mut r = Reader::new(&raw);
        let minutes = r.u16()?;
        let price = r.price()?;
        let avg_price = r.price()?;
        let volume = r.u32()?;
        let open_interest = r.u32()?;
        Ok(ExMinuteTick {
            minutes,
            hour: minutes / 60,
            minute: minutes % 60,
            price,
            avg_price,
            volume,
            open_interest,
            raw,
        })
    })
}

/// Decodes current trades; market context must come from the matching request.
pub fn decode_trade(response: &Response, cache: ExTradeCache) -> Result<ExPage<ExTradeTick>> {
    decode_trades(body(response, TYPE_EX_TRADE)?, cache.market)
}

/// Decodes historical trades (same 16-byte header/records as current trades).
pub fn decode_hist_trade(response: &Response, cache: ExTradeCache) -> Result<ExPage<ExTradeTick>> {
    decode_trades(body(response, TYPE_EX_HIST_TRADE)?, cache.market)
}

fn decode_trades(data: &[u8], market: u8) -> Result<ExPage<ExTradeTick>> {
    records::<_, 16>(data, 16, |raw| {
        let mut r = Reader::new(&raw);
        let minutes = r.u16()?;
        let price_raw = r.u32()?;
        let volume = r.u32()?;
        let zeng_cang = r.u32()? as i32;
        let nature = r.u16()?;
        let second = nature % 10000;
        let (direction, nature_name) = trade_nature(market, nature, volume, zeng_cang);
        Ok(ExTradeTick {
            market,
            minutes,
            hour: minutes / 60,
            minute: minutes % 60,
            second: if second > 59 { 0 } else { second },
            price_raw,
            volume,
            zeng_cang,
            nature,
            nature_name,
            direction,
            raw,
        })
    })
}

/// Decodes range bars after the 14-byte header, always using packed time.
pub fn decode_bars_range(response: &Response) -> Result<ExPage<ExRangeKline>> {
    records::<_, 32>(body(response, TYPE_EX_BARS_RANGE)?, 14, |raw| {
        let mut r = Reader::new(&raw);
        let time = decode_bar_time(r.array()?, 7)?;
        let open = r.price()?;
        let high = r.price()?;
        let low = r.price()?;
        let close = r.price()?;
        let position = r.u32()?;
        let trade = r.u32()?;
        let settlement_price = r.price()?;
        Ok(ExRangeKline {
            time,
            open,
            high,
            low,
            close,
            position,
            trade,
            settlement_price,
            raw,
        })
    })
}

fn body(response: &Response, expected: u16) -> Result<&[u8]> {
    if response.r#type != expected {
        return Err(Error::InvalidFrame(format!(
            "ExHq response type {:#06x}, expected {expected:#06x}",
            response.r#type
        )));
    }
    Ok(&response.data)
}

fn records<T, const N: usize>(
    data: &[u8],
    header_length: usize,
    mut decode: impl FnMut([u8; N]) -> Result<T>,
) -> Result<ExPage<T>> {
    let mut r = Reader::new(data);
    let header = r.take(header_length)?;
    let declared_count = u16::from_le_bytes([header[header_length - 2], header[header_length - 1]]);
    // Validate the entire counted region *before* allocating from an untrusted count.
    let count = usize::from(declared_count);
    if count > r.rest().len() / N {
        return Err(Error::InvalidData(format!(
            "truncated ExHq page: {count} records of {N} bytes, {} bytes available",
            r.rest().len()
        )));
    }
    let mut items = Vec::with_capacity(count);
    for _ in 0..count {
        items.push(decode(r.array()?)?);
    }
    Ok(ExPage {
        header: header.to_vec(),
        declared_count,
        items,
        trailing: r.rest().to_vec(),
    })
}

fn gbk(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(bytes.len());
    // Replacement decoding mirrors the Go decoder; raw bytes remain available.
    GBK.decode_without_bom_handling(&bytes[..end])
        .0
        .into_owned()
}

fn read_depth(r: &mut Reader<'_>) -> Result<ExDepth> {
    let mut depth = ExDepth::default();
    for value in &mut depth.bid {
        *value = Some(r.price()?);
    }
    for value in &mut depth.bid_volume {
        *value = Some(r.u32()?);
    }
    for value in &mut depth.ask {
        *value = Some(r.price()?);
    }
    for value in &mut depth.ask_volume {
        *value = Some(r.u32()?);
    }
    Ok(depth)
}

fn decode_bar_time(raw: [u8; 4], category: u8) -> Result<DateTime<FixedOffset>> {
    let (year, month, day, hour, minute) = if matches!(category, 0..=3 | 7 | 8) {
        let date = u32::from(u16::from_le_bytes([raw[0], raw[1]]));
        let minutes = u32::from(u16::from_le_bytes([raw[2], raw[3]]));
        (
            date / 2048 + 2004,
            date % 2048 / 100,
            date % 2048 % 100,
            minutes / 60,
            minutes % 60,
        )
    } else {
        let date = u32::from_le_bytes(raw);
        (date / 10000, date % 10000 / 100, date % 100, 15, 0)
    };
    market_timezone()
        .with_ymd_and_hms(year as i32, month, day, hour, minute, 0)
        .single()
        .ok_or_else(|| {
            Error::InvalidData(format!(
                "invalid ExHq bar time {raw:02x?} for category {category}"
            ))
        })
}

fn candle(
    time: DateTime<FixedOffset>,
    open: Price,
    high: Price,
    low: Price,
    close: Price,
    volume: i64,
    amount: Price,
) -> Kline {
    let mut kline = Kline::new(time);
    kline.open = open;
    kline.high = high;
    kline.low = low;
    kline.close = close;
    kline.volume = volume;
    kline.amount = amount;
    kline
}

fn trade_nature(market: u8, nature: u16, volume: u32, change: i32) -> (i8, &'static str) {
    if matches!(market, 31 | 48) {
        return match nature {
            0 => (1, "B"),
            256 => (-1, "S"),
            _ => (0, ""),
        };
    }
    // Preserve Go's explicit uint32 -> int32 volume cast, including high-bit values.
    // Widen the comparison to avoid negating i32::MIN in Rust debug builds.
    let volume = i64::from(volume as i32);
    let change = i64::from(change);
    match nature / 10000 {
        0 => (
            1,
            if change > 0 {
                if volume == change {
                    "双开"
                } else {
                    "多开"
                }
            } else if change == 0 {
                "多换"
            } else if volume == -change {
                "双平"
            } else {
                "空平"
            },
        ),
        1 => (
            -1,
            if change > 0 {
                if volume == change {
                    "双开"
                } else {
                    "空开"
                }
            } else if change == 0 {
                "空换"
            } else if volume == -change {
                "双平"
            } else {
                "多平"
            },
        ),
        _ => (
            0,
            if change > 0 {
                if volume == change {
                    "双开"
                } else {
                    "开仓"
                }
            } else if change < 0 {
                if volume == -change {
                    "双平"
                } else {
                    "平仓"
                }
            } else {
                "换手"
            },
        ),
    }
}

/// Bounds-checked little-endian reader. No unchecked indexing of wire slices.
struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    fn new(rest: &'a [u8]) -> Self {
        Self { rest }
    }

    fn rest(&self) -> &'a [u8] {
        self.rest
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8]> {
        if length > self.rest.len() {
            return Err(Error::InvalidData(format!(
                "truncated ExHq data: need {length} bytes, have {}",
                self.rest.len()
            )));
        }
        let (head, tail) = self.rest.split_at(length);
        self.rest = tail;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut array = [0; N];
        array.copy_from_slice(self.take(N)?);
        Ok(array)
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.array()?))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }
    fn price(&mut self) -> Result<Price> {
        Price::try_from_yuan(f64::from(f32::from_bits(self.u32()?)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(kind: u16, data: Vec<u8>) -> Response {
        Response {
            prefix: super::super::RESPONSE_PREFIX,
            control: 0,
            msg_id: 0,
            unknown: 0,
            r#type: kind,
            zip_length: data.len() as u16,
            raw_length: data.len() as u16,
            data,
        }
    }

    fn floats(bytes: &mut [u8], offset: usize, values: &[f32]) {
        for (index, value) in values.iter().enumerate() {
            let start = offset + index * 4;
            bytes[start..start + 4].copy_from_slice(&value.to_le_bytes());
        }
    }

    #[test]
    fn frame_builders_keep_exhq_prefix_types_controls_and_wire_fields() {
        let setup = frame_setup();
        assert_eq!(setup.prefix, EX_PREFIX);
        assert_eq!(setup.control, 1);
        assert_eq!(setup.r#type, TYPE_EX_SETUP);
        assert_eq!(setup.data.len(), 80);
        assert_eq!(
            &setup.data[..8],
            &[0x1f, 0x32, 0xc6, 0xe5, 0xd5, 0x3d, 0xfb, 0x41]
        );

        assert_eq!(frame_markets().r#type, TYPE_EX_MARKETS);
        assert_eq!(frame_count().r#type, TYPE_EX_COUNT);
        assert_eq!(
            frame_instrument(0x1234_5678, 0x9abc).data,
            [0x78, 0x56, 0x34, 0x12, 0xbc, 0x9a]
        );
        assert_eq!(
            frame_quote(31, "HSI").unwrap().data,
            [31, b'H', b'S', b'I', 0, 0, 0, 0, 0, 0]
        );
        assert!(frame_quote(1, "1234567890").is_err());
        assert!(frame_minute(1, "bad\0code").is_err());

        let quotes = frame_quote_list(48, 7, 9);
        assert_eq!((quotes.r#type, quotes.control), (TYPE_EX_QUOTE_LIST, 2));
        assert_eq!(quotes.data, [48, 0, 0, 7, 0, 9, 0, 1, 0]);
        assert_eq!(
            frame_bars(8, 2, "X", 0x1234, 0x5678).unwrap().data,
            [2, b'X', 0, 0, 0, 0, 0, 0, 0, 0, 8, 0, 1, 0, 0x34, 0x12, 0, 0, 0x78, 0x56]
        );
        assert_eq!(
            frame_hist_minute(31, "HSI", 20250102).unwrap().data,
            [0xf6, 0xfd, 0x34, 0x01, 31, b'H', b'S', b'I', 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            frame_trade(31, "HSI", 3, 4).unwrap().data,
            [31, b'H', b'S', b'I', 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 4, 0]
        );
        assert_eq!(
            frame_hist_trade(31, "HSI", 20250102, 3, 4)
                .unwrap()
                .data
                .len(),
            20
        );
        assert_eq!(
            frame_bars_range(31, "HSI", 20250102, 20250103)
                .unwrap()
                .data
                .len(),
            20
        );
    }

    #[test]
    fn decoders_preserve_unknown_envelopes_and_check_response_types() {
        assert_eq!(
            decode_setup(&response(TYPE_EX_SETUP, vec![1, 2, 3]))
                .unwrap()
                .raw,
            [1, 2, 3]
        );
        let mut count_data = vec![0xaa; 19];
        count_data.extend_from_slice(&0x1234_5678u32.to_le_bytes());
        count_data.push(0xee);
        let count = decode_count(&response(TYPE_EX_COUNT, count_data)).unwrap();
        assert_eq!(count.count, 0x1234_5678);
        assert_eq!(count.unknown, [0xaa; 19]);
        assert_eq!(count.trailing, [0xee]);
        assert!(decode_count(&response(TYPE_EX_COUNT, vec![0; 22])).is_err());
        assert!(matches!(
            decode_setup(&response(TYPE_EX_COUNT, vec![])),
            Err(Error::InvalidFrame(_))
        ));
    }

    #[test]
    fn markets_and_instruments_decode_gbk_and_preserve_record_bytes() {
        let mut market_data = vec![1, 0];
        let mut market = [0u8; 64];
        market[0] = 3;
        market[1..3].copy_from_slice(&[0xbb, 0xa6]); // GBK 沪
        market[33] = 48;
        market[34..36].copy_from_slice(b"HK");
        market[63] = 0xee;
        market_data.extend_from_slice(&market);
        let markets = decode_markets(&response(TYPE_EX_MARKETS, market_data)).unwrap();
        assert_eq!(markets.declared_count, 1);
        assert_eq!(markets.items[0].name, "沪");
        assert_eq!(markets.items[0].market, 48);
        assert_eq!(markets.items[0].short_name, "HK");
        assert_eq!(markets.items[0].raw, market);

        let mut instrument_data = vec![0; 6];
        instrument_data[4..6].copy_from_slice(&1u16.to_le_bytes());
        let mut instrument = [0u8; 64];
        instrument[0] = 3;
        instrument[1] = 48;
        instrument[5..8].copy_from_slice(b"HSI");
        instrument[14..18].copy_from_slice(b"Hang");
        instrument[31..36].copy_from_slice(b"index");
        instrument[63] = 0xfe;
        instrument_data.extend_from_slice(&instrument);
        let instruments =
            decode_instrument(&response(TYPE_EX_INSTRUMENT, instrument_data)).unwrap();
        assert_eq!(instruments.items[0].code, "HSI");
        assert_eq!(instruments.items[0].name, "Hang");
        assert_eq!(instruments.items[0].desc, "index");
        assert_eq!(instruments.items[0].raw, instrument);
    }

    #[test]
    fn single_quote_decodes_floats_and_keeps_unknown_words() {
        let mut data = vec![0; 151];
        data[0] = 31;
        data[1..4].copy_from_slice(b"HSI");
        data[10..14].copy_from_slice(&0xdead_beefu32.to_le_bytes());
        floats(&mut data, 14, &[1.0, 2.0, 3.0, 0.5, 4.0]);
        data[34..38].copy_from_slice(&10u32.to_le_bytes());
        data[38..42].copy_from_slice(&0xcafe_babeu32.to_le_bytes());
        data[42..46].copy_from_slice(&11u32.to_le_bytes());
        data[46..50].copy_from_slice(&12u32.to_le_bytes());
        data[50..54].copy_from_slice(&0xabcd_1234u32.to_le_bytes());
        data[54..58].copy_from_slice(&13u32.to_le_bytes());
        data[58..62].copy_from_slice(&14u32.to_le_bytes());
        data[62..66].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        data[66..70].copy_from_slice(&15u32.to_le_bytes());
        floats(&mut data, 70, &[5.0, 4.0, 3.0, 2.0, 1.0]);
        data[146..150].copy_from_slice(&1u32.to_le_bytes());
        data[150] = 0xaa;
        let quote = decode_quote(&response(TYPE_EX_QUOTE, data)).unwrap();
        assert_eq!((quote.market, quote.code.as_str()), (31, "HSI"));
        assert_eq!(quote.pre_close, Price(1000));
        assert_eq!(quote.price, Price(4000));
        assert_eq!(quote.kai_cang, 10);
        assert_eq!(quote.open_interest, 15);
        assert_eq!(quote.depth.bid[0], Some(Price(5000)));
        assert_eq!(quote.depth.ask_volume[4], Some(1));
        assert_eq!(&quote.raw[10..14], &0xdead_beefu32.to_le_bytes());
        assert_eq!(quote.trailing, [0xaa]);
        assert!(decode_quote(&response(TYPE_EX_QUOTE, vec![0; 149])).is_err());
    }

    #[test]
    fn quote_list_retains_category_dependent_hk_and_futures_shapes() {
        let mut data = vec![0; 2 + 300];
        data[..2].copy_from_slice(&1u16.to_le_bytes());
        data[2] = 48;
        data[3..6].copy_from_slice(b"HSI");
        let base = 12;
        floats(&mut data, base + 4, &[1.0, 2.0, 3.0, 0.5, 4.0]);
        data[base + 32..base + 36].copy_from_slice(&123u32.to_le_bytes());
        floats(&mut data, base + 40, &[9.5]);
        data[base + 52..base + 56].copy_from_slice(&44u32.to_le_bytes());
        data[base + 56..base + 60].copy_from_slice(&55u32.to_le_bytes());
        floats(&mut data, base + 60, &[4.5, 4.4, 4.3, 4.2, 4.1]);
        let hk = decode_quote_list(
            &response(TYPE_EX_QUOTE_LIST, data.clone()),
            ExQuoteListCache { category: 2 },
        )
        .unwrap();
        assert_eq!(hk.items[0].total_volume, 123);
        assert_eq!(hk.items[0].amount, Price(9500));
        assert_eq!(hk.items[0].inner, 44);
        assert_eq!(hk.items[0].open_interest, None);
        assert_eq!(hk.items[0].depth.bid[0], Some(Price(4500)));

        data.fill(0);
        data[..2].copy_from_slice(&1u16.to_le_bytes());
        data[2] = 3;
        floats(&mut data, base + 4, &[1.0, 2.0, 3.0, 0.5, 4.0]);
        floats(&mut data, base + 60, &[8.5]);
        data[base + 80..base + 84].copy_from_slice(&88u32.to_le_bytes());
        let futures = decode_quote_list(
            &response(TYPE_EX_QUOTE_LIST, data),
            ExQuoteListCache { category: 3 },
        )
        .unwrap();
        assert_eq!(futures.items[0].open_interest, Some(0));
        assert_eq!(futures.items[0].depth.ask[0], Some(Price(8500)));
        assert_eq!(futures.items[0].depth.ask_volume[0], Some(88));
        assert!(matches!(
            decode_quote_list(
                &response(TYPE_EX_QUOTE_LIST, vec![0, 0]),
                ExQuoteListCache { category: 9 }
            ),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn bars_use_request_category_and_market_timezone() {
        let packed_date = 20u16 * 2048 + 6 * 100 + 15;
        let packed_time = 13u16 * 60 + 30;
        let mut data = vec![0; 20 + 32];
        data[18..20].copy_from_slice(&1u16.to_le_bytes());
        data[20..22].copy_from_slice(&packed_date.to_le_bytes());
        data[22..24].copy_from_slice(&packed_time.to_le_bytes());
        floats(&mut data, 24, &[1.0, 2.0, 0.5, 1.5]);
        data[40..44].copy_from_slice(&2.5f32.to_le_bytes());
        data[44..48].copy_from_slice(&9u32.to_le_bytes());
        data[48..52].copy_from_slice(&3.0f32.to_le_bytes());
        let bars = decode_bars(&response(TYPE_EX_BARS, data), ExBarsCache { category: 7 }).unwrap();
        let bar = &bars.items[0];
        assert_eq!(
            bar.time.format("%Y-%m-%d %H:%M %:z").to_string(),
            "2024-06-15 13:30 +08:00"
        );
        assert_eq!(bar.amount_raw, 2.5);
        assert_eq!(bar.position, 2.5f32.to_bits());
        assert_eq!(bar.trade, 9);
        let kline = bar.to_kline(7, Price(123));
        assert_eq!(
            (kline.volume, kline.amount, kline.close),
            (7, Price(123), Price(1500))
        );
    }

    #[test]
    fn minutes_and_trades_keep_raw_clock_units_and_market_context() {
        let mut minute_data = vec![0; 12 + 18];
        minute_data[10..12].copy_from_slice(&1u16.to_le_bytes());
        minute_data[12..14].copy_from_slice(&1500u16.to_le_bytes());
        minute_data[14..18].copy_from_slice(&1.25f32.to_le_bytes());
        minute_data[18..22].copy_from_slice(&1.5f32.to_le_bytes());
        minute_data[22..26].copy_from_slice(&20u32.to_le_bytes());
        minute_data[26..30].copy_from_slice(&30u32.to_le_bytes());
        let minute = decode_minute(&response(TYPE_EX_MINUTE, minute_data)).unwrap();
        assert_eq!((minute.items[0].hour, minute.items[0].minute), (25, 0));
        assert_eq!(minute.items[0].price, Price(1250));

        let mut trade_data = vec![0; 16 + 16];
        trade_data[14..16].copy_from_slice(&1u16.to_le_bytes());
        trade_data[16..18].copy_from_slice(&600u16.to_le_bytes());
        trade_data[18..22].copy_from_slice(&0xdead_beefu32.to_le_bytes());
        trade_data[22..26].copy_from_slice(&7u32.to_le_bytes());
        trade_data[26..30].copy_from_slice(&(-7i32).to_le_bytes());
        trade_data[30..32].copy_from_slice(&256u16.to_le_bytes());
        let hk = decode_trade(
            &response(TYPE_EX_TRADE, trade_data.clone()),
            ExTradeCache { market: 31 },
        )
        .unwrap();
        assert_eq!(hk.items[0].price_raw, 0xdead_beef);
        assert_eq!((hk.items[0].direction, hk.items[0].nature_name), (-1, "S"));
        let futures = decode_hist_trade(
            &response(TYPE_EX_HIST_TRADE, trade_data),
            ExTradeCache { market: 1 },
        )
        .unwrap();
        assert_eq!(futures.items[0].nature, 256);
        assert_eq!(futures.items[0].nature_name, "双平");
    }

    #[test]
    fn counted_pages_reject_truncation_and_preserve_trailing_bytes() {
        let mut short = vec![0; 12];
        short[10..12].copy_from_slice(&1u16.to_le_bytes());
        assert!(decode_minute(&response(TYPE_EX_MINUTE, short)).is_err());

        let mut empty = vec![0; 12];
        empty[10..12].copy_from_slice(&0u16.to_le_bytes());
        empty.extend_from_slice(&[0xde, 0xad]);
        let page = decode_minute(&response(TYPE_EX_MINUTE, empty)).unwrap();
        assert_eq!(page.declared_count, 0);
        assert_eq!(page.trailing, [0xde, 0xad]);
        assert!(decode_instrument(&response(TYPE_EX_INSTRUMENT, vec![0; 5])).is_err());
    }
}
