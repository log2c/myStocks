//! Binary codecs ported from gotdx (MIT, Copyright (c) 2026 bense).
//! See the crate LICENSE for source attribution and the complete license.
use std::{collections::BTreeMap, io::Read};

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime};
use encoding_rs::GBK;
use flate2::read::ZlibDecoder;

use crate::{Error, Result, dto::*};

pub const QUOTES: u16 = 0x122b;
pub const TIMELINE: u16 = 0x123e;
pub const KLINES: u16 = 0x122e;
pub const BOARD_LIST: u16 = 0x1231;
pub const BOARD_MEMBERS: u16 = 0x122c;
pub const SECURITY_COUNT: u16 = 0x044e;
pub const SECURITY_LIST: u16 = 0x044d;
pub const EXTENDED_COUNT: u16 = 0x23f0;
pub const EXTENDED_CATEGORIES: u16 = 0x23f4;
pub const EXTENDED_LIST: u16 = 0x23f5;
pub const EXTENDED_LOGIN: u16 = 0x2454;
pub const HEARTBEAT: u16 = 0x0004;
pub const HELLO: u16 = 0x000d;
pub const PUSH: u16 = 0x0547;
pub const RESPONSE_HEADER_SIZE: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestStyle {
    Mac,
    Standard,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub style: RequestStyle,
    pub method: u16,
    pub payload: Vec<u8>,
}
impl Request {
    pub fn mac(method: u16, payload: Vec<u8>) -> Self {
        Self {
            style: RequestStyle::Mac,
            method,
            payload,
        }
    }
    pub fn standard(method: u16, payload: Vec<u8>) -> Self {
        Self {
            style: RequestStyle::Standard,
            method,
            payload,
        }
    }
    pub fn encode(&self, sequence: u32) -> Result<Vec<u8>> {
        let length = self
            .payload
            .len()
            .checked_add(2)
            .and_then(|v| u16::try_from(v).ok())
            .ok_or_else(|| Error::InvalidRequest("request is too large".into()))?;
        let mut frame = Vec::with_capacity(self.payload.len() + 12);
        frame.push(if self.style == RequestStyle::Mac {
            0x01
        } else {
            0x0c
        });
        frame.extend_from_slice(
            &if self.style == RequestStyle::Mac {
                0
            } else {
                sequence
            }
            .to_le_bytes(),
        );
        frame.push(0x01);
        frame.extend_from_slice(&length.to_le_bytes());
        frame.extend_from_slice(&length.to_le_bytes());
        frame.extend_from_slice(&self.method.to_le_bytes());
        frame.extend_from_slice(&self.payload);
        Ok(frame)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseFrame {
    pub sequence: u32,
    pub method: u16,
    pub body: Vec<u8>,
}

/// Incremental assembly retains partial headers and bodies across refresh timers.
#[derive(Debug)]
pub struct FrameDecoder {
    buffer: Vec<u8>,
    max_response_bytes: usize,
}
impl FrameDecoder {
    pub fn new(max_response_bytes: usize) -> Self {
        Self {
            buffer: Vec::new(),
            max_response_bytes,
        }
    }
    pub fn feed(&mut self, data: &[u8]) -> Result<()> {
        // One read can contain several frames; cap pending data without requiring alignment.
        if self.buffer.len().saturating_add(data.len())
            > self
                .max_response_bytes
                .saturating_mul(2)
                .saturating_add(65536)
        {
            return Err(Error::protocol(
                0,
                0,
                "pending frame buffer exceeds its bound",
            ));
        }
        self.buffer.extend_from_slice(data);
        Ok(())
    }
    pub fn pending_len(&self) -> usize {
        self.buffer.len()
    }
    pub fn next_frame(&mut self) -> Result<Option<ResponseFrame>> {
        if self.buffer.len() < RESPONSE_HEADER_SIZE {
            return Ok(None);
        }
        let h = &self.buffer[..RESPONSE_HEADER_SIZE];
        let sequence = u32::from_le_bytes(h[5..9].try_into().unwrap());
        let method = u16::from_le_bytes(h[10..12].try_into().unwrap());
        let compressed = u16::from_le_bytes(h[12..14].try_into().unwrap()) as usize;
        let uncompressed = u16::from_le_bytes(h[14..16].try_into().unwrap()) as usize;
        if compressed > self.max_response_bytes || uncompressed > self.max_response_bytes {
            return Err(Error::protocol(
                method,
                12,
                "response exceeds configured size bound",
            ));
        }
        let end = RESPONSE_HEADER_SIZE + compressed;
        if self.buffer.len() < end {
            return Ok(None);
        }
        let payload = &self.buffer[RESPONSE_HEADER_SIZE..end];
        let body = if compressed == uncompressed {
            payload.to_vec()
        } else {
            let mut decoder = ZlibDecoder::new(payload).take(self.max_response_bytes as u64 + 1);
            let mut output = Vec::with_capacity(uncompressed);
            decoder.read_to_end(&mut output).map_err(|_| {
                Error::protocol(method, RESPONSE_HEADER_SIZE, "invalid zlib response")
            })?;
            if output.len() > self.max_response_bytes || output.len() != uncompressed {
                return Err(Error::protocol(
                    method,
                    RESPONSE_HEADER_SIZE,
                    "decompressed length does not match header",
                ));
            }
            output
        };
        self.buffer.drain(..end);
        Ok(Some(ResponseFrame {
            sequence,
            method,
            body,
        }))
    }
}

pub(crate) struct Reader<'a> {
    method: u16,
    data: &'a [u8],
    position: usize,
}
impl<'a> Reader<'a> {
    pub fn new(method: u16, data: &'a [u8]) -> Self {
        Self {
            method,
            data,
            position: 0,
        }
    }
    pub fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let end = self
            .position
            .checked_add(count)
            .ok_or_else(|| Error::protocol(self.method, self.position, "length overflow"))?;
        let out = self
            .data
            .get(self.position..end)
            .ok_or_else(|| Error::protocol(self.method, self.position, "truncated response"))?;
        self.position = end;
        Ok(out)
    }
    pub fn skip(&mut self, count: usize) -> Result<()> {
        self.take(count).map(|_| ())
    }
    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    pub fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    pub fn float(&mut self) -> Result<Option<f64>> {
        Ok(finite(f32::from_bits(self.u32()?) as f64))
    }
    pub fn text(&mut self, size: usize) -> Result<String> {
        Ok(decode_text(self.take(size)?))
    }
    pub fn remaining(&self) -> usize {
        self.data.len() - self.position
    }
}
pub(crate) fn finite(value: f64) -> Option<f64> {
    value.is_finite().then_some(value)
}
pub(crate) fn decode_text(data: &[u8]) -> String {
    let end = data.iter().position(|v| *v == 0).unwrap_or(data.len());
    let bytes = &data[..end];
    if let Ok(value) = std::str::from_utf8(bytes) {
        value.trim_end().to_owned()
    } else {
        GBK.decode_without_bom_handling(bytes)
            .0
            .trim_end()
            .to_owned()
    }
}
fn put_code(out: &mut Vec<u8>, code: &str, width: usize) -> Result<()> {
    if code.len() > width || !code.is_ascii() {
        return Err(Error::InvalidRequest(
            "symbol exceeds wire field size".into(),
        ));
    }
    out.extend_from_slice(code.as_bytes());
    out.resize(out.len() + width - code.len(), 0);
    Ok(())
}
pub(crate) fn date(raw: u32) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt((raw / 10000) as i32, raw / 100 % 100, raw % 100)
}
pub(crate) fn date_time(raw_date: u32, raw_clock: u32) -> Option<NaiveDateTime> {
    date(raw_date)?.and_hms_opt(raw_clock / 10000, raw_clock / 100 % 100, raw_clock % 100)
}

