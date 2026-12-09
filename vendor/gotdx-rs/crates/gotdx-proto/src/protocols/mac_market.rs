//! MAC market protocols: symbol info/order book, capital flow, server info,
//! K-line offset, market monitor, belong-board, symbol bars, tick charts and
//! MAC file list/download.
//!
//! This module is intentionally self-contained: it is not yet registered in
//! `protocols/mod.rs` by the integration owner. All MAC requests use the
//! "ex" request layout: head/customize/packet/lengths/method + payload.

use chrono::NaiveDateTime;

use crate::codec::{gbk_to_utf8, local_datetime_normalized};
use crate::protocols::common::{generic_frame, Protocol};
use crate::wire::{
    RespHeader, KMSG_MACCAPITALFLOW, KMSG_MACFILEDOWNLOAD, KMSG_MACFILELIST, KMSG_MACKLINEOFFSET,
    KMSG_MACMARKETMONITOR, KMSG_MACSERVERINFO, KMSG_MACSYMBOLBARS, KMSG_MACSYMBOLBELONGBOARD,
    KMSG_MACSYMBOLINFO, KMSG_MACTICKCHARTS,
};
use crate::{Error, Result};

fn zero_datetime() -> NaiveDateTime {
    chrono::NaiveDate::from_ymd_opt(1, 1, 1)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .expect("valid zero datetime")
}

fn format_mac_quote_datetime(date_raw: u32, time_raw: u32) -> NaiveDateTime {
    local_datetime_normalized(
        (date_raw / 10000) as i32,
        i64::from((date_raw % 10000) / 100),
        i64::from(date_raw % 100),
        i64::from(time_raw / 10000),
        i64::from((time_raw % 10000) / 100),
        i64::from(time_raw % 100),
    )
    .unwrap_or_else(zero_datetime)
}

fn format_mac_server_date(raw: u32) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        raw / 10000,
        (raw % 10000) / 100,
        raw % 100
    )
}

fn format_mac_session_time(minutes: u16) -> String {
    format!("{}:{:02}", minutes / 60, minutes % 60)
}

#[cfg(test)]
fn code22(code: &str) -> [u8; 22] {
    let mut out = [0u8; 22];
    let bytes = code.as_bytes();
    let n = bytes.len().min(22);
    out[..n].copy_from_slice(&bytes[..n]);
    out
}

fn code21(code: &str) -> [u8; 21] {
    let mut out = [0u8; 21];
    let bytes = code.as_bytes();
    let n = bytes.len().min(21);
    out[..n].copy_from_slice(&bytes[..n]);
    out
}

fn f32_at(data: &[u8], pos: usize) -> f64 {
    f64::from(f32::from_bits(u32::from_le_bytes([
        data[pos],
        data[pos + 1],
        data[pos + 2],
        data[pos + 3],
    ])))
}

fn hex_lower(data: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(data.len() * 2);
    for byte in data {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

fn build_ex(method: u16, payload: &[u8]) -> Result<Vec<u8>> {
    generic_frame(0x01, 0, 0x01, method, payload)
}

fn build_generic(head: u8, method: u16, payload: &[u8]) -> Result<Vec<u8>> {
    generic_frame(head, 0, 0x01, method, payload)
}

// ---------------------------------------------------------------------------
// MACSymbolInfo
// ---------------------------------------------------------------------------

/// Request for a MAC stock summary.
#[derive(Debug, Clone)]
pub struct MACSymbolInfoRequest {
    pub market: u16,
    pub code: [u8; 22],
    pub one: u32,
    pub reserved: [u8; 12],
}

impl Default for MACSymbolInfoRequest {
    fn default() -> Self {
        Self {
            market: 0,
            code: [0; 22],
            one: 1,
            reserved: [0; 12],
        }
    }
}

/// MAC stock summary reply.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MACSymbolInfoReply {
    pub market: u16,
    pub code: String,
    pub name: String,
    pub date_time: NaiveDateTime,
    pub activity: u32,
    pub pre_close: f64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub momentum: f64,
    pub vol: u32,
    pub amount: f64,
    pub inside_volume: u32,
    pub outside_volume: u32,
    pub decimal: u16,
    pub unknown_a: u32,
    pub unknown_b: f64,
    pub unknown_c: u32,
    #[cfg_attr(feature = "serde", serde(rename = "VR"))]
    pub vr: f64,
    pub turnover: f64,
    pub avg: f64,
}

/// MAC stock-summary protocol.
#[derive(Debug, Clone)]
pub struct MACSymbolInfo {
    request: MACSymbolInfoRequest,
}

impl MACSymbolInfo {
    pub fn new(mut request: MACSymbolInfoRequest) -> Self {
        if request.one == 0 {
            request.one = 1;
        }
        Self { request }
    }

    pub fn with_seq(mut request: MACSymbolInfoRequest, _seq_id: u32) -> Self {
        if request.one == 0 {
            request.one = 1;
        }
        Self { request }
    }

    pub fn request(&self) -> &MACSymbolInfoRequest {
        &self.request
    }
}

impl Protocol for MACSymbolInfo {
    type Reply = MACSymbolInfoReply;

    fn method(&self) -> u16 {
        KMSG_MACSYMBOLINFO
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(40);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.code);
        payload.extend_from_slice(&self.request.one.to_le_bytes());
        payload.extend_from_slice(&self.request.reserved);
        build_ex(KMSG_MACSYMBOLINFO, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 194 {
            return Err(Error::Decode(format!(
                "invalid mac symbol info response length: {}",
                data.len()
            )));
        }
        let date_raw = u32::from_le_bytes([data[96], data[97], data[98], data[99]]);
        let time_raw = u32::from_le_bytes([data[100], data[101], data[102], data[103]]);
        Ok(MACSymbolInfoReply {
            market: u16::from_le_bytes([data[8], data[9]]),
            code: gbk_to_utf8(&data[10..32]),
            name: gbk_to_utf8(&data[32..76]),
            date_time: format_mac_quote_datetime(date_raw, time_raw),
            activity: u32::from_le_bytes([data[104], data[105], data[106], data[107]]),
            pre_close: f32_at(data, 108),
            open: f32_at(data, 112),
            high: f32_at(data, 116),
            low: f32_at(data, 120),
            close: f32_at(data, 124),
            momentum: f32_at(data, 128),
            vol: u32::from_le_bytes([data[132], data[133], data[134], data[135]]),
            amount: f32_at(data, 136),
            inside_volume: u32::from_le_bytes([data[140], data[141], data[142], data[143]]),
            outside_volume: u32::from_le_bytes([data[144], data[145], data[146], data[147]]),
            decimal: u16::from_le_bytes([data[148], data[149]]),
            unknown_a: u32::from_le_bytes([data[150], data[151], data[152], data[153]]),
            unknown_b: f32_at(data, 154),
            unknown_c: u32::from_le_bytes([data[178], data[179], data[180], data[181]]),
            vr: f32_at(data, 182),
            turnover: f32_at(data, 186),
            avg: f32_at(data, 190),
        })
    }
}

// ---------------------------------------------------------------------------
// MACCapitalFlow
// ---------------------------------------------------------------------------

/// Request for MAC capital flow.
#[derive(Debug, Clone)]
pub struct MACCapitalFlowRequest {
    pub market: u16,
    pub symbol: [u8; 8],
    pub reserved: [u8; 16],
    pub query: [u8; 21],
}

impl Default for MACCapitalFlowRequest {
    fn default() -> Self {
        Self {
            market: 0,
            symbol: [0; 8],
            reserved: [0; 16],
            query: code21("Stock_ZJLX"),
        }
    }
}

/// MAC capital-flow reply.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MACCapitalFlowReply {
    pub market: u16,
    pub query_info: String,
    pub ext: String,
    pub today: Vec<f64>,
    pub five_days: Vec<f64>,
    pub today_main_in: f64,
    pub today_main_out: f64,
    pub today_retail_in: f64,
    pub today_retail_out: f64,
    pub today_main_net_in: f64,
    pub today_retail_net_in: f64,
    pub five_day_main_buy: f64,
    pub five_day_main_sell: f64,
    pub five_day_super_net: f64,
    pub five_day_large_net: f64,
    pub five_day_medium_net: f64,
    pub five_day_small_net: f64,
    pub five_day_main_net_in: f64,
}

