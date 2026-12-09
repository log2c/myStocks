//! Extended-market (Ex) protocols, byte-compatible with the Go `proto/ex_*.go` files.
//!
//! Every Ex request uses the extended header:
//! `head=0x01, customize=0, packet_type=0x01, len=2+payload, method`, which maps
//! onto [`crate::protocols::common::generic_frame`].

use crate::codec::{decode_date_num, gbk_to_utf8, local_datetime_normalized};
use crate::protocols::common::{Level, Protocol};
use crate::wire::{
    RespHeader, KMSG_EXBOARDLIST, KMSG_EXCATEGORYLIST, KMSG_EXCHARTSAMPLING, KMSG_EXCOUNT,
    KMSG_EXFILEDOWNLOAD, KMSG_EXFILEMETA, KMSG_EXHISTORYTICKCHART, KMSG_EXHISTORYTRANSACTION,
    KMSG_EXKLINE, KMSG_EXKLINE2, KMSG_EXLIST, KMSG_EXLIST_EXTRA, KMSG_EXLOGIN, KMSG_EXMAPPING2562,
    KMSG_EXQUOTES, KMSG_EXQUOTES2, KMSG_EXQUOTESINGLE, KMSG_EXQUOTESLIST,
    KMSG_EXQUOTES_EXPERIMENT1, KMSG_EXQUOTES_EXPERIMENT2, KMSG_EXSERVERINFO, KMSG_EXTABLE,
    KMSG_EXTABLEDETAIL, KMSG_EXTICKCHART,
};
use crate::{Error, Result};

fn ex_frame(method: u16, payload: &[u8]) -> Result<Vec<u8>> {
    crate::protocols::common::generic_frame(0x01, 0, 0x01, method, payload)
}

fn code_fixed<const N: usize>(code: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let bytes = code.as_bytes();
    let n = bytes.len().min(N);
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

fn u16_at(data: &[u8], pos: usize) -> u16 {
    u16::from_le_bytes([data[pos], data[pos + 1]])
}

fn u32_at(data: &[u8], pos: usize) -> u32 {
    u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]])
}

fn hex_encode(data: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(data.len() * 2);
    for byte in data {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

fn decode_hex(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut index = 0;
    while index + 1 < bytes.len() {
        let high = hex_value(bytes[index]);
        let low = hex_value(bytes[index + 1]);
        out.push((high << 4) | low);
        index += 2;
    }
    out
}

fn hex_value(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        _ => 0,
    }
}

fn ex_goods_type_name(goods_type: u8) -> &'static str {
    match goods_type {
        1 => "STOCK",
        2 => "HK",
        3 => "FUTURES",
        4 => "FX",
        5 => "INDEX",
        6 => "VALUATION",
        7 => "MONEY",
        8 => "FUND",
        9 => "MONETARY_FUND",
        10 => "INDICATOR",
        11 => "MIRROR",
        12 => "OPTION",
        13 => "US",
        14 => "DE",
        15 => "SG",
        _ => "",
    }
}

fn ex_action(code: u16) -> &'static str {
    match code {
        0 => "BUY",
        1 => "SELL",
        2 => "NEUTRAL",
        _ => "",
    }
}

fn date_text(raw: u32) -> String {
    local_datetime_normalized(
        (raw / 10000) as i32,
        i64::from((raw % 10000) / 100),
        i64::from(raw % 100),
        0,
        0,
        0,
    )
    .map(|dt| dt.format("%Y-%m-%d").to_string())
    .unwrap_or_else(|| {
        format!(
            "{:04}-{:02}-{:02}",
            raw / 10000,
            (raw % 10000) / 100,
            raw % 100
        )
    })
}