pub fn quote_request(symbols: &[Symbol], bitmap: FieldBitmap) -> Result<Request> {
    if symbols.is_empty() || symbols.len() > 80 {
        return Err(Error::InvalidRequest(
            "quote page must contain 1..=80 symbols".into(),
        ));
    }
    let family = symbols[0].family;
    let mut payload = bitmap.0.to_vec();
    payload.extend_from_slice(&(symbols.len() as u16).to_le_bytes());
    for symbol in symbols {
        symbol.validate()?;
        if symbol.family != family {
            return Err(Error::InvalidRequest(
                "quote page cannot mix market families".into(),
            ));
        }
        payload.extend_from_slice(&symbol.market.to_le_bytes());
        put_code(&mut payload, &symbol.code, 22)?;
    }
    Ok(Request::mac(QUOTES, payload))
}
fn raw_value(bit: u8, bytes: [u8; 4]) -> RawValue {
    let value = u32::from_le_bytes(bytes);
    match bit {
        5
        | 8
        | 9
        | 19
        | 20
        | 21
        | 24
        | 25
        | 26
        | 28
        | 30
        | 31
        | 34
        | 35
        | 43
        | 44
        | 50..=52
        | 58
        | 62
        | 63
        | 74
        | 75
        | 89
        | 93..=95
        | 134..=139 => RawValue::Unsigned(value),
        22 | 46 | 88 | 92 | 140 | 141 => RawValue::Signed(value as i32),
        0..=95 | 102..=120 | 122 | 123 | 125 | 128..=133 | 142..=150 => {
            RawValue::Float(finite(f32::from_bits(value) as f64))
        }
        _ => RawValue::Unknown(bytes),
    }
}
pub fn parse_quotes(family: MarketFamily, method: u16, data: &[u8]) -> Result<RawQuotePage> {
    let mut r = Reader::new(method, data);
    let bitmap = FieldBitmap(r.take(20)?.try_into().unwrap());
    let total = r.u32()?;
    let count = r.u16()? as usize;
    let bits: Vec<_> = bitmap.bits().collect();
    let row_length = 68 + bits.len() * 4;
    if count > r.remaining() / row_length {
        return Err(Error::protocol(
            method,
            26,
            "quote count exceeds body length",
        ));
    }
    let mut items = Vec::with_capacity(count);
    for _ in 0..count {
        let market = r.u16()?;
        let code = r.text(22)?;
        let name = r.text(44)?;
        let symbol = Symbol::new(family, market, code)
            .map_err(|_| Error::protocol(method, r.position - 68, "invalid response symbol"))?;
        let mut fields = BTreeMap::new();
        for bit in &bits {
            fields.insert(*bit, raw_value(*bit, r.take(4)?.try_into().unwrap()));
        }
        items.push(RawQuote {
            symbol,
            name,
            fields,
        });
    }
    Ok(RawQuotePage {
        bitmap,
        total,
        items,
    })
}