/// MAC capital-flow protocol.
#[derive(Debug, Clone)]
pub struct MACCapitalFlow {
    request: MACCapitalFlowRequest,
}

impl MACCapitalFlow {
    pub fn new(mut request: MACCapitalFlowRequest) -> Self {
        if request.query == [0u8; 21] {
            request.query = code21("Stock_ZJLX");
        }
        Self { request }
    }

    pub fn with_seq(mut request: MACCapitalFlowRequest, _seq_id: u32) -> Self {
        if request.query == [0u8; 21] {
            request.query = code21("Stock_ZJLX");
        }
        Self { request }
    }

    pub fn request(&self) -> &MACCapitalFlowRequest {
        &self.request
    }
}

impl Protocol for MACCapitalFlow {
    type Reply = MACCapitalFlowReply;

    fn method(&self) -> u16 {
        KMSG_MACCAPITALFLOW
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(47);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.symbol);
        payload.extend_from_slice(&self.request.reserved);
        payload.extend_from_slice(&self.request.query);
        build_generic(0x02, KMSG_MACCAPITALFLOW, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 27 {
            return Err(Error::Decode(format!(
                "invalid mac capital flow response length: {}",
                data.len()
            )));
        }
        let market = u16::from_le_bytes([data[0], data[1]]);
        let query_info = gbk_to_utf8(&data[2..14]);
        let ext = gbk_to_utf8(&data[19..27]);
        let value = parse_json(&data[27..])
            .ok_or_else(|| Error::Decode("invalid capital flow json".to_string()))?;
        let rows = match value {
            JsonValue::Arr(rows) => rows,
            _ => Vec::new(),
        };
        let row_to_floats = |row: &JsonValue| -> Vec<f64> {
            match row {
                JsonValue::Arr(items) => items.iter().map(any_to_float).collect(),
                _ => Vec::new(),
            }
        };
        let today = rows.first().map(row_to_floats).unwrap_or_default();
        let five_days = rows.get(1).map(row_to_floats).unwrap_or_default();
        let mut reply = MACCapitalFlowReply {
            market,
            query_info,
            ext,
            today: today.clone(),
            five_days: five_days.clone(),
            ..Default::default()
        };
        if today.len() >= 4 {
            reply.today_main_in = today[0];
            reply.today_main_out = today[1];
            reply.today_retail_in = today[2];
            reply.today_retail_out = today[3];
            reply.today_main_net_in = reply.today_main_in - reply.today_main_out;
            reply.today_retail_net_in = reply.today_retail_in - reply.today_retail_out;
        }
        if five_days.len() >= 6 {
            reply.five_day_main_buy = five_days[0];
            reply.five_day_main_sell = five_days[1];
            reply.five_day_super_net = five_days[2];
            reply.five_day_large_net = five_days[3];
            reply.five_day_medium_net = five_days[4];
            reply.five_day_small_net = five_days[5];
            reply.five_day_main_net_in = reply.five_day_main_buy - reply.five_day_main_sell;
        }
        Ok(reply)
    }
}

// ---------------------------------------------------------------------------
// MACServerInfo
// ---------------------------------------------------------------------------

fn default_mac_server_info_payload() -> [u8; 68] {
    let mut payload = [0u8; 68];
    payload[..4].copy_from_slice(&[0x04, 0x00, 0x2d, 0x31]);
    payload[12..16].copy_from_slice(&[0x00, 0x27, 0x06, 0x0e]);
    payload
}

/// Request for MAC server info.
#[derive(Debug, Clone)]
pub struct MACServerInfoRequest {
    pub payload: [u8; 68],
}

impl Default for MACServerInfoRequest {
    fn default() -> Self {
        Self {
            payload: default_mac_server_info_payload(),
        }
    }
}

/// One MAC trading session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MACTradingSession {
    pub open_minutes: u16,
    pub close_minutes: u16,
    pub open: String,
    pub close: String,
}

/// MAC server info reply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MACServerInfoReply {
    pub count: u16,
    pub flags_hex: String,
    pub tag: String,
    pub today: String,
    #[cfg_attr(feature = "serde", serde(rename = "TS1"))]
    pub ts1: u32,
    pub sessions1: Vec<MACTradingSession>,
    pub sessions2: Vec<MACTradingSession>,
    pub flag: u8,
    pub last_trading_day: String,
    #[cfg_attr(feature = "serde", serde(rename = "TS2"))]
    pub ts2: u32,
    pub last_trading_day2: String,
    #[cfg_attr(feature = "serde", serde(rename = "TS3"))]
    pub ts3: u32,
    pub market_param1: u32,
    pub market_param2: u32,
    pub extra_hex: String,
}

/// MAC server-info protocol.
#[derive(Debug, Clone)]
pub struct MACServerInfo {
    request: MACServerInfoRequest,
}

impl MACServerInfo {
    pub fn new(mut request: MACServerInfoRequest) -> Self {
        if request.payload == [0u8; 68] {
            request.payload = default_mac_server_info_payload();
        }
        Self { request }
    }

    pub fn with_seq(mut request: MACServerInfoRequest, _seq_id: u32) -> Self {
        if request.payload == [0u8; 68] {
            request.payload = default_mac_server_info_payload();
        }
        Self { request }
    }

    pub fn request(&self) -> &MACServerInfoRequest {
        &self.request
    }
}

impl Protocol for MACServerInfo {
    type Reply = MACServerInfoReply;

