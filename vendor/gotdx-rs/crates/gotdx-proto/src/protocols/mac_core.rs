//! MAC (通达信移动端) protocol codecs: boards, board members, quotes,
//! transactions and auction.
//!
//! All requests use the extended-market frame (`head=1`, customize=0,
//! packet_type=1, length includes the two-byte method word) via
//! `protocols::common::generic_frame`.

#![allow(non_upper_case_globals)]
#![allow(dead_code)]

use std::collections::HashMap;

use chrono::{NaiveDate, NaiveDateTime};

use crate::codec::{gbk_to_utf8, local_datetime_normalized, parse_ymd};
use crate::protocols::common::{generic_frame, Protocol};
use crate::wire::{
    ReqHeader, RespHeader, KMSG_EXBOARDLIST, KMSG_MACAUCTION, KMSG_MACBOARDMEMBERS, KMSG_MACQUOTES,
    KMSG_MACSYMBOLQUOTES, KMSG_MACTRANSACTIONS,
};
use crate::{Error, Result};

fn zero_naive() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(1, 1, 1)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .expect("valid zero timestamp")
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
    .unwrap_or_else(zero_naive)
}

fn mac_lot_size_board_symbol(lot_size: u32) -> String {
    if lot_size == 0 {
        String::new()
    } else {
        (880200 + u64::from(lot_size)).to_string()
    }
}

/// Maps a board symbol (e.g. `880000`, `US123`, `399001`) to the MAC numeric
/// board code. Mirrors Go `proto.ExchangeMACBoardCode`.
pub fn exchange_mac_board_code(board_symbol: &str) -> Result<u32> {
    let parse = |value: &str| -> Result<u32> {
        value
            .parse::<u32>()
            .map_err(|_| Error::Decode(format!("invalid board symbol {board_symbol:?}")))
    };
    if let Some(rest) = board_symbol.strip_prefix("US") {
        return parse(rest).map(|value| 30000 + value);
    }
    if let Some(rest) = board_symbol.strip_prefix("HK") {
        return parse(rest).map(|value| 20000 + value);
    }
    if board_symbol.starts_with("000") {
        return parse(board_symbol).map(|value| 31000 + value);
    }
    if board_symbol.starts_with("399") {
        return parse(board_symbol).map(|value| value - 399000 + 30000);
    }
    if board_symbol.starts_with("899") {
        return parse(board_symbol).map(|value| value - 899000 + 32000);
    }
    if board_symbol.starts_with("88") {
        return parse(board_symbol).map(|value| value - 880000 + 20000);
    }
    parse(board_symbol)
}

/// A single MAC dynamic-field bit (0..=159).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MacFieldBit(pub u8);

impl MacFieldBit {
    pub fn apply(&self, bitmap: &mut [u8; 20]) {
        let bit = usize::from(self.0);
        if bit < 160 {
            bitmap[bit / 8] |= 1 << (bit % 8);
        }
    }
}

/// A preset group of MAC dynamic-field bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MacPresetField(pub u8);

impl MacPresetField {
    pub fn apply(&self, bitmap: &mut [u8; 20]) {
        match self.0 {
            0 => {}
            1 => apply_bits(bitmap, &[1, 2, 3, 4]),
            2 => apply_bits(bitmap, &[0, 1, 2, 3, 4, 5]),
            3 => apply_bits(bitmap, &[0x11, 0x12, 0x18, 0x19, 0x1a]),
            4 => apply_bits(bitmap, &[5, 7, 0x1b, 6]),
            5 => apply_bits(bitmap, &[0xa, 0xb, 0xc, 0xd]),
            6 => apply_bits(bitmap, &[1, 2, 3, 4, 5, 0xb, 0x59]),
            7 => apply_bits(bitmap, &[1, 2, 3, 4, 5, 0x4a, 0x23, 0x1c]),
            8 => apply_bits(bitmap, &[0x5d, 0x5e, 0x88, 0x8b]),
            9 => apply_bits(
                bitmap,
                &[
                    0x11, 0x48, 0x80, 0x81, 0x82, 0x12, 0x49, 0x83, 0x84, 0x85, 0x18, 0x5d, 0x86,
                    0x87, 0x88, 0x19, 0x5e, 0x89, 0x8a, 0x8b,
                ],
            ),
            10 => apply_bits(
                bitmap,
                &[
                    0, 1, 2, 3, 4, 5, 6, 7, 0xa, 0xb, 0xc, 0xd, 0xe, 0xf, 0x10, 0x15, 0x17, 0x1a,
                    0x1b, 0x1e, 0x1f, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x2b, 0x30, 0x31, 0x38,
                    0x68, 0x69, 0x2d,
                ],
            ),
            11 => bitmap.fill(0xff),
            12 => {
                for (bit, _, _, _, _) in MAC_DYNAMIC_FIELDS {
                    let bit = usize::from(*bit);
                    bitmap[bit / 8] |= 1 << (bit % 8);
                }
            }
            _ => {}
        }
    }
}

fn apply_bits(bitmap: &mut [u8; 20], bits: &[u8]) {
    for bit in bits {
        MacFieldBit(*bit).apply(bitmap);
    }
}

/// Either a single field bit or a preset, mirroring Go `MACFieldSelector`.
pub type MACFieldSelector = MacFieldSelection;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacFieldSelection {
    Bit(MacFieldBit),
    Preset(MacPresetField),
}

impl From<MacFieldBit> for MacFieldSelection {
    fn from(value: MacFieldBit) -> Self {
        Self::Bit(value)
    }
}

impl From<MacPresetField> for MacFieldSelection {
    fn from(value: MacPresetField) -> Self {
        Self::Preset(value)
    }
}

/// Builds a 20-byte dynamic-field bitmap from bits/presets.
pub fn mac_field_bitmap(selectors: &[MacFieldSelection]) -> [u8; 20] {
    let mut bitmap = [0u8; 20];
    for selector in selectors {
        match selector {
            MacFieldSelection::Bit(bit) => bit.apply(&mut bitmap),
            MacFieldSelection::Preset(preset) => preset.apply(&mut bitmap),
        }
    }
    bitmap
}

/// Builds a bitmap from explicit bit numbers, ignoring out-of-range values.
pub fn mac_board_members_quotes_field_bitmap_from_bits(bits: &[i32]) -> [u8; 20] {
    let mut bitmap = [0u8; 20];
    for bit in bits {
        if *bit < 0 || *bit >= 160 {
            continue;
        }
        let bit = *bit as usize;
        bitmap[bit / 8] |= 1 << (bit % 8);
    }
    bitmap
}

pub fn default_mac_board_members_quotes_field_bitmap() -> [u8; 20] {
    [
        0xff, 0xfc, 0xe1, 0xcc, 0x3f, 0x08, 0x03, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00,
    ]
}

pub fn full_mac_board_members_quotes_field_bitmap() -> [u8; 20] {
    [0xff; 20]
}

pub fn default_mac_symbol_quotes_field_bitmap() -> [u8; 20] {
    default_mac_board_members_quotes_field_bitmap()
}

pub fn full_mac_symbol_quotes_field_bitmap() -> [u8; 20] {
    full_mac_board_members_quotes_field_bitmap()
}

pub fn mac_symbol_quotes_field_bitmap_from_bits(bits: &[i32]) -> [u8; 20] {
    mac_board_members_quotes_field_bitmap_from_bits(bits)
}

/// MAC sort field type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacSortType(pub u16);

/// MAC sort direction type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacSortOrder(pub u8);

/// MAC filter bitmap type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacFilterType(pub u8);

pub fn mac_filter_flags(filters: &[MacFilterType]) -> u8 {
    filters.iter().fold(0u8, |flags, filter| flags | filter.0)
}

pub fn mac_board_members_quotes_request_bitmap(
    mut field_bitmap: [u8; 20],
    filters: &[MacFilterType],
) -> [u8; 20] {
    field_bitmap[17] = mac_filter_flags(filters);
    field_bitmap[19] |= 1;
    field_bitmap
}

/// One dynamic value decoded from a MAC reply.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(untagged))]
pub enum MacDynamicValue {
    UInt(u32),
    Int(i32),
    Float(f64),
}

/// A dynamic-field definition derived from the reply bitmap.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacDynamicFieldDef {
    pub bit: u8,
    pub name: String,
    pub format: String,
    pub description: String,
    pub aliases: Vec<String>,
}

fn decode_mac_dynamic_value(format: &str, raw: &[u8]) -> MacDynamicValue {
    let value = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
    match format {
        "uint32" => MacDynamicValue::UInt(value),
        "int32" => MacDynamicValue::Int(value as i32),
        _ => MacDynamicValue::Float(f64::from(f32::from_bits(value))),
    }
}

fn active_mac_dynamic_fields(bitmap: [u8; 20]) -> Vec<MacDynamicFieldDef> {
    let mut fields = Vec::new();
    for bit in 0..160usize {
        if bitmap[bit / 8] & (1 << (bit % 8)) == 0 {
            continue;
        }
        let def = MAC_DYNAMIC_FIELDS
            .iter()
            .find(|(known, _, _, _, _)| usize::from(*known) == bit);
        fields.push(match def {
            Some((known, name, format, description, aliases)) => MacDynamicFieldDef {
                bit: *known,
                name: (*name).to_string(),
                format: (*format).to_string(),
                description: (*description).to_string(),
                aliases: aliases.iter().map(|alias| (*alias).to_string()).collect(),
            },
            None => MacDynamicFieldDef {
                bit: bit as u8,
                name: format!("unknown_field_{bit}"),
                format: "uint32".to_string(),
                description: "未映射字段".to_string(),
                aliases: Vec::new(),
            },
        });
    }
    fields
}

// ---------------------------------------------------------------------------
// Board count / list
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacBoardListRequest {
    pub page_size: u16,
    pub board_type: u16,
    pub sort_type: u8,
    pub sort_order: u8,
    pub start: u16,
    pub one: u16,
    pub reserved: [u8; 8],
}

impl MacBoardListRequest {
    fn normalize(&mut self) {
        if self.page_size == 0 {
            self.page_size = 150;
        }
        if self.sort_order == 0 {
            self.sort_order = 1;
        }
        if self.one == 0 {
            self.one = 1;
        }
    }