pub fn timeline_request(symbol: &Symbol, query: TimelineRequest) -> Result<Request> {
    symbol.validate()?;
    if query.days == 0 || query.days > 5 {
        return Err(Error::InvalidRequest("timeline days must be 1..=5".into()));
    }
    if query.date != 0 && date(query.date).is_none() {
        return Err(Error::InvalidRequest("invalid timeline date".into()));
    }
    let mut payload = symbol.market.to_le_bytes().to_vec();
    put_code(&mut payload, &symbol.code, 22)?;
    payload.extend_from_slice(&query.date.to_le_bytes());
    payload.extend_from_slice(&query.days.to_le_bytes());
    payload.extend_from_slice(&1u16.to_le_bytes());
    payload.extend_from_slice(&[0; 6]);
    Ok(Request::mac(TIMELINE, payload))
}
pub fn parse_timeline(family: MarketFamily, data: &[u8]) -> Result<RawTimeline> {
    let mut r = Reader::new(TIMELINE, data);
    let market = r.u16()?;
    let code = r.text(22)?;
    let symbol = Symbol::new(family, market, code)
        .map_err(|_| Error::protocol(TIMELINE, 0, "invalid response symbol"))?;
    let mut dates = [None; 5];
    for value in &mut dates {
        *value = date(r.u32()?);
    }
    let mut closes = [None; 5];
    for value in &mut closes {
        *value = r.float()?;
    }
    let count = r.u16()? as usize;
    if count > 5 {
        return Err(Error::protocol(
            TIMELINE,
            64,
            "more than five timeline sessions",
        ));
    }
    r.skip(1)?;
    let page_size = r.u16()?;
    let total = r.u16()?;
    if total as usize > r.remaining() / 14 {
        return Err(Error::protocol(
            TIMELINE,
            71,
            "tick count exceeds body length",
        ));
    }
    let mut days: Vec<_> = (0..count)
        .map(|i| RawTimelineDay {
            date: dates[i],
            previous_close: closes[i],
            ticks: Vec::new(),
        })
        .collect();
    let mut day_index = 0;
    let mut last_minute = None;
    for _ in 0..total {
        let minute = r.u16()?;
        if last_minute.is_some_and(|last| {
            crate::calendar::timeline_minute_position(&symbol, minute)
                < crate::calendar::timeline_minute_position(&symbol, last)
                || minute == last
        }) && day_index + 1 < count
        {
            day_index += 1;
        }
        let tick = RawTick {
            minute,
            time: NaiveTime::from_hms_opt((minute / 60) as u32 % 24, (minute % 60) as u32, 0),
            price: r.float()?,
            average: r.float()?,
            volume: r.u32()?,
        };
        if let Some(day) = days.get_mut(day_index) {
            day.ticks.push(tick);
        } else {
            return Err(Error::protocol(
                TIMELINE,
                64,
                "ticks present without a session",
            ));
        }
        last_minute = Some(minute);
    }
    let snapshot = parse_snapshot(&mut r)?;
    Ok(RawTimeline {
        symbol,
        page_size,
        total,
        days,
        snapshot,
    })
}
fn parse_snapshot(r: &mut Reader<'_>) -> Result<Option<RawSnapshot>> {
    if r.remaining() < 120 {
        return Ok(None);
    }
    let name = r.text(44)?;
    let decimals = r.u8()?;
    let category = r.u16()?;
    let volume_unit = r.float()?;
    r.skip(5)?;
    let updated_at = date_time(r.u32()?, r.u32()?);
    let previous_close = r.float()?;
    let open = r.float()?;
    let high = r.float()?;
    let low = r.float()?;
    let close = r.float()?;
    r.skip(4)?;
    let volume = r.u32()?;
    let amount = r.float()?;
    r.skip(12)?;
    let turnover = r.float()?;
    let average = r.float()?;
    let industry = r.u32()?;
    Ok(Some(RawSnapshot {
        name,
        decimals,
        category,
        volume_unit,
        updated_at,
        previous_close,
        open,
        high,
        low,
        close,
        volume,
        amount,
        turnover,
        average,
        industry,
    }))
}