    fn method(&self) -> u16 {
        KMSG_MACSERVERINFO
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        build_ex(KMSG_MACSERVERINFO, &self.request.payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 87 {
            return Err(Error::Decode(format!(
                "invalid mac server info response length: {}",
                data.len()
            )));
        }
        let mut pos = 0usize;
        let count = u16::from_le_bytes([data[0], data[1]]);
        pos += 2;
        let flags_hex = hex_lower(&data[pos..pos + 8]);
        pos += 8;
        let tag = String::from_utf8_lossy(&data[pos..pos + 3])
            .trim_end_matches('\0')
            .to_string();
        pos += 3;
        pos += 9;
        let today = format_mac_server_date(u32::from_le_bytes([
            data[pos],
            data[pos + 1],
            data[pos + 2],
            data[pos + 3],
        ]));
        pos += 4;
        let ts1 = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
        pos += 4;
        let sessions1 = parse_mac_sessions(&data[pos..pos + 16]);
        pos += 16;
        let sessions2 = parse_mac_sessions(&data[pos..pos + 16]);
        pos += 16;
        let flag = data[pos];
        pos += 1;
        let last_trading_day = format_mac_server_date(u32::from_le_bytes([
            data[pos],
            data[pos + 1],
            data[pos + 2],
            data[pos + 3],
        ]));
        pos += 4;
        let ts2 = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
        pos += 4;
        let last_trading_day2 = format_mac_server_date(u32::from_le_bytes([
            data[pos],
            data[pos + 1],
            data[pos + 2],
            data[pos + 3],
        ]));
        pos += 4;
        let ts3 = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
        pos += 4;
        let market_param1 =
            u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
        pos += 4;
        let market_param2 =
            u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
        pos += 4;
        let extra_hex = if pos < data.len() {
            hex_lower(&data[pos..])
        } else {
            String::new()
        };
        Ok(MACServerInfoReply {
            count,
            flags_hex,
            tag,
            today,
            ts1,
            sessions1,
            sessions2,
            flag,
            last_trading_day,
            ts2,
            last_trading_day2,
            ts3,
            market_param1,
            market_param2,
            extra_hex,
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

fn parse_mac_sessions(data: &[u8]) -> Vec<MACTradingSession> {
    let mut sessions = Vec::with_capacity(4);
    let mut index = 0usize;
    while index + 4 <= data.len() {
        let open_minutes = u16::from_le_bytes([data[index], data[index + 1]]);
        let close_minutes = u16::from_le_bytes([data[index + 2], data[index + 3]]);
        sessions.push(MACTradingSession {
            open_minutes,
            close_minutes,
            open: format_mac_session_time(open_minutes),
            close: format_mac_session_time(close_minutes),
        });
        index += 4;
    }
    sessions
}

// ---------------------------------------------------------------------------
// MACKLineOffset
// ---------------------------------------------------------------------------

/// Request for MAC K-line offset info.
#[derive(Debug, Clone)]
pub struct MACKLineOffsetRequest {
    pub offset: u32,
    pub count: u32,
    pub reserved: [u8; 5],
}

impl Default for MACKLineOffsetRequest {
    fn default() -> Self {
        Self {
            offset: 0,
            count: 128000,
            reserved: [0; 5],
        }
    }
}

/// MAC K-line offset reply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MACKLineOffsetReply {
    pub total: u32,
    pub returned: u32,
}

/// MAC K-line offset protocol.
#[derive(Debug, Clone)]
pub struct MACKLineOffset {
    request: MACKLineOffsetRequest,
}

impl MACKLineOffset {
    pub fn new(mut request: MACKLineOffsetRequest) -> Self {
        if request.count == 0 {
            request.count = 128000;
        }
        Self { request }
    }

    pub fn with_seq(mut request: MACKLineOffsetRequest, _seq_id: u32) -> Self {
        if request.count == 0 {
            request.count = 128000;
        }
        Self { request }
    }

    pub fn request(&self) -> &MACKLineOffsetRequest {
        &self.request
    }
}

impl Protocol for MACKLineOffset {
    type Reply = MACKLineOffsetReply;

    fn method(&self) -> u16 {
        KMSG_MACKLINEOFFSET
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(13);
        payload.extend_from_slice(&self.request.offset.to_le_bytes());
        payload.extend_from_slice(&self.request.count.to_le_bytes());
        payload.extend_from_slice(&self.request.reserved);
        build_ex(KMSG_MACKLINEOFFSET, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 8 {
            return Err(Error::Decode(format!(
                "invalid mac kline offset response length: {}",
                data.len()
            )));
        }
        Ok(MACKLineOffsetReply {
            total: u32::from_be_bytes([data[0], data[1], data[2], data[3]]),
            returned: u32::from_le_bytes([data[4], data[5], data[6], data[7]]),
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.returned == 0
    }
}

// ---------------------------------------------------------------------------
// MACMarketMonitor
// ---------------------------------------------------------------------------

fn default_mac_monitor_limits() -> [u16; 5] {
    [200, 30, 40, 50, 200]
}

/// Request for MAC market monitor.
#[derive(Debug, Clone)]
pub struct MACMarketMonitorRequest {
    pub market: u16,
    pub start: u16,
    pub reserved1: u16,
    pub count: u16,
    pub reserved2: u16,
    pub mode: u16,
    pub limits: [u16; 5],
}

impl Default for MACMarketMonitorRequest {
    fn default() -> Self {
        Self {
            market: 0,
            start: 0,
            reserved1: 0,
            count: 600,
            reserved2: 0,
            mode: 1,
            limits: default_mac_monitor_limits(),
        }
    }
}

/// One MAC market-monitor record.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MACMarketMonitorItem {
    pub index: u16,
    pub market: u16,
    pub code: String,
    pub name: String,
    pub time: String,
    pub desc: String,
    pub value: String,
    pub unusual_type: u8,
    pub v1: u8,
    pub v2: f64,
    pub v3: f64,
    pub v4: f64,
}

/// MAC market-monitor reply.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MACMarketMonitorReply {
    pub count: u16,
    pub list: Vec<MACMarketMonitorItem>,
}

/// MAC market-monitor protocol.
#[derive(Debug, Clone)]
pub struct MACMarketMonitor {
    request: MACMarketMonitorRequest,
}

impl MACMarketMonitor {
    pub fn new(mut request: MACMarketMonitorRequest) -> Self {
        if request.count == 0 {
            request.count = 600;
        }
        if request.mode == 0 {
            request.mode = 1;
        }
        if request.limits == [0u16; 5] {
            request.limits = default_mac_monitor_limits();
        }
        Self { request }
    }

    pub fn with_seq(mut request: MACMarketMonitorRequest, _seq_id: u32) -> Self {
        if request.count == 0 {
            request.count = 600;
        }
        if request.mode == 0 {
            request.mode = 1;
        }
        if request.limits == [0u16; 5] {
            request.limits = default_mac_monitor_limits();
        }
        Self { request }
    }

    pub fn request(&self) -> &MACMarketMonitorRequest {
        &self.request
    }
}

impl Protocol for MACMarketMonitor {
    type Reply = MACMarketMonitorReply;

    fn method(&self) -> u16 {
        KMSG_MACMARKETMONITOR
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(22);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        payload.extend_from_slice(&self.request.reserved1.to_le_bytes());
        payload.extend_from_slice(&self.request.count.to_le_bytes());
        payload.extend_from_slice(&self.request.reserved2.to_le_bytes());
        payload.extend_from_slice(&self.request.mode.to_le_bytes());
        for limit in self.request.limits {
            payload.extend_from_slice(&limit.to_le_bytes());
        }
        build_ex(KMSG_MACMARKETMONITOR, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 2 {
            return Err(Error::Decode(format!(
                "invalid mac market monitor response length: {}",
                data.len()
            )));
        }
        let count = u16::from_le_bytes([data[0], data[1]]);
        let mut list = Vec::with_capacity(count as usize);
        for index in 0..count {
            let base = 2 + usize::from(index) * 32;
            if base + 32 > data.len() {
                return Err(Error::Decode(
                    "unexpected EOF in mac market monitor".to_string(),
                ));
            }
            let payload = &data[base + 15..base + 28];
            let v1 = payload[0];
            let v2 = f64::from(f32::from_bits(u32::from_le_bytes([
                payload[1], payload[2], payload[3], payload[4],
            ])));
            let v3 = f64::from(f32::from_bits(u32::from_le_bytes([
                payload[5], payload[6], payload[7], payload[8],
            ])));
            let v4 = f64::from(f32::from_bits(u32::from_le_bytes([
                payload[9],
                payload[10],
                payload[11],
                payload[12],
            ])));
            let (desc, value) = unpack_unusual(data[base + 9], payload);
            let minute_sec = u16::from_le_bytes([data[base + 30], data[base + 31]]);
            list.push(MACMarketMonitorItem {
                index: u16::from_le_bytes([data[base + 11], data[base + 12]]),
                market: u16::from_le_bytes([data[base], data[base + 1]]),
                code: gbk_to_utf8(&data[base + 2..base + 8]),
                name: String::new(),
                time: format!(
                    "{:02}:{:02}:{:02}",
                    data[base + 29],
                    minute_sec / 100,
                    minute_sec % 100
                ),
                desc,
                value,
                unusual_type: data[base + 9],
                v1,
                v2,
                v3,
                v4,
            });
        }
        let binary_length = 2 + usize::from(count) * 32;
        if binary_length < data.len() {
            let names = gbk_to_utf8(&data[binary_length..]);
            let names = names.trim_matches(',');
            if !names.is_empty() {
                let parts: Vec<&str> = names.split(',').collect();
                for (index, item) in list.iter_mut().enumerate() {
                    if let Some(name) = parts.get(index) {
                        item.name = (*name).to_string();
                    }
                }
            }
        }
        Ok(MACMarketMonitorReply { count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

// ---------------------------------------------------------------------------
// MACSymbolBelongBoard
// ---------------------------------------------------------------------------

/// Request for MAC symbol belong-board.
#[derive(Debug, Clone)]
pub struct MACSymbolBelongBoardRequest {
    pub market: u16,
    pub symbol: [u8; 8],
    pub reserved: [u8; 16],
    pub query: [u8; 21],
}

impl Default for MACSymbolBelongBoardRequest {
    fn default() -> Self {
        Self {
            market: 0,
            symbol: [0; 8],
            reserved: [0; 16],
            query: code21("Stock_GLHQ"),
        }
    }
}

/// One belong-board entry.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MACBelongBoardItem {
    pub board_type: String,
    pub market_code: i64,
    pub status_code: i64,
    pub board_code: String,
    pub board_name: String,
    pub price: f64,
    pub pre_close: f64,
    pub schema_columns: usize,
    pub limit_up_count: f64,
    pub limit_down_count: f64,
    pub most_similar: f64,
    pub speed_pct: f64,
    pub symbol_market: i64,
    pub symbol: String,
    pub symbol_name: String,
    pub symbol_close: f64,
    pub symbol_pre_close: f64,
    pub symbol_speed_pct: f64,
    pub metric1: f64,
    pub metric2: f64,
    pub metric3: f64,
}

/// Reply for MAC symbol belong-board.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MACSymbolBelongBoardReply {
    pub market: u16,
    pub query: String,
    pub list: Vec<MACBelongBoardItem>,
}

/// MAC symbol belong-board protocol.
#[derive(Debug, Clone)]
pub struct MACSymbolBelongBoard {
    request: MACSymbolBelongBoardRequest,
}

impl MACSymbolBelongBoard {
    pub fn new(mut request: MACSymbolBelongBoardRequest) -> Self {
        if request.query == [0u8; 21] {
            request.query = code21("Stock_GLHQ");
        }
        Self { request }
    }

    pub fn with_seq(mut request: MACSymbolBelongBoardRequest, _seq_id: u32) -> Self {
        if request.query == [0u8; 21] {
            request.query = code21("Stock_GLHQ");
        }
        Self { request }
    }

    pub fn request(&self) -> &MACSymbolBelongBoardRequest {
        &self.request
    }
}

impl Protocol for MACSymbolBelongBoard {
    type Reply = MACSymbolBelongBoardReply;

    fn method(&self) -> u16 {
        KMSG_MACSYMBOLBELONGBOARD
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(47);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.symbol);
        payload.extend_from_slice(&self.request.reserved);
        payload.extend_from_slice(&self.request.query);
        build_ex(KMSG_MACSYMBOLBELONGBOARD, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 27 {
            return Err(Error::Decode(format!(
                "invalid mac belong board response length: {}",
                data.len()
            )));
        }
        let market = u16::from_le_bytes([data[0], data[1]]);
        let query = gbk_to_utf8(&data[2..14]);
        let json_text = gbk_to_utf8(&data[27..]);
        let value = parse_json(json_text.as_bytes())
            .ok_or_else(|| Error::Decode("invalid belong board json".to_string()))?;
        let rows = match value {
            JsonValue::Arr(rows) => rows,
            _ => Vec::new(),
        };
        let mut list = Vec::new();
        for row in rows {
            let JsonValue::Arr(row) = row else {
                continue;
            };
            if row.len() < 9 {
                continue;
            }
            let mut item = MACBelongBoardItem {
                board_type: any_to_string(&row[0]),
                market_code: any_to_int(&row[1]),
                board_code: any_to_string(&row[2]),
                board_name: any_to_string(&row[3]),
                price: any_to_float(&row[4]),
                pre_close: any_to_float(&row[5]),
                schema_columns: row.len(),
                ..Default::default()
            };
            item.status_code = item.market_code;
            match row.len() {
                9 => {
                    item.limit_up_count = any_to_float(&row[6]);
                    item.limit_down_count = any_to_float(&row[7]);
                    item.most_similar = any_to_float(&row[8]);
                    item.metric1 = item.limit_up_count;
                    item.metric2 = item.limit_down_count;
                    item.metric3 = item.most_similar;
                }
                13 => {
                    item.speed_pct = any_to_float(&row[6]);
                    item.symbol_market = any_to_int(&row[7]);
                    item.symbol = any_to_string(&row[8]);
                    item.symbol_name = any_to_string(&row[9]);
                    item.symbol_close = any_to_float(&row[10]);
                    item.symbol_pre_close = any_to_float(&row[11]);
                    item.symbol_speed_pct = any_to_float(&row[12]);
                    item.metric1 = item.speed_pct;
                    item.metric2 = item.symbol_close;
                    item.metric3 = item.symbol_speed_pct;
                }
                _ => {
                    item.metric1 = any_to_float(&row[6]);
                    item.metric2 = any_to_float(&row[7]);
                    item.metric3 = any_to_float(&row[8]);
                }
            }
            list.push(item);
        }
        Ok(MACSymbolBelongBoardReply {
            market,
            query,
            list,
        })
    }
}

// ---------------------------------------------------------------------------
// MACSymbolBars
// ---------------------------------------------------------------------------

/// Request for MAC symbol bars.
#[derive(Debug, Clone)]
pub struct MACSymbolBarsRequest {
    pub market: u16,
    pub code: [u8; 22],
    pub period: u16,
    pub times: u16,
    pub start: u32,
    pub count: u16,
    pub adjust: u16,
    pub flag1: i8,
    pub flag2: i8,
    pub flag3: i8,
    pub flag4: i8,
    pub zero: u16,
    pub reserved: [u8; 4],
}

impl Default for MACSymbolBarsRequest {
    fn default() -> Self {
        Self {
            market: 0,
            code: [0; 22],
            period: 0,
            times: 1,
            start: 0,
            count: 0,
            adjust: 0,
            flag1: 1,
            flag2: 1,
            flag3: 0,
            flag4: 1,
            zero: 0,
            reserved: [0; 4],
        }
    }
}

/// One MAC symbol bar.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MACSymbolBar {
    pub date_time: NaiveDateTime,
    #[cfg_attr(feature = "serde", serde(rename = "RawYMD"))]
    pub raw_ymd: u32,
    pub raw_seconds: u32,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub amount: f64,
    pub vol: f64,
    pub float_shares: f64,
    pub turnover: f64,
    pub pre_close: f64,
    pub rise_price: f64,
    pub rise_rate: f64,
}

/// Reply for MAC symbol bars.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MACSymbolBarsReply {
    pub market: u16,
    pub code: String,
    pub period: u8,
    pub unknown: u16,
    pub count: u16,
    pub start: u32,
    pub list: Vec<MACSymbolBar>,
    pub name: String,
    pub decimal: u8,
    pub category: u16,
    pub vol_unit: f64,
    pub date_time: NaiveDateTime,
    pub pre_close: f64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub momentum: f64,
    pub vol: u32,
    pub amount: f64,
    pub turnover: f64,
    pub avg: f64,
    pub industry: u32,
    pub industry_code: String,
}

impl MACSymbolBar {
    #[allow(non_snake_case)]
    pub fn GetRisePrice(&self) -> f64 {
        self.rise_price()
    }
    #[allow(non_snake_case)]
    pub fn GetRiseRate(&self) -> f64 {
        self.rise_rate()
    }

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

/// MAC symbol-bars protocol.
#[derive(Debug, Clone)]
pub struct MACSymbolBars {
    request: MACSymbolBarsRequest,
}

impl MACSymbolBars {
    pub fn new(mut request: MACSymbolBarsRequest) -> Self {
        Self::normalize(&mut request);
        Self { request }
    }

    pub fn with_seq(mut request: MACSymbolBarsRequest, _seq_id: u32) -> Self {
        Self::normalize(&mut request);
        Self { request }
    }

    fn normalize(request: &mut MACSymbolBarsRequest) {
        if request.times == 0 {
            request.times = 1;
        }
        if request.flag1 == 0 {
            request.flag1 = 1;
        }
        if request.flag2 == 0 {
            request.flag2 = 1;
        }
        if request.flag4 == 0 {
            request.flag4 = 1;
        }
        request.count = request.count.wrapping_add(1);
    }

    pub fn request(&self) -> &MACSymbolBarsRequest {
        &self.request
    }
}

impl Protocol for MACSymbolBars {
    type Reply = MACSymbolBarsReply;

    fn method(&self) -> u16 {
        KMSG_MACSYMBOLBARS
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(46);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.code);
        payload.extend_from_slice(&self.request.period.to_le_bytes());
        payload.extend_from_slice(&self.request.times.to_le_bytes());
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        payload.extend_from_slice(&self.request.count.to_le_bytes());
        payload.extend_from_slice(&self.request.adjust.to_le_bytes());
        payload.push(self.request.flag1 as u8);
        payload.push(self.request.flag2 as u8);
        payload.push(self.request.flag3 as u8);
        payload.push(self.request.flag4 as u8);
        payload.extend_from_slice(&self.request.zero.to_le_bytes());
        payload.extend_from_slice(&self.request.reserved);
        build_ex(KMSG_MACSYMBOLBARS, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 33 {
            return Err(Error::Decode(format!(
                "invalid mac symbol bars response length: {}",
                data.len()
            )));
        }
        let market = u16::from_le_bytes([data[0], data[1]]);
        let code = gbk_to_utf8(&data[2..14]);
        let period = data[24];
        let unknown = u16::from_le_bytes([data[25], data[26]]);
        let mut count = u16::from_le_bytes([data[27], data[28]]);
        let start = u32::from_le_bytes([data[29], data[30], data[31], data[32]]);
        let mut pos = 33usize;
        let mut pre_close_raw = 0.0f64;
        let mut list = Vec::with_capacity(count as usize);
        for index in 0..count {
            if pos + 36 > data.len() {
                return Err(Error::Decode(format!(
                    "invalid mac symbol bar item {index}"
                )));
            }
            let ymd = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
            let seconds =
                u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]]);
            let mut item = MACSymbolBar {
                date_time: combine_mac_datetime(ymd, seconds),
                raw_ymd: ymd,
                raw_seconds: seconds,
                open: f32_at(data, pos + 8),
                high: f32_at(data, pos + 12),
                low: f32_at(data, pos + 16),
                close: f32_at(data, pos + 20),
                amount: f32_at(data, pos + 24),
                vol: f32_at(data, pos + 28),
                float_shares: f32_at(data, pos + 32),
                ..Default::default()
            };
            item.pre_close = pre_close_raw;
            pre_close_raw = item.close;
            item.rise_rate = item.rise_rate();
            item.rise_price = item.rise_price();
            pos += 36;
            if index != 0 {
                list.push(item);
            }
        }
        count = count.saturating_sub(1);
        let mut reply = MACSymbolBarsReply {
            market,
            code,
            period,
            unknown,
            count,
            start,
            list,
            ..Default::default()
        };
        if pos + 120 <= data.len() {
            reply.name = gbk_to_utf8(&data[pos..pos + 44]);
            reply.decimal = data[pos + 44];
            reply.category = u16::from_le_bytes([data[pos + 45], data[pos + 46]]);
            reply.vol_unit = f32_at(data, pos + 47);
            let date_raw = u32::from_le_bytes([
                data[pos + 56],
                data[pos + 57],
                data[pos + 58],
                data[pos + 59],
            ]);
            let time_raw = u32::from_le_bytes([
                data[pos + 60],
                data[pos + 61],
                data[pos + 62],
                data[pos + 63],
            ]);
            reply.date_time = format_mac_quote_datetime(date_raw, time_raw);
            reply.pre_close = f32_at(data, pos + 64);
            reply.open = f32_at(data, pos + 68);
            reply.high = f32_at(data, pos + 72);
            reply.low = f32_at(data, pos + 76);
            reply.close = f32_at(data, pos + 80);
            reply.momentum = f32_at(data, pos + 84);
            reply.vol = u32::from_le_bytes([
                data[pos + 88],
                data[pos + 89],
                data[pos + 90],
                data[pos + 91],
            ]);
            reply.amount = f32_at(data, pos + 92);
            reply.turnover = f32_at(data, pos + 108);
            reply.avg = f32_at(data, pos + 112);
            reply.industry = u32::from_le_bytes([
                data[pos + 116],
                data[pos + 117],
                data[pos + 118],
                data[pos + 119],
            ]);
            reply.industry_code = mac_industry_board_symbol(reply.industry);
        }
        Ok(reply)
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

fn combine_mac_datetime(ymd: u32, seconds: u32) -> NaiveDateTime {
    local_datetime_normalized(
        (ymd / 10000) as i32,
        i64::from((ymd % 10000) / 100),
        i64::from(ymd % 100),
        i64::from(seconds / 3600),
        i64::from((seconds % 3600) / 60),
        0,
    )
    .unwrap_or_else(zero_datetime)
}

// ---------------------------------------------------------------------------
// MACTickCharts
// ---------------------------------------------------------------------------

/// Request for MAC multi-day tick charts.
#[derive(Debug, Clone)]
pub struct MACTickChartsRequest {
    pub market: u16,
    pub code: [u8; 22],
    pub query_date: u32,
    pub days: u16,
    pub one: u16,
    pub reserved: [u8; 6],
}

impl Default for MACTickChartsRequest {
    fn default() -> Self {
        Self {
            market: 0,
            code: [0; 22],
            query_date: 0,
            days: 5,
            one: 1,
            reserved: [0; 6],
        }
    }
}

/// One MAC tick point.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MACTickChartItem {
    pub time: String,
    pub price: f64,
    pub avg: f64,
    pub vol: u16,
    pub amount: f64,
    pub unknown: u16,
    pub date_time: NaiveDateTime,
    pub pre_close: f64,
}

/// One trading day of MAC tick points.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MACTickChartDay {
    pub date: String,
    pub pre_close: f64,
    pub ticks: Vec<MACTickChartItem>,
}

/// Reply for MAC multi-day tick charts.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MACTickChartsReply {
    pub market: u16,
    pub code: String,
    /// Trading days after request-day truncation.
    pub count: u16,
    pub send_last: u8,
    pub page_size: u16,
    pub total: u16,
    pub charts: Vec<MACTickChartDay>,
    /// Unsplit wire ticks: `(minute, price, average, raw_volume)`.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub raw_ticks: Vec<(u16, f64, f64, u32)>,
    /// Five session dates from the reply header (`YYYYMMDD`, zero when absent).
    #[cfg_attr(feature = "serde", serde(skip))]
    pub dates: [u32; 5],
    /// Five previous closes matching [`Self::dates`].
    #[cfg_attr(feature = "serde", serde(skip))]
    pub pre_closes: [f32; 5],
    /// Trading-day count advertised by the server, before truncation.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub server_count: u16,
    pub name: String,
    pub decimal: u8,
    pub category: u16,
    pub vol_unit: f64,
    pub date_time: NaiveDateTime,
    pub pre_close: f64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub momentum: f64,
    pub vol: u32,
    pub amount: f64,
    pub turnover: f64,
    pub avg: f64,
    pub industry: u32,
    pub industry_code: String,
}

/// MAC multi-day tick-charts protocol.
#[derive(Debug, Clone)]
pub struct MACTickCharts {
    request: MACTickChartsRequest,
}

impl MACTickCharts {
    pub fn new(mut request: MACTickChartsRequest) -> Self {
        Self::normalize(&mut request);
        Self { request }
    }

    pub fn with_seq(mut request: MACTickChartsRequest, _seq_id: u32) -> Self {
        Self::normalize(&mut request);
        Self { request }
    }

    fn normalize(request: &mut MACTickChartsRequest) {
        if request.days == 0 {
            request.days = 5;
        }
        if request.one == 0 {
            request.one = 1;
        }
    }

    pub fn request(&self) -> &MACTickChartsRequest {
        &self.request
    }
}

impl Protocol for MACTickCharts {
    type Reply = MACTickChartsReply;

    fn method(&self) -> u16 {
        KMSG_MACTICKCHARTS
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(38);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.code);
        payload.extend_from_slice(&self.request.query_date.to_le_bytes());
        payload.extend_from_slice(&self.request.days.to_le_bytes());
        payload.extend_from_slice(&self.request.one.to_le_bytes());
        payload.extend_from_slice(&self.request.reserved);
        build_ex(KMSG_MACTICKCHARTS, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 71 {
            return Err(Error::Decode(format!(
                "invalid mac tick charts response length: {}",
                data.len()
            )));
        }
        let market = u16::from_le_bytes([data[0], data[1]]);
        let code = gbk_to_utf8(&data[2..24]);
        let mut dates = [0u32; 5];
        let mut pre_closes = [0f32; 5];
        for index in 0..5 {
            dates[index] = u32::from_le_bytes([
                data[24 + index * 4],
                data[25 + index * 4],
                data[26 + index * 4],
                data[27 + index * 4],
            ]);
            pre_closes[index] = f32::from_bits(u32::from_le_bytes([
                data[44 + index * 4],
                data[45 + index * 4],
                data[46 + index * 4],
                data[47 + index * 4],
            ]));
        }
        let count = u16::from_le_bytes([data[64], data[65]]);
        let send_last = data[66];
        let page_size = u16::from_le_bytes([data[67], data[68]]);
        let total = u16::from_le_bytes([data[69], data[70]]);
        let mut pos = 71usize;
        let mut raw_ticks = Vec::with_capacity(total as usize);
        let mut ticks: Vec<(u16, MACTickChartItem)> = Vec::with_capacity(total as usize);
        for index in 0..total {
            if pos + 14 > data.len() {
                return Err(Error::Decode(format!(
                    "invalid mac tick charts item {index}"
                )));
            }
            let minutes = u16::from_le_bytes([data[pos], data[pos + 1]]);
            let price = f32_at(data, pos + 2);
            let avg = f32_at(data, pos + 6);
            let vol = u16::from_le_bytes([data[pos + 10], data[pos + 11]]);
            let unknown = u16::from_le_bytes([data[pos + 12], data[pos + 13]]);
            raw_ticks.push((
                minutes,
                price,
                avg,
                u32::from(vol) | (u32::from(unknown) << 16),
            ));
            let total_minutes = u32::from(minutes) + 1;
            let hour = (total_minutes / 60) % 24;
            let minute = total_minutes % 60;
            ticks.push((
                minutes,
                MACTickChartItem {
                    time: format!("{hour:02}:{minute:02}:00"),
                    price,
                    avg,
                    vol,
                    amount: f64::from(vol) * avg * 100.0,
                    unknown,
                    date_time: zero_datetime(),
                    pre_close: 0.0,
                },
            ));
            pos += 14;
        }
        let mut charts = Vec::new();
        if count > 0 {
            let mut current_day = 0usize;
            let mut day = new_mac_tick_day(&dates, &pre_closes, current_day);
            for index in 0..ticks.len() {
                day.ticks.push(ticks[index].1.clone());
                if current_day >= usize::from(count) - 1 {
                    continue;
                }
                if index + 1 < ticks.len() && ticks[index + 1].0 <= ticks[index].0 {
                    charts.push(day);
                    current_day += 1;
                    day = new_mac_tick_day(&dates, &pre_closes, current_day);
                }
            }
            charts.push(day);
            while charts.len() < usize::from(count) {
                charts.push(new_mac_tick_day(&dates, &pre_closes, charts.len()));
            }
        }
        let days = usize::from(self.request.days);
        if charts.len() > days {
            charts.truncate(days);
        }
        let mut reply = MACTickChartsReply {
            market,
            code,
            count: u16::try_from(charts.len()).unwrap_or(0),
            send_last,
            page_size,
            total,
            charts,
            raw_ticks,
            dates,
            pre_closes,
            server_count: count,
            ..Default::default()
        };
        for day in &mut reply.charts {
            if day.date.is_empty() {
                continue;
            }
            for tick in &mut day.ticks {
                tick.pre_close = day.pre_close;
                if let Some(datetime) = parse_day_time(&day.date, &tick.time) {
                    tick.date_time = datetime;
                }
            }
        }
        if pos + 120 <= data.len() {
            reply.name = gbk_to_utf8(&data[pos..pos + 44]);
            reply.decimal = data[pos + 44];
            reply.category = u16::from_le_bytes([data[pos + 45], data[pos + 46]]);
            reply.vol_unit = f32_at(data, pos + 47);
            let date_raw = u32::from_le_bytes([
                data[pos + 56],
                data[pos + 57],
                data[pos + 58],
                data[pos + 59],
            ]);
            let time_raw = u32::from_le_bytes([
                data[pos + 60],
                data[pos + 61],
                data[pos + 62],
                data[pos + 63],
            ]);
            reply.date_time = format_mac_quote_datetime(date_raw, time_raw);
            reply.pre_close = f32_at(data, pos + 64);
            reply.open = f32_at(data, pos + 68);
            reply.high = f32_at(data, pos + 72);
            reply.low = f32_at(data, pos + 76);
            reply.close = f32_at(data, pos + 80);
            reply.momentum = f32_at(data, pos + 84);
            reply.vol = u32::from_le_bytes([
                data[pos + 88],
                data[pos + 89],
                data[pos + 90],
                data[pos + 91],
            ]);
            reply.amount = f32_at(data, pos + 92);
            reply.turnover = f32_at(data, pos + 108);
            reply.avg = f32_at(data, pos + 112);
            reply.industry = u32::from_le_bytes([
                data[pos + 116],
                data[pos + 117],
                data[pos + 118],
                data[pos + 119],
            ]);
            reply.industry_code = mac_industry_board_symbol(reply.industry);
        }
        Ok(reply)
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

fn new_mac_tick_day(dates: &[u32; 5], pre_closes: &[f32; 5], index: usize) -> MACTickChartDay {
    let mut day = MACTickChartDay::default();
    if index < dates.len() && dates[index] != 0 {
        day.date = format_mac_date(dates[index]);
        day.pre_close = f64::from(pre_closes[index]);
    }
    day
}

fn format_mac_date(raw: u32) -> String {
    local_datetime_normalized(
        (raw / 10000) as i32,
        i64::from((raw % 10000) / 100),
        i64::from(raw % 100),
        0,
        0,
        0,
    )
    .map(|dt| dt.format("%Y-%m-%d").to_string())
    .unwrap_or_default()
}

fn parse_day_time(date: &str, time: &str) -> Option<NaiveDateTime> {
    let date = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    let time = chrono::NaiveTime::parse_from_str(time, "%H:%M:%S").ok()?;
    Some(date.and_time(time))
}

// ---------------------------------------------------------------------------
// MAC file list/download
// ---------------------------------------------------------------------------

/// Request for MAC file metadata.
#[derive(Debug, Clone)]
pub struct MACFileListRequest {
    pub offset: u32,
    pub filename: [u8; 70],
    pub reserved: [u8; 30],
}

impl Default for MACFileListRequest {
    fn default() -> Self {
        Self {
            offset: 0,
            filename: [0; 70],
            reserved: [0; 30],
        }
    }
}

/// MAC file metadata reply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MACFileListReply {
    pub offset: u32,
    pub size: u32,
    pub flag: i8,
    pub hash: String,
}

/// MAC file-metadata protocol.
#[derive(Debug, Clone)]
pub struct MACFileList {
    request: MACFileListRequest,
}

impl MACFileList {
    pub fn new(request: MACFileListRequest) -> Self {
        Self { request }
    }

    pub fn with_seq(request: MACFileListRequest, _seq_id: u32) -> Self {
        Self { request }
    }

    pub fn request(&self) -> &MACFileListRequest {
        &self.request
    }
}

impl Protocol for MACFileList {
    type Reply = MACFileListReply;

    fn method(&self) -> u16 {
        KMSG_MACFILELIST
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(104);
        payload.extend_from_slice(&self.request.offset.to_le_bytes());
        payload.extend_from_slice(&self.request.filename);
        payload.extend_from_slice(&self.request.reserved);
        build_ex(KMSG_MACFILELIST, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 41 {
            return Err(Error::Decode(format!(
                "invalid mac file list response length: {}",
                data.len()
            )));
        }
        Ok(MACFileListReply {
            offset: u32::from_le_bytes([data[0], data[1], data[2], data[3]]),
            size: u32::from_le_bytes([data[4], data[5], data[6], data[7]]),
            flag: data[8] as i8,
            hash: String::from_utf8_lossy(&data[9..41])
                .trim_end_matches('\0')
                .to_string(),
        })
    }
}

/// Request for a MAC file chunk.
#[derive(Debug, Clone)]
pub struct MACFileDownloadRequest {
    pub index: u32,
    pub offset: u32,
    pub size: u32,
    pub filename: [u8; 70],
    pub reserved: [u8; 30],
}

impl Default for MACFileDownloadRequest {
    fn default() -> Self {
        Self {
            index: 1,
            offset: 0,
            size: 30000,
            filename: [0; 70],
            reserved: [0; 30],
        }
    }
}

/// MAC file chunk reply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MACFileDownloadReply {
    pub index: u32,
    pub size: u32,
    pub data: Vec<u8>,
}

/// MAC file-download protocol.
#[derive(Debug, Clone)]
pub struct MACFileDownload {
    request: MACFileDownloadRequest,
}

impl MACFileDownload {
    pub fn new(mut request: MACFileDownloadRequest) -> Self {
        Self::normalize(&mut request);
        Self { request }
    }

    pub fn with_seq(mut request: MACFileDownloadRequest, _seq_id: u32) -> Self {
        Self::normalize(&mut request);
        Self { request }
    }

    fn normalize(request: &mut MACFileDownloadRequest) {
        if request.index == 0 {
            request.index = 1;
        }
        if request.size == 0 {
            request.size = 30000;
        }
    }

    pub fn request(&self) -> &MACFileDownloadRequest {
        &self.request
    }
}

impl Protocol for MACFileDownload {
    type Reply = MACFileDownloadReply;

    fn method(&self) -> u16 {
        KMSG_MACFILEDOWNLOAD
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(138);
        payload.extend_from_slice(&self.request.index.to_le_bytes());
        payload.extend_from_slice(&self.request.offset.to_le_bytes());
        payload.extend_from_slice(&self.request.size.to_le_bytes());
        payload.extend_from_slice(&self.request.filename);
        payload.extend_from_slice(&self.request.reserved);
        build_ex(KMSG_MACFILEDOWNLOAD, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 8 {
            return Err(Error::Decode(format!(
                "invalid mac file download response length: {}",
                data.len()
            )));
        }
        Ok(MACFileDownloadReply {
            index: u32::from_le_bytes([data[0], data[1], data[2], data[3]]),
            size: u32::from_le_bytes([data[4], data[5], data[6], data[7]]),
            data: data[8..].to_vec(),
        })
    }
}

// ---------------------------------------------------------------------------
// Self-contained JSON parser and conversion helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum JsonValue {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<JsonValue>),
}

struct JsonParser<'a> {
    data: &'a [u8],
    pos: usize,
}

fn parse_json(data: &[u8]) -> Option<JsonValue> {
    let mut parser = JsonParser { data, pos: 0 };
    let value = parser.value()?;
    parser.skip_ws();
    if parser.pos == data.len() {
        Some(value)
    } else {
        None
    }
}

impl<'a> JsonParser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.data.len() && self.data[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn value(&mut self) -> Option<JsonValue> {
        self.skip_ws();
        match *self.data.get(self.pos)? {
            b'n' => {
                self.expect(b"null")?;
                Some(JsonValue::Null)
            }
            b't' => {
                self.expect(b"true")?;
                Some(JsonValue::Bool(true))
            }
            b'f' => {
                self.expect(b"false")?;
                Some(JsonValue::Bool(false))
            }
            b'"' => Some(JsonValue::Str(self.string()?)),
            b'[' => self.array(),
            b'-' | b'0'..=b'9' => self.number(),
            _ => None,
        }
    }

    fn expect(&mut self, text: &[u8]) -> Option<()> {
        if self.data.get(self.pos..self.pos + text.len())? == text {
            self.pos += text.len();
            Some(())
        } else {
            None
        }
    }

    fn string(&mut self) -> Option<String> {
        if self.data.get(self.pos)? != &b'"' {
            return None;
        }
        self.pos += 1;
        let mut bytes = Vec::new();
        while let Some(&byte) = self.data.get(self.pos) {
            self.pos += 1;
            match byte {
                b'"' => return String::from_utf8(bytes).ok(),
                b'\\' => {
                    let escaped = *self.data.get(self.pos)?;
                    self.pos += 1;
                    match escaped {
                        b'"' => bytes.push(b'"'),
                        b'\\' => bytes.push(b'\\'),
                        b'/' => bytes.push(b'/'),
                        b'b' => bytes.push(8),
                        b'f' => bytes.push(12),
                        b'n' => bytes.push(b'\n'),
                        b'r' => bytes.push(b'\r'),
                        b't' => bytes.push(b'\t'),
                        b'u' => {
                            let hex = self.data.get(self.pos..self.pos + 4)?;
                            self.pos += 4;
                            let code =
                                u32::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?;
                            let ch = char::from_u32(code)?;
                            let mut buffer = [0u8; 4];
                            bytes.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
                        }
                        _ => return None,
                    }
                }
                other => bytes.push(other),
            }
        }
        None
    }

    fn number(&mut self) -> Option<JsonValue> {
        let start = self.pos;
        while let Some(&byte) = self.data.get(self.pos) {
            if matches!(byte, b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E') {
                self.pos += 1;
            } else {
                break;
            }
        }
        let text = std::str::from_utf8(&self.data[start..self.pos]).ok()?;
        text.parse::<f64>().ok().map(JsonValue::Num)
    }

    fn array(&mut self) -> Option<JsonValue> {
        if self.data.get(self.pos)? != &b'[' {
            return None;
        }
        self.pos += 1;
        let mut values = Vec::new();
        loop {
            self.skip_ws();
            if self.data.get(self.pos)? == &b']' {
                self.pos += 1;
                return Some(JsonValue::Arr(values));
            }
            values.push(self.value()?);
            self.skip_ws();
            match self.data.get(self.pos)? {
                b',' => self.pos += 1,
                b']' => {
                    self.pos += 1;
                    return Some(JsonValue::Arr(values));
                }
                _ => return None,
            }
        }
    }
}

fn any_to_string(value: &JsonValue) -> String {
    match value {
        JsonValue::Str(text) => text.clone(),
        JsonValue::Num(number) => format!("{number}"),
        JsonValue::Bool(flag) => flag.to_string(),
        JsonValue::Null => String::new(),
        JsonValue::Arr(_) => String::new(),
    }
}

fn any_to_int(value: &JsonValue) -> i64 {
    match value {
        JsonValue::Num(number) => *number as i64,
        JsonValue::Str(text) => text.parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

fn any_to_float(value: &JsonValue) -> f64 {
    match value {
        JsonValue::Num(number) => *number,
        JsonValue::Str(text) => text.parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    }
}

// ---------------------------------------------------------------------------
// MAC helper functions
// ---------------------------------------------------------------------------

fn unpack_unusual(event_type: u8, data: &[u8]) -> (String, String) {
    if data.len() < 13 {
        return (String::new(), String::new());
    }
    let v1 = data[0];
    let v2 = f32::from_bits(u32::from_le_bytes([data[1], data[2], data[3], data[4]]));
    let v3 = f32::from_bits(u32::from_le_bytes([data[5], data[6], data[7], data[8]]));
    let v4 = f32::from_bits(u32::from_le_bytes([data[9], data[10], data[11], data[12]]));
    let pair = |a: f32, b: f32| format!("{a:.2}/{b:.2}");
    let pct = |v: f32| format!("{:.2}%", v * 100.0);
    match event_type {
        0x03 => {
            if v1 == 0 {
                ("主力买入".to_string(), pair(v2, v3))
            } else {
                ("主力卖出".to_string(), pair(v2, v3))
            }
        }
        0x04 => ("加速拉升".to_string(), pct(v2)),
        0x05 => ("加速下跌".to_string(), String::new()),
        0x06 => ("低位反弹".to_string(), pct(v2)),
        0x07 => ("高位回落".to_string(), pct(v2)),
        0x08 => ("撑杆跳高".to_string(), pct(v2)),
        0x09 => ("平台跳水".to_string(), pct(v2)),
        0x0a => {
            if v2 < 0.0 {
                ("单笔冲跌".to_string(), pct(v2))
            } else {
                ("单笔冲涨".to_string(), pct(v2))
            }
        }
        0x0b => {
            if v3 == 0.0 {
                ("区间放量平".to_string(), format!("{v2:.1}倍"))
            } else if v3 < 0.0 {
                (
                    "区间放量跌".to_string(),
                    format!("{v2:.1}倍{:.2}%", v3 * 100.0),
                )
            } else {
                (
                    "区间放量涨".to_string(),
                    format!("{v2:.1}倍{:.2}%", v3 * 100.0),
                )
            }
        }
        0x0c => ("区间缩量".to_string(), String::new()),
        0x10 => ("大单托盘".to_string(), pair(v4, v3)),
        0x11 => ("大单压盘".to_string(), pair(v2, v3)),
        0x12 => ("大单锁盘".to_string(), String::new()),
        0x13 => ("竞价试买".to_string(), pair(v2, v3)),
        0x14 => {
            if data.len() < 10 {
                return (String::new(), String::new());
            }
            let sub_type = data[1];
            let uv2 = f32::from_bits(u32::from_le_bytes([data[2], data[3], data[4], data[5]]));
            let uv3 = f32::from_bits(u32::from_le_bytes([data[6], data[7], data[8], data[9]]));
            let direction = if v1 != 0 { "跌" } else { "涨" };
            let desc = match sub_type {
                0x01 => format!("逼近{direction}停"),
                0x02 => format!("封{direction}停板"),
                0x04 => format!("封{direction}大减"),
                0x05 => format!("打开{direction}停"),
                _ => String::new(),
            };
            (desc, pair(uv2, uv3))
        }
        0x15 => {
            let desc = match v1 {
                0x00 => "尾盘??",
                0x01 => "尾盘对倒",
                0x02 => "尾盘拉升",
                _ => "尾盘打压",
            };
            (desc.to_string(), format!("{:.2}%/{:.2}", v2 * 100.0, v3))
        }
        0x16 => {
            if v2 < 0.0 {
                ("盘中弱势".to_string(), pct(v2))
            } else {
                ("盘中强势".to_string(), pct(v2))
            }
        }
        0x1d => ("急速拉升".to_string(), pct(v2)),
        0x1e => ("急速下跌".to_string(), pct(v2)),
        _ => (String::new(), String::new()),
    }
}

static MAC_INDUSTRY_MAP: &[(&str, &str)] = &[
    ("1001", "881002"),
    ("1102", "881008"),
    ("1103", "881011"),
    ("1201", "881016"),
    ("1202", "881019"),
    ("1203", "881026"),
    ("1204", "881034"),
    ("1205", "881044"),
    ("1206", "881051"),
    ("1207", "881055"),
    ("1208", "881104"),
    ("1301", "881062"),
    ("1302", "881065"),
    ("1303", "881069"),
    ("1401", "881071"),
    ("1402", "881075"),
    ("1403", "881078"),
    ("1404", "881082"),
    ("1405", "881087"),
    ("1501", "881091"),
    ("1502", "881094"),
    ("1503", "881097"),
    ("2001", "881106"),
    ("2002", "881111"),
    ("2003", "881115"),
    ("2004", "881116"),
    ("2005", "881119"),
    ("2006", "881123"),
    ("2007", "881127"),
    ("2102", "881130"),
    ("2103", "881136"),
    ("2104", "881139"),
    ("2105", "881140"),
    ("2106", "881144"),
    ("2201", "881151"),
    ("2202", "881157"),
    ("2203", "881162"),
    ("2301", "881167"),
    ("2302", "881171"),
    ("2303", "881177"),
    ("2304", "881180"),
    ("2401", "881184"),
    ("2402", "881187"),
    ("2403", "881190"),
    ("2404", "881194"),
    ("2406", "881198"),
    ("2501", "881200"),
    ("2503", "881204"),
    ("2504", "881205"),
    ("2505", "881206"),
    ("2506", "881207"),
    ("2601", "881212"),
    ("2602", "881215"),
    ("2603", "881218"),
    ("2604", "881224"),
    ("2605", "881227"),
    ("2701", "881231"),
    ("2702", "881234"),
    ("2703", "881241"),
    ("2704", "881247"),
    ("2705", "881252"),
    ("2706", "881256"),
    ("2707", "881257"),
    ("3001", "881261"),
    ("3002", "881262"),
    ("3003", "881268"),
    ("3004", "881275"),
    ("3005", "881282"),
    ("3006", "881285"),
    ("3101", "881287"),
    ("3102", "881288"),
    ("3103", "881289"),
    ("3104", "881290"),
    ("3105", "881291"),
    ("3201", "881293"),
    ("3202", "881294"),
    ("3203", "881303"),
    ("3204", "881310"),
    ("3205", "881313"),
    ("4001", "881319"),
    ("4002", "881326"),
    ("4003", "881329"),
    ("4004", "881333"),
    ("4005", "881336"),
    ("4101", "881338"),
    ("4102", "881344"),
    ("4103", "881347"),
    ("4201", "881352"),
    ("4202", "881355"),
    ("4203", "881359"),
    ("4204", "881364"),
    ("4301", "881369"),
    ("4302", "881370"),
    ("4303", "881373"),
    ("4304", "881376"),
    ("4306", "881380"),
    ("4307", "881384"),
    ("5001", "881386"),
    ("5002", "881389"),
    ("5101", "881394"),
    ("5102", "881395"),
    ("5103", "881396"),
    ("5201", "881406"),
    ("5202", "881407"),
    ("5203", "881410"),
    ("5204", "881415"),
    ("5205", "881416"),
    ("5301", "881418"),
    ("5302", "881422"),
    ("6001", "881427"),
    ("6002", "881428"),
    ("6003", "881429"),
    ("6005", "881432"),
    ("6006", "881436"),
    ("6101", "881442"),
    ("6102", "881446"),
    ("6103", "881449"),
    ("6104", "881452"),
    ("6201", "881459"),
    ("6202", "881467"),
    ("6203", "881468"),
    ("6301", "881470"),
    ("6302", "881471"),
    ("6303", "881476"),
    ("9901", "881478"),
];

fn mac_industry_board_symbol(industry: u32) -> String {
    if industry == 0 {
        return String::new();
    }
    let key = format!("{:04}", industry % 10000);
    MAC_INDUSTRY_MAP
        .iter()
        .find_map(|(code, symbol)| (*code == key.as_str()).then(|| (*symbol).to_string()))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbol_info_request_layout() {
        let protocol = MACSymbolInfo::with_seq(
            MACSymbolInfoRequest {
                market: 0,
                code: code22("000001"),
                one: 0,
                reserved: [0; 12],
            },
            1,
        );
        assert_eq!(protocol.request().one, 1);
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 12 + 40);
        assert_eq!(frame[0], 0x01);
        assert_eq!(frame[5], 0x01);
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 42);
        assert_eq!(
            u16::from_le_bytes(frame[10..12].try_into().unwrap()),
            0x122a
        );
    }

    #[test]
    fn capital_flow_request_uses_generic_head() {
        let protocol = MACCapitalFlow::with_seq(MACCapitalFlowRequest::default(), 1);
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 12 + 47);
        assert_eq!(frame[0], 0x02);
        assert_eq!(
            u16::from_le_bytes(frame[10..12].try_into().unwrap()),
            0x1218
        );
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 49);
    }

    #[test]
    fn kline_offset_request_and_reply() {
        let protocol = MACKLineOffset::with_seq(MACKLineOffsetRequest::default(), 1);
        assert_eq!(protocol.request().count, 128000);
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 12 + 13);
        assert_eq!(
            u16::from_le_bytes(frame[10..12].try_into().unwrap()),
            0x124a
        );
        let mut data = vec![0u8; 8];
        data[..4].copy_from_slice(&123u32.to_be_bytes());
        data[4..].copy_from_slice(&7u32.to_le_bytes());
        let reply = protocol
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.total, 123);
        assert_eq!(reply.returned, 7);
    }

    #[test]
    fn symbol_info_parses_fixed_layout() {
        let mut data = vec![0u8; 194];
        data[8..10].copy_from_slice(&1u16.to_le_bytes());
        data[10..16].copy_from_slice(b"600519");
        data[32..38].copy_from_slice(b"TEST  ");
        data[96..100].copy_from_slice(&20261209u32.to_le_bytes());
        data[100..104].copy_from_slice(&103000u32.to_le_bytes());
        data[108..112].copy_from_slice(&12.5f32.to_le_bytes());
        data[182..186].copy_from_slice(&1.25f32.to_le_bytes());
        let protocol = MACSymbolInfo::with_seq(MACSymbolInfoRequest::default(), 0);
        let reply = protocol
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.market, 1);
        assert_eq!(reply.code, "600519");
        assert_eq!(reply.pre_close, 12.5);
        assert_eq!(reply.vr, 1.25);
        assert_eq!(
            reply.date_time.format("%Y-%m-%d %H:%M:%S").to_string(),
            "2026-12-09 10:30:00"
        );
    }

    #[test]
    fn tick_charts_request_layout() {
        let protocol = MACTickCharts::with_seq(MACTickChartsRequest::default(), 1);
        assert_eq!(protocol.request().days, 5);
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 12 + 38);
        assert_eq!(
            u16::from_le_bytes(frame[10..12].try_into().unwrap()),
            0x123e
        );
    }

    #[test]
    fn file_download_request_layout() {
        let protocol = MACFileDownload::with_seq(MACFileDownloadRequest::default(), 1);
        assert_eq!(protocol.request().index, 1);
        assert_eq!(protocol.request().size, 30000);
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 124);
        assert_eq!(
            u16::from_le_bytes(frame[10..12].try_into().unwrap()),
            0x1217
        );
    }

    #[test]
    fn json_parser_handles_rows() {
        let value = parse_json(br#"[[1,2.5],[3,"4"]]"#).unwrap();
        let JsonValue::Arr(rows) = value else {
            panic!("expected array");
        };
        assert_eq!(rows.len(), 2);
        let JsonValue::Arr(first) = &rows[0] else {
            panic!("expected first row");
        };
        assert_eq!(any_to_float(&first[0]), 1.0);
        assert_eq!(any_to_int(&first[1]), 2);
    }

    #[test]
    fn industry_mapping() {
        assert_eq!(mac_industry_board_symbol(0), "");
        assert_eq!(mac_industry_board_symbol(1001), "881002");
        assert_eq!(mac_industry_board_symbol(9999), "");
    }
}
