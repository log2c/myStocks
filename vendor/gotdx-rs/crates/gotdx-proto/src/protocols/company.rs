use chrono::{NaiveDate, NaiveDateTime};

use crate::codec::{gbk_to_utf8, parse_ymd};
use crate::protocols::common::Protocol;
use crate::wire::{
    ReqHeader, RespHeader, KMSG_COMPANYCATEGORY, KMSG_COMPANYCONTENT, KMSG_XDXRINFO,
};
use crate::{Error, Result};

fn decode_fixed_gbk(data: &[u8]) -> String {
    let end = data
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(data.len());
    gbk_to_utf8(&data[..end]).trim().to_string()
}

fn zero_naive() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(1, 1, 1)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .expect("valid zero date")
}

/// Request for F10 company categories.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetCompanyCategoryRequest {
    pub market: u16,
    pub code: [u8; 6],
    pub zero: u32,
}

/// One company category entry.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct CompanyCategory {
    pub name: String,
    pub filename: String,
    pub start: u32,
    pub length: u32,
}

/// Reply for company categories.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetCompanyCategoryReply {
    pub count: u16,
    pub categories: Vec<CompanyCategory>,
}

/// Company-category protocol.
#[derive(Debug, Clone)]
pub struct GetCompanyCategory {
    header: ReqHeader,
    request: GetCompanyCategoryRequest,
}