pub fn kline_request(symbol: &Symbol, query: KlineRequest) -> Result<Request> {
    symbol.validate()?;
    if query.count == 0 || query.count > 700 {
        return Err(Error::InvalidRequest(
            "K-line page must request 1..=700 bars".into(),
        ));
    }
    let mut payload = symbol.market.to_le_bytes().to_vec();
    put_code(&mut payload, &symbol.code, 22)?;
    payload.extend_from_slice(&(query.period as u16).to_le_bytes());
    payload.extend_from_slice(&1u16.to_le_bytes());
    payload.extend_from_slice(&query.start.to_le_bytes());
    // The leading bar supplies the real previous close for the first requested bar.
    payload.extend_from_slice(&((query.count + 1) as u16).to_le_bytes());
    payload.extend_from_slice(&(query.adjustment as u16).to_le_bytes());
    payload.extend_from_slice(&[1, 1, 0, 1, 0, 0, 0, 0, 0, 0]);
    Ok(Request::mac(KLINES, payload))
}
pub fn parse_klines(family: MarketFamily, data: &[u8]) -> Result<RawKlines> {
    let mut r = Reader::new(KLINES, data);
    let market = r.u16()?;
    let code = r.text(22)?;
    let symbol = Symbol::new(family, market, code)
        .map_err(|_| Error::protocol(KLINES, 0, "invalid response symbol"))?;
    let period = r.u8()?;
    r.skip(2)?;
    let count = r.u16()? as usize;
    let start = r.u32()?;
    if count > r.remaining() / 36 {
        return Err(Error::protocol(KLINES, 33, "bar count exceeds body length"));
    }
    let mut bars = Vec::with_capacity(count.saturating_sub(1));
    let mut previous_close = None;
    for i in 0..count {
        let raw_date = r.u32()?;
        let seconds = r.u32()?;
        let time = date(raw_date).and_then(|d| {
            if seconds < 86400 {
                d.and_hms_opt(seconds / 3600, seconds / 60 % 60, seconds % 60)
            } else {
                None
            }
        });
        let bar = RawBar {
            date: raw_date,
            seconds,
            time,
            open: r.float()?,
            high: r.float()?,
            low: r.float()?,
            close: r.float()?,
            amount: r.float()?,
            volume: r.float()?,
            float_shares: r.float()?,
            previous_close,
        };
        previous_close = bar.close.filter(|v| *v > 0.0);
        if i > 0 {
            bars.push(bar);
        }
    }
    let snapshot = parse_snapshot(&mut r)?;
    Ok(RawKlines {
        symbol,
        period,
        start,
        bars,
        snapshot,
    })
}

