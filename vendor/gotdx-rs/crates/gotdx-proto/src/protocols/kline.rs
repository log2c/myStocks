use chrono::{Datelike, Local, NaiveDateTime, NaiveTime, Timelike};
use gotdx_types::constants::{
    KLINE_TYPE_15MIN, KLINE_TYPE_1HOUR, KLINE_TYPE_1MIN, KLINE_TYPE_30MIN, KLINE_TYPE_5MIN,
    KLINE_TYPE_EXHQ_1MIN,
};

use crate::codec::{decode_date_num, get_volume, local_datetime_normalized, Reader};
use crate::protocols::common::Protocol;
use crate::wire::{
    ReqHeader, RespHeader, KMSG_INDEXBARS, KMSG_SECURITYBARS, KMSG_SECURITYBARS_OFFSET,
};
use crate::{Error, Result};

/// Request for security K-lines.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetSecurityBarsRequest {
    pub market: u16,
    pub code: [u8; 6],
    pub category: u16,
    pub times: u16,
    pub start: u16,
    pub count: u16,
    pub adjust: u16,
    pub reserved: [u8; 8],
}

/// One security K-line bar.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct SecurityBar {
    pub pre_close: f64,
    pub open: f64,
    pub close: f64,
    pub high: f64,
    pub low: f64,
    pub vol: f64,
    pub amount: f64,
    pub turnover: f64,
    pub rise_price: f64,
    pub rise_rate: f64,
    pub year: i32,
    pub month: i32,
    pub day: i32,
    pub hour: i32,
    pub minute: i32,
    pub date_time: NaiveDateTime,
    pub up_count: u16,
    pub down_count: u16,
}

impl SecurityBar {
    /// Rise price, falling back to close-open when pre-close is unavailable.
    pub fn rise_price(&self) -> f64 {
        if self.pre_close == 0.0 {
            self.close - self.open
        } else {
            self.close - self.pre_close
        }
    }

    /// Rise percentage, matching Go `SecurityBar.GetRiseRate`.
    pub fn rise_rate(&self) -> f64 {
        if self.pre_close == 0.0 {
            (self.close - self.open) / self.open * 100.0
        } else {
            (self.close - self.pre_close) / self.pre_close * 100.0
        }
    }
}

/// Reply for security K-lines.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetSecurityBarsReply {
    pub count: u16,
    pub list: Vec<SecurityBar>,
}

/// Security K-line protocol.
#[derive(Debug, Clone)]
pub struct GetSecurityBars {
    header: ReqHeader,
    request: GetSecurityBarsRequest,
}