    fn payload(&self) -> Vec<u8> {
        let mut payload = Vec::with_capacity(18);
        payload.extend_from_slice(&self.page_size.to_le_bytes());
        payload.extend_from_slice(&self.board_type.to_le_bytes());
        payload.push(self.sort_type);
        payload.push(self.sort_order);
        payload.extend_from_slice(&self.start.to_le_bytes());
        payload.extend_from_slice(&self.one.to_le_bytes());
        payload.extend_from_slice(&self.reserved);
        payload
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacBoardCountReply {
    pub count_all: u16,
    pub total: u16,
}

#[derive(Debug, Clone)]
pub struct MacBoardCount {
    header: ReqHeader,
    request: MacBoardListRequest,
}

impl MacBoardCount {
    pub fn new(mut request: MacBoardListRequest) -> Self {
        request.normalize();
        let mut header = ReqHeader::new(KMSG_EXBOARDLIST);
        header.packet_type = 0x01;
        Self { header, request }
    }

    pub fn with_seq(mut request: MacBoardListRequest, seq_id: u32) -> Self {
        request.normalize();
        let mut header = ReqHeader::with_seq(KMSG_EXBOARDLIST, seq_id);
        header.packet_type = 0x01;
        Self { header, request }
    }

    pub fn request(&self) -> &MacBoardListRequest {
        &self.request
    }
}

impl Protocol for MacBoardCount {
    type Reply = MacBoardCountReply;

    fn method(&self) -> u16 {
        KMSG_EXBOARDLIST
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let payload = self.request.payload();
        generic_frame(0x01, 0, 0x01, KMSG_EXBOARDLIST, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 4 {
            return Err(Error::Decode(format!(
                "invalid mac board count response length: {}",
                data.len()
            )));
        }
        Ok(MacBoardCountReply {
            count_all: u16::from_le_bytes([data[0], data[1]]),
            total: u16::from_le_bytes([data[2], data[3]]),
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacBoardListItem {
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
pub struct MacBoardListReply {
    pub count_all: u16,
    pub total: u16,
    pub count: u16,
    pub list: Vec<MacBoardListItem>,
}

#[derive(Debug, Clone)]
pub struct MacBoardList {
    header: ReqHeader,
    request: MacBoardListRequest,
}

impl MacBoardList {
    pub fn new(mut request: MacBoardListRequest) -> Self {
        request.normalize();
        let mut header = ReqHeader::new(KMSG_EXBOARDLIST);
        header.packet_type = 0x01;
        Self { header, request }
    }

    pub fn with_seq(mut request: MacBoardListRequest, seq_id: u32) -> Self {
        request.normalize();
        let mut header = ReqHeader::with_seq(KMSG_EXBOARDLIST, seq_id);
        header.packet_type = 0x01;
        Self { header, request }
    }

    pub fn request(&self) -> &MacBoardListRequest {
        &self.request
    }
}

impl Protocol for MacBoardList {
    type Reply = MacBoardListReply;

    fn method(&self) -> u16 {
        KMSG_EXBOARDLIST
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let payload = self.request.payload();
        generic_frame(0x01, 0, 0x01, KMSG_EXBOARDLIST, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 4 {
            return Err(Error::Decode(format!(
                "invalid mac board list response length: {}",
                data.len()
            )));
        }
        let count_all = u16::from_le_bytes([data[0], data[1]]);
        let total = u16::from_le_bytes([data[2], data[3]]);
        let mut count = count_all / 2;
        if count == 0 && count_all > 0 {
            count = count_all;
        }
        let mut list = Vec::with_capacity(count as usize);
        let mut pos = 4usize;
        for index in 0..count {
            if pos + 160 > data.len() {
                return Err(Error::Decode(format!(
                    "invalid mac board list item {index}"
                )));
            }
            let read_f32 = |offset: usize| {
                f64::from(f32::from_bits(u32::from_le_bytes([
                    data[pos + offset],
                    data[pos + offset + 1],
                    data[pos + offset + 2],
                    data[pos + offset + 3],
                ])))
            };
            list.push(MacBoardListItem {
                market: u16::from_le_bytes([data[pos], data[pos + 1]]),
                code: gbk_to_utf8(&data[pos + 2..pos + 8]),
                name: gbk_to_utf8(&data[pos + 24..pos + 68]),
                price: read_f32(68),
                rise_speed: read_f32(72),
                pre_close: read_f32(76),
                symbol_market: u16::from_le_bytes([data[pos + 80], data[pos + 81]]),
                symbol_code: gbk_to_utf8(&data[pos + 82..pos + 88]),
                symbol_name: gbk_to_utf8(&data[pos + 104..pos + 148]),
                symbol_price: read_f32(148),
                symbol_rise_speed: read_f32(152),
                symbol_pre_close: read_f32(156),
            });
            pos += 160;
        }
        Ok(MacBoardListReply {
            count_all,
            total,
            count,
            list,
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

// ---------------------------------------------------------------------------
// Board members
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacBoardMembersRequest {
    pub board_code: u32,
    pub reserved1: [u8; 9],
    pub sort_type: u16,
    pub start: u32,
    pub page_size: u8,
    pub zero: u8,
    pub sort_order: u16,
    pub extra: [u8; 20],
}

impl MacBoardMembersRequest {
    fn normalize(&mut self) {
        if self.page_size == 0 {
            self.page_size = 80;
        }
        if self.sort_type == 0 {
            self.sort_type = 14;
        }
        if self.sort_order == 0 {
            self.sort_order = 1;
        }
    }

    fn payload(&self) -> Vec<u8> {
        let mut payload = Vec::with_capacity(43);
        payload.extend_from_slice(&self.board_code.to_le_bytes());
        payload.extend_from_slice(&self.reserved1);
        payload.extend_from_slice(&self.sort_type.to_le_bytes());
        payload.extend_from_slice(&self.start.to_le_bytes());
        payload.push(self.page_size);
        payload.push(self.zero);
        payload.extend_from_slice(&self.sort_order.to_le_bytes());
        payload.extend_from_slice(&self.extra);
        payload
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacBoardMemberItem {
    pub name: String,
    pub market: u16,
    pub symbol: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacBoardMembersReply {
    pub name: String,
    pub count: u16,
    pub total: u32,
    pub stocks: Vec<MacBoardMemberItem>,
}

#[derive(Debug, Clone)]
pub struct MacBoardMembers {
    header: ReqHeader,
    request: MacBoardMembersRequest,
}

impl MacBoardMembers {
    pub fn new(mut request: MacBoardMembersRequest) -> Self {
        request.normalize();
        let mut header = ReqHeader::new(KMSG_MACBOARDMEMBERS);
        header.packet_type = 0x01;
        Self { header, request }
    }

    pub fn with_seq(mut request: MacBoardMembersRequest, seq_id: u32) -> Self {
        request.normalize();
        let mut header = ReqHeader::with_seq(KMSG_MACBOARDMEMBERS, seq_id);
        header.packet_type = 0x01;
        Self { header, request }
    }

    pub fn request(&self) -> &MacBoardMembersRequest {
        &self.request
    }
}

impl Protocol for MacBoardMembers {
    type Reply = MacBoardMembersReply;

    fn method(&self) -> u16 {
        KMSG_MACBOARDMEMBERS
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let payload = self.request.payload();
        generic_frame(0x01, 0, 0x01, KMSG_MACBOARDMEMBERS, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 26 {
            return Err(Error::Decode(format!(
                "invalid mac board members response length: {}",
                data.len()
            )));
        }
        let name = gbk_to_utf8(&data[16..20]);
        let total = u32::from_le_bytes([data[20], data[21], data[22], data[23]]);
        let count = u16::from_le_bytes([data[24], data[25]]);
        let mut stocks = Vec::with_capacity(count as usize);
        let mut pos = 26usize;
        for index in 0..count {
            if pos + 68 > data.len() {
                return Err(Error::Decode(format!(
                    "invalid mac board member item {index}"
                )));
            }
            stocks.push(MacBoardMemberItem {
                market: u16::from_le_bytes([data[pos], data[pos + 1]]),
                symbol: gbk_to_utf8(&data[pos + 2..pos + 8]),
                name: gbk_to_utf8(&data[pos + 24..pos + 40]),
            });
            pos += 68;
        }
        Ok(MacBoardMembersReply {
            name,
            count,
            total,
            stocks,
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacBoardMembersQuotesRequest {
    pub board_code: u32,
    pub reserved1: [u8; 9],
    pub sort_type: u16,
    pub start: u32,
    pub page_size: u8,
    pub zero: u8,
    pub sort_order: u8,
    pub extra: [u8; 21],
}

impl MacBoardMembersQuotesRequest {
    fn normalize(&mut self) {
        if self.page_size == 0 {
            self.page_size = 80;
        }
        if self.sort_type == 0 {
            self.sort_type = 14;
        }
        if self.sort_order == 0 {
            self.sort_order = 1;
        }
        if self.extra == [0u8; 21] {
            self.extra = [
                0x00, 0xff, 0xfc, 0xe1, 0xcc, 0x3f, 0x08, 0x03, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            ];
        }
    }

    fn payload(&self) -> Vec<u8> {
        let mut payload = Vec::with_capacity(43);
        payload.extend_from_slice(&self.board_code.to_le_bytes());
        payload.extend_from_slice(&self.reserved1);
        payload.extend_from_slice(&self.sort_type.to_le_bytes());
        payload.extend_from_slice(&self.start.to_le_bytes());
        payload.push(self.page_size);
        payload.push(self.zero);
        payload.push(self.sort_order);
        payload.extend_from_slice(&self.extra);
        payload
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacBoardMemberQuoteItem {
    pub name: String,
    pub market: u16,
    pub symbol: String,
    pub pre_close: f64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub unknown6: f64,
    pub vol: u32,
    pub volume_ratio: f64,
    pub amount: f64,
    pub total_shares: f64,
    pub float_shares: f64,
    #[cfg_attr(feature = "serde", serde(rename = "EPS"))]
    pub eps: f64,
    #[cfg_attr(feature = "serde", serde(rename = "ROE"))]
    pub roe: f64,
    pub net_assets: f64,
    pub action_price: f64,
    pub unknown13: f64,
    pub unknown_action_price: f64,
    pub market_cap: f64,
    #[cfg_attr(feature = "serde", serde(rename = "TotalMarketCapAB"))]
    pub total_market_cap_ab: f64,
    #[cfg_attr(feature = "serde", serde(rename = "PEDynamic"))]
    pub pe_dynamic: f64,
    pub zero16: f64,
    pub lot_size_info: u32,
    pub unknown23: f64,
    pub zero17: f64,
    pub dividend_yield: f64,
    pub rise_speed: f64,
    pub current_vol: u16,
    pub last_volume: u32,
    pub turnover: f64,
    pub turnover_rate: f64,
    pub unknown21: f64,
    pub some_bitmap: u32,
    pub unknown22: f64,
    pub decimal_point: u32,
    pub limit_up: f64,
    pub buy_price_limit: f64,
    pub limit_down: f64,
    pub sell_price_limit: f64,
    pub zero25: f64,
    pub unknown34: u32,
    pub unknown26: f64,
    pub lot_size: u32,
    pub lot_size_board_symbol: String,
    pub unknown27: f64,
    #[cfg_attr(feature = "serde", serde(rename = "PreIPOV"))]
    pub pre_ipov: f64,
    pub rise_speed2: f64,
    pub speed_pct: f64,
    pub zero29: f64,
    #[cfg_attr(feature = "serde", serde(rename = "FlagKCB"))]
    pub flag_kcb: u32,
    #[cfg_attr(feature = "serde", serde(rename = "KCBFlag"))]
    pub kcb_flag: u32,
    #[cfg_attr(feature = "serde", serde(rename = "PEStatic"))]
    pub pe_static: f64,
    #[cfg_attr(feature = "serde", serde(rename = "PETTM"))]
    pub pe_ttm: f64,
    pub unknown31: f64,
    pub unknown_close_price: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacBoardMembersQuotesReply {
    pub name: String,
    pub count: u16,
    pub total: u32,
    pub stocks: Vec<MacBoardMemberQuoteItem>,
}

#[derive(Debug, Clone)]
pub struct MacBoardMembersQuotes {
    header: ReqHeader,
    request: MacBoardMembersQuotesRequest,
}

impl MacBoardMembersQuotes {
    pub fn new(mut request: MacBoardMembersQuotesRequest) -> Self {
        request.normalize();
        let mut header = ReqHeader::new(KMSG_MACBOARDMEMBERS);
        header.packet_type = 0x01;
        Self { header, request }
    }

    pub fn with_seq(mut request: MacBoardMembersQuotesRequest, seq_id: u32) -> Self {
        request.normalize();
        let mut header = ReqHeader::with_seq(KMSG_MACBOARDMEMBERS, seq_id);
        header.packet_type = 0x01;
        Self { header, request }
    }

    pub fn request(&self) -> &MacBoardMembersQuotesRequest {
        &self.request
    }
}

fn read_f32(data: &[u8], offset: usize) -> f64 {
    f64::from(f32::from_bits(u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])))
}

fn read_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

impl Protocol for MacBoardMembersQuotes {
    type Reply = MacBoardMembersQuotesReply;

    fn method(&self) -> u16 {
        KMSG_MACBOARDMEMBERS
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let payload = self.request.payload();
        generic_frame(0x01, 0, 0x01, KMSG_MACBOARDMEMBERS, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 26 {
            return Err(Error::Decode(format!(
                "invalid mac board members quotes response length: {}",
                data.len()
            )));
        }
        let name = gbk_to_utf8(&data[16..20]);
        let total = u32::from_le_bytes([data[20], data[21], data[22], data[23]]);
        let count = u16::from_le_bytes([data[24], data[25]]);
        let mut stocks = Vec::with_capacity(count as usize);
        let mut pos = 26usize;
        for index in 0..count {
            if pos + 196 > data.len() {
                return Err(Error::Decode(format!(
                    "invalid mac board member quote item {index}"
                )));
            }
            let metrics = &data[pos + 68..pos + 196];
            let float_at = |slot: usize| read_f32(metrics, slot * 4);
            let uint_at = |slot: usize| read_u32(metrics, slot * 4);
            let vol = uint_at(5);
            let net_assets = float_at(11);
            let action_price = float_at(12);
            let total_market_cap_ab = float_at(13);
            let lot_size_info = uint_at(15);
            let unknown23 = float_at(16);
            let speed_pct = float_at(27);
            let last_volume = uint_at(18);
            let turnover = float_at(19);
            let some_bitmap = uint_at(20);
            let decimal_point = uint_at(21);
            let buy_price_limit = float_at(22);
            let sell_price_limit = float_at(23);
            let unknown34 = uint_at(24);
            let lot_size = uint_at(25);
            let pre_ipov = float_at(26);
            let kcb_flag = uint_at(28);
            let unknown_close_price = float_at(31);
            stocks.push(MacBoardMemberQuoteItem {
                market: u16::from_le_bytes([data[pos], data[pos + 1]]),
                symbol: gbk_to_utf8(&data[pos + 2..pos + 8]),
                name: gbk_to_utf8(&data[pos + 24..pos + 48]),
                pre_close: float_at(0),
                open: float_at(1),
                high: float_at(2),
                low: float_at(3),
                close: float_at(4),
                vol,
                unknown6: f64::from(vol),
                volume_ratio: float_at(6),
                amount: float_at(7),
                total_shares: float_at(8),
                float_shares: float_at(9),
                eps: float_at(10),
                net_assets,
                roe: net_assets,
                action_price,
                unknown_action_price: action_price,
                unknown13: action_price,
                total_market_cap_ab,
                market_cap: total_market_cap_ab,
                pe_dynamic: float_at(14),
                lot_size_info,
                zero16: f64::from(lot_size_info),
                unknown23,
                zero17: unknown23,
                dividend_yield: float_at(17),
                speed_pct,
                rise_speed: speed_pct,
                last_volume,
                current_vol: last_volume as u16,
                turnover,
                turnover_rate: turnover,
                some_bitmap,
                unknown21: f64::from(some_bitmap),
                decimal_point,
                unknown22: f64::from(decimal_point),
                buy_price_limit,
                limit_up: buy_price_limit,
                sell_price_limit,
                limit_down: sell_price_limit,
                unknown34,
                zero25: f64::from(unknown34),
                lot_size,
                lot_size_board_symbol: mac_lot_size_board_symbol(lot_size),
                unknown26: f64::from(lot_size),
                pre_ipov,
                unknown27: pre_ipov,
                rise_speed2: speed_pct,
                kcb_flag,
                flag_kcb: kcb_flag,
                zero29: f64::from(kcb_flag),
                pe_ttm: float_at(29),
                pe_static: float_at(30),
                unknown_close_price,
                unknown31: unknown_close_price,
            });
            pos += 196;
        }
        Ok(MacBoardMembersQuotesReply {
            name,
            count,
            total,
            stocks,
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

// ---------------------------------------------------------------------------
// Dynamic-field board members / symbol quotes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacBoardMembersQuotesDynamicRequest {
    pub board_code: u32,
    pub reserved1: [u8; 9],
    pub sort_type: u16,
    pub start: u32,
    pub page_size: u8,
    pub zero: u8,
    pub sort_order: u8,
    pub filter: u8,
    pub field_bitmap: [u8; 20],
}

impl Default for MacBoardMembersQuotesDynamicRequest {
    fn default() -> Self {
        Self {
            board_code: 0,
            reserved1: [0; 9],
            sort_type: 0,
            start: 0,
            page_size: 0,
            zero: 0,
            sort_order: 0,
            filter: 0,
            field_bitmap: default_mac_board_members_quotes_field_bitmap(),
        }
    }
}

impl MacBoardMembersQuotesDynamicRequest {
    fn normalize(&mut self) {
        if self.page_size == 0 {
            self.page_size = 80;
        }
        if self.sort_type == 0 {
            self.sort_type = 14;
        }
        if self.sort_order == 0 {
            self.sort_order = 1;
        }
        if self.field_bitmap == [0u8; 20] {
            self.field_bitmap = default_mac_board_members_quotes_field_bitmap();
        }
    }

    fn payload(&self) -> Vec<u8> {
        let mut payload = Vec::with_capacity(43);
        payload.extend_from_slice(&self.board_code.to_le_bytes());
        payload.extend_from_slice(&self.reserved1);
        payload.extend_from_slice(&self.sort_type.to_le_bytes());
        payload.extend_from_slice(&self.start.to_le_bytes());
        payload.extend_from_slice(&u16::from(self.page_size).to_le_bytes());
        payload.push(self.sort_order);
        payload.push(self.zero);
        let mut bitmap = self.field_bitmap;
        bitmap[17] = self.filter;
        bitmap[19] |= 1;
        payload.extend_from_slice(&bitmap);
        payload
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacBoardMemberQuoteDynamicItem {
    pub name: String,
    pub market: u16,
    pub symbol: String,
    pub values: HashMap<String, MacDynamicValue>,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacBoardMembersQuotesDynamicReply {
    pub field_bitmap: [u8; 20],
    pub active_fields: Vec<MacDynamicFieldDef>,
    pub count: u16,
    pub total: u32,
    pub stocks: Vec<MacBoardMemberQuoteDynamicItem>,
}

#[derive(Debug, Clone)]
pub struct MacBoardMembersQuotesDynamic {
    header: ReqHeader,
    request: MacBoardMembersQuotesDynamicRequest,
}

impl MacBoardMembersQuotesDynamic {
    pub fn new(mut request: MacBoardMembersQuotesDynamicRequest) -> Self {
        request.normalize();
        let mut header = ReqHeader::new(KMSG_MACBOARDMEMBERS);
        header.packet_type = 0x01;
        Self { header, request }
    }

    pub fn with_seq(mut request: MacBoardMembersQuotesDynamicRequest, seq_id: u32) -> Self {
        request.normalize();
        let mut header = ReqHeader::with_seq(KMSG_MACBOARDMEMBERS, seq_id);
        header.packet_type = 0x01;
        Self { header, request }
    }

    pub fn request(&self) -> &MacBoardMembersQuotesDynamicRequest {
        &self.request
    }
}

impl Protocol for MacBoardMembersQuotesDynamic {
    type Reply = MacBoardMembersQuotesDynamicReply;

    fn method(&self) -> u16 {
        KMSG_MACBOARDMEMBERS
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let payload = self.request.payload();
        generic_frame(0x01, 0, 0x01, KMSG_MACBOARDMEMBERS, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 26 {
            return Err(Error::Decode(format!(
                "invalid mac dynamic response length: {}",
                data.len()
            )));
        }
        let mut field_bitmap = [0u8; 20];
        field_bitmap.copy_from_slice(&data[..20]);
        let total = u32::from_le_bytes([data[20], data[21], data[22], data[23]]);
        let count = u16::from_le_bytes([data[24], data[25]]);
        let active_fields = active_mac_dynamic_fields(field_bitmap);
        let row_length = 68 + active_fields.len() * 4;
        let mut stocks = Vec::with_capacity(count as usize);
        let mut pos = 26usize;
        for index in 0..count {
            if pos + row_length > data.len() {
                return Err(Error::Decode(format!(
                    "invalid mac dynamic quote item {index}"
                )));
            }
            let row = &data[pos..pos + row_length];
            let mut values = HashMap::with_capacity(active_fields.len());
            let mut field_pos = 68usize;
            for field in &active_fields {
                let value = decode_mac_dynamic_value(&field.format, &row[field_pos..field_pos + 4]);
                values.insert(field.name.clone(), value.clone());
                for alias in &field.aliases {
                    values.insert(alias.clone(), value.clone());
                }
                field_pos += 4;
            }
            stocks.push(MacBoardMemberQuoteDynamicItem {
                market: u16::from_le_bytes([row[0], row[1]]),
                symbol: gbk_to_utf8(&row[2..24]),
                name: gbk_to_utf8(&row[24..68]),
                values,
            });
            pos += row_length;
        }
        Ok(MacBoardMembersQuotesDynamicReply {
            field_bitmap,
            active_fields,
            count,
            total,
            stocks,
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacSymbolQuoteStock {
    pub market: u16,
    pub code: [u8; 22],
}

#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacSymbolQuotesRequest {
    pub field_bitmap: [u8; 20],
    pub stocks: Vec<MacSymbolQuoteStock>,
}

impl Default for MacSymbolQuotesRequest {
    fn default() -> Self {
        Self {
            field_bitmap: default_mac_symbol_quotes_field_bitmap(),
            stocks: Vec::new(),
        }
    }
}

impl MacSymbolQuotesRequest {
    fn normalize(&mut self) {
        if self.field_bitmap == [0u8; 20] {
            self.field_bitmap = default_mac_symbol_quotes_field_bitmap();
        }
    }

    fn payload(&self) -> Vec<u8> {
        let mut payload = Vec::with_capacity(22 + self.stocks.len() * 24);
        payload.extend_from_slice(&self.field_bitmap);
        payload.extend_from_slice(&(self.stocks.len() as u16).to_le_bytes());
        for stock in &self.stocks {
            payload.extend_from_slice(&stock.market.to_le_bytes());
            payload.extend_from_slice(&stock.code);
        }
        payload
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacSymbolQuoteItem {
    pub name: String,
    pub market: u16,
    pub symbol: String,
    pub values: HashMap<String, MacDynamicValue>,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacSymbolQuotesReply {
    pub field_bitmap: [u8; 20],
    pub active_fields: Vec<MacDynamicFieldDef>,
    pub count: u16,
    pub total: u32,
    pub stocks: Vec<MacSymbolQuoteItem>,
}

#[derive(Debug, Clone)]
pub struct MacSymbolQuotes {
    header: ReqHeader,
    request: MacSymbolQuotesRequest,
}

impl MacSymbolQuotes {
    pub fn new(mut request: MacSymbolQuotesRequest) -> Self {
        request.normalize();
        let mut header = ReqHeader::new(KMSG_MACSYMBOLQUOTES);
        header.packet_type = 0x01;
        Self { header, request }
    }

    pub fn with_seq(mut request: MacSymbolQuotesRequest, seq_id: u32) -> Self {
        request.normalize();
        let mut header = ReqHeader::with_seq(KMSG_MACSYMBOLQUOTES, seq_id);
        header.packet_type = 0x01;
        Self { header, request }
    }

    pub fn request(&self) -> &MacSymbolQuotesRequest {
        &self.request
    }
}

impl Protocol for MacSymbolQuotes {
    type Reply = MacSymbolQuotesReply;

    fn method(&self) -> u16 {
        KMSG_MACSYMBOLQUOTES
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let payload = self.request.payload();
        generic_frame(0x01, 0, 0x01, KMSG_MACSYMBOLQUOTES, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 26 {
            return Err(Error::Decode(format!(
                "invalid mac symbol quotes response length: {}",
                data.len()
            )));
        }
        let mut field_bitmap = [0u8; 20];
        field_bitmap.copy_from_slice(&data[..20]);
        let total = u32::from_le_bytes([data[20], data[21], data[22], data[23]]);
        let count = u16::from_le_bytes([data[24], data[25]]);
        let active_fields = active_mac_dynamic_fields(field_bitmap);
        let row_length = 68 + active_fields.len() * 4;
        let mut stocks = Vec::with_capacity(count as usize);
        let mut pos = 26usize;
        for index in 0..count {
            if pos + row_length > data.len() {
                return Err(Error::Decode(format!(
                    "invalid mac symbol quote item {index}"
                )));
            }
            let row = &data[pos..pos + row_length];
            let mut values = HashMap::with_capacity(active_fields.len());
            let mut field_pos = 68usize;
            for field in &active_fields {
                let value = decode_mac_dynamic_value(&field.format, &row[field_pos..field_pos + 4]);
                values.insert(field.name.clone(), value.clone());
                for alias in &field.aliases {
                    values.insert(alias.clone(), value.clone());
                }
                field_pos += 4;
            }
            stocks.push(MacSymbolQuoteItem {
                market: u16::from_le_bytes([row[0], row[1]]),
                symbol: gbk_to_utf8(&row[2..24]),
                name: gbk_to_utf8(&row[24..68]),
                values,
            });
            pos += row_length;
        }
        Ok(MacSymbolQuotesReply {
            field_bitmap,
            active_fields,
            count,
            total,
            stocks,
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

// ---------------------------------------------------------------------------
// Single-symbol quotes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacQuotesRequest {
    pub market: u16,
    pub code: [u8; 22],
    pub zero1: u16,
    pub zero2: u16,
    pub one: u16,
    pub zero3: u16,
    pub zero4: u16,
    pub zero5: u16,
    pub zero6: u16,
}

impl MacQuotesRequest {
    fn normalize(&mut self) {
        if self.one == 0 {
            self.one = 1;
        }
    }

    fn payload(&self) -> Vec<u8> {
        let mut payload = Vec::with_capacity(38);
        payload.extend_from_slice(&self.market.to_le_bytes());
        payload.extend_from_slice(&self.code);
        for value in [
            self.zero1, self.zero2, self.one, self.zero3, self.zero4, self.zero5, self.zero6,
        ] {
            payload.extend_from_slice(&value.to_le_bytes());
        }
        payload
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacQuoteChartItem {
    pub time: String,
    pub price: f64,
    pub avg: f64,
    pub vol: u32,
    pub momentum: f64,
    pub date_time: NaiveDateTime,
    pub pre_close: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacQuotesReply {
    pub market: u16,
    pub code: String,
    pub date: u32,
    pub unknown: u8,
    pub price: f64,
    pub count: u16,
    pub chart_data: Vec<MacQuoteChartItem>,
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

#[derive(Debug, Clone)]
pub struct MacQuotes {
    header: ReqHeader,
    request: MacQuotesRequest,
}

impl MacQuotes {
    pub fn new(mut request: MacQuotesRequest) -> Self {
        request.normalize();
        let mut header = ReqHeader::new(KMSG_MACQUOTES);
        header.packet_type = 0x01;
        Self { header, request }
    }

    pub fn with_seq(mut request: MacQuotesRequest, seq_id: u32) -> Self {
        request.normalize();
        let mut header = ReqHeader::with_seq(KMSG_MACQUOTES, seq_id);
        header.packet_type = 0x01;
        Self { header, request }
    }

    pub fn request(&self) -> &MacQuotesRequest {
        &self.request
    }
}

impl Protocol for MacQuotes {
    type Reply = MacQuotesReply;

    fn method(&self) -> u16 {
        KMSG_MACQUOTES
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let payload = self.request.payload();
        generic_frame(0x01, 0, 0x01, KMSG_MACQUOTES, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 35 {
            return Err(Error::Decode(format!(
                "invalid mac quotes response length: {}",
                data.len()
            )));
        }
        let market = u16::from_le_bytes([data[0], data[1]]);
        let code = gbk_to_utf8(&data[2..24]);
        let date = u32::from_le_bytes([data[24], data[25], data[26], data[27]]);
        let unknown = data[28];
        let price = read_f32(data, 29);
        let count = u16::from_le_bytes([data[33], data[34]]);
        let mut chart_data = Vec::with_capacity(count as usize);
        let mut pos = 35usize;
        for index in 0..count {
            if pos + 18 > data.len() {
                return Err(Error::Decode(format!(
                    "invalid mac quote chart item {index}"
                )));
            }
            let minutes = u16::from_le_bytes([data[pos], data[pos + 1]]);
            let total = u32::from(minutes) + 1;
            let hour = (total / 60) % 24;
            let minute = total % 60;
            let time = format!("{hour:02}:{minute:02}:00");
            let date_time = format_mac_quote_datetime(date, hour * 10000 + minute * 100);
            chart_data.push(MacQuoteChartItem {
                time,
                price: read_f32(data, pos + 2),
                avg: read_f32(data, pos + 6),
                vol: read_u32(data, pos + 10),
                momentum: read_f32(data, pos + 14),
                date_time,
                pre_close: price,
            });
            pos += 18;
        }
        if pos + 120 > data.len() {
            return Err(Error::Decode(format!(
                "invalid mac quotes summary length: {}",
                data.len() - pos
            )));
        }
        let name = gbk_to_utf8(&data[pos..pos + 44]);
        let decimal = data[pos + 44];
        let category = u16::from_le_bytes([data[pos + 45], data[pos + 46]]);
        let vol_unit = read_f32(data, pos + 47);
        let date_raw = read_u32(data, pos + 56);
        let time_raw = read_u32(data, pos + 60);
        let date_time = format_mac_quote_datetime(date_raw, time_raw);
        let industry = read_u32(data, pos + 116);
        Ok(MacQuotesReply {
            market,
            code,
            date,
            unknown,
            price,
            count,
            chart_data,
            name,
            decimal,
            category,
            vol_unit,
            date_time,
            pre_close: read_f32(data, pos + 64),
            open: read_f32(data, pos + 68),
            high: read_f32(data, pos + 72),
            low: read_f32(data, pos + 76),
            close: read_f32(data, pos + 80),
            momentum: read_f32(data, pos + 84),
            vol: read_u32(data, pos + 88),
            amount: read_f32(data, pos + 92),
            turnover: read_f32(data, pos + 108),
            avg: read_f32(data, pos + 112),
            industry,
            industry_code: mac_industry_board_symbol(industry),
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

// ---------------------------------------------------------------------------
// Transactions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacTransactionsRequest {
    pub market: u16,
    pub code: [u8; 22],
    pub query_date: u32,
    pub start: u32,
    pub count: u16,
    pub reserved: [u8; 10],
}

impl MacTransactionsRequest {
    fn normalize(&mut self) {
        if self.count == 0 {
            self.count = 1000;
        }
    }

    fn payload(&self) -> Vec<u8> {
        let mut payload = Vec::with_capacity(44);
        payload.extend_from_slice(&self.market.to_le_bytes());
        payload.extend_from_slice(&self.code);
        payload.extend_from_slice(&self.query_date.to_le_bytes());
        payload.extend_from_slice(&self.start.to_le_bytes());
        payload.extend_from_slice(&self.count.to_le_bytes());
        payload.extend_from_slice(&self.reserved);
        payload
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacTransactionItem {
    pub time: String,
    pub datetime: NaiveDateTime,
    pub price: f64,
    pub vol: u32,
    pub trade_count: u32,
    pub buy_or_sell: u16,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacTransactionsReply {
    pub market: u16,
    pub code: String,
    pub query_date: u32,
    pub count: u16,
    pub start: u32,
    pub total: u32,
    pub list: Vec<MacTransactionItem>,
}

#[derive(Debug, Clone)]
pub struct MacTransactions {
    header: ReqHeader,
    request: MacTransactionsRequest,
}

impl MacTransactions {
    pub fn new(mut request: MacTransactionsRequest) -> Self {
        request.normalize();
        let mut header = ReqHeader::new(KMSG_MACTRANSACTIONS);
        header.packet_type = 0x01;
        Self { header, request }
    }

    pub fn with_seq(mut request: MacTransactionsRequest, seq_id: u32) -> Self {
        request.normalize();
        let mut header = ReqHeader::with_seq(KMSG_MACTRANSACTIONS, seq_id);
        header.packet_type = 0x01;
        Self { header, request }
    }

    pub fn request(&self) -> &MacTransactionsRequest {
        &self.request
    }
}

impl Protocol for MacTransactions {
    type Reply = MacTransactionsReply;

    fn method(&self) -> u16 {
        KMSG_MACTRANSACTIONS
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let payload = self.request.payload();
        generic_frame(0x01, 0, 0x01, KMSG_MACTRANSACTIONS, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 39 {
            return Err(Error::Decode(format!(
                "invalid mac transactions response length: {}",
                data.len()
            )));
        }
        let market = u16::from_le_bytes([data[0], data[1]]);
        let code = gbk_to_utf8(&data[2..24]);
        let query_date = u32::from_le_bytes([data[24], data[25], data[26], data[27]]);
        let count = u16::from_le_bytes([data[29], data[30]]);
        let start = u32::from_le_bytes([data[31], data[32], data[33], data[34]]);
        let total = u32::from_le_bytes([data[35], data[36], data[37], data[38]]);
        let date = parse_ymd(query_date);
        let mut list = Vec::with_capacity(count as usize);
        let mut pos = 39usize;
        for index in 0..count {
            if pos + 18 > data.len() {
                return Err(Error::Decode(format!(
                    "invalid mac transactions item {index}"
                )));
            }
            let seconds = read_u32(data, pos);
            let time = format!(
                "{:02}:{:02}:{:02}",
                (seconds / 3600) % 24,
                (seconds % 3600) / 60,
                seconds % 60
            );
            let datetime = match date {
                Some(date) => date
                    .date()
                    .and_hms_opt((seconds / 3600) % 24, (seconds % 3600) / 60, seconds % 60)
                    .unwrap_or_else(zero_naive),
                None => zero_naive(),
            };
            list.push(MacTransactionItem {
                time,
                datetime,
                price: read_f32(data, pos + 4),
                vol: read_u32(data, pos + 8),
                trade_count: read_u32(data, pos + 12),
                buy_or_sell: u16::from_le_bytes([data[pos + 16], data[pos + 17]]),
            });
            pos += 18;
        }
        Ok(MacTransactionsReply {
            market,
            code,
            query_date,
            count,
            start,
            total,
            list,
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

// ---------------------------------------------------------------------------
// Auction
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacAuctionRequest {
    pub market: u16,
    pub code: [u8; 22],
    pub start: u32,
    pub count: u32,
    pub reserved: [u8; 10],
}

impl MacAuctionRequest {
    fn normalize(&mut self) {
        if self.count == 0 {
            self.count = 500;
        }
    }

    fn payload(&self) -> Vec<u8> {
        let mut payload = Vec::with_capacity(42);
        payload.extend_from_slice(&self.market.to_le_bytes());
        payload.extend_from_slice(&self.code);
        payload.extend_from_slice(&self.start.to_le_bytes());
        payload.extend_from_slice(&self.count.to_le_bytes());
        payload.extend_from_slice(&self.reserved);
        payload
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacAuctionItem {
    pub time: String,
    pub price: f64,
    pub matched: u32,
    pub unmatched: i32,
    pub flag: i8,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MacAuctionReply {
    pub market: u16,
    pub code: String,
    pub count: u32,
    pub list: Vec<MacAuctionItem>,
}

#[derive(Debug, Clone)]
pub struct MacAuction {
    header: ReqHeader,
    request: MacAuctionRequest,
}

impl MacAuction {
    pub fn new(mut request: MacAuctionRequest) -> Self {
        request.normalize();
        let mut header = ReqHeader::new(KMSG_MACAUCTION);
        header.packet_type = 0x01;
        Self { header, request }
    }

    pub fn with_seq(mut request: MacAuctionRequest, seq_id: u32) -> Self {
        request.normalize();
        let mut header = ReqHeader::with_seq(KMSG_MACAUCTION, seq_id);
        header.packet_type = 0x01;
        Self { header, request }
    }

    pub fn request(&self) -> &MacAuctionRequest {
        &self.request
    }
}

impl Protocol for MacAuction {
    type Reply = MacAuctionReply;

    fn method(&self) -> u16 {
        KMSG_MACAUCTION
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let payload = self.request.payload();
        generic_frame(0x01, 0, 0x01, KMSG_MACAUCTION, &payload)
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 36 {
            return Err(Error::Decode(format!(
                "invalid mac auction response length: {}",
                data.len()
            )));
        }
        let market = u16::from_le_bytes([data[0], data[1]]);
        let code = gbk_to_utf8(&data[2..24]);
        let count = read_u32(data, 24);
        let mut list = Vec::with_capacity(count as usize);
        let mut pos = 36usize;
        for index in 0..count {
            if pos + 16 > data.len() {
                return Err(Error::Decode(format!("invalid mac auction item {index}")));
            }
            let seconds = read_u32(data, pos);
            let mut unmatched = read_u32(data, pos + 12) as i32;
            let flag = if unmatched < 0 {
                unmatched = unmatched.unsigned_abs() as i32;
                -1
            } else {
                1
            };
            list.push(MacAuctionItem {
                time: format!(
                    "{:02}:{:02}:{:02}",
                    (seconds / 3600) % 24,
                    (seconds % 3600) / 60,
                    seconds % 60
                ),
                price: read_f32(data, pos + 4),
                matched: read_u32(data, pos + 8),
                unmatched,
                flag,
            });
            pos += 16;
        }
        Ok(MacAuctionReply {
            market,
            code,
            count,
            list,
        })
    }
}
pub const MACFieldPreClose: MacFieldBit = MacFieldBit(0x0);
pub const MACFieldOpen: MacFieldBit = MacFieldBit(0x1);
pub const MACFieldHigh: MacFieldBit = MacFieldBit(0x2);
pub const MACFieldLow: MacFieldBit = MacFieldBit(0x3);
pub const MACFieldClose: MacFieldBit = MacFieldBit(0x4);
pub const MACFieldVol: MacFieldBit = MacFieldBit(0x5);
pub const MACFieldVolRatio: MacFieldBit = MacFieldBit(0x6);
pub const MACFieldAmount: MacFieldBit = MacFieldBit(0x7);
pub const MACFieldInsideVolume: MacFieldBit = MacFieldBit(0x8);
pub const MACFieldOutsideVolume: MacFieldBit = MacFieldBit(0x9);
pub const MACFieldTotalShares: MacFieldBit = MacFieldBit(0xa);
pub const MACFieldFloatShares: MacFieldBit = MacFieldBit(0xb);
pub const MACFieldEPS: MacFieldBit = MacFieldBit(0xc);
pub const MACFieldNetAssets: MacFieldBit = MacFieldBit(0xd);
pub const MACFieldSecurityTypePrice: MacFieldBit = MacFieldBit(0xe);
pub const MACFieldTotalMarketCapAb: MacFieldBit = MacFieldBit(0xf);
pub const MACFieldPEDynamic: MacFieldBit = MacFieldBit(0x10);
pub const MACFieldBidPrice: MacFieldBit = MacFieldBit(0x11);
pub const MACFieldAskPrice: MacFieldBit = MacFieldBit(0x12);
pub const MACFieldServerUpdateDate: MacFieldBit = MacFieldBit(0x13);
pub const MACFieldServerUpdateTime: MacFieldBit = MacFieldBit(0x14);
pub const MACFieldLotSizeInfo: MacFieldBit = MacFieldBit(0x15);
pub const MACFieldBoardStrength: MacFieldBit = MacFieldBit(0x16);
pub const MACFieldDividendYield: MacFieldBit = MacFieldBit(0x17);
pub const MACFieldBidVolume: MacFieldBit = MacFieldBit(0x18);
pub const MACFieldAskVolume: MacFieldBit = MacFieldBit(0x19);
pub const MACFieldLastVolume: MacFieldBit = MacFieldBit(0x1a);
pub const MACFieldTurnover: MacFieldBit = MacFieldBit(0x1b);
pub const MACFieldIndustry: MacFieldBit = MacFieldBit(0x1c);
pub const MACFieldIndustryChangeUp: MacFieldBit = MacFieldBit(0x1d);
pub const MACFieldStockTagFlags: MacFieldBit = MacFieldBit(0x1e);
pub const MACFieldDecimalPoint: MacFieldBit = MacFieldBit(0x1f);
pub const MACFieldBuyPriceLimit: MacFieldBit = MacFieldBit(0x20);
pub const MACFieldSellPriceLimit: MacFieldBit = MacFieldBit(0x21);
pub const MACFieldPriceDecimalInfo: MacFieldBit = MacFieldBit(0x22);
pub const MACFieldLotSize: MacFieldBit = MacFieldBit(0x23);
pub const MACFieldPreIOPV: MacFieldBit = MacFieldBit(0x24);
pub const MACFieldSpeedPct: MacFieldBit = MacFieldBit(0x25);
pub const MACFieldAvgPrice: MacFieldBit = MacFieldBit(0x26);
pub const MACFieldIOPV: MacFieldBit = MacFieldBit(0x27);
pub const MACFieldPETTMVolRelated: MacFieldBit = MacFieldBit(0x28);
pub const MACFieldExPricePlaceholder: MacFieldBit = MacFieldBit(0x29);
pub const MACFieldOperatingRevenue: MacFieldBit = MacFieldBit(0x2a);
pub const MACFieldFlagKCB: MacFieldBit = MacFieldBit(0x2b);
pub const MACFieldFlagBJ: MacFieldBit = MacFieldBit(0x2c);
pub const MACFieldCirculatingCapitalZ: MacFieldBit = MacFieldBit(0x2d);
pub const MACFieldAfterHoursVolume: MacFieldBit = MacFieldBit(0x2e);
pub const MACFieldPETTM: MacFieldBit = MacFieldBit(0x30);
pub const MACFieldPEStatic: MacFieldBit = MacFieldBit(0x31);
pub const MACFieldIndexMetric: MacFieldBit = MacFieldBit(0x37);
pub const MACFieldMainNetAmount: MacFieldBit = MacFieldBit(0x38);
pub const MACFieldBidAskRatio: MacFieldBit = MacFieldBit(0x39);
pub const MACFieldNonIndexFlag: MacFieldBit = MacFieldBit(0x3a);
pub const MACFieldChange20DPct: MacFieldBit = MacFieldBit(0x3b);
pub const MACFieldYTDPct: MacFieldBit = MacFieldBit(0x3c);
pub const MACFieldStockClassCode: MacFieldBit = MacFieldBit(0x3e);
pub const MACFieldPercentBase: MacFieldBit = MacFieldBit(0x3f);
pub const MACFieldMTDPct: MacFieldBit = MacFieldBit(0x40);
pub const MACFieldChange1yPct: MacFieldBit = MacFieldBit(0x41);
pub const MACFieldPrevChangePct: MacFieldBit = MacFieldBit(0x42);
pub const MACFieldChange3DPct: MacFieldBit = MacFieldBit(0x43);
pub const MACFieldChange60DPct: MacFieldBit = MacFieldBit(0x44);
pub const MACFieldChange5DPct: MacFieldBit = MacFieldBit(0x45);
pub const MACFieldChange10DPct: MacFieldBit = MacFieldBit(0x46);
pub const MACFieldPrev2ChangePct: MacFieldBit = MacFieldBit(0x47);
pub const MACFieldBid2Price: MacFieldBit = MacFieldBit(0x48);
pub const MACFieldAsk2Price: MacFieldBit = MacFieldBit(0x49);
pub const MACFieldAHCode: MacFieldBit = MacFieldBit(0x4a);
pub const MACFieldUnknownCode: MacFieldBit = MacFieldBit(0x4b);
pub const MACFieldOpenAmount: MacFieldBit = MacFieldBit(0x57);
pub const MACFieldAnnualLimitUpDays: MacFieldBit = MacFieldBit(0x58);
pub const MACFieldActivity: MacFieldBit = MacFieldBit(0x59);
pub const MACFieldDividendYieldRate: MacFieldBit = MacFieldBit(0x5b);
pub const MACFieldConsecutiveUpDays: MacFieldBit = MacFieldBit(0x5c);
pub const MACFieldLimitUpCount: MacFieldBit = MacFieldBit(0x5d);
pub const MACFieldLimitDownCount: MacFieldBit = MacFieldBit(0x5e);
pub const MACFieldIndustrySub: MacFieldBit = MacFieldBit(0x5f);
pub const MACFieldAuctionBuyLimit: MacFieldBit = MacFieldBit(0x66);
pub const MACFieldAuctionSellLimit: MacFieldBit = MacFieldBit(0x67);
pub const MACFieldVolSpeedPct: MacFieldBit = MacFieldBit(0x68);
pub const MACFieldShortTurnoverPct: MacFieldBit = MacFieldBit(0x69);
pub const MACFieldAmount2m: MacFieldBit = MacFieldBit(0x6a);
pub const MACFieldMainNetAmountCopy: MacFieldBit = MacFieldBit(0x6b);
pub const MACFieldMainNetRatio: MacFieldBit = MacFieldBit(0x6c);
pub const MACFieldRetailNetAmount: MacFieldBit = MacFieldBit(0x6d);
pub const MACFieldMainNet5mAmount: MacFieldBit = MacFieldBit(0x6e);
pub const MACFieldMainNet3DAmount: MacFieldBit = MacFieldBit(0x6f);
pub const MACFieldMainNet5DAmount: MacFieldBit = MacFieldBit(0x70);
pub const MACFieldMainNet10DAmount: MacFieldBit = MacFieldBit(0x71);
pub const MACFieldMainBuyNetAmount: MacFieldBit = MacFieldBit(0x72);
pub const MACFieldDDX: MacFieldBit = MacFieldBit(0x73);
pub const MACFieldDDY: MacFieldBit = MacFieldBit(0x74);
pub const MACFieldDDZ: MacFieldBit = MacFieldBit(0x75);
pub const MACFieldDDF: MacFieldBit = MacFieldBit(0x76);
pub const MACFieldStockFlagA: MacFieldBit = MacFieldBit(0x77);
pub const MACFieldStockFlagB: MacFieldBit = MacFieldBit(0x78);
pub const MACFieldAuctionVolRatio: MacFieldBit = MacFieldBit(0x7a);
pub const MACFieldPrevAmount: MacFieldBit = MacFieldBit(0x7b);
pub const MACFieldRecentIndicator: MacFieldBit = MacFieldBit(0x7d);
pub const MACFieldBid3Price: MacFieldBit = MacFieldBit(0x80);
pub const MACFieldBid4Price: MacFieldBit = MacFieldBit(0x81);
pub const MACFieldBid5Price: MacFieldBit = MacFieldBit(0x82);
pub const MACFieldAsk3Price: MacFieldBit = MacFieldBit(0x83);
pub const MACFieldAsk4Price: MacFieldBit = MacFieldBit(0x84);
pub const MACFieldAsk5Price: MacFieldBit = MacFieldBit(0x85);
pub const MACFieldBid3Volume: MacFieldBit = MacFieldBit(0x86);
pub const MACFieldBid4Volume: MacFieldBit = MacFieldBit(0x87);
pub const MACFieldUpCount: MacFieldBit = MacFieldBit(0x88);
pub const MACFieldAsk3Volume: MacFieldBit = MacFieldBit(0x89);
pub const MACFieldAsk4Volume: MacFieldBit = MacFieldBit(0x8a);
pub const MACFieldDownCount: MacFieldBit = MacFieldBit(0x8b);
pub const MACFieldBidAskDiff: MacFieldBit = MacFieldBit(0x8c);
pub const MACFieldChangeUpType: MacFieldBit = MacFieldBit(0x8d);
pub const MACFieldSafetyScore: MacFieldBit = MacFieldBit(0x8e);
pub const MACFieldHighlightCount: MacFieldBit = MacFieldBit(0x8f);
pub const MACFieldChangeAt1000: MacFieldBit = MacFieldBit(0x90);
pub const MACFieldChangeAt1030: MacFieldBit = MacFieldBit(0x91);
pub const MACFieldChangeAt1100: MacFieldBit = MacFieldBit(0x92);
pub const MACFieldChangeAt1130: MacFieldBit = MacFieldBit(0x93);
pub const MACFieldChangeAt1330: MacFieldBit = MacFieldBit(0x94);
pub const MACFieldChangeAt1400: MacFieldBit = MacFieldBit(0x95);
pub const MACFieldChangeAt1430: MacFieldBit = MacFieldBit(0x96);
pub const MACFieldSomeBitmap: MacFieldBit = MACFieldStockTagFlags;
pub const MACFieldPreIPOV: MacFieldBit = MACFieldPreIOPV;
pub const MACFieldIPOV: MacFieldBit = MACFieldIOPV;
pub const MACFieldGEMStarInfo: MacFieldBit = MACFieldAfterHoursVolume;
pub const MACFieldDividendYieldPct: MacFieldBit = MACFieldDividendYieldRate;
pub const MACFieldConstantNegOne: MacFieldBit = MACFieldSafetyScore;
pub const MACFieldStockRating: MacFieldBit = MACFieldHighlightCount;
pub const MACFieldBid2Volume: MacFieldBit = MACFieldLimitUpCount;
pub const MACFieldAsk2Volume: MacFieldBit = MACFieldLimitDownCount;
pub const MACFieldBid5Volume: MacFieldBit = MACFieldUpCount;
pub const MACFieldAsk5Volume: MacFieldBit = MACFieldDownCount;

pub const MACPresetNone: MacPresetField = MacPresetField(0);
pub const MACPresetOHLC: MacPresetField = MacPresetField(1);
pub const MACPresetBasic: MacPresetField = MacPresetField(2);
pub const MACPresetQuote: MacPresetField = MacPresetField(3);
pub const MACPresetVolume: MacPresetField = MacPresetField(4);
pub const MACPresetFundamental: MacPresetField = MacPresetField(5);
pub const MACPresetEnhanced: MacPresetField = MacPresetField(6);
pub const MACPresetAHCode: MacPresetField = MacPresetField(7);
pub const MACPresetBoardStats: MacPresetField = MacPresetField(8);
pub const MACPresetHandicap: MacPresetField = MacPresetField(9);
pub const MACPresetCommon: MacPresetField = MacPresetField(10);
pub const MACPresetDebug: MacPresetField = MacPresetField(11);
pub const MACPresetAll: MacPresetField = MacPresetField(12);
pub const MACSortCode: MacSortType = MacSortType(0x00);
pub const MACSortName: MacSortType = MacSortType(0x01);
pub const MACSortPrice: MacSortType = MacSortType(0x06);
pub const MACSortVol: MacSortType = MacSortType(0x07);
pub const MACSortAmount: MacSortType = MacSortType(0x08);
pub const MACSortTotalAmount: MacSortType = MacSortType(0x0a);
pub const MACSortLastVolume: MacSortType = MacSortType(0x0b);
pub const MACSortChange: MacSortType = MacSortType(0x0c);
pub const MACSortIndustry: MacSortType = MacSortType(0x0d);
pub const MACSortChangePct: MacSortType = MacSortType(0x0e);
pub const MACSortAmplitudePct: MacSortType = MacSortType(0x0f);
pub const MACSortShortTurnoverPct: MacSortType = MacSortType(0xcc);
pub const MACSortVolSpeedPct: MacSortType = MacSortType(0xd0);
pub const MACSortChange5DPct: MacSortType = MacSortType(0xd1);
pub const MACSortChange10DPct: MacSortType = MacSortType(0xd2);
pub const MACSortMainNetAmount: MacSortType = MacSortType(0xd4);
pub const MACSortMainNetRatio: MacSortType = MacSortType(0xd7);
pub const MACSortAuctionLimitBuy: MacSortType = MacSortType(0x102);
pub const MACSortAuctionLimitSell: MacSortType = MacSortType(0x103);
pub const MACSortLimitUpTime: MacSortType = MacSortType(0x108);
pub const MACSortLimitDownTime: MacSortType = MacSortType(0x109);
pub const MACSortDrawdownPct: MacSortType = MacSortType(0x11e);
pub const MACSortAttackPct: MacSortType = MacSortType(0x11f);
pub const MACSortYTDPct: MacSortType = MacSortType(0x121);
pub const MACSortConsecutiveUpDays: MacSortType = MacSortType(0x138);
pub const MACSortChange3DPct: MacSortType = MacSortType(0x139);
pub const MACSortDividendYieldRate: MacSortType = MacSortType(0x13a);
pub const MACSortChange20DPct: MacSortType = MacSortType(0x172);
pub const MACSortChange60DPct: MacSortType = MacSortType(0x173);
pub const MACSortPrevChangePct: MacSortType = MacSortType(0x17e);
pub const MACSortMTDPct: MacSortType = MacSortType(0x19c);
pub const MACSortChange1YPct: MacSortType = MacSortType(0x19d);
pub const MACSortPETTM: MacSortType = MacSortType(0x3ee);
pub const MACSortPEStatic: MacSortType = MacSortType(0x3ef);
pub const MACSortOrderNone: MacSortOrder = MacSortOrder(0);
pub const MACSortOrderDesc: MacSortOrder = MacSortOrder(1);
pub const MACSortOrderAsc: MacSortOrder = MacSortOrder(2);
pub const MACFilterNew: MacFilterType = MacFilterType(1);
pub const MACFilterKCB: MacFilterType = MacFilterType(2);
pub const MACFilterST: MacFilterType = MacFilterType(4);
pub const MACFilterGEM: MacFilterType = MacFilterType(8);
pub const MACFilterHKConnect: MacFilterType = MacFilterType(16);
pub const MACFilterBJ: MacFilterType = MacFilterType(32);
pub const MACFilterApproval: MacFilterType = MacFilterType(64);
pub const MACFilterRegistration: MacFilterType = MacFilterType(128);
static MAC_DYNAMIC_FIELDS: &[(u8, &str, &str, &str, &[&str])] = &[
    (0, "pre_close", "float32", "昨收", &[]),
    (1, "open", "float32", "开盘价", &[]),
    (2, "high", "float32", "最高价", &[]),
    (3, "low", "float32", "最低价", &[]),
    (4, "close", "float32", "收盘价", &[]),
    (5, "vol", "uint32", "成交量", &[]),
    (6, "vol_ratio", "float32", "量比", &[]),
    (7, "amount", "float32", "总金额(元)", &[]),
    (8, "inside_volume", "uint32", "内盘", &[]),
    (9, "outside_volume", "uint32", "外盘", &[]),
    (10, "total_shares", "float32", "总股数(单位万)", &[]),
    (
        11,
        "float_shares",
        "float32",
        "流通股(单位万)",
        &["total_shares_hk"],
    ),
    (12, "eps", "float32", "每股收益", &[]),
    (13, "net_assets", "float32", "净资产", &[]),
    (
        14,
        "security_type_price",
        "float32",
        "证券类型价",
        &["action_price"],
    ),
    (15, "total_market_cap_ab", "float32", "AB股总市值", &[]),
    (16, "pe_dynamic", "float32", "市盈率(动)", &[]),
    (17, "bid_price", "float32", "买一价", &["bid"]),
    (18, "ask_price", "float32", "卖一价", &["ask"]),
    (
        19,
        "server_update_date",
        "uint32",
        "服务器更新日期 YYYYMMDD",
        &[],
    ),
    (
        20,
        "server_update_time",
        "uint32",
        "服务器更新时间 HHMMSS",
        &[],
    ),
    (21, "lot_size_info", "uint32", "未确定", &[]),
    (
        22,
        "board_strength",
        "int32",
        "板块强度(涨跌家数差)",
        &["unknown_22"],
    ),
    (23, "dividend_yield", "float32", "每股股息(元)", &[]),
    (24, "bid_volume", "uint32", "买量", &[]),
    (25, "ask_volume", "uint32", "卖量", &[]),
    (26, "last_volume", "uint32", "现量", &[]),
    (27, "turnover", "float32", "换手", &[]),
    (28, "industry", "uint32", "行业分类代码", &["block5"]),
    (
        29,
        "industry_change_up",
        "float32",
        "行业涨跌幅",
        &["block_ext_info"],
    ),
    (
        30,
        "stock_tag_flags",
        "uint32",
        "股票标签位图",
        &["some_bitmap"],
    ),
    (31, "decimal_point", "uint32", "数据精度", &[]),
    (32, "buy_price_limit", "float32", "涨停价", &[]),
    (33, "sell_price_limit", "float32", "跌停价", &[]),
    (
        34,
        "price_decimal_info",
        "uint32",
        "价格精度标志",
        &["unknown_34"],
    ),
    (
        35,
        "lot_size",
        "uint32",
        "所属地区板块(A股)/每手股数(港股)",
        &[],
    ),
    (
        36,
        "pre_iopv",
        "float32",
        "昨IOPV",
        &["pre_ipov", "float_shares"],
    ),
    (37, "speed_pct", "float32", "涨速", &[]),
    (38, "avg_price", "float32", "均价", &[]),
    (39, "iopv", "float32", "IOPV", &["ipov", "float_shares2"]),
    (
        40,
        "pe_ttm_vol_related",
        "float32",
        "前参考价(美股适用)",
        &[],
    ),
    (
        41,
        "ex_price_placeholder",
        "float32",
        "前金额参考",
        &["close_placeholder"],
    ),
    (
        42,
        "operating_revenue",
        "float32",
        "营业收入(万)",
        &["unknown_42"],
    ),
    (43, "flag_kcb", "uint32", "科创板标志", &["kcb_flag"]),
    (44, "flag_bj", "uint32", "北交所标志", &["bj_flag"]),
    (
        45,
        "circulating_capital_z",
        "float32",
        "流通股本Z（单位：万股）",
        &["unknown_45"],
    ),
    (
        46,
        "after_hours_volume",
        "int32",
        "盘后量",
        &["gem_star_info", "unknown_46"],
    ),
    (47, "unknown_47", "float32", "未知字段 47", &[]),
    (48, "pe_ttm", "float32", "市盈率TTM", &[]),
    (49, "pe_static", "float32", "市盈率静", &[]),
    (50, "unknown_50", "uint32", "未知字段 50", &[]),
    (51, "unknown_51", "uint32", "未知字段 51", &[]),
    (52, "unknown_52", "uint32", "未知字段 52", &[]),
    (53, "unknown_53", "float32", "未知字段 53", &[]),
    (54, "unknown_54", "float32", "未知字段 54", &[]),
    (55, "index_metric", "float32", "指数指标", &["unknown_55"]),
    (
        56,
        "main_net_amount",
        "float32",
        "今日主力净流入",
        &["unknown_close_price"],
    ),
    (57, "bid_ask_ratio", "float32", "委比", &["unknown_57"]),
    (
        58,
        "non_index_flag",
        "uint32",
        "非指数标志",
        &["unknown_58"],
    ),
    (59, "change_20d_pct", "float32", "20日涨幅%", &[]),
    (60, "ytd_pct", "float32", "年初至今%", &[]),
    (61, "unknown_61", "float32", "未知字段 61", &[]),
    (
        62,
        "stock_class_code",
        "uint32",
        "证券子分类码",
        &["unknown_62"],
    ),
    (63, "percent_base", "uint32", "百分比基底", &["unknown_63"]),
    (64, "mtd_pct", "float32", "月初至今%", &[]),
    (65, "change_1y_pct", "float32", "一年涨幅%", &[]),
    (66, "prev_change_pct", "float32", "昨涨幅%", &[]),
    (67, "change_3d_pct", "float32", "3日涨幅%", &[]),
    (68, "change_60d_pct", "float32", "60日涨幅%", &[]),
    (69, "change_5d_pct", "float32", "5日涨幅%", &[]),
    (70, "change_10d_pct", "float32", "10日涨幅%", &[]),
    (
        71,
        "prev2_change_pct",
        "float32",
        "前日涨幅%",
        &["unknown_71"],
    ),
    (72, "bid2_price", "float32", "买二价", &["low_copy"]),
    (73, "ask2_price", "float32", "卖二价", &["low_copy2"]),
    (
        74,
        "ah_code",
        "uint32",
        "对应A/H股code,不足位数前面补0",
        &[],
    ),
    (75, "unknown_code", "uint32", "少部分有数据,6位数字", &[]),
    (76, "unknown_76", "float32", "未知字段 76", &[]),
    (77, "unknown_77", "float32", "未知字段 77", &[]),
    (78, "unknown_78", "float32", "未知字段 78", &[]),
    (79, "unknown_79", "float32", "未知字段 79", &[]),
    (80, "unknown_80", "float32", "未知字段 80", &[]),
    (81, "unknown_81", "float32", "未知字段 81", &[]),
    (82, "unknown_82", "float32", "未知字段 82", &[]),
    (83, "unknown_83", "float32", "未知字段 83", &[]),
    (84, "unknown_84", "float32", "未知字段 84", &[]),
    (85, "unknown_85", "float32", "未知字段 85", &[]),
    (86, "unknown_86", "float32", "未知字段 86", &[]),
    (87, "open_amount", "float32", "开盘金额(元)", &[]),
    (88, "annual_limit_up_days", "int32", "年涨停天数", &[]),
    (89, "activity", "uint32", "活跃度", &[]),
    (
        91,
        "dividend_yield_rate",
        "float32",
        "股息率%",
        &["dividend_yield_pct"],
    ),
    (92, "consecutive_up_days", "int32", "连涨天", &[]),
    (
        93,
        "limit_up_count",
        "uint32",
        "涨停数(板块) / 买二量(个股)",
        &["bid2_volume"],
    ),
    (
        94,
        "limit_down_count",
        "uint32",
        "跌停数(板块) / 卖二量(个股)",
        &["ask2_volume"],
    ),
    (95, "industry_sub", "uint32", "行业二级分类", &[]),
    (102, "auction_buy_limit", "float32", "连续竞价买入上限", &[]),
    (
        103,
        "auction_sell_limit",
        "float32",
        "连续竞价卖出下限",
        &[],
    ),
    (104, "vol_speed_pct", "float32", "量涨速%", &[]),
    (105, "short_turnover_pct", "float32", "短换手%", &[]),
    (106, "amount_2m", "float32", "2分钟金额(元)", &[]),
    (
        107,
        "main_net_amount_copy",
        "float32",
        "今日主力净流入(副本)",
        &[],
    ),
    (108, "main_net_ratio", "float32", "主力净比%", &[]),
    (109, "retail_net_amount", "float32", "散户单增比", &[]),
    (110, "main_net_5m_amount", "float32", "5分钟主力净额", &[]),
    (111, "main_net_3d_amount", "float32", "近三日主力净额", &[]),
    (112, "main_net_5d_amount", "float32", "近五日主力净额", &[]),
    (
        113,
        "main_net_10d_amount",
        "float32",
        "近十日主买金额(待确定)",
        &[],
    ),
    (114, "main_buy_net_amount", "float32", "今日主买净额", &[]),
    (115, "ddx", "float32", "DDX", &[]),
    (116, "ddy", "float32", "DDY", &[]),
    (117, "ddz", "float32", "DDZ", &[]),
    (118, "ddf", "float32", "DDF", &[]),
    (119, "stock_flag_a", "float32", "个股标志位A", &[]),
    (120, "stock_flag_b", "float32", "个股标志位B(副本)", &[]),
    (122, "auction_vol_ratio", "float32", "竞价昨比", &[]),
    (123, "prev_amount", "float32", "昨成交额(元)", &[]),
    (125, "recent_indicator", "float32", "近日指标提示", &[]),
    (128, "bid3_price", "float32", "买三价", &[]),
    (129, "bid4_price", "float32", "买四价", &[]),
    (130, "bid5_price", "float32", "买五价", &[]),
    (131, "ask3_price", "float32", "卖三价", &[]),
    (132, "ask4_price", "float32", "卖四价", &[]),
    (133, "ask5_price", "float32", "卖五价", &["avg_price_copy"]),
    (134, "bid3_volume", "uint32", "买三量", &[]),
    (135, "bid4_volume", "uint32", "买四量", &[]),
    (
        136,
        "up_count",
        "uint32",
        "上涨家数(板块) / 买五量(个股)",
        &["bid5_volume"],
    ),
    (137, "ask3_volume", "uint32", "卖三量", &[]),
    (138, "ask4_volume", "uint32", "卖四量", &[]),
    (
        139,
        "down_count",
        "uint32",
        "下跌家数(板块) / 卖五量(个股)",
        &["ask5_volume"],
    ),
    (140, "bid_ask_diff", "int32", "委差", &[]),
    (141, "change_up_type", "int32", "封板状态", &[]),
    (
        142,
        "safety_score",
        "float32",
        "安全分",
        &["constant_neg_one"],
    ),
    (
        143,
        "highlight_count",
        "float32",
        "亮点数",
        &["stock_rating"],
    ),
    (144, "change_at_1000", "float32", "日内涨幅% 10:00", &[]),
    (145, "change_at_1030", "float32", "日内涨幅% 10:30", &[]),
    (146, "change_at_1100", "float32", "日内涨幅% 11:00", &[]),
    (147, "change_at_1130", "float32", "日内涨幅% 11:30", &[]),
    (148, "change_at_1330", "float32", "日内涨幅% 13:30", &[]),
    (149, "change_at_1400", "float32", "日内涨幅% 14:00", &[]),
    (150, "change_at_1430", "float32", "日内涨幅% 14:30", &[]),
];
fn mac_industry_board_symbol(industry: u32) -> String {
    if industry == 0 {
        return String::new();
    }
    match format!("{:04}", industry % 10000).as_str() {
        "1001" => "881002".to_string(),
        "1102" => "881008".to_string(),
        "1103" => "881011".to_string(),
        "1201" => "881016".to_string(),
        "1202" => "881019".to_string(),
        "1203" => "881026".to_string(),
        "1204" => "881034".to_string(),
        "1205" => "881044".to_string(),
        "1206" => "881051".to_string(),
        "1207" => "881055".to_string(),
        "1208" => "881104".to_string(),
        "1301" => "881062".to_string(),
        "1302" => "881065".to_string(),
        "1303" => "881069".to_string(),
        "1401" => "881071".to_string(),
        "1402" => "881075".to_string(),
        "1403" => "881078".to_string(),
        "1404" => "881082".to_string(),
        "1405" => "881087".to_string(),
        "1501" => "881091".to_string(),
        "1502" => "881094".to_string(),
        "1503" => "881097".to_string(),
        "2001" => "881106".to_string(),
        "2002" => "881111".to_string(),
        "2003" => "881115".to_string(),
        "2004" => "881116".to_string(),
        "2005" => "881119".to_string(),
        "2006" => "881123".to_string(),
        "2007" => "881127".to_string(),
        "2102" => "881130".to_string(),
        "2103" => "881136".to_string(),
        "2104" => "881139".to_string(),
        "2105" => "881140".to_string(),
        "2106" => "881144".to_string(),
        "2201" => "881151".to_string(),
        "2202" => "881157".to_string(),
        "2203" => "881162".to_string(),
        "2301" => "881167".to_string(),
        "2302" => "881171".to_string(),
        "2303" => "881177".to_string(),
        "2304" => "881180".to_string(),
        "2401" => "881184".to_string(),
        "2402" => "881187".to_string(),
        "2403" => "881190".to_string(),
        "2404" => "881194".to_string(),
        "2406" => "881198".to_string(),
        "2501" => "881200".to_string(),
        "2503" => "881204".to_string(),
        "2504" => "881205".to_string(),
        "2505" => "881206".to_string(),
        "2506" => "881207".to_string(),
        "2601" => "881212".to_string(),
        "2602" => "881215".to_string(),
        "2603" => "881218".to_string(),
        "2604" => "881224".to_string(),
        "2605" => "881227".to_string(),
        "2701" => "881231".to_string(),
        "2702" => "881234".to_string(),
        "2703" => "881241".to_string(),
        "2704" => "881247".to_string(),
        "2705" => "881252".to_string(),
        "2706" => "881256".to_string(),
        "2707" => "881257".to_string(),
        "3001" => "881261".to_string(),
        "3002" => "881262".to_string(),
        "3003" => "881268".to_string(),
        "3004" => "881275".to_string(),
        "3005" => "881282".to_string(),
        "3006" => "881285".to_string(),
        "3101" => "881287".to_string(),
        "3102" => "881288".to_string(),
        "3103" => "881289".to_string(),
        "3104" => "881290".to_string(),
        "3105" => "881291".to_string(),
        "3201" => "881293".to_string(),
        "3202" => "881294".to_string(),
        "3203" => "881303".to_string(),
        "3204" => "881310".to_string(),
        "3205" => "881313".to_string(),
        "4001" => "881319".to_string(),
        "4002" => "881326".to_string(),
        "4003" => "881329".to_string(),
        "4004" => "881333".to_string(),
        "4005" => "881336".to_string(),
        "4101" => "881338".to_string(),
        "4102" => "881344".to_string(),
        "4103" => "881347".to_string(),
        "4201" => "881352".to_string(),
        "4202" => "881355".to_string(),
        "4203" => "881359".to_string(),
        "4204" => "881364".to_string(),
        "4301" => "881369".to_string(),
        "4302" => "881370".to_string(),
        "4303" => "881373".to_string(),
        "4304" => "881376".to_string(),
        "4306" => "881380".to_string(),
        "4307" => "881384".to_string(),
        "5001" => "881386".to_string(),
        "5002" => "881389".to_string(),
        "5101" => "881394".to_string(),
        "5102" => "881395".to_string(),
        "5103" => "881396".to_string(),
        "5201" => "881406".to_string(),
        "5202" => "881407".to_string(),
        "5203" => "881410".to_string(),
        "5204" => "881415".to_string(),
        "5205" => "881416".to_string(),
        "5301" => "881418".to_string(),
        "5302" => "881422".to_string(),
        "6001" => "881427".to_string(),
        "6002" => "881428".to_string(),
        "6003" => "881429".to_string(),
        "6005" => "881432".to_string(),
        "6006" => "881436".to_string(),
        "6101" => "881442".to_string(),
        "6102" => "881446".to_string(),
        "6103" => "881449".to_string(),
        "6104" => "881452".to_string(),
        "6201" => "881459".to_string(),
        "6202" => "881467".to_string(),
        "6203" => "881468".to_string(),
        "6301" => "881470".to_string(),
        "6302" => "881471".to_string(),
        "6303" => "881476".to_string(),
        "9901" => "881478".to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn board_count_request_layout() {
        let protocol = MacBoardCount::with_seq(
            MacBoardListRequest {
                board_type: 0,
                ..Default::default()
            },
            1,
        );
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 12 + 18);
        assert_eq!(frame[0], 0x01);
        assert_eq!(
            u16::from_le_bytes(frame[10..12].try_into().unwrap()),
            0x1231
        );
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 20);
    }

    #[test]
    fn board_member_quote_metrics() {
        let mut data = vec![0u8; 26 + 196];
        data[16..20].copy_from_slice(b"TEST");
        data[20..24].copy_from_slice(&1u32.to_le_bytes());
        data[24..26].copy_from_slice(&1u16.to_le_bytes());
        let pos = 26;
        data[pos..pos + 2].copy_from_slice(&0u16.to_le_bytes());
        data[pos + 2..pos + 8].copy_from_slice(b"000001");
        data[pos + 24..pos + 28].copy_from_slice(b"TEST");
        data[pos + 68..pos + 72].copy_from_slice(&12.5f32.to_le_bytes());
        data[pos + 68 + 5 * 4..pos + 68 + 6 * 4].copy_from_slice(&1000u32.to_le_bytes());
        let protocol = MacBoardMembersQuotes::new(MacBoardMembersQuotesRequest::default());
        let reply = protocol
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.count, 1);
        assert_eq!(reply.stocks[0].pre_close, 12.5);
        assert_eq!(reply.stocks[0].vol, 1000);
    }

    #[test]
    fn dynamic_fields_scan_bitmap() {
        let fields = active_mac_dynamic_fields(default_mac_board_members_quotes_field_bitmap());
        assert!(!fields.is_empty());
        assert_eq!(fields[0].name, "pre_close");
    }

    #[test]
    fn filter_flags_roundtrip() {
        let bitmap = mac_board_members_quotes_request_bitmap([0u8; 20], &[MACFilterST]);
        assert_eq!(bitmap[17], 4);
        assert_eq!(bitmap[19], 1);
    }
}