pub fn board_list_request(kind: BoardKind, start: u16, count: u16) -> Result<Request> {
    if count == 0 || count > 150 {
        return Err(Error::InvalidRequest(
            "board page size must be 1..=150".into(),
        ));
    }
    let mut payload = count.to_le_bytes().to_vec();
    payload.extend_from_slice(&(kind as u16).to_le_bytes());
    payload.extend_from_slice(&[0, 1]);
    payload.extend_from_slice(&start.to_le_bytes());
    payload.extend_from_slice(&1u16.to_le_bytes());
    payload.extend_from_slice(&[0; 8]);
    Ok(Request::mac(BOARD_LIST, payload))
}
pub fn parse_board_list(family: MarketFamily, data: &[u8]) -> Result<BoardPage> {
    let mut r = Reader::new(BOARD_LIST, data);
    let all = r.u16()? as usize;
    let total = r.u16()?;
    let count = if all < 2 { all } else { all / 2 };
    if count > r.remaining() / 160 {
        return Err(Error::protocol(
            BOARD_LIST,
            4,
            "board count exceeds body length",
        ));
    }
    let mut items = Vec::with_capacity(count);
    for _ in 0..count {
        let market = r.u16()?;
        let code = r.text(22)?;
        let name = r.text(44)?;
        let price = r.float()?;
        let rise_speed = r.float()?;
        let previous_close = r.float()?;
        let leader_market = r.u16()?;
        let leader_code = r.text(22)?;
        let leader_name = r.text(44)?;
        let leader_price = r.float()?;
        let leader_speed = r.float()?;
        let leader_pre = r.float()?;
        let symbol = Symbol::new(family, market, code)
            .map_err(|_| Error::protocol(BOARD_LIST, r.position - 160, "invalid board symbol"))?;
        let leader = if leader_code.is_empty() {
            None
        } else {
            let leader_symbol = Symbol::new(family, leader_market, leader_code).map_err(|_| {
                Error::protocol(BOARD_LIST, r.position - 80, "invalid board leader")
            })?;
            Some(RawQuote {
                symbol: leader_symbol,
                name: leader_name,
                fields: [
                    (Field::Close as u8, RawValue::Float(leader_price)),
                    (Field::SpeedPercent as u8, RawValue::Float(leader_speed)),
                    (Field::PreClose as u8, RawValue::Float(leader_pre)),
                ]
                .into_iter()
                .collect(),
            })
        };
        items.push(Board {
            symbol,
            name,
            price,
            rise_speed,
            previous_close,
            leader,
        });
    }
    Ok(BoardPage { total, items })
}