impl GetSecurityBars {
    /// Builds the protocol, adding one bar to `count` for pre-close derivation.
    pub fn new(mut request: GetSecurityBarsRequest) -> Self {
        Self::normalize(&mut request);
        let mut header = ReqHeader::new(KMSG_SECURITYBARS);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(mut request: GetSecurityBarsRequest, seq_id: u32) -> Self {
        Self::normalize(&mut request);
        let mut header = ReqHeader::with_seq(KMSG_SECURITYBARS, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    fn normalize(request: &mut GetSecurityBarsRequest) {
        request.count = request.count.wrapping_add(1);
        if request.times == 0 {
            request.times = 1;
        }
    }

    pub fn request(&self) -> &GetSecurityBarsRequest {
        &self.request
    }

    pub fn new_offset(request: GetSecurityBarsRequest) -> Self {
        let mut protocol = Self::new(request);
        protocol.header.method = KMSG_SECURITYBARS_OFFSET;
        protocol
    }

    pub fn with_seq_offset(request: GetSecurityBarsRequest, seq_id: u32) -> Self {
        let mut protocol = Self::with_seq(request, seq_id);
        protocol.header.method = KMSG_SECURITYBARS_OFFSET;
        protocol
    }

    fn encode_payload(&self) -> Vec<u8> {
        let mut payload = Vec::with_capacity(26);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.code);
        payload.extend_from_slice(&self.request.category.to_le_bytes());
        payload.extend_from_slice(&self.request.times.to_le_bytes());
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        payload.extend_from_slice(&self.request.count.to_le_bytes());
        payload.extend_from_slice(&self.request.adjust.to_le_bytes());
        payload.extend_from_slice(&self.request.reserved);
        payload
    }
}

impl Protocol for GetSecurityBars {
    type Reply = GetSecurityBarsReply;

    fn method(&self) -> u16 {
        self.header.method
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        Ok(crate::protocols::common::frame(
            &self.header,
            0x1c,
            &self.encode_payload(),
        ))
    }

    fn parse_response(&self, header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        let mut reader = Reader::new(data);
        let mut count = reader.u16()?;
        let is_offset = header.method == KMSG_SECURITYBARS_OFFSET;
        let mut pre_close_raw: i64 = 0;
        let mut list = Vec::with_capacity(count as usize);
        for index in 0..count {
            let date_num = reader.u32()?;
            let date_time = decode_date_num(self.request.category, date_num)
                .ok_or_else(|| Error::Decode(format!("invalid kline datetime: {date_num}")))?;
            let open_raw;
            let close_raw;
            let high_raw;
            let low_raw;
            if is_offset {
                open_raw = pre_close_raw + reader.price();
                close_raw = reader.price() + open_raw;
                high_raw = reader.price() + open_raw;
                low_raw = reader.price() + open_raw;
            } else {
                open_raw = reader.price();
                close_raw = reader.price();
                high_raw = reader.price();
                low_raw = reader.price();
            }
            let vol = f64::from(reader.f32()?);
            let amount = f64::from(reader.f32()?);

            let mut bar = SecurityBar {
                open: open_raw as f64 / 1000.0,
                close: close_raw as f64 / 1000.0,
                high: high_raw as f64 / 1000.0,
                low: low_raw as f64 / 1000.0,
                vol,
                amount,
                year: date_time.year(),
                month: date_time.month() as i32,
                day: date_time.day() as i32,
                hour: date_time.hour() as i32,
                minute: date_time.minute() as i32,
                date_time,
                ..Default::default()
            };
            bar.pre_close = pre_close_raw as f64 / 1000.0;
            pre_close_raw = close_raw;
            bar.rise_rate = bar.rise_rate();
            bar.rise_price = bar.rise_price();

            if reader.remaining() >= 4 {
                let pos = reader.pos();
                let candidate =
                    u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
                if decode_date_num(self.request.category, candidate).is_none() {
                    bar.up_count = u16::from_le_bytes([data[pos], data[pos + 1]]);
                    bar.down_count = u16::from_le_bytes([data[pos + 2], data[pos + 3]]);
                    reader.skip(4)?;
                }
            }
            if index != 0 {
                list.push(bar);
            }
        }
        count = count.saturating_sub(1);
        Ok(GetSecurityBarsReply { count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

/// Request for index K-lines.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetIndexBarsRequest {
    pub market: u16,
    pub code: [u8; 6],
    pub category: u16,
    pub times: u16,
    pub start: u16,
    pub count: u16,
    pub adjust: u16,
    pub reserved: [u8; 8],
}

/// One index K-line bar.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct IndexBar {
    pub pre_close: f64,
    pub rise_price: f64,
    pub rise_rate: f64,
    pub open: f64,
    pub close: f64,
    pub high: f64,
    pub low: f64,
    pub vol: f64,
    pub amount: f64,
    pub year: i32,
    pub month: i32,
    pub day: i32,
    pub hour: i32,
    pub minute: i32,
    pub date_time: NaiveDateTime,
    pub up_count: u16,
    pub down_count: u16,
}

impl IndexBar {
    pub fn rise_price(&self) -> f64 {
        if self.pre_close == 0.0 {
            self.close - self.open
        } else {
            self.close - self.pre_close
        }
    }

    pub fn rise_rate(&self) -> f64 {
        if self.pre_close == 0.0 {
            (self.close - self.open) / self.open * 100.0
        } else {
            (self.close - self.pre_close) / self.pre_close * 100.0
        }
    }
}

/// Reply for index K-lines.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetIndexBarsReply {
    pub count: u16,
    pub list: Vec<IndexBar>,
}

/// Index K-line protocol.
#[derive(Debug, Clone)]
pub struct GetIndexBars {
    header: ReqHeader,
    request: GetIndexBarsRequest,
}

impl GetIndexBars {
    pub fn new(mut request: GetIndexBarsRequest) -> Self {
        Self::normalize(&mut request);
        let mut header = ReqHeader::new(KMSG_INDEXBARS);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(mut request: GetIndexBarsRequest, seq_id: u32) -> Self {
        Self::normalize(&mut request);
        let mut header = ReqHeader::with_seq(KMSG_INDEXBARS, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    fn normalize(request: &mut GetIndexBarsRequest) {
        request.count = request.count.wrapping_add(1);
        if request.times == 0 {
            request.times = 1;
        }
    }

    pub fn request(&self) -> &GetIndexBarsRequest {
        &self.request
    }

    fn encode_payload(&self) -> Vec<u8> {
        let mut payload = Vec::with_capacity(26);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.code);
        payload.extend_from_slice(&self.request.category.to_le_bytes());
        payload.extend_from_slice(&self.request.times.to_le_bytes());
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        payload.extend_from_slice(&self.request.count.to_le_bytes());
        payload.extend_from_slice(&self.request.adjust.to_le_bytes());
        payload.extend_from_slice(&self.request.reserved);
        payload
    }
}

/// Mirrors Go `proto.GetTime`: minute categories decode date + minutes, everything
/// else decodes `YYYYMMDD` at 15:00, with Go `time.Date` normalization.
fn decode_index_time(category: u16, num: u32) -> Option<NaiveDateTime> {
    match category {
        0 | 1 | 2 | 3 | 7 | 8 => {
            let year_month_day = (num & 0xFFFF) as u16;
            let hour_minute = (num >> 16) as u16;
            let year = i32::from((year_month_day >> 11) + 2004);
            let month = i64::from((year_month_day % 2048) / 100);
            let day = i64::from((year_month_day % 2048) % 100);
            let hour = i64::from(hour_minute / 60);
            let minute = i64::from(hour_minute % 60);
            local_datetime_normalized(year, month, day, hour, minute, 0)
        }
        _ => {
            let year = (num / 10000) as i32;
            let month = i64::from((num % 10000) / 100);
            let day = i64::from(num % 100);
            local_datetime_normalized(year, month, day, 15, 0, 0)
        }
    }
}

/// Mirrors Go `proto.FixKlineTimeIndexBar`: only for today's 13:00-15:00 window,
/// rewrite a 13:00 bar at the tail to 11:30.
#[allow(non_snake_case)]
pub fn FixKlineTimeIndexBar(list: &mut [IndexBar]) {
    let Some(last) = list.last() else {
        return;
    };
    let now = Local::now();
    let today = now.date_naive();
    let node1 = today.and_time(NaiveTime::from_hms_opt(13, 0, 0).expect("valid"));
    let node2 = today.and_time(NaiveTime::from_hms_opt(15, 0, 0).expect("valid"));
    if last.date_time < node1 || last.date_time > node2 {
        return;
    }
    let start = list.len().saturating_sub(120);
    for bar in &mut list[start..] {
        if bar.date_time == node1 {
            bar.date_time = today.and_time(NaiveTime::from_hms_opt(11, 30, 0).expect("valid"));
        }
    }
}

impl Protocol for GetIndexBars {
    type Reply = GetIndexBarsReply;

    fn method(&self) -> u16 {
        KMSG_INDEXBARS
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        Ok(crate::protocols::common::frame(
            &self.header,
            0x1c,
            &self.encode_payload(),
        ))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        let mut reader = Reader::new(data);
        let mut count = reader.u16()?;
        let category = self.request.category;
        let mut last_close: i64 = 0;
        let mut list = Vec::with_capacity(count as usize);
        for index in 0..count {
            let date_num = reader.u32()?;
            let date_time = decode_index_time(category, date_num).ok_or_else(|| {
                Error::Decode(format!("invalid index kline datetime: {date_num}"))
            })?;
            let open = reader.price();
            let close = reader.price();
            let high = reader.price();
            let low = reader.price();
            let mut vol = get_volume(reader.u32()?);
            if matches!(
                category,
                KLINE_TYPE_EXHQ_1MIN
                    | KLINE_TYPE_1MIN
                    | KLINE_TYPE_5MIN
                    | KLINE_TYPE_15MIN
                    | KLINE_TYPE_30MIN
                    | KLINE_TYPE_1HOUR
            ) {
                vol /= 100.0;
            }
            let amount = get_volume(reader.u32()?);
            vol *= 100.0;
            let up_count = reader.u16()?;
            let down_count = reader.u16()?;

            let mut bar = IndexBar {
                pre_close: last_close as f64 / 1000.0,
                open: open as f64 / 1000.0,
                close: close as f64 / 1000.0,
                high: high as f64 / 1000.0,
                low: low as f64 / 1000.0,
                vol,
                amount,
                year: date_time.year(),
                month: date_time.month() as i32,
                day: date_time.day() as i32,
                hour: date_time.hour() as i32,
                minute: date_time.minute() as i32,
                date_time,
                up_count,
                down_count,
                ..Default::default()
            };
            last_close = close;
            bar.rise_rate = bar.rise_rate();
            bar.rise_price = bar.rise_price();
            if index != 0 {
                list.push(bar);
            }
        }
        FixKlineTimeIndexBar(&mut list);
        count = count.saturating_sub(1);
        Ok(GetIndexBarsReply { count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

/// Go-compatible offset request alias.
pub type GetSecurityBarsOffsetRequest = GetSecurityBarsRequest;
/// Go-compatible offset reply alias.
pub type GetSecurityBarsOffsetReply = GetSecurityBarsReply;

/// Offset-encoded K-line protocol (same wire layout, delta prices).
#[derive(Debug, Clone)]
pub struct GetSecurityBarsOffset {
    inner: GetSecurityBars,
}

impl GetSecurityBarsOffset {
    pub fn new(request: GetSecurityBarsRequest) -> Self {
        Self {
            inner: GetSecurityBars::new_offset(request),
        }
    }

    pub fn with_seq(request: GetSecurityBarsRequest, seq_id: u32) -> Self {
        Self {
            inner: GetSecurityBars::with_seq_offset(request, seq_id),
        }
    }

    pub fn request(&self) -> &GetSecurityBarsRequest {
        self.inner.request()
    }
}

impl Protocol for GetSecurityBarsOffset {
    type Reply = GetSecurityBarsReply;

    fn method(&self) -> u16 {
        KMSG_SECURITYBARS_OFFSET
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        self.inner.build_request()
    }

    fn parse_response(&self, header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        self.inner.parse_response(header, data)
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocols::common::Protocol;

    #[test]
    fn kline_request_layout() {
        let protocol = GetSecurityBars::with_seq(
            GetSecurityBarsRequest {
                market: 0,
                code: *b"000001",
                category: 4,
                times: 0,
                start: 0,
                count: 9,
                adjust: 0,
                reserved: [0; 8],
            },
            1,
        );
        assert_eq!(protocol.request().count, 10);
        assert_eq!(protocol.request().times, 1);
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 12 + 26);
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 0x1c);
        assert_eq!(
            u16::from_le_bytes(frame[10..12].try_into().unwrap()),
            0x0523
        );
    }

    #[test]
    fn minute_date_decoding() {
        let zip_day: u32 = ((2025 - 2004) << 11) | (5 * 100 + 12);
        let num = (570u32 << 16) | zip_day;
        let dt = decode_index_time(0, num).unwrap();
        assert_eq!(dt.format("%Y-%m-%d %H:%M").to_string(), "2025-05-12 09:30");
        let dt = decode_index_time(4, 20250512).unwrap();
        assert_eq!(dt.format("%Y-%m-%d %H:%M").to_string(), "2025-05-12 15:00");
    }
}