impl GetCompanyCategory {
    pub fn new(request: GetCompanyCategoryRequest) -> Self {
        let mut header = ReqHeader::new(KMSG_COMPANYCATEGORY);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(request: GetCompanyCategoryRequest, seq_id: u32) -> Self {
        let mut header = ReqHeader::with_seq(KMSG_COMPANYCATEGORY, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn request(&self) -> &GetCompanyCategoryRequest {
        &self.request
    }
}

impl Protocol for GetCompanyCategory {
    type Reply = GetCompanyCategoryReply;

    fn method(&self) -> u16 {
        KMSG_COMPANYCATEGORY
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(10);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.code);
        payload.extend_from_slice(&self.request.zero.to_le_bytes());
        Ok(crate::protocols::common::frame(&self.header, 14, &payload))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 2 {
            return Err(Error::Decode(
                "company category response too short".to_string(),
            ));
        }
        let count = u16::from_le_bytes([data[0], data[1]]);
        let mut categories = Vec::with_capacity(count as usize);
        for index in 0..count {
            let base = 2 + usize::from(index) * 152;
            if base + 152 > data.len() {
                return Err(Error::Decode(format!(
                    "invalid company category item {index}"
                )));
            }
            categories.push(CompanyCategory {
                name: decode_fixed_gbk(&data[base..base + 64]),
                filename: decode_fixed_gbk(&data[base + 64..base + 144]),
                start: u32::from_le_bytes([
                    data[base + 144],
                    data[base + 145],
                    data[base + 146],
                    data[base + 147],
                ]),
                length: u32::from_le_bytes([
                    data[base + 148],
                    data[base + 149],
                    data[base + 150],
                    data[base + 151],
                ]),
            });
        }
        Ok(GetCompanyCategoryReply { count, categories })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

/// Request for F10 company content.
#[derive(Debug, Clone)]
pub struct GetCompanyContentRequest {
    pub market: u16,
    pub code: [u8; 6],
    pub zero: u16,
    pub filename: [u8; 80],
    pub start: u32,
    pub length: u32,
    pub zero2: u32,
}

impl Default for GetCompanyContentRequest {
    fn default() -> Self {
        Self {
            market: 0,
            code: [0; 6],
            zero: 0,
            filename: [0; 80],
            start: 0,
            length: 0,
            zero2: 0,
        }
    }
}

/// Reply for F10 company content.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetCompanyContentReply {
    pub market: u16,
    pub code: String,
    #[cfg_attr(feature = "serde", serde(rename = "MarketOR"))]
    pub market_or: u16,
    pub length: u16,
    pub content: String,
}

/// Company-content protocol.
#[derive(Debug, Clone)]
pub struct GetCompanyContent {
    header: ReqHeader,
    request: GetCompanyContentRequest,
}

impl GetCompanyContent {
    pub fn new(request: GetCompanyContentRequest) -> Self {
        let mut header = ReqHeader::new(KMSG_COMPANYCONTENT);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(request: GetCompanyContentRequest, seq_id: u32) -> Self {
        let mut header = ReqHeader::with_seq(KMSG_COMPANYCONTENT, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn request(&self) -> &GetCompanyContentRequest {
        &self.request
    }
}

impl Protocol for GetCompanyContent {
    type Reply = GetCompanyContentReply;

    fn method(&self) -> u16 {
        KMSG_COMPANYCONTENT
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(102);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.code);
        payload.extend_from_slice(&self.request.zero.to_le_bytes());
        payload.extend_from_slice(&self.request.filename);
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        payload.extend_from_slice(&self.request.length.to_le_bytes());
        payload.extend_from_slice(&self.request.zero2.to_le_bytes());
        Ok(crate::protocols::common::frame(&self.header, 104, &payload))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 12 {
            return Err(Error::Decode(
                "company content response too short".to_string(),
            ));
        }
        let market = u16::from_le_bytes([data[0], data[1]]);
        let code = gbk_to_utf8(&data[2..8]);
        let market_or = u16::from_le_bytes([data[8], data[9]]);
        let length = u16::from_le_bytes([data[10], data[11]]);
        let end = 12 + usize::from(length);
        if end > data.len() {
            return Err(Error::Decode("company content truncated".to_string()));
        }
        let content = gbk_to_utf8(&data[12..end]);
        Ok(GetCompanyContentReply {
            market,
            code,
            market_or,
            length,
            content,
        })
    }
}

/// Request for dividend / share-change history.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetXDXRInfoRequest {
    pub one: u16,
    pub market: u8,
    pub code: [u8; 6],
}

/// One dividend / share-change record.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct XDXRItem {
    pub market: u8,
    pub code: String,
    pub unknown: u8,
    pub date: NaiveDateTime,
    pub category: u8,
    pub name: String,
    pub fenhong: Option<f32>,
    pub peigujia: Option<f32>,
    pub songzhuangu: Option<f32>,
    pub peigu: Option<f32>,
    pub suogu: Option<f32>,
    pub xingquanjia: Option<f32>,
    pub fenshu: Option<f32>,
    pub pre_float_shares: Option<f32>,
    pub pre_total_shares: Option<f32>,
    pub post_float_shares: Option<f32>,
    pub post_total_shares: Option<f32>,
}

/// Reply for dividend / share-change history.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetXDXRInfoReply {
    pub market: u8,
    #[cfg_attr(feature = "serde", serde(rename = "MarketOR"))]
    pub market_or: u16,
    pub code: String,
    pub count: u16,
    pub list: Vec<XDXRItem>,
}

/// XDXR protocol.
#[derive(Debug, Clone)]
pub struct GetXDXRInfo {
    header: ReqHeader,
    request: GetXDXRInfoRequest,
}

impl GetXDXRInfo {
    pub fn new(mut request: GetXDXRInfoRequest) -> Self {
        if request.one == 0 {
            request.one = 1;
        }
        let mut header = ReqHeader::new(KMSG_XDXRINFO);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(mut request: GetXDXRInfoRequest, seq_id: u32) -> Self {
        if request.one == 0 {
            request.one = 1;
        }
        let mut header = ReqHeader::with_seq(KMSG_XDXRINFO, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn request(&self) -> &GetXDXRInfoRequest {
        &self.request
    }
}

impl Protocol for GetXDXRInfo {
    type Reply = GetXDXRInfoReply;

    fn method(&self) -> u16 {
        KMSG_XDXRINFO
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(9);
        payload.extend_from_slice(&self.request.one.to_le_bytes());
        payload.push(self.request.market);
        payload.extend_from_slice(&self.request.code);
        Ok(crate::protocols::common::frame(&self.header, 11, &payload))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 11 {
            return Err(Error::Decode("xdxr response too short".to_string()));
        }
        let market = data[0];
        let market_or = u16::from_le_bytes([data[1], data[2]]);
        let code = gbk_to_utf8(&data[3..9]);
        let count = u16::from_le_bytes([data[9], data[10]]);
        let mut list = Vec::with_capacity(count as usize);
        for index in 0..count {
            let pos = 11 + usize::from(index) * 29;
            if pos + 29 > data.len() {
                return Err(Error::Decode(format!("invalid xdxr item {index}")));
            }
            let category = data[pos + 12];
            let date = parse_ymd(u32::from_le_bytes([
                data[pos + 8],
                data[pos + 9],
                data[pos + 10],
                data[pos + 11],
            ]))
            .unwrap_or_else(zero_naive);
            let a = f32::from_bits(u32::from_le_bytes([
                data[pos + 13],
                data[pos + 14],
                data[pos + 15],
                data[pos + 16],
            ]));
            let b = f32::from_bits(u32::from_le_bytes([
                data[pos + 17],
                data[pos + 18],
                data[pos + 19],
                data[pos + 20],
            ]));
            let c = f32::from_bits(u32::from_le_bytes([
                data[pos + 21],
                data[pos + 22],
                data[pos + 23],
                data[pos + 24],
            ]));
            let d = f32::from_bits(u32::from_le_bytes([
                data[pos + 25],
                data[pos + 26],
                data[pos + 27],
                data[pos + 28],
            ]));
            let mut item = XDXRItem {
                market: data[pos],
                code: gbk_to_utf8(&data[pos + 1..pos + 7]),
                unknown: data[pos + 7],
                date,
                category,
                name: xdxr_category_name(category).to_string(),
                ..Default::default()
            };
            match category {
                1 => {
                    item.fenhong = Some(a);
                    item.peigujia = Some(b);
                    item.songzhuangu = Some(c);
                    item.peigu = Some(d);
                }
                11 | 12 => item.suogu = Some(c),
                13 | 14 => {
                    item.xingquanjia = Some(a);
                    item.fenshu = Some(c);
                }
                _ => {
                    item.pre_float_shares = Some(a);
                    item.pre_total_shares = Some(b);
                    item.post_float_shares = Some(c);
                    item.post_total_shares = Some(d);
                }
            }
            list.push(item);
        }
        list.sort_by(|a, b| b.date.cmp(&a.date).then(b.category.cmp(&a.category)));
        Ok(GetXDXRInfoReply {
            market,
            market_or,
            code,
            count,
            list,
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

fn xdxr_category_name(category: u8) -> &'static str {
    match category {
        1 => "除权除息",
        2 => "送配股上市",
        3 => "非流通股上市",
        4 => "未知股本变动",
        5 => "股本变化",
        6 => "增发新股",
        7 => "股份回购",
        8 => "增发新股上市",
        9 => "转配股上市",
        10 => "可转债上市",
        11 => "扩缩股",
        12 => "非流通股缩股",
        13 => "送认购权证",
        14 => "送认沽权证",
        _ => "",
    }
}