pub fn board_code(code: &str) -> Result<u32> {
    let parse = |s: &str| {
        s.parse::<u32>()
            .map_err(|_| Error::InvalidRequest("invalid board code".into()))
    };
    if let Some(value) = code.strip_prefix("US") {
        return parse(value)?
            .checked_add(30000)
            .ok_or_else(|| Error::InvalidRequest("board code overflow".into()));
    }
    if let Some(value) = code.strip_prefix("HK") {
        return parse(value)?
            .checked_add(20000)
            .ok_or_else(|| Error::InvalidRequest("board code overflow".into()));
    }
    let value = parse(code)?;
    let mapped = if code.starts_with("000") {
        value.checked_add(31000)
    } else if code.starts_with("399") {
        value.checked_sub(399000).and_then(|v| v.checked_add(30000))
    } else if code.starts_with("899") {
        value.checked_sub(899000).and_then(|v| v.checked_add(32000))
    } else if code.starts_with("88") {
        value.checked_sub(880000).and_then(|v| v.checked_add(20000))
    } else {
        Some(value)
    };
    mapped.ok_or_else(|| Error::InvalidRequest("invalid board code range".into()))
}
pub fn board_members_request(
    code: &str,
    query: &BoardMembersRequest,
    bitmap: Option<FieldBitmap>,
) -> Result<Request> {
    if query.count == 0 || query.count > 80 {
        return Err(Error::InvalidRequest(
            "member page must request 1..=80 entries".into(),
        ));
    }
    let mut payload = board_code(code)?.to_le_bytes().to_vec();
    payload.extend_from_slice(&[0; 9]);
    payload.extend_from_slice(&query.sort_field.to_le_bytes());
    payload.extend_from_slice(&query.start.to_le_bytes());
    payload.extend_from_slice(&(query.count as u16).to_le_bytes());
    payload.extend_from_slice(&[query.order.wire(), 0]);
    let mut bits = bitmap.unwrap_or_default().0;
    if bitmap.is_some() {
        bits[17] = query.filter;
        bits[19] |= 1;
    }
    payload.extend_from_slice(&bits);
    Ok(Request::mac(BOARD_MEMBERS, payload))
}
pub fn parse_board_members(family: MarketFamily, data: &[u8]) -> Result<(u32, Vec<CatalogEntry>)> {
    let mut r = Reader::new(BOARD_MEMBERS, data);
    r.skip(20)?;
    let total = r.u32()?;
    let count = r.u16()? as usize;
    if count > r.remaining() / 68 {
        return Err(Error::protocol(
            BOARD_MEMBERS,
            26,
            "member count exceeds body length",
        ));
    }
    let mut items = Vec::with_capacity(count);
    for _ in 0..count {
        let market = r.u16()?;
        let code = r.text(22)?;
        let name = r.text(44)?;
        let symbol = Symbol::new(family, market, code).map_err(|_| {
            Error::protocol(BOARD_MEMBERS, r.position - 68, "invalid member symbol")
        })?;
        items.push(CatalogEntry {
            symbol,
            name,
            kind: CatalogKind::Security,
        });
    }
    Ok((total, items))
}