// ---------------------------------------------------------------------------
// Login / server info
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExLoginReply {
    pub date_time: String,
    pub server_name: String,
    pub desc: String,
    #[cfg_attr(feature = "serde", serde(rename = "IP"))]
    pub ip: String,
    pub unknown: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ExLogin {
    payload: Vec<u8>,
}

impl ExLogin {
    pub fn new() -> Self {
        Self {
            payload: decode_hex(EX_LOGIN_HEX),
        }
    }

    pub fn with_seq(_seq_id: u32) -> Self {
        Self::new()
    }
}

impl Default for ExLogin {
    fn default() -> Self {
        Self::new()
    }
}

impl Protocol for ExLogin {
    type Reply = ExLoginReply;

    fn method(&self) -> u16 {
        KMSG_EXLOGIN
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        ex_frame(KMSG_EXLOGIN, &self.payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 299 {
            return Err(Error::Decode("ex login response too short".to_string()));
        }
        let year = u16_at(data, 53);
        let date_time = local_datetime_normalized(
            i32::from(year),
            i64::from(data[55]),
            i64::from(data[56]),
            i64::from(data[58]),
            i64::from(data[57]),
            i64::from(data[60]),
        )
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default();
        Ok(ExLoginReply {
            date_time,
            server_name: gbk_to_utf8(&data[61..82]),
            desc: gbk_to_utf8(&data[93..244]),
            ip: gbk_to_utf8(&data[247..299]),
            unknown: vec![
                f32_at(data, 82).to_string(),
                data[86].to_string(),
                u16_at(data, 87).to_string(),
                u16_at(data, 89).to_string(),
                u16_at(data, 91).to_string(),
                data[244].to_string(),
                data[245].to_string(),
                data[246].to_string(),
            ],
        })
    }
}

const EX_LOGIN_HEX: &str = "e5bb1c2fafe525941f32c6e5d53dfb415b734cc9cdbf0ac92021bfdd1eb06d22d008884c1611cb1378f6abd824d899d21f32c6e5d53dfb411f32c6e5d53dfb41a9325ac935dc0837335a16e4ce17c1bb";

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExServerInfoReply {
    pub delay: u32,
    pub info: String,
    pub version: String,
    pub server_sign: String,
    pub server_sign2: String,
    pub time_now: String,
    pub server_name: String,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct ExServerInfo;

impl ExServerInfo {
    pub fn new() -> Self {
        Self
    }
    pub fn with_seq(_seq_id: u32) -> Self {
        Self
    }
}

impl Default for ExServerInfo {
    fn default() -> Self {
        Self::new()
    }
}

impl Protocol for ExServerInfo {
    type Reply = ExServerInfoReply;

    fn method(&self) -> u16 {
        KMSG_EXSERVERINFO
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        ex_frame(KMSG_EXSERVERINFO, &[])
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 327 {
            return Err(Error::Decode(
                "ex server info response too short".to_string(),
            ));
        }
        let date_now = u32_at(data, 80);
        let time_now = u32_at(data, 84);
        let time_text = local_datetime_normalized(
            (date_now / 10000) as i32,
            i64::from((date_now % 10000) / 100),
            i64::from(date_now % 100),
            i64::from(time_now / 10000),
            i64::from((time_now % 10000) / 100),
            i64::from(time_now % 100),
        )
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default();
        let name = gbk_to_utf8(&data[159..189]);
        Ok(ExServerInfoReply {
            delay: u32_at(data, 0),
            info: gbk_to_utf8(&data[16..41]),
            version: gbk_to_utf8(&data[41..70]),
            server_sign: gbk_to_utf8(&data[117..130]),
            server_sign2: gbk_to_utf8(&data[240..253]),
            time_now: time_text,
            server_name: name.clone(),
            name,
        })
    }
}

// ---------------------------------------------------------------------------
// Count / category / list
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetCountReply {
    pub count: u32,
}

#[derive(Debug, Clone)]
pub struct ExGetCount;

impl ExGetCount {
    pub fn new() -> Self {
        Self
    }
    pub fn with_seq(_seq_id: u32) -> Self {
        Self
    }
}

impl Default for ExGetCount {
    fn default() -> Self {
        Self::new()
    }
}

impl Protocol for ExGetCount {
    type Reply = ExGetCountReply;

    fn method(&self) -> u16 {
        KMSG_EXCOUNT
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        ex_frame(KMSG_EXCOUNT, &[])
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 23 {
            return Err(Error::Decode("ex count response too short".to_string()));
        }
        Ok(ExGetCountReply {
            count: u32_at(data, 19),
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExCategoryItem {
    pub goods_type: u8,
    pub goods_type_name: String,
    pub market: u8,
    pub name: String,
    pub code: u8,
    pub abbr: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetCategoryListReply {
    pub count: u16,
    pub list: Vec<ExCategoryItem>,
}

#[derive(Debug, Clone)]
pub struct ExGetCategoryList;

impl ExGetCategoryList {
    pub fn new() -> Self {
        Self
    }
    pub fn with_seq(_seq_id: u32) -> Self {
        Self
    }
}

impl Default for ExGetCategoryList {
    fn default() -> Self {
        Self::new()
    }
}

impl Protocol for ExGetCategoryList {
    type Reply = ExGetCategoryListReply;

    fn method(&self) -> u16 {
        KMSG_EXCATEGORYLIST
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        ex_frame(KMSG_EXCATEGORYLIST, &[])
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 2 {
            return Err(Error::Decode(
                "ex category list response too short".to_string(),
            ));
        }
        let count = u16_at(data, 0);
        let mut list = Vec::with_capacity(count as usize);
        for index in 0..count {
            let base = 2 + usize::from(index) * 64;
            if base + 64 > data.len() {
                return Err(Error::Decode(format!("invalid ex category item {index}")));
            }
            let goods_type = data[base];
            list.push(ExCategoryItem {
                goods_type,
                goods_type_name: ex_goods_type_name(goods_type).to_string(),
                market: goods_type,
                name: gbk_to_utf8(&data[base + 1..base + 33]),
                code: data[base + 33],
                abbr: gbk_to_utf8(&data[base + 34..base + 64]),
            });
        }
        Ok(ExGetCategoryListReply { count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetListRequest {
    pub start: u32,
    pub count: u16,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExListItem {
    pub market: u8,
    pub category: u8,
    pub code: String,
    pub name: String,
    pub desc: Vec<f64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetListReply {
    pub start: u32,
    pub count: u16,
    pub list: Vec<ExListItem>,
}

#[derive(Debug, Clone)]
pub struct ExGetList {
    request: ExGetListRequest,
}

impl ExGetList {
    pub fn new(request: ExGetListRequest) -> Self {
        Self { request }
    }
    pub fn with_seq(request: ExGetListRequest, _seq_id: u32) -> Self {
        Self { request }
    }
    pub fn request(&self) -> &ExGetListRequest {
        &self.request
    }
}

impl Protocol for ExGetList {
    type Reply = ExGetListReply;

    fn method(&self) -> u16 {
        KMSG_EXLIST
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(6);
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        payload.extend_from_slice(&self.request.count.to_le_bytes());
        ex_frame(KMSG_EXLIST, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 6 {
            return Err(Error::Decode("ex list response too short".to_string()));
        }
        let start = u32_at(data, 0);
        let count = u16_at(data, 4);
        let mut list = Vec::with_capacity(count as usize);
        for index in 0..count {
            let base = 6 + usize::from(index) * 64;
            if base + 64 > data.len() {
                return Err(Error::Decode(format!("invalid ex list item {index}")));
            }
            let mut desc = Vec::with_capacity(12);
            desc.push(f64::from(data[base + 2]));
            desc.push(f64::from(u16_at(data, base + 3)));
            desc.push(f32_at(data, base + 40));
            desc.push(f32_at(data, base + 44));
            for offset in 0..8 {
                desc.push(f64::from(u16_at(data, base + 48 + offset * 2)));
            }
            list.push(ExListItem {
                market: data[base],
                category: data[base + 1],
                code: gbk_to_utf8(&data[base + 5..base + 14]),
                name: gbk_to_utf8(&data[base + 14..base + 40]),
                desc,
            });
        }
        Ok(ExGetListReply { start, count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetListExtraRequest {
    pub a: u16,
    pub b: u16,
    pub count: u16,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExExtraListItem {
    pub category: u8,
    pub code: String,
    pub flag: u8,
    pub values: Vec<u16>,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetListExtraReply {
    pub start: u32,
    pub count: u16,
    pub list: Vec<ExExtraListItem>,
}

#[derive(Debug, Clone)]
pub struct ExGetListExtra {
    request: ExGetListExtraRequest,
}

impl ExGetListExtra {
    pub fn new(mut request: ExGetListExtraRequest) -> Self {
        if request.count == 0 {
            request.count = 500;
        }
        Self { request }
    }
    pub fn with_seq(mut request: ExGetListExtraRequest, _seq_id: u32) -> Self {
        if request.count == 0 {
            request.count = 500;
        }
        Self { request }
    }
    pub fn request(&self) -> &ExGetListExtraRequest {
        &self.request
    }
}

impl Protocol for ExGetListExtra {
    type Reply = ExGetListExtraReply;

    fn method(&self) -> u16 {
        KMSG_EXLIST_EXTRA
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(6);
        payload.extend_from_slice(&self.request.a.to_le_bytes());
        payload.extend_from_slice(&self.request.b.to_le_bytes());
        payload.extend_from_slice(&self.request.count.to_le_bytes());
        ex_frame(KMSG_EXLIST_EXTRA, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 6 {
            return Err(Error::Decode(
                "ex list extra response too short".to_string(),
            ));
        }
        let start = u32_at(data, 0);
        let count = u16_at(data, 4);
        let mut list = Vec::with_capacity(count as usize);
        for index in 0..count {
            let base = 6 + usize::from(index) * 34;
            if base + 34 > data.len() {
                return Err(Error::Decode(format!("invalid ex list extra item {index}")));
            }
            let mut values = Vec::with_capacity(12);
            for offset in 0..12 {
                values.push(u16_at(data, base + 10 + offset * 2));
            }
            list.push(ExExtraListItem {
                category: data[base],
                code: gbk_to_utf8(&data[base + 1..base + 9]),
                flag: data[base + 9],
                values,
            });
        }
        Ok(ExGetListExtraReply { start, count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

// ---------------------------------------------------------------------------
// Quotes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExStock {
    pub category: u8,
    pub code: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExQuoteItem {
    pub category: u8,
    pub code: String,
    pub active: u32,
    pub pre_close: f64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub open_position: i64,
    pub add_position: i64,
    pub vol: i64,
    pub cur_vol: i64,
    pub amount: f64,
    pub in_vol: i64,
    pub out_vol: i64,
    pub hold_position: i64,
    pub unknown14: i64,
    pub bid_levels: Vec<Level>,
    pub ask_levels: Vec<Level>,
    pub settlement: f64,
    pub avg: f64,
    pub pre_settlement: f64,
    pub pre_vol: f64,
    pub day3_raise: f64,
    pub settlement2: f64,
    pub date: String,
    pub raise_speed: f64,
    pub unknown1: u16,
    pub unknown2: u32,
    pub unknown3: Vec<u32>,
    pub unknown7: f64,
    pub unknown8: f64,
    pub unknown9: u32,
    pub unknown10: f64,
    pub unknown11: u16,
    pub unknown12: u8,
}

fn parse_ex_quote_item(data: &[u8], code_len: usize) -> Result<ExQuoteItem> {
    if data.len() < 291 + code_len {
        return Err(Error::Decode(format!(
            "invalid ex quote item length: {}",
            data.len()
        )));
    }
    let mut pos = 1 + code_len;
    let mut item = ExQuoteItem {
        category: data[0],
        code: gbk_to_utf8(&data[1..1 + code_len]),
        ..Default::default()
    };
    item.active = u32_at(data, pos);
    pos += 4;
    item.pre_close = f32_at(data, pos);
    pos += 4;
    item.open = f32_at(data, pos);
    pos += 4;
    item.high = f32_at(data, pos);
    pos += 4;
    item.low = f32_at(data, pos);
    pos += 4;
    item.close = f32_at(data, pos);
    pos += 4;
    item.open_position = i64::from(u32_at(data, pos));
    pos += 4;
    item.add_position = i64::from(u32_at(data, pos));
    pos += 4;
    item.vol = i64::from(u32_at(data, pos));
    pos += 4;
    item.cur_vol = i64::from(u32_at(data, pos));
    pos += 4;
    item.amount = f32_at(data, pos);
    pos += 4;
    item.in_vol = i64::from(u32_at(data, pos));
    pos += 4;
    item.out_vol = i64::from(u32_at(data, pos));
    pos += 4;
    item.unknown14 = i64::from(u32_at(data, pos));
    pos += 4;
    item.hold_position = i64::from(u32_at(data, pos));
    pos += 4;

    let mut bid = Vec::with_capacity(5);
    for i in 0..5 {
        bid.push(Level {
            price: f32_at(data, pos + i * 4),
            vol: 0,
        });
    }
    pos += 20;
    for (i, level) in bid.iter_mut().enumerate() {
        level.vol = i64::from(u32_at(data, pos + i * 4));
    }
    pos += 20;
    let mut ask = Vec::with_capacity(5);
    for i in 0..5 {
        ask.push(Level {
            price: f32_at(data, pos + i * 4),
            vol: 0,
        });
    }
    pos += 20;
    for (i, level) in ask.iter_mut().enumerate() {
        level.vol = i64::from(u32_at(data, pos + i * 4));
    }
    pos += 20;
    item.bid_levels = bid;
    item.ask_levels = ask;

    item.unknown1 = u16_at(data, pos);
    pos += 2;
    item.settlement = f32_at(data, pos);
    pos += 4;
    item.unknown2 = u32_at(data, pos);
    pos += 4;
    item.avg = f32_at(data, pos);
    pos += 4;
    item.pre_settlement = f32_at(data, pos);
    pos += 4;
    for i in 0..4 {
        item.unknown3.push(u32_at(data, pos + i * 4));
    }
    pos += 16;
    item.pre_close = f32_at(data, pos);
    pos += 4;
    pos += 12;
    item.pre_vol = f32_at(data, pos);
    pos += 4;
    item.unknown7 = f32_at(data, pos);
    pos += 4;
    pos += 12;
    item.unknown8 = f32_at(data, pos);
    pos += 4;
    item.day3_raise = f32_at(data, pos);
    pos += 4;
    pos += 25;
    item.settlement2 = f32_at(data, pos);
    pos += 4;
    let date_raw = u32_at(data, pos);
    pos += 4;
    item.unknown9 = u32_at(data, pos);
    pos += 4;
    item.raise_speed = f32_at(data, pos);
    pos += 4;
    item.unknown10 = f32_at(data, pos);
    pos += 4;
    pos += 24;
    item.unknown11 = u16_at(data, pos);
    pos += 2;
    item.unknown12 = data[pos];
    item.date = if date_raw == 0 {
        "1900-01-01".to_string()
    } else {
        local_datetime_normalized(
            (date_raw / 10000) as i32,
            i64::from((date_raw % 10000) / 100),
            i64::from(date_raw % 100),
            0,
            0,
            0,
        )
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| date_text(date_raw))
    };
    Ok(item)
}

fn parse_ex_quotes_reply(data: &[u8]) -> Result<(u16, Vec<ExQuoteItem>)> {
    if data.len() < 10 {
        return Err(Error::Decode("ex quotes response too short".to_string()));
    }
    let count = u16_at(data, 8);
    let mut list = Vec::with_capacity(count as usize);
    for index in 0..count {
        let base = 10 + usize::from(index) * 314;
        if base + 314 > data.len() {
            return Err(Error::Decode(format!("invalid ex quotes item {index}")));
        }
        list.push(parse_ex_quote_item(&data[base..base + 314], 23)?);
    }
    Ok((count, list))
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetQuotesListRequest {
    pub category: u8,
    pub sort_type: u16,
    pub start: u16,
    pub count: u16,
    pub sort_reverse: u16,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetQuotesListReply {
    pub count: u16,
    pub list: Vec<ExQuoteItem>,
}

#[derive(Debug, Clone)]
pub struct ExGetQuotesList {
    request: ExGetQuotesListRequest,
}

impl ExGetQuotesList {
    pub fn new(request: ExGetQuotesListRequest) -> Self {
        Self { request }
    }
    pub fn with_seq(request: ExGetQuotesListRequest, _seq_id: u32) -> Self {
        Self { request }
    }
    pub fn request(&self) -> &ExGetQuotesListRequest {
        &self.request
    }
}

impl Protocol for ExGetQuotesList {
    type Reply = ExGetQuotesListReply;

    fn method(&self) -> u16 {
        KMSG_EXQUOTESLIST
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(9);
        payload.push(self.request.category);
        payload.extend_from_slice(&self.request.sort_type.to_le_bytes());
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        payload.extend_from_slice(&self.request.count.to_le_bytes());
        payload.extend_from_slice(&self.request.sort_reverse.to_le_bytes());
        ex_frame(KMSG_EXQUOTESLIST, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        let (count, list) = parse_ex_quotes_reply(data)?;
        Ok(ExGetQuotesListReply { count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetQuoteRequest {
    pub category: u8,
    pub code: [u8; 9],
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetQuoteReply {
    pub item: ExQuoteItem,
}

#[derive(Debug, Clone)]
pub struct ExGetQuote {
    request: ExGetQuoteRequest,
}

impl ExGetQuote {
    pub fn new(request: ExGetQuoteRequest) -> Self {
        Self { request }
    }
    pub fn with_seq(request: ExGetQuoteRequest, _seq_id: u32) -> Self {
        Self { request }
    }
    pub fn request(&self) -> &ExGetQuoteRequest {
        &self.request
    }
}

impl Protocol for ExGetQuote {
    type Reply = ExGetQuoteReply;

    fn method(&self) -> u16 {
        KMSG_EXQUOTESINGLE
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(10);
        payload.push(self.request.category);
        payload.extend_from_slice(&self.request.code);
        ex_frame(KMSG_EXQUOTESINGLE, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        Ok(ExGetQuoteReply {
            item: parse_ex_quote_item(data, 9)?,
        })
    }
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetQuotesRequest {
    pub stocks: Vec<ExStock>,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetQuotesReply {
    pub count: u16,
    pub list: Vec<ExQuoteItem>,
}

fn ex_quotes_payload(stocks: &[ExStock], prefix: &[u8]) -> Vec<u8> {
    let mut payload = Vec::with_capacity(prefix.len() + 2 + stocks.len() * 24);
    payload.extend_from_slice(prefix);
    payload.extend_from_slice(&(stocks.len() as u16).to_le_bytes());
    for stock in stocks {
        payload.push(stock.category);
        payload.extend_from_slice(&code_fixed::<23>(&stock.code));
    }
    payload
}

#[derive(Debug, Clone)]
pub struct ExGetQuotes {
    request: ExGetQuotesRequest,
}

impl ExGetQuotes {
    pub fn new(request: ExGetQuotesRequest) -> Self {
        Self { request }
    }
    pub fn with_seq(request: ExGetQuotesRequest, _seq_id: u32) -> Self {
        Self { request }
    }
    pub fn request(&self) -> &ExGetQuotesRequest {
        &self.request
    }
}

impl Protocol for ExGetQuotes {
    type Reply = ExGetQuotesReply;

    fn method(&self) -> u16 {
        KMSG_EXQUOTES
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut prefix = Vec::with_capacity(10);
        prefix.push(5);
        prefix.extend_from_slice(&[0u8; 7]);
        let payload = ex_quotes_payload(&self.request.stocks, &prefix);
        ex_frame(KMSG_EXQUOTES, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        let (count, list) = parse_ex_quotes_reply(data)?;
        Ok(ExGetQuotesReply { count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

#[derive(Debug, Clone)]
pub struct ExGetQuotes2 {
    request: ExGetQuotesRequest,
}

impl ExGetQuotes2 {
    pub fn new(request: ExGetQuotesRequest) -> Self {
        Self { request }
    }
    pub fn with_seq(request: ExGetQuotesRequest, _seq_id: u32) -> Self {
        Self { request }
    }
    pub fn request(&self) -> &ExGetQuotesRequest {
        &self.request
    }
}

impl Protocol for ExGetQuotes2 {
    type Reply = ExGetQuotesReply;

    fn method(&self) -> u16 {
        KMSG_EXQUOTES2
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut prefix = Vec::with_capacity(10);
        prefix.extend_from_slice(&2u16.to_le_bytes());
        prefix.extend_from_slice(&3148u16.to_le_bytes());
        prefix.extend_from_slice(&0u16.to_le_bytes());
        prefix.extend_from_slice(&600u16.to_le_bytes());
        let payload = ex_quotes_payload(&self.request.stocks, &prefix);
        ex_frame(KMSG_EXQUOTES2, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        let (count, list) = parse_ex_quotes_reply(data)?;
        Ok(ExGetQuotesReply { count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

// ---------------------------------------------------------------------------
// K-line
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetKLineRequest {
    pub category: u8,
    pub code: [u8; 9],
    pub period: u16,
    pub times: u16,
    pub start: u32,
    pub count: u16,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExKLineItem {
    pub date_time: chrono::NaiveDateTime,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub amount: f64,
    pub vol: u32,
    pub pre_close: f64,
    pub rise_price: f64,
    pub rise_rate: f64,
}

impl ExKLineItem {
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

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetKLineReply {
    pub category: u8,
    pub name: String,
    pub period: u16,
    pub times: u16,
    pub start: u32,
    pub count: u16,
    pub list: Vec<ExKLineItem>,
}

#[derive(Debug, Clone)]
pub struct ExGetKLine {
    request: ExGetKLineRequest,
}

impl ExGetKLine {
    pub fn new(mut request: ExGetKLineRequest) -> Self {
        request.count = request.count.wrapping_add(1);
        if request.times == 0 {
            request.times = 1;
        }
        Self { request }
    }
    pub fn with_seq(mut request: ExGetKLineRequest, _seq_id: u32) -> Self {
        request.count = request.count.wrapping_add(1);
        if request.times == 0 {
            request.times = 1;
        }
        Self { request }
    }
    pub fn request(&self) -> &ExGetKLineRequest {
        &self.request
    }
}

impl Protocol for ExGetKLine {
    type Reply = ExGetKLineReply;

    fn method(&self) -> u16 {
        KMSG_EXKLINE
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(20);
        payload.push(self.request.category);
        payload.extend_from_slice(&self.request.code);
        payload.extend_from_slice(&self.request.period.to_le_bytes());
        payload.extend_from_slice(&self.request.times.to_le_bytes());
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        payload.extend_from_slice(&self.request.count.to_le_bytes());
        ex_frame(KMSG_EXKLINE, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 20 {
            return Err(Error::Decode("ex kline response too short".to_string()));
        }
        let category = data[0];
        let name = gbk_to_utf8(&data[1..10]);
        let period = u16_at(data, 10);
        let times = u16_at(data, 12);
        let start = u32_at(data, 14);
        let mut count = u16_at(data, 18);
        let mut pos = 20usize;
        let mut pre_close_raw = 0.0f64;
        let mut list = Vec::with_capacity(count as usize);
        for index in 0..count {
            if pos + 32 > data.len() {
                return Err(Error::Decode(format!("invalid ex kline item {index}")));
            }
            let date_num = u32_at(data, pos);
            let date_time = decode_date_num(period, date_num)
                .ok_or_else(|| Error::Decode(format!("invalid ex kline datetime: {date_num}")))?;
            let mut item = ExKLineItem {
                date_time,
                open: f32_at(data, pos + 4),
                high: f32_at(data, pos + 8),
                low: f32_at(data, pos + 12),
                close: f32_at(data, pos + 16),
                amount: f32_at(data, pos + 20),
                vol: u32_at(data, pos + 24),
                pre_close: pre_close_raw,
                ..Default::default()
            };
            pre_close_raw = f32_at(data, pos + 16);
            item.rise_rate = item.rise_rate();
            item.rise_price = item.rise_price();
            pos += 32;
            if index == 0 {
                continue;
            }
            list.push(item);
        }
        count = count.saturating_sub(1);
        Ok(ExGetKLineReply {
            category,
            name,
            period,
            times,
            start,
            count,
            list,
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetKLine2Request {
    pub category: u8,
    pub code: [u8; 23],
    pub period: u16,
    pub times: u16,
    pub start: u32,
    pub count: u32,
    pub reserved: [u8; 16],
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetKLine2Reply {
    pub category: u8,
    pub name: String,
    pub period: u16,
    pub times: u16,
    pub start: u32,
    pub count: u16,
    pub list: Vec<ExKLineItem>,
}

#[derive(Debug, Clone)]
pub struct ExGetKLine2 {
    request: ExGetKLine2Request,
}

impl ExGetKLine2 {
    pub fn new(mut request: ExGetKLine2Request) -> Self {
        request.count = request.count.wrapping_add(1);
        if request.times == 0 {
            request.times = 1;
        }
        if request.count == 0 {
            request.count = 800;
        }
        Self { request }
    }
    pub fn with_seq(mut request: ExGetKLine2Request, _seq_id: u32) -> Self {
        request.count = request.count.wrapping_add(1);
        if request.times == 0 {
            request.times = 1;
        }
        if request.count == 0 {
            request.count = 800;
        }
        Self { request }
    }
    pub fn request(&self) -> &ExGetKLine2Request {
        &self.request
    }
}

impl Protocol for ExGetKLine2 {
    type Reply = ExGetKLine2Reply;

    fn method(&self) -> u16 {
        KMSG_EXKLINE2
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(52);
        payload.push(self.request.category);
        payload.extend_from_slice(&self.request.code);
        payload.extend_from_slice(&self.request.period.to_le_bytes());
        payload.extend_from_slice(&self.request.times.to_le_bytes());
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        payload.extend_from_slice(&self.request.count.to_le_bytes());
        payload.extend_from_slice(&self.request.reserved);
        ex_frame(KMSG_EXKLINE2, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 42 {
            return Err(Error::Decode("ex kline2 response too short".to_string()));
        }
        let category = data[0];
        let name = gbk_to_utf8(&data[1..24]);
        let period = u16_at(data, 24);
        let times = u16_at(data, 26);
        let start = u32_at(data, 28);
        let mut count = u16_at(data, 40);
        let mut pos = 42usize;
        let mut pre_close_raw = 0.0f64;
        let mut list = Vec::with_capacity(count as usize);
        for index in 0..count {
            if pos + 32 > data.len() {
                return Err(Error::Decode(format!("invalid ex kline2 item {index}")));
            }
            let date_num = u32_at(data, pos);
            let date_time = decode_date_num(period, date_num)
                .ok_or_else(|| Error::Decode(format!("invalid ex kline2 datetime: {date_num}")))?;
            let mut item = ExKLineItem {
                date_time,
                open: f32_at(data, pos + 4),
                high: f32_at(data, pos + 8),
                low: f32_at(data, pos + 12),
                close: f32_at(data, pos + 16),
                amount: f32_at(data, pos + 20),
                vol: u32_at(data, pos + 24),
                pre_close: pre_close_raw,
                ..Default::default()
            };
            pre_close_raw = f32_at(data, pos + 16);
            item.rise_rate = item.rise_rate();
            item.rise_price = item.rise_price();
            pos += 32;
            if index == 0 {
                continue;
            }
            list.push(item);
        }
        count = count.saturating_sub(1);
        Ok(ExGetKLine2Reply {
            category,
            name,
            period,
            times,
            start,
            count,
            list,
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

// ---------------------------------------------------------------------------
// History transactions / tick charts / sampling / board / mapping / experimental
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ExGetHistoryTransactionRequest {
    pub date: u32,
    pub category: u8,
    pub code: [u8; 43],
    pub count: u16,
}

impl Default for ExGetHistoryTransactionRequest {
    fn default() -> Self {
        Self {
            date: 0,
            category: 0,
            code: [0; 43],
            count: 0,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExHistoryTransactionItem {
    pub time: String,
    pub price: u32,
    pub vol: u32,
    pub action: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetHistoryTransactionReply {
    pub category: u8,
    pub name: String,
    pub date: String,
    pub start_price: f64,
    pub count: u16,
    pub list: Vec<ExHistoryTransactionItem>,
}

#[derive(Debug, Clone)]
pub struct ExGetHistoryTransaction {
    request: ExGetHistoryTransactionRequest,
}

impl ExGetHistoryTransaction {
    pub fn new(mut request: ExGetHistoryTransactionRequest) -> Self {
        if request.count == 0 {
            request.count = 0x78;
        }
        Self { request }
    }
    pub fn with_seq(mut request: ExGetHistoryTransactionRequest, _seq_id: u32) -> Self {
        if request.count == 0 {
            request.count = 0x78;
        }
        Self { request }
    }
    pub fn request(&self) -> &ExGetHistoryTransactionRequest {
        &self.request
    }
}

impl Protocol for ExGetHistoryTransaction {
    type Reply = ExGetHistoryTransactionReply;

    fn method(&self) -> u16 {
        KMSG_EXHISTORYTRANSACTION
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(50);
        payload.extend_from_slice(&self.request.date.to_le_bytes());
        payload.push(self.request.category);
        payload.extend_from_slice(&self.request.code);
        payload.extend_from_slice(&self.request.count.to_le_bytes());
        ex_frame(KMSG_EXHISTORYTRANSACTION, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 58 {
            return Err(Error::Decode(
                "ex history transaction response too short".to_string(),
            ));
        }
        let category = data[0];
        let name = gbk_to_utf8(&data[1..40]);
        let date_raw = u32_at(data, 40);
        let count = u16_at(data, 56);
        let mut list = Vec::with_capacity(count as usize);
        let mut pos = 58usize;
        for index in 0..count {
            if pos + 16 > data.len() {
                return Err(Error::Decode(format!(
                    "invalid ex history transaction item {index}"
                )));
            }
            let minutes = u16_at(data, pos);
            let action_code = u16_at(data, pos + 14);
            list.push(ExHistoryTransactionItem {
                time: format!("{:02}:{:02}", (minutes / 60) % 24, minutes % 60),
                price: u32_at(data, pos + 2),
                vol: u32_at(data, pos + 6),
                action: ex_action(action_code).to_string(),
            });
            pos += 16;
        }
        Ok(ExGetHistoryTransactionReply {
            category,
            name,
            date: date_text(date_raw),
            start_price: f32_at(data, 44),
            count,
            list,
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetTickChartRequest {
    pub category: u8,
    pub code: [u8; 23],
    pub reserved: [u8; 8],
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExTickChartData {
    pub time: String,
    pub price: f64,
    pub avg: f64,
    pub vol: i64,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetTickChartReply {
    pub category: u8,
    pub code: String,
    pub count: u16,
    pub list: Vec<ExTickChartData>,
}

#[derive(Debug, Clone)]
pub struct ExGetTickChart {
    request: ExGetTickChartRequest,
}

impl ExGetTickChart {
    pub fn new(request: ExGetTickChartRequest) -> Self {
        Self { request }
    }
    pub fn with_seq(request: ExGetTickChartRequest, _seq_id: u32) -> Self {
        Self { request }
    }
    pub fn request(&self) -> &ExGetTickChartRequest {
        &self.request
    }
}

impl Protocol for ExGetTickChart {
    type Reply = ExGetTickChartReply;

    fn method(&self) -> u16 {
        KMSG_EXTICKCHART
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(32);
        payload.push(self.request.category);
        payload.extend_from_slice(&self.request.code);
        payload.extend_from_slice(&self.request.reserved);
        ex_frame(KMSG_EXTICKCHART, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 34 {
            return Err(Error::Decode(
                "ex tick chart response too short".to_string(),
            ));
        }
        let category = data[0];
        let code = gbk_to_utf8(&data[1..32]);
        let count = u16_at(data, 32);
        let mut list = Vec::with_capacity(count as usize);
        let mut pos = 34usize;
        for index in 0..count {
            if pos + 18 > data.len() {
                return Err(Error::Decode(format!("invalid ex tick chart item {index}")));
            }
            let minutes = u16_at(data, pos) + 1;
            list.push(ExTickChartData {
                time: format!("{:02}:{:02}", (minutes / 60) % 24, minutes % 60),
                price: f32_at(data, pos + 2),
                avg: f32_at(data, pos + 6),
                vol: i64::from(u32_at(data, pos + 10)),
            });
            pos += 18;
        }
        Ok(ExGetTickChartReply {
            category,
            code,
            count,
            list,
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetHistoryTickChartRequest {
    pub date: u32,
    pub category: u8,
    pub code: [u8; 23],
    pub reserved: [u8; 6],
    pub unknown: u16,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetHistoryTickChartReply {
    pub category: u8,
    pub name: String,
    pub date: String,
    pub avg_price: f64,
    pub count: u16,
    pub list: Vec<ExTickChartData>,
}

#[derive(Debug, Clone)]
pub struct ExGetHistoryTickChart {
    request: ExGetHistoryTickChartRequest,
}

impl ExGetHistoryTickChart {
    pub fn new(request: ExGetHistoryTickChartRequest) -> Self {
        Self { request }
    }
    pub fn with_seq(request: ExGetHistoryTickChartRequest, _seq_id: u32) -> Self {
        Self { request }
    }
    pub fn request(&self) -> &ExGetHistoryTickChartRequest {
        &self.request
    }
}

impl Protocol for ExGetHistoryTickChart {
    type Reply = ExGetHistoryTickChartReply;

    fn method(&self) -> u16 {
        KMSG_EXHISTORYTICKCHART
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(36);
        payload.extend_from_slice(&self.request.date.to_le_bytes());
        payload.push(self.request.category);
        payload.extend_from_slice(&self.request.code);
        payload.extend_from_slice(&self.request.reserved);
        payload.extend_from_slice(&self.request.unknown.to_le_bytes());
        ex_frame(KMSG_EXHISTORYTICKCHART, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 42 {
            return Err(Error::Decode(
                "ex history tick chart response too short".to_string(),
            ));
        }
        let category = data[0];
        let name = gbk_to_utf8(&data[1..24]);
        let date_raw = u32_at(data, 24);
        let avg_price = f32_at(data, 28);
        let count = u16_at(data, 40);
        let mut list = Vec::with_capacity(count as usize);
        let mut pos = 42usize;
        for index in 0..count {
            if pos + 18 > data.len() {
                return Err(Error::Decode(format!(
                    "invalid ex history tick chart item {index}"
                )));
            }
            let minutes = u16_at(data, pos) + 1;
            list.push(ExTickChartData {
                time: format!("{:02}:{:02}", (minutes / 60) % 24, minutes % 60),
                price: f32_at(data, pos + 2),
                avg: f32_at(data, pos + 6),
                vol: i64::from(u32_at(data, pos + 10)),
            });
            pos += 18;
        }
        Ok(ExGetHistoryTickChartReply {
            category,
            name,
            date: date_text(date_raw),
            avg_price,
            count,
            list,
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetChartSamplingRequest {
    pub category: u16,
    pub code: [u8; 22],
    pub one: u16,
    pub count: u16,
    pub reserved: [u8; 9],
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetChartSamplingReply {
    pub category: u16,
    pub code: String,
    pub count: u16,
    pub prices: Vec<f64>,
}

#[derive(Debug, Clone)]
pub struct ExGetChartSampling {
    request: ExGetChartSamplingRequest,
}

impl ExGetChartSampling {
    pub fn new(mut request: ExGetChartSamplingRequest) -> Self {
        if request.one == 0 {
            request.one = 1;
        }
        if request.count == 0 {
            request.count = 20;
        }
        Self { request }
    }
    pub fn with_seq(mut request: ExGetChartSamplingRequest, _seq_id: u32) -> Self {
        if request.one == 0 {
            request.one = 1;
        }
        if request.count == 0 {
            request.count = 20;
        }
        Self { request }
    }
    pub fn request(&self) -> &ExGetChartSamplingRequest {
        &self.request
    }
}

impl Protocol for ExGetChartSampling {
    type Reply = ExGetChartSamplingReply;

    fn method(&self) -> u16 {
        KMSG_EXCHARTSAMPLING
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(37);
        payload.extend_from_slice(&self.request.category.to_le_bytes());
        payload.extend_from_slice(&self.request.code);
        payload.extend_from_slice(&self.request.one.to_le_bytes());
        payload.extend_from_slice(&self.request.count.to_le_bytes());
        payload.extend_from_slice(&self.request.reserved);
        ex_frame(KMSG_EXCHARTSAMPLING, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 42 {
            return Err(Error::Decode(
                "ex chart sampling response too short".to_string(),
            ));
        }
        let category = u16_at(data, 0);
        let code = gbk_to_utf8(&data[2..24]);
        let count = u16_at(data, 40);
        let mut prices = Vec::with_capacity(count as usize);
        let mut pos = 42usize;
        for index in 0..count {
            if pos + 4 > data.len() {
                return Err(Error::Decode(format!(
                    "invalid ex chart sampling item {index}"
                )));
            }
            prices.push(f32_at(data, pos));
            pos += 4;
        }
        Ok(ExGetChartSamplingReply {
            category,
            code,
            count,
            prices,
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetBoardListRequest {
    pub page_size: u16,
    pub board_type: u16,
    pub sort_type: u8,
    pub sort_order: u8,
    pub start: u16,
    pub one: u16,
    pub reserved: [u8; 8],
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExBoardListItem {
    pub market: u16,
    pub code: String,
    pub name: String,
    pub price: f64,
    pub rise_speed: f64,
    pub pre_close: f64,
    pub symbol_market: u16,
    pub symbol_code: String,
    pub symbol_name: String,
    pub symbol_price: f64,
    pub symbol_rise_speed: f64,
    pub symbol_pre_close: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetBoardListReply {
    pub unknown: u16,
    pub count: u16,
    pub list: Vec<ExBoardListItem>,
}

#[derive(Debug, Clone)]
pub struct ExGetBoardList {
    request: ExGetBoardListRequest,
}

impl ExGetBoardList {
    pub fn new(mut request: ExGetBoardListRequest) -> Self {
        if request.page_size == 0 {
            request.page_size = 300;
        }
        if request.one == 0 {
            request.one = 1;
        }
        if request.sort_order == 0 {
            request.sort_order = 1;
        }
        Self { request }
    }
    pub fn with_seq(mut request: ExGetBoardListRequest, _seq_id: u32) -> Self {
        if request.page_size == 0 {
            request.page_size = 300;
        }
        if request.one == 0 {
            request.one = 1;
        }
        if request.sort_order == 0 {
            request.sort_order = 1;
        }
        Self { request }
    }
    pub fn request(&self) -> &ExGetBoardListRequest {
        &self.request
    }
}

impl Protocol for ExGetBoardList {
    type Reply = ExGetBoardListReply;

    fn method(&self) -> u16 {
        KMSG_EXBOARDLIST
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(18);
        payload.extend_from_slice(&self.request.page_size.to_le_bytes());
        payload.extend_from_slice(&self.request.board_type.to_le_bytes());
        payload.push(self.request.sort_type);
        payload.push(self.request.sort_order);
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        payload.extend_from_slice(&self.request.one.to_le_bytes());
        payload.extend_from_slice(&self.request.reserved);
        ex_frame(KMSG_EXBOARDLIST, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 4 {
            return Err(Error::Decode(
                "ex board list response too short".to_string(),
            ));
        }
        let unknown = u16_at(data, 0);
        let count = u16_at(data, 2);
        let mut list = Vec::with_capacity(count as usize);
        let mut pos = 4usize;
        for index in 0..count {
            if pos + 160 > data.len() {
                return Err(Error::Decode(format!("invalid ex board item {index}")));
            }
            list.push(ExBoardListItem {
                market: u16_at(data, pos),
                code: gbk_to_utf8(&data[pos + 2..pos + 24]),
                name: gbk_to_utf8(&data[pos + 24..pos + 68]),
                price: f32_at(data, pos + 68),
                rise_speed: f32_at(data, pos + 72),
                pre_close: f32_at(data, pos + 76),
                symbol_market: u16_at(data, pos + 80),
                symbol_code: gbk_to_utf8(&data[pos + 82..pos + 104]),
                symbol_name: gbk_to_utf8(&data[pos + 104..pos + 148]),
                symbol_price: f32_at(data, pos + 148),
                symbol_rise_speed: f32_at(data, pos + 152),
                symbol_pre_close: f32_at(data, pos + 156),
            });
            pos += 160;
        }
        Ok(ExGetBoardListReply {
            unknown,
            count,
            list,
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

// Mapping 2562
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExMapping2562Request {
    pub market: u16,
    pub start: u32,
    pub count: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExMapping2562Item {
    pub category: u16,
    pub name: String,
    pub unknown: u16,
    pub index: u32,
    pub switch: u8,
    pub code1: f64,
    pub code2: f64,
    pub code3: f64,
    pub code4: u16,
    pub code5: u16,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExMapping2562Reply {
    pub count: u16,
    pub list: Vec<ExMapping2562Item>,
}

#[derive(Debug, Clone)]
pub struct ExMapping2562 {
    request: ExMapping2562Request,
}

impl ExMapping2562 {
    pub fn new(mut request: ExMapping2562Request) -> Self {
        if request.count == 0 {
            request.count = 600;
        }
        Self { request }
    }
    pub fn with_seq(mut request: ExMapping2562Request, _seq_id: u32) -> Self {
        if request.count == 0 {
            request.count = 600;
        }
        Self { request }
    }
    pub fn request(&self) -> &ExMapping2562Request {
        &self.request
    }
}

impl Protocol for ExMapping2562 {
    type Reply = ExMapping2562Reply;

    fn method(&self) -> u16 {
        KMSG_EXMAPPING2562
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(10);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        payload.extend_from_slice(&self.request.count.to_le_bytes());
        ex_frame(KMSG_EXMAPPING2562, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 2 {
            return Err(Error::Decode("ex mapping response too short".to_string()));
        }
        let count = u16_at(data, 0);
        let mut list = Vec::with_capacity(count as usize);
        let mut pos = 2usize;
        for index in 0..count {
            if pos + 48 > data.len() {
                return Err(Error::Decode(format!("invalid ex mapping item {index}")));
            }
            list.push(ExMapping2562Item {
                category: u16_at(data, pos),
                name: gbk_to_utf8(&data[pos + 2..pos + 25]),
                unknown: u16_at(data, pos + 25),
                index: u32_at(data, pos + 27),
                switch: data[pos + 31],
                code1: f32_at(data, pos + 32),
                code2: f32_at(data, pos + 36),
                code3: f32_at(data, pos + 40),
                code4: u16_at(data, pos + 44),
                code5: u16_at(data, pos + 46),
            });
            pos += 48;
        }
        Ok(ExMapping2562Reply { count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

// ---------------------------------------------------------------------------
// Tables / files
// ---------------------------------------------------------------------------

const EX_TABLE_TOKEN: [u8; 16] = [
    0x00, 0x78, 0x1f, 0x0e, 0x6a, 0x37, 0x44, 0x7b, 0x50, 0x2b, 0x7c, 0x0d, 0x01, 0x40, 0x4c, 0x0a,
];

#[derive(Debug, Clone)]
pub struct ExGetTableChunkRequest {
    pub start: u32,
    pub zero: u32,
    pub token: [u8; 16],
    pub reserved: [u8; 85],
    pub mode: u8,
    pub pad: [u8; 16],
}

impl Default for ExGetTableChunkRequest {
    fn default() -> Self {
        Self {
            start: 0,
            zero: 0,
            token: [0; 16],
            reserved: [0; 85],
            mode: 0,
            pad: [0; 16],
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetTableChunkReply {
    pub start: u32,
    pub count: u32,
    pub content: String,
}

#[derive(Debug, Clone)]
pub struct ExTable {
    request: ExGetTableChunkRequest,
}

pub type ExGetTable = ExTable;
pub type ExGetTableDetail = ExTableDetail;
pub type ExGetTableChunk = ExGetTableChunkRequest;

#[derive(Debug, Clone)]
pub struct ExTableDetail {
    request: ExGetTableChunkRequest,
}

fn ex_table_request(start: u32, mode: u8) -> ExGetTableChunkRequest {
    ExGetTableChunkRequest {
        start,
        zero: 0,
        token: EX_TABLE_TOKEN,
        reserved: [0; 85],
        mode,
        pad: [0; 16],
    }
}

impl ExTable {
    pub fn new(start: u32) -> Self {
        Self {
            request: ex_table_request(start, 1),
        }
    }
    pub fn with_seq(start: u32, _seq_id: u32) -> Self {
        Self::new(start)
    }
    pub fn request(&self) -> &ExGetTableChunkRequest {
        &self.request
    }
}

impl ExTableDetail {
    pub fn new(start: u32) -> Self {
        Self {
            request: ex_table_request(start, 0),
        }
    }
    pub fn with_seq(start: u32, _seq_id: u32) -> Self {
        Self::new(start)
    }
    pub fn request(&self) -> &ExGetTableChunkRequest {
        &self.request
    }
}

fn ex_table_build(request: &ExGetTableChunkRequest, method: u16) -> Result<Vec<u8>> {
    let mut payload = Vec::with_capacity(126);
    payload.extend_from_slice(&request.start.to_le_bytes());
    payload.extend_from_slice(&request.zero.to_le_bytes());
    payload.extend_from_slice(&request.token);
    payload.extend_from_slice(&request.reserved);
    payload.push(request.mode);
    payload.extend_from_slice(&request.pad);
    ex_frame(method, &payload)
}

fn ex_table_parse(data: &[u8]) -> Result<ExGetTableChunkReply> {
    if data.len() < 169 {
        return Err(Error::Decode("ex table response too short".to_string()));
    }
    Ok(ExGetTableChunkReply {
        start: u32_at(data, 35),
        count: u32_at(data, 161),
        content: gbk_to_utf8(&data[169..]),
    })
}

impl Protocol for ExTable {
    type Reply = ExGetTableChunkReply;
    fn method(&self) -> u16 {
        KMSG_EXTABLE
    }
    fn build_request(&self) -> Result<Vec<u8>> {
        ex_table_build(&self.request, KMSG_EXTABLE)
    }
    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        ex_table_parse(data)
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

impl Protocol for ExTableDetail {
    type Reply = ExGetTableChunkReply;
    fn method(&self) -> u16 {
        KMSG_EXTABLEDETAIL
    }
    fn build_request(&self) -> Result<Vec<u8>> {
        ex_table_build(&self.request, KMSG_EXTABLEDETAIL)
    }
    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        ex_table_parse(data)
    }
}

#[derive(Debug, Clone)]
pub struct ExGetFileMetaRequest {
    pub filename: [u8; 40],
}

impl Default for ExGetFileMetaRequest {
    fn default() -> Self {
        Self { filename: [0; 40] }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExGetFileMetaReply {
    pub size: u32,
    pub unknown1: u8,
    pub hash_value: [u8; 32],
    pub unknown2: u8,
}

#[derive(Debug, Clone)]
pub struct ExGetFileMeta {
    request: ExGetFileMetaRequest,
}

impl ExGetFileMeta {
    pub fn new(request: ExGetFileMetaRequest) -> Self {
        Self { request }
    }
    pub fn with_seq(request: ExGetFileMetaRequest, _seq_id: u32) -> Self {
        Self { request }
    }
    pub fn request(&self) -> &ExGetFileMetaRequest {
        &self.request
    }
}

impl Protocol for ExGetFileMeta {
    type Reply = ExGetFileMetaReply;
    fn method(&self) -> u16 {
        KMSG_EXFILEMETA
    }
    fn build_request(&self) -> Result<Vec<u8>> {
        ex_frame(KMSG_EXFILEMETA, &self.request.filename)
    }
    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 38 {
            return Err(Error::Decode("ex file meta response too short".to_string()));
        }
        let mut hash_value = [0u8; 32];
        hash_value.copy_from_slice(&data[5..37]);
        Ok(ExGetFileMetaReply {
            size: u32_at(data, 0),
            unknown1: data[4],
            hash_value,
            unknown2: data[37],
        })
    }
}

#[derive(Debug, Clone)]
pub struct ExDownloadFileRequest {
    pub start: u32,
    pub size: u32,
    pub filename: [u8; 40],
}

impl Default for ExDownloadFileRequest {
    fn default() -> Self {
        Self {
            start: 0,
            size: 0,
            filename: [0; 40],
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExDownloadFileReply {
    pub size: u32,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct ExDownloadFile {
    request: ExDownloadFileRequest,
}

impl ExDownloadFile {
    pub fn new(request: ExDownloadFileRequest) -> Self {
        Self { request }
    }
    pub fn with_seq(request: ExDownloadFileRequest, _seq_id: u32) -> Self {
        Self { request }
    }
    pub fn request(&self) -> &ExDownloadFileRequest {
        &self.request
    }
}

impl Protocol for ExDownloadFile {
    type Reply = ExDownloadFileReply;
    fn method(&self) -> u16 {
        KMSG_EXFILEDOWNLOAD
    }
    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(48);
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        payload.extend_from_slice(&self.request.size.to_le_bytes());
        payload.extend_from_slice(&self.request.filename);
        ex_frame(KMSG_EXFILEDOWNLOAD, &payload)
    }
    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 4 {
            return Err(Error::Decode(
                "ex download file response too short".to_string(),
            ));
        }
        Ok(ExDownloadFileReply {
            size: u32_at(data, 0),
            data: data[4..].to_vec(),
        })
    }
}

// ---------------------------------------------------------------------------
// 2487 / 2488 experimental
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExExperiment2487Request {
    pub category: u8,
    pub code: [u8; 23],
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExExperiment2487Reply {
    pub category: u8,
    pub code: String,
    pub active: u32,
    pub pre_close: f64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub u1: f64,
    pub price: f64,
    pub vol: u32,
    pub cur_vol: u32,
    pub amount: f64,
    pub tail_hex: String,
}

#[derive(Debug, Clone)]
pub struct ExExperiment2487 {
    request: ExExperiment2487Request,
}

impl ExExperiment2487 {
    pub fn new(request: ExExperiment2487Request) -> Self {
        Self { request }
    }
    pub fn with_seq(request: ExExperiment2487Request, _seq_id: u32) -> Self {
        Self { request }
    }
    pub fn request(&self) -> &ExExperiment2487Request {
        &self.request
    }
}

impl Protocol for ExExperiment2487 {
    type Reply = ExExperiment2487Reply;
    fn method(&self) -> u16 {
        KMSG_EXQUOTES_EXPERIMENT1
    }
    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(24);
        payload.push(self.request.category);
        payload.extend_from_slice(&self.request.code);
        ex_frame(KMSG_EXQUOTES_EXPERIMENT1, &payload)
    }
    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 68 {
            return Err(Error::Decode("2487 response too short".to_string()));
        }
        Ok(ExExperiment2487Reply {
            category: data[0],
            code: gbk_to_utf8(&data[1..24]),
            active: u32_at(data, 24),
            pre_close: f32_at(data, 28),
            open: f32_at(data, 32),
            high: f32_at(data, 36),
            low: f32_at(data, 40),
            close: f32_at(data, 44),
            u1: f32_at(data, 48),
            price: f32_at(data, 52),
            vol: u32_at(data, 56),
            cur_vol: u32_at(data, 60),
            amount: f32_at(data, 64),
            tail_hex: if data.len() > 68 {
                hex_encode(&data[68..])
            } else {
                String::new()
            },
        })
    }
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExExperiment2488Request {
    pub category: u8,
    pub code: [u8; 23],
    pub zero1: u32,
    pub mode: u16,
    pub zero2: u32,
    pub zero3: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExExperiment2488Item {
    pub id: u32,
    pub values: Vec<u16>,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExExperiment2488Reply {
    pub category: u8,
    pub code: String,
    pub count: u16,
    pub list: Vec<ExExperiment2488Item>,
}

#[derive(Debug, Clone)]
pub struct ExExperiment2488 {
    request: ExExperiment2488Request,
}

impl ExExperiment2488 {
    pub fn new(mut request: ExExperiment2488Request) -> Self {
        if request.mode == 0 {
            request.mode = 55;
        }
        Self { request }
    }
    pub fn with_seq(mut request: ExExperiment2488Request, _seq_id: u32) -> Self {
        if request.mode == 0 {
            request.mode = 55;
        }
        Self { request }
    }
    pub fn request(&self) -> &ExExperiment2488Request {
        &self.request
    }
}

impl Protocol for ExExperiment2488 {
    type Reply = ExExperiment2488Reply;
    fn method(&self) -> u16 {
        KMSG_EXQUOTES_EXPERIMENT2
    }
    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(38);
        payload.push(self.request.category);
        payload.extend_from_slice(&self.request.code);
        payload.extend_from_slice(&self.request.zero1.to_le_bytes());
        payload.extend_from_slice(&self.request.mode.to_le_bytes());
        payload.extend_from_slice(&self.request.zero2.to_le_bytes());
        payload.extend_from_slice(&self.request.zero3.to_le_bytes());
        ex_frame(KMSG_EXQUOTES_EXPERIMENT2, &payload)
    }
    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 38 {
            return Err(Error::Decode("2488 response too short".to_string()));
        }
        let count = u16_at(data, 36);
        let mut list = Vec::with_capacity(count as usize);
        let mut pos = 38usize;
        for index in 0..count {
            if pos + 16 > data.len() {
                return Err(Error::Decode(format!("invalid 2488 item {index}")));
            }
            let mut values = Vec::with_capacity(6);
            for offset in 0..6 {
                values.push(u16_at(data, pos + 4 + offset * 2));
            }
            list.push(ExExperiment2488Item {
                id: u32_at(data, pos),
                values,
            });
            pos += 16;
        }
        Ok(ExExperiment2488Reply {
            category: data[0],
            code: gbk_to_utf8(&data[1..36]),
            count,
            list,
        })
    }
    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::RespHeader;

    fn assert_ex_header(frame: &[u8], method: u16) {
        assert_eq!(frame[0], 0x01);
        assert_eq!(frame[5], 0x01);
        assert_eq!(u16::from_le_bytes([frame[10], frame[11]]), method);
        let declared = u16::from_le_bytes([frame[6], frame[7]]);
        assert_eq!(declared as usize, frame.len() - 10);
    }

    #[test]
    fn request_frames_have_ex_header() {
        let login = ExLogin::new().build_request().unwrap();
        assert_ex_header(&login, KMSG_EXLOGIN);
        let count = ExGetCount::new().build_request().unwrap();
        assert_ex_header(&count, KMSG_EXCOUNT);
        let list = ExGetList::with_seq(
            ExGetListRequest {
                start: 0,
                count: 10,
            },
            0,
        )
        .build_request()
        .unwrap();
        assert_ex_header(&list, KMSG_EXLIST);
        let quotes = ExGetQuotes::with_seq(
            ExGetQuotesRequest {
                stocks: vec![ExStock {
                    category: 1,
                    code: "TSLA".into(),
                }],
            },
            0,
        )
        .build_request()
        .unwrap();
        assert_ex_header(&quotes, KMSG_EXQUOTES);
        let kline = ExGetKLine::with_seq(
            ExGetKLineRequest {
                category: 1,
                code: code_fixed::<9>("TSLA"),
                period: 4,
                times: 1,
                start: 0,
                count: 10,
            },
            0,
        )
        .build_request()
        .unwrap();
        assert_ex_header(&kline, KMSG_EXKLINE);
        let board = ExGetBoardList::with_seq(ExGetBoardListRequest::default(), 0)
            .build_request()
            .unwrap();
        assert_ex_header(&board, KMSG_EXBOARDLIST);
        let table = ExTable::with_seq(0, 0).build_request().unwrap();
        assert_ex_header(&table, KMSG_EXTABLE);
        let file = ExGetFileMeta::with_seq(ExGetFileMetaRequest::default(), 0)
            .build_request()
            .unwrap();
        assert_ex_header(&file, KMSG_EXFILEMETA);
    }

    #[test]
    fn parses_count_and_category() {
        let mut count_data = vec![0u8; 23];
        count_data[19..23].copy_from_slice(&12345u32.to_le_bytes());
        let reply = ExGetCount::with_seq(0)
            .parse_response(&RespHeader::default(), &count_data)
            .unwrap();
        assert_eq!(reply.count, 12345);

        let mut data = Vec::new();
        data.extend_from_slice(&1u16.to_le_bytes());
        let mut item = [0u8; 64];
        item[0] = 1;
        item[1..5].copy_from_slice(&[0xC6, 0xD6, 0xB7, 0xA2]);
        item[34..38].copy_from_slice(b"ABBR");
        data.extend_from_slice(&item);
        let reply = ExGetCategoryList::with_seq(0)
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.count, 1);
        assert_eq!(reply.list[0].goods_type_name, "STOCK");
        assert_eq!(reply.list[0].abbr, "ABBR");
    }

    #[test]
    fn parses_quotes_item() {
        let mut data = vec![0u8; 10 + 314];
        data[8..10].copy_from_slice(&1u16.to_le_bytes());
        let base = 10;
        data[base] = 1;
        data[base + 1..base + 5].copy_from_slice(b"TSLA");
        // close at code_len=23 -> offset 1+23+5*4 = 44
        data[base + 44..base + 48].copy_from_slice(&100.5f32.to_le_bytes());
        let protocol = ExGetQuotes::with_seq(ExGetQuotesRequest::default(), 0);
        let reply = protocol
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.count, 1);
        assert_eq!(reply.list[0].code, "TSLA");
        assert_eq!(reply.list[0].close, 100.5);
    }

    #[test]
    fn parses_kline_with_first_bar_removed() {
        let mut data = vec![0u8; 20 + 32 * 2];
        data[0] = 1;
        data[1..10].copy_from_slice(b"TSLA\0\0\0\0\0");
        data[10..12].copy_from_slice(&4u16.to_le_bytes());
        data[12..14].copy_from_slice(&1u16.to_le_bytes());
        data[18..20].copy_from_slice(&2u16.to_le_bytes());
        for index in 0..2 {
            let pos = 20 + index * 32;
            data[pos..pos + 4].copy_from_slice(&20250512u32.to_le_bytes());
            data[pos + 16..pos + 20].copy_from_slice(&(10.0 + index as f32).to_le_bytes());
        }
        let protocol = ExGetKLine::with_seq(
            ExGetKLineRequest {
                category: 1,
                code: code_fixed::<9>("TSLA"),
                period: 4,
                times: 1,
                start: 0,
                count: 1,
            },
            0,
        );
        let reply = protocol
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.count, 1);
        assert_eq!(reply.list.len(), 1);
        assert_eq!(reply.list[0].close, 11.0);
    }

    #[test]
    fn parses_experiment_2488() {
        let mut data = vec![0u8; 38 + 16];
        data[0] = 1;
        data[1..4].copy_from_slice(b"AAA");
        data[36..38].copy_from_slice(&1u16.to_le_bytes());
        data[38..42].copy_from_slice(&7u32.to_le_bytes());
        let reply = ExExperiment2488::with_seq(ExExperiment2488Request::default(), 0)
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.count, 1);
        assert_eq!(reply.list[0].id, 7);
    }

    #[test]
    fn parses_ex_table() {
        let mut data = vec![0u8; 169 + 5];
        data[35..39].copy_from_slice(&3u32.to_le_bytes());
        data[161..165].copy_from_slice(&1u32.to_le_bytes());
        data[169..174].copy_from_slice(b"hello");
        let reply = ExTable::with_seq(0, 0)
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.start, 3);
        assert_eq!(reply.count, 1);
        assert_eq!(reply.content, "hello");
    }
    #[test]
    fn all_request_frames_have_expected_payload_lengths() {
        let frames: Vec<(&str, usize, Vec<u8>)> = vec![
            ("login", 80, ExLogin::with_seq(0).build_request().unwrap()),
            (
                "server_info",
                0,
                ExServerInfo::with_seq(0).build_request().unwrap(),
            ),
            ("count", 0, ExGetCount::with_seq(0).build_request().unwrap()),
            (
                "category",
                0,
                ExGetCategoryList::with_seq(0).build_request().unwrap(),
            ),
            (
                "list",
                6,
                ExGetList::with_seq(ExGetListRequest::default(), 0)
                    .build_request()
                    .unwrap(),
            ),
            (
                "list_extra",
                6,
                ExGetListExtra::with_seq(ExGetListExtraRequest::default(), 0)
                    .build_request()
                    .unwrap(),
            ),
            (
                "quotes_list",
                9,
                ExGetQuotesList::with_seq(ExGetQuotesListRequest::default(), 0)
                    .build_request()
                    .unwrap(),
            ),
            (
                "quote",
                10,
                ExGetQuote::with_seq(ExGetQuoteRequest::default(), 0)
                    .build_request()
                    .unwrap(),
            ),
            (
                "quotes",
                34,
                ExGetQuotes::with_seq(
                    ExGetQuotesRequest {
                        stocks: vec![ExStock {
                            category: 1,
                            code: "TSLA".into(),
                        }],
                    },
                    0,
                )
                .build_request()
                .unwrap(),
            ),
            (
                "quotes2",
                34,
                ExGetQuotes2::with_seq(
                    ExGetQuotesRequest {
                        stocks: vec![ExStock {
                            category: 1,
                            code: "TSLA".into(),
                        }],
                    },
                    0,
                )
                .build_request()
                .unwrap(),
            ),
            (
                "kline",
                20,
                ExGetKLine::with_seq(
                    ExGetKLineRequest {
                        category: 1,
                        code: code_fixed::<9>("TSLA"),
                        period: 4,
                        times: 1,
                        start: 0,
                        count: 1,
                    },
                    0,
                )
                .build_request()
                .unwrap(),
            ),
            (
                "kline2",
                52,
                ExGetKLine2::with_seq(
                    ExGetKLine2Request {
                        category: 1,
                        code: code_fixed::<23>("TSLA"),
                        period: 4,
                        times: 1,
                        start: 0,
                        count: 1,
                        reserved: [0; 16],
                    },
                    0,
                )
                .build_request()
                .unwrap(),
            ),
            (
                "history_tx",
                50,
                ExGetHistoryTransaction::with_seq(
                    ExGetHistoryTransactionRequest {
                        date: 20250512,
                        category: 1,
                        code: code_fixed::<43>("TSLA"),
                        count: 1,
                    },
                    0,
                )
                .build_request()
                .unwrap(),
            ),
            (
                "tick",
                32,
                ExGetTickChart::with_seq(
                    ExGetTickChartRequest {
                        category: 1,
                        code: code_fixed::<23>("TSLA"),
                        reserved: [0; 8],
                    },
                    0,
                )
                .build_request()
                .unwrap(),
            ),
            (
                "history_tick",
                36,
                ExGetHistoryTickChart::with_seq(
                    ExGetHistoryTickChartRequest {
                        date: 20250512,
                        category: 1,
                        code: code_fixed::<23>("TSLA"),
                        reserved: [0; 6],
                        unknown: 0,
                    },
                    0,
                )
                .build_request()
                .unwrap(),
            ),
            (
                "sampling",
                37,
                ExGetChartSampling::with_seq(
                    ExGetChartSamplingRequest {
                        category: 1,
                        code: code_fixed::<22>("TSLA"),
                        one: 0,
                        count: 0,
                        reserved: [0; 9],
                    },
                    0,
                )
                .build_request()
                .unwrap(),
            ),
            (
                "board",
                18,
                ExGetBoardList::with_seq(ExGetBoardListRequest::default(), 0)
                    .build_request()
                    .unwrap(),
            ),
            (
                "mapping",
                10,
                ExMapping2562::with_seq(ExMapping2562Request::default(), 0)
                    .build_request()
                    .unwrap(),
            ),
            (
                "table",
                126,
                ExTable::with_seq(0, 0).build_request().unwrap(),
            ),
            (
                "table_detail",
                126,
                ExTableDetail::with_seq(0, 0).build_request().unwrap(),
            ),
            (
                "exp2487",
                24,
                ExExperiment2487::with_seq(ExExperiment2487Request::default(), 0)
                    .build_request()
                    .unwrap(),
            ),
            (
                "exp2488",
                38,
                ExExperiment2488::with_seq(ExExperiment2488Request::default(), 0)
                    .build_request()
                    .unwrap(),
            ),
            (
                "file_meta",
                40,
                ExGetFileMeta::with_seq(ExGetFileMetaRequest::default(), 0)
                    .build_request()
                    .unwrap(),
            ),
            (
                "download",
                48,
                ExDownloadFile::with_seq(ExDownloadFileRequest::default(), 0)
                    .build_request()
                    .unwrap(),
            ),
        ];
        let methods = [
            KMSG_EXLOGIN,
            KMSG_EXSERVERINFO,
            KMSG_EXCOUNT,
            KMSG_EXCATEGORYLIST,
            KMSG_EXLIST,
            KMSG_EXLIST_EXTRA,
            KMSG_EXQUOTESLIST,
            KMSG_EXQUOTESINGLE,
            KMSG_EXQUOTES,
            KMSG_EXQUOTES2,
            KMSG_EXKLINE,
            KMSG_EXKLINE2,
            KMSG_EXHISTORYTRANSACTION,
            KMSG_EXTICKCHART,
            KMSG_EXHISTORYTICKCHART,
            KMSG_EXCHARTSAMPLING,
            KMSG_EXBOARDLIST,
            KMSG_EXMAPPING2562,
            KMSG_EXTABLE,
            KMSG_EXTABLEDETAIL,
            KMSG_EXQUOTES_EXPERIMENT1,
            KMSG_EXQUOTES_EXPERIMENT2,
            KMSG_EXFILEMETA,
            KMSG_EXFILEDOWNLOAD,
        ];
        for ((name, payload_len, frame), method) in frames.iter().zip(methods) {
            assert_eq!(frame.len(), 12 + payload_len, "{name}");
            assert_ex_header(frame, method);
        }
    }

    #[test]
    fn parses_list_and_extra_list() {
        let mut data = vec![0u8; 6 + 64];
        data[4..6].copy_from_slice(&1u16.to_le_bytes());
        data[6] = 1;
        data[7] = 2;
        data[11..15].copy_from_slice(b"TSLA");
        data[20..26].copy_from_slice(b"Tesla\0");
        let reply = ExGetList::with_seq(ExGetListRequest::default(), 0)
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.count, 1);
        assert_eq!(reply.list[0].code, "TSLA");

        let mut data = vec![0u8; 6 + 34];
        data[4..6].copy_from_slice(&1u16.to_le_bytes());
        data[6] = 1;
        data[7..9].copy_from_slice(b"AA");
        let reply = ExGetListExtra::with_seq(ExGetListExtraRequest::default(), 0)
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.count, 1);
        assert_eq!(reply.list[0].values.len(), 12);
    }

    #[test]
    fn parses_single_quote() {
        let mut data = vec![0u8; 300];
        data[0] = 1;
        data[1..5].copy_from_slice(b"TSLA");
        data[30..34].copy_from_slice(&12.5f32.to_le_bytes());
        let reply = ExGetQuote::with_seq(ExGetQuoteRequest::default(), 0)
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.item.code, "TSLA");
        assert_eq!(reply.item.close, 12.5);
    }

    #[test]
    fn parses_history_transaction_and_ticks() {
        let mut data = vec![0u8; 58 + 16];
        data[0] = 1;
        data[40..44].copy_from_slice(&20250512u32.to_le_bytes());
        data[56..58].copy_from_slice(&1u16.to_le_bytes());
        data[58..60].copy_from_slice(&570u16.to_le_bytes());
        data[60..64].copy_from_slice(&100u32.to_le_bytes());
        data[64..68].copy_from_slice(&10u32.to_le_bytes());
        data[72..74].copy_from_slice(&0u16.to_le_bytes());
        let reply = ExGetHistoryTransaction::with_seq(ExGetHistoryTransactionRequest::default(), 0)
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.date, "2025-05-12");
        assert_eq!(reply.list[0].time, "09:30");
        assert_eq!(reply.list[0].action, "BUY");

        let mut data = vec![0u8; 34 + 18];
        data[32..34].copy_from_slice(&1u16.to_le_bytes());
        data[34..36].copy_from_slice(&569u16.to_le_bytes());
        let reply = ExGetTickChart::with_seq(ExGetTickChartRequest::default(), 0)
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.list[0].time, "09:30");

        let mut data = vec![0u8; 42 + 18];
        data[24..28].copy_from_slice(&20250512u32.to_le_bytes());
        data[40..42].copy_from_slice(&1u16.to_le_bytes());
        data[42..44].copy_from_slice(&569u16.to_le_bytes());
        let reply = ExGetHistoryTickChart::with_seq(ExGetHistoryTickChartRequest::default(), 0)
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.date, "2025-05-12");
        assert_eq!(reply.list[0].time, "09:30");
    }

    #[test]
    fn parses_sampling_board_mapping_and_files() {
        let mut data = vec![0u8; 42 + 4];
        data[40..42].copy_from_slice(&1u16.to_le_bytes());
        data[42..46].copy_from_slice(&12.5f32.to_le_bytes());
        let reply = ExGetChartSampling::with_seq(ExGetChartSamplingRequest::default(), 0)
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.prices, vec![12.5]);

        let mut data = vec![0u8; 4 + 160];
        data[2..4].copy_from_slice(&1u16.to_le_bytes());
        data[4..6].copy_from_slice(&1u16.to_le_bytes());
        data[6..10].copy_from_slice(b"BK01");
        let reply = ExGetBoardList::with_seq(ExGetBoardListRequest::default(), 0)
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.list[0].code, "BK01");

        let mut data = vec![0u8; 2 + 48];
        data[0..2].copy_from_slice(&1u16.to_le_bytes());
        data[2..4].copy_from_slice(&1u16.to_le_bytes());
        data[4..8].copy_from_slice(b"Name");
        let reply = ExMapping2562::with_seq(ExMapping2562Request::default(), 0)
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.list[0].name, "Name");

        let mut data = vec![0u8; 38];
        data[0..4].copy_from_slice(&42u32.to_le_bytes());
        let reply = ExGetFileMeta::with_seq(ExGetFileMetaRequest::default(), 0)
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.size, 42);

        let data = vec![3, 0, 0, 0, 9, 8, 7];
        let reply = ExDownloadFile::with_seq(ExDownloadFileRequest::default(), 0)
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.size, 3);
        assert_eq!(reply.data, vec![9, 8, 7]);
    }

    #[test]
    fn parses_login_server_info_and_kline2() {
        let mut data = vec![0u8; 299];
        data[53..55].copy_from_slice(&2025u16.to_le_bytes());
        data[55] = 5;
        data[56] = 12;
        data[57] = 30;
        data[58] = 9;
        data[60] = 15;
        data[61..64].copy_from_slice(b"SRV");
        let reply = ExLogin::with_seq(0)
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.date_time, "2025-05-12 09:30:15");
        assert_eq!(reply.server_name, "SRV");

        let mut data = vec![0u8; 327];
        data[80..84].copy_from_slice(&20250512u32.to_le_bytes());
        data[84..88].copy_from_slice(&93015u32.to_le_bytes());
        data[159..162].copy_from_slice(b"SRV");
        let reply = ExServerInfo::with_seq(0)
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.time_now, "2025-05-12 09:30:15");
        assert_eq!(reply.name, "SRV");

        let mut data = vec![0u8; 42 + 32 * 2];
        data[0] = 1;
        data[1..4].copy_from_slice(b"AAA");
        data[24..26].copy_from_slice(&4u16.to_le_bytes());
        data[40..42].copy_from_slice(&2u16.to_le_bytes());
        for index in 0..2 {
            let pos = 42 + index * 32;
            data[pos..pos + 4].copy_from_slice(&20250512u32.to_le_bytes());
            data[pos + 16..pos + 20].copy_from_slice(&(10.0 + index as f32).to_le_bytes());
        }
        let reply = ExGetKLine2::with_seq(
            ExGetKLine2Request {
                category: 1,
                code: code_fixed::<23>("AAA"),
                period: 4,
                times: 1,
                start: 0,
                count: 1,
                reserved: [0; 16],
            },
            0,
        )
        .parse_response(&RespHeader::default(), &data)
        .unwrap();
        assert_eq!(reply.count, 1);
        assert_eq!(reply.list[0].close, 11.0);
    }

    #[test]
    fn parses_experiment_2487_and_table_detail() {
        let mut data = vec![0u8; 68 + 2];
        data[0] = 1;
        data[1..5].copy_from_slice(b"TSLA");
        data[44..48].copy_from_slice(&12.5f32.to_le_bytes());
        data[68] = 0xAB;
        let reply = ExExperiment2487::with_seq(ExExperiment2487Request::default(), 0)
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.close, 12.5);
        assert_eq!(reply.tail_hex, "ab00");

        let mut data = vec![0u8; 169 + 4];
        data[35..39].copy_from_slice(&1u32.to_le_bytes());
        data[161..165].copy_from_slice(&2u32.to_le_bytes());
        data[169..173].copy_from_slice(b"text");
        let reply = ExTableDetail::with_seq(0, 0)
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.count, 2);
        assert_eq!(reply.content, "text");
    }
}