pub fn security_list_request(market: u16, start: u32, count: u32) -> Result<Request> {
    if count == 0 || count > 1000 {
        return Err(Error::InvalidRequest(
            "security page must request 1..=1000 entries".into(),
        ));
    }
    let mut payload = market.to_le_bytes().to_vec();
    payload.extend_from_slice(&start.to_le_bytes());
    payload.extend_from_slice(&count.to_le_bytes());
    payload.extend_from_slice(&[0; 4]);
    Ok(Request::standard(SECURITY_LIST, payload))
}
pub fn security_count_request(market: u16) -> Request {
    let now = chrono::Utc::now() + chrono::Duration::hours(8);
    let mut payload = market.to_le_bytes().to_vec();
    payload.extend_from_slice(
        &(now.year() as u32 * 10000 + now.month() * 100 + now.day()).to_le_bytes(),
    );
    Request::standard(SECURITY_COUNT, payload)
}
pub fn parse_security_list(market: u16, data: &[u8]) -> Result<Vec<Security>> {
    let mut r = Reader::new(SECURITY_LIST, data);
    let count = r.u16()? as usize;
    if count > r.remaining() / 37 {
        return Err(Error::protocol(
            SECURITY_LIST,
            2,
            "security count exceeds body length",
        ));
    }
    let mut items = Vec::with_capacity(count);
    for _ in 0..count {
        let code = r.text(6)?;
        let volume_unit = r.u16()?;
        let name = r.text(16)?;
        let mut unknown = r.take(4)?.to_vec();
        let decimal = r.u8()?;
        let previous_close = r.float()?;
        unknown.extend_from_slice(r.take(4)?);
        items.push(Security {
            symbol: Symbol::main(market, code).map_err(|_| {
                Error::protocol(SECURITY_LIST, r.position - 37, "invalid security symbol")
            })?,
            name,
            volume_unit,
            decimals: (decimal <= 8).then_some(decimal),
            previous_close,
            unknown,
        });
    }
    Ok(items)
}
pub fn parse_security_count(data: &[u8]) -> Result<u16> {
    Reader::new(SECURITY_COUNT, data).u16()
}
pub fn parse_extended_count(data: &[u8]) -> Result<u32> {
    let mut r = Reader::new(EXTENDED_COUNT, data);
    r.skip(19)?;
    r.u32()
}
pub fn parse_extended_categories(data: &[u8]) -> Result<Vec<ExtendedCategory>> {
    let mut r = Reader::new(EXTENDED_CATEGORIES, data);
    let count = r.u16()? as usize;
    if count > r.remaining() / 64 {
        return Err(Error::protocol(
            EXTENDED_CATEGORIES,
            2,
            "category count exceeds body length",
        ));
    }
    let mut items = Vec::with_capacity(count);
    for _ in 0..count {
        items.push(ExtendedCategory {
            goods_type: r.u8()?,
            name: r.text(32)?,
            code: r.u8()?,
            abbreviation: r.text(30)?,
        });
    }
    Ok(items)
}
pub fn extended_list_request(start: u32, count: u16) -> Result<Request> {
    if count == 0 || count > 1000 {
        return Err(Error::InvalidRequest(
            "extended page must request 1..=1000 entries".into(),
        ));
    }
    let mut payload = start.to_le_bytes().to_vec();
    payload.extend_from_slice(&count.to_le_bytes());
    Ok(Request::mac(EXTENDED_LIST, payload))
}
pub fn parse_extended_list(data: &[u8]) -> Result<(u32, Vec<ExtendedSecurity>)> {
    let mut r = Reader::new(EXTENDED_LIST, data);
    let start = r.u32()?;
    let count = r.u16()? as usize;
    if count > r.remaining() / 64 {
        return Err(Error::protocol(
            EXTENDED_LIST,
            6,
            "extended count exceeds body length",
        ));
    }
    let mut items = Vec::with_capacity(count);
    for _ in 0..count {
        let row = r.take(64)?;
        let symbol = Symbol::extended(row[1] as u16, decode_text(&row[5..14])).map_err(|_| {
            Error::protocol(EXTENDED_LIST, r.position - 64, "invalid extended symbol")
        })?;
        let mut raw_metadata = row[2..5].to_vec();
        raw_metadata.extend_from_slice(&row[40..64]);
        items.push(ExtendedSecurity {
            symbol,
            wire_market: row[0],
            name: decode_text(&row[14..40]),
            raw_metadata,
        });
    }
    Ok((start, items))
}
pub fn directory_hello(family: MarketFamily) -> Request {
    if family == MarketFamily::Main {
        return Request::standard(HELLO, vec![1]);
    }
    // Fixed protocol client identifier from gotdx proto/ex_server.go; it is not
    // an account token or user credential and requires no authentication service.
    let bytes = "e5bb1c2fafe525941f32c6e5d53dfb415b734cc9cdbf0ac92021bfdd1eb06d22d008884c1611cb1378f6abd824d899d21f32c6e5d53dfb411f32c6e5d53dfb41a9325ac935dc0837335a16e4ce17c1bb";
    let payload = bytes
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let digit = |b: u8| if b <= b'9' { b - b'0' } else { b - b'a' + 10 };
            digit(pair[0]) << 4 | digit(pair[1])
        })
        .collect();
    Request::mac(EXTENDED_LOGIN, payload)
}
pub fn heartbeat_request() -> Request {
    Request::standard(HEARTBEAT, Vec::new())
}
pub fn parse_heartbeat(data: &[u8]) -> Result<Option<NaiveDate>> {
    let mut r = Reader::new(HEARTBEAT, data);
    r.skip(6)?;
    Ok(date(r.u32()?))
}
