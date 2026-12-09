use crate::codec::Reader;
use crate::protocols::common::{code6, Level, Protocol, Stock};
use crate::protocols::security_list::Security;
use crate::wire::{ReqHeader, RespHeader, KMSG_AUCTION};
use crate::{Error, Result};

/// Request for auction data.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetAuctionRequest {
    pub market: u16,
    pub code: [u8; 6],
    pub zero1: u32,
    pub mode: u32,
    pub zero2: u32,
    pub start: u32,
    pub count: u32,
}

/// One auction record.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct AuctionData {
    pub time: String,
    pub price: f64,
    pub matched: u32,
    pub unmatched: u32,
    pub flag: i8,
}

/// Reply for auction data.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetAuctionReply {
    pub count: u16,
    pub list: Vec<AuctionData>,
}

/// Auction protocol.
#[derive(Debug, Clone)]
pub struct GetAuction {
    header: ReqHeader,
    request: GetAuctionRequest,
}

impl GetAuction {
    pub fn new(mut request: GetAuctionRequest) -> Self {
        Self::normalize(&mut request);
        let mut header = ReqHeader::new(KMSG_AUCTION);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(mut request: GetAuctionRequest, seq_id: u32) -> Self {
        Self::normalize(&mut request);
        let mut header = ReqHeader::with_seq(KMSG_AUCTION, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    fn normalize(request: &mut GetAuctionRequest) {
        if request.mode == 0 {
            request.mode = 3;
        }
        if request.count == 0 {
            request.count = 500;
        }
    }

    pub fn request(&self) -> &GetAuctionRequest {
        &self.request
    }
}

impl Protocol for GetAuction {
    type Reply = GetAuctionReply;

    fn method(&self) -> u16 {
        KMSG_AUCTION
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(28);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.code);
        payload.extend_from_slice(&self.request.zero1.to_le_bytes());
        payload.extend_from_slice(&self.request.mode.to_le_bytes());
        payload.extend_from_slice(&self.request.zero2.to_le_bytes());
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        payload.extend_from_slice(&self.request.count.to_le_bytes());
        Ok(crate::protocols::common::frame(
            &self.header,
            0x1e,
            &payload,
        ))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        let mut reader = Reader::new(data);
        let count = reader.u16()?;
        let mut list = Vec::with_capacity(count as usize);
        for index in 0..count {
            let base = 2 + usize::from(index) * 16;
            if base + 16 > data.len() {
                return Err(Error::Decode("unexpected EOF in auction".to_string()));
            }
            let time_raw = u16::from_le_bytes([data[base], data[base + 1]]);
            let price = f32::from_bits(u32::from_le_bytes([
                data[base + 2],
                data[base + 3],
                data[base + 4],
                data[base + 5],
            ]));
            let matched = u32::from_le_bytes([
                data[base + 6],
                data[base + 7],
                data[base + 8],
                data[base + 9],
            ]);
            let unmatched_raw = i32::from_le_bytes([
                data[base + 10],
                data[base + 11],
                data[base + 12],
                data[base + 13],
            ]);
            let second = data[base + 15];
            let (flag, unmatched) = if unmatched_raw < 0 {
                (-1, unmatched_raw.unsigned_abs())
            } else {
                (1, unmatched_raw as u32)
            };
            list.push(AuctionData {
                time: format!("{:02}:{:02}:{:02}", time_raw / 60, time_raw % 60, second),
                price: f64::from(price),
                matched,
                unmatched,
                flag,
            });
        }
        Ok(GetAuctionReply { count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

/// Request for the top-board rankings.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetTopBoardRequest {
    pub category: u8,
    pub mode: u8,
    pub reserved: [u8; 7],
    pub size: u8,
}

/// One top-board entry.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct TopBoardItem {
    pub market: u8,
    pub code: String,
    pub price: f64,
    pub value: f64,
}

/// Reply for the top-board rankings.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetTopBoardReply {
    pub size: u8,
    pub increase: Vec<TopBoardItem>,
    pub decrease: Vec<TopBoardItem>,
    pub amplitude: Vec<TopBoardItem>,
    pub rise_speed: Vec<TopBoardItem>,
    pub fall_speed: Vec<TopBoardItem>,
    pub vol_ratio: Vec<TopBoardItem>,
    pub pos_commission_ratio: Vec<TopBoardItem>,
    pub neg_commission_ratio: Vec<TopBoardItem>,
    pub turnover: Vec<TopBoardItem>,
}

/// Top-board protocol.
#[derive(Debug, Clone)]
pub struct GetTopBoard {
    header: ReqHeader,
    request: GetTopBoardRequest,
}

impl GetTopBoard {
    pub fn new(mut request: GetTopBoardRequest) -> Self {
        Self::normalize(&mut request);
        let mut header = ReqHeader::new(crate::wire::KMSG_TOPBOARD);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(mut request: GetTopBoardRequest, seq_id: u32) -> Self {
        Self::normalize(&mut request);
        let mut header = ReqHeader::with_seq(crate::wire::KMSG_TOPBOARD, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    fn normalize(request: &mut GetTopBoardRequest) {
        if request.mode == 0 {
            request.mode = 5;
        }
        if request.size == 0 {
            request.size = 20;
        }
        if request.reserved == [0u8; 7] {
            request.reserved = [0, 0, 0, 0, 1, 0, 0];
        }
    }

    pub fn request(&self) -> &GetTopBoardRequest {
        &self.request
    }
}

impl Protocol for GetTopBoard {
    type Reply = GetTopBoardReply;

    fn method(&self) -> u16 {
        crate::wire::KMSG_TOPBOARD
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(10);
        payload.push(self.request.category);
        payload.push(self.request.mode);
        payload.extend_from_slice(&self.request.reserved);
        payload.push(self.request.size);
        Ok(crate::protocols::common::frame(
            &self.header,
            0x0c,
            &payload,
        ))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.is_empty() {
            return Err(Error::Decode("empty top board response".to_string()));
        }
        let size = data[0];
        let mut pos = 1usize;
        let mut reply = GetTopBoardReply {
            size,
            ..Default::default()
        };
        for target in 0..9 {
            let list = match target {
                0 => &mut reply.increase,
                1 => &mut reply.decrease,
                2 => &mut reply.amplitude,
                3 => &mut reply.rise_speed,
                4 => &mut reply.fall_speed,
                5 => &mut reply.vol_ratio,
                6 => &mut reply.pos_commission_ratio,
                7 => &mut reply.neg_commission_ratio,
                _ => &mut reply.turnover,
            };
            for _ in 0..size {
                if pos + 15 > data.len() {
                    return Err(Error::Decode("unexpected EOF in top board".to_string()));
                }
                let market = data[pos];
                let code = crate::codec::gbk_to_utf8(&data[pos + 1..pos + 7]);
                let price = f32::from_bits(u32::from_le_bytes([
                    data[pos + 7],
                    data[pos + 8],
                    data[pos + 9],
                    data[pos + 10],
                ]));
                let value = f32::from_bits(u32::from_le_bytes([
                    data[pos + 11],
                    data[pos + 12],
                    data[pos + 13],
                    data[pos + 14],
                ]));
                list.push(TopBoardItem {
                    market,
                    code,
                    price: f64::from(price),
                    value: f64::from(value),
                });
                pos += 15;
            }
        }
        Ok(reply)
    }
}

/// Request for unusual-event monitoring.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetUnusualRequest {
    pub market: u16,
    pub start: u32,
    pub count: u32,
}

/// One unusual event.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct UnusualData {
    pub index: u16,
    pub market: u16,
    pub code: String,
    pub time: String,
    pub desc: String,
    pub value: String,
    pub unusual_type: u8,
}

/// Reply for unusual events.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetUnusualReply {
    pub count: u16,
    pub list: Vec<UnusualData>,
}

/// Unusual-event protocol.
#[derive(Debug, Clone)]
pub struct GetUnusual {
    header: ReqHeader,
    request: GetUnusualRequest,
}

impl GetUnusual {
    pub fn new(mut request: GetUnusualRequest) -> Self {
        Self::normalize(&mut request);
        let mut header = ReqHeader::new(crate::wire::KMSG_UNUSUAL);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(mut request: GetUnusualRequest, seq_id: u32) -> Self {
        Self::normalize(&mut request);
        let mut header = ReqHeader::with_seq(crate::wire::KMSG_UNUSUAL, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    fn normalize(request: &mut GetUnusualRequest) {
        if request.count == 0 {
            request.count = 600;
        }
    }

    pub fn request(&self) -> &GetUnusualRequest {
        &self.request
    }
}

impl Protocol for GetUnusual {
    type Reply = GetUnusualReply;

    fn method(&self) -> u16 {
        crate::wire::KMSG_UNUSUAL
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(10);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        payload.extend_from_slice(&self.request.count.to_le_bytes());
        Ok(crate::protocols::common::frame(
            &self.header,
            0x0c,
            &payload,
        ))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        let mut reader = Reader::new(data);
        let count = reader.u16()?;
        let mut list = Vec::with_capacity(count as usize);
        for index in 0..count {
            let base = 2 + usize::from(index) * 32;
            if base + 32 > data.len() {
                return Err(Error::Decode("unexpected EOF in unusual".to_string()));
            }
            let market = u16::from_le_bytes([data[base], data[base + 1]]);
            let code = crate::codec::gbk_to_utf8(&data[base + 2..base + 8]);
            let event_type = data[base + 9];
            let idx = u16::from_le_bytes([data[base + 11], data[base + 12]]);
            let (desc, value) = unpack_unusual_by_type(event_type, &data[base + 15..base + 28]);
            let hour = data[base + 29];
            let minute_sec = u16::from_le_bytes([data[base + 30], data[base + 31]]);
            list.push(UnusualData {
                index: idx,
                market,
                code,
                time: format!(
                    "{:02}:{:02}:{:02}",
                    hour,
                    minute_sec / 100,
                    minute_sec % 100
                ),
                desc,
                value,
                unusual_type: event_type,
            });
        }
        Ok(GetUnusualReply { count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

fn unpack_unusual_by_type(event_type: u8, data: &[u8]) -> (String, String) {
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

/// Request for chart sampling.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetChartSamplingRequest {
    pub market: u16,
    pub code: [u8; 6],
    pub reserved: [u8; 28],
}

impl Default for GetChartSamplingRequest {
    fn default() -> Self {
        Self {
            market: 0,
            code: [0; 6],
            reserved: default_chart_sampling_reserved(),
        }
    }
}

fn default_chart_sampling_reserved() -> [u8; 28] {
    [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0x14, 0, 0, 0, 0, 1, 0, 0, 0, 0,
    ]
}

/// Reply for chart sampling.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetChartSamplingReply {
    pub market: u16,
    pub code: String,
    pub count: u16,
    pub pre_close: f64,
    pub prices: Vec<f64>,
}

/// Chart-sampling protocol.
#[derive(Debug, Clone)]
pub struct GetChartSampling {
    request: GetChartSamplingRequest,
}

impl GetChartSampling {
    pub fn new(mut request: GetChartSamplingRequest) -> Self {
        if request.reserved == [0u8; 28] {
            request.reserved = default_chart_sampling_reserved();
        }
        Self { request }
    }

    pub fn with_seq(mut request: GetChartSamplingRequest, _seq_id: u32) -> Self {
        if request.reserved == [0u8; 28] {
            request.reserved = default_chart_sampling_reserved();
        }
        Self { request }
    }

    pub fn request(&self) -> &GetChartSamplingRequest {
        &self.request
    }
}

impl Protocol for GetChartSampling {
    type Reply = GetChartSamplingReply;

    fn method(&self) -> u16 {
        crate::wire::KMSG_CHARTSAMPLING
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(36);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.code);
        payload.extend_from_slice(&self.request.reserved);
        crate::protocols::common::generic_frame(
            0x0c,
            0,
            0x01,
            crate::wire::KMSG_CHARTSAMPLING,
            &payload,
        )
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 42 {
            return Err(Error::Decode(
                "chart sampling response too short".to_string(),
            ));
        }
        let market = u16::from_le_bytes([data[0], data[1]]);
        let code = crate::codec::gbk_to_utf8(&data[2..8]);
        let count = u16::from_le_bytes([data[34], data[35]]);
        let pre_close =
            f32::from_bits(u32::from_le_bytes([data[36], data[37], data[38], data[39]]));
        let mut prices = Vec::with_capacity(count as usize);
        let mut pos = 42usize;
        while prices.len() < usize::from(count) && pos + 4 <= data.len() {
            prices.push(f64::from(f32::from_bits(u32::from_le_bytes([
                data[pos],
                data[pos + 1],
                data[pos + 2],
                data[pos + 3],
            ]))));
            pos += 4;
        }
        Ok(GetChartSamplingReply {
            market,
            code,
            count,
            pre_close: f64::from(pre_close),
            prices,
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

/// Request for encrypted quotes.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetQuotesEncryptRequest {
    pub stocks: Vec<Stock>,
}

/// One decrypted quote item.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct EncryptedQuoteItem {
    pub market: u8,
    pub code: String,
    pub active: u16,
    pub close: f64,
    pub pre_close: f64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub time: String,
    pub vol: i64,
    pub cur_vol: i64,
    pub amount: f64,
    pub in_vol: i64,
    pub out_vol: i64,
    pub s_amount: i64,
    pub open_amount: i64,
    pub bid_levels: Vec<Level>,
    pub ask_levels: Vec<Level>,
}

/// Reply for encrypted quotes.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetQuotesEncryptReply {
    pub count: u16,
    pub list: Vec<EncryptedQuoteItem>,
}

/// Encrypted quotes protocol.
#[derive(Debug, Clone)]
pub struct GetQuotesEncrypt {
    request: GetQuotesEncryptRequest,
}

impl GetQuotesEncrypt {
    pub fn new(request: GetQuotesEncryptRequest) -> Self {
        Self { request }
    }

    pub fn with_seq(request: GetQuotesEncryptRequest, _seq_id: u32) -> Self {
        Self { request }
    }

    pub fn request(&self) -> &GetQuotesEncryptRequest {
        &self.request
    }
}

impl Protocol for GetQuotesEncrypt {
    type Reply = GetQuotesEncryptReply;

    fn method(&self) -> u16 {
        crate::wire::KMSG_QUOTESENCRYPT
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(2 + self.request.stocks.len() * 11);
        payload.extend_from_slice(&(self.request.stocks.len() as u16).to_le_bytes());
        for stock in &self.request.stocks {
            payload.push(stock.market);
            payload.extend_from_slice(&code6(&stock.code));
            payload.extend_from_slice(&22234u16.to_le_bytes());
            payload.extend_from_slice(&2u16.to_le_bytes());
        }
        crate::protocols::common::generic_frame(
            0x0c,
            0,
            0x01,
            crate::wire::KMSG_QUOTESENCRYPT,
            &payload,
        )
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        let decrypted: Vec<u8> = data.iter().map(|byte| byte ^ 0x93).collect();
        if decrypted.len() < 2 {
            return Err(Error::Decode("encrypted quotes too short".to_string()));
        }
        let mut reader = Reader::new(&decrypted);
        let count = reader.u16()?;
        let mut list = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let market = reader.u8()?;
            let code = crate::codec::gbk_to_utf8(reader.take(6)?);
            let active = reader.u16()?;
            let close_raw = reader.price();
            let pre_close_diff = reader.price();
            let open_diff = reader.price();
            let high_diff = reader.price();
            let low_diff = reader.price();
            let time_raw = reader.u32()?;
            let _reserved = reader.price();
            let vol = reader.price();
            let cur_vol = reader.price();
            let amount = f64::from(reader.f32()?);
            let in_vol = reader.price();
            let out_vol = reader.price();
            let s_amount = reader.price();
            let open_amount = reader.price();
            let mut bid_levels = Vec::with_capacity(5);
            let mut ask_levels = Vec::with_capacity(5);
            for _ in 0..5 {
                let bid = reader.price() + close_raw;
                let ask = reader.price() + close_raw;
                let bid_vol = reader.price();
                let ask_vol = reader.price();
                bid_levels.push(Level {
                    price: bid as f64 / 100.0,
                    vol: bid_vol,
                });
                ask_levels.push(Level {
                    price: ask as f64 / 100.0,
                    vol: ask_vol,
                });
            }
            reader.skip(10)?;
            for _ in 0..6 {
                for _ in 0..4 {
                    let _ = reader.price();
                }
            }
            list.push(EncryptedQuoteItem {
                market,
                code,
                active,
                close: close_raw as f64 / 100.0,
                pre_close: (close_raw + pre_close_diff) as f64 / 100.0,
                open: (close_raw + open_diff) as f64 / 100.0,
                high: (close_raw + high_diff) as f64 / 100.0,
                low: (close_raw + low_diff) as f64 / 100.0,
                time: format!(
                    "{:02}:{:02}:{:02}",
                    time_raw / 10000,
                    (time_raw / 100) % 100,
                    time_raw % 100
                ),
                vol,
                cur_vol,
                amount,
                in_vol,
                out_vol,
                s_amount,
                open_amount,
                bid_levels,
                ask_levels,
            });
        }
        Ok(GetQuotesEncryptReply { count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

/// Request for the old security list format.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetSecurityListOldRequest {
    pub market: u16,
    pub start: u16,
}

/// Reply for the old security list format.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetSecurityListOldReply {
    pub count: u16,
    pub list: Vec<Security>,
}

/// Old security-list protocol.
#[derive(Debug, Clone)]
pub struct GetSecurityListOld {
    header: ReqHeader,
    request: GetSecurityListOldRequest,
}

impl GetSecurityListOld {
    pub fn new(request: GetSecurityListOldRequest) -> Self {
        Self {
            header: ReqHeader::new(crate::wire::KMSG_SECURITYLIST_OLD),
            request,
        }
    }

    pub fn with_seq(request: GetSecurityListOldRequest, seq_id: u32) -> Self {
        Self {
            header: ReqHeader::with_seq(crate::wire::KMSG_SECURITYLIST_OLD, seq_id),
            request,
        }
    }

    pub fn request(&self) -> &GetSecurityListOldRequest {
        &self.request
    }
}

impl Protocol for GetSecurityListOld {
    type Reply = GetSecurityListOldReply;

    fn method(&self) -> u16 {
        crate::wire::KMSG_SECURITYLIST_OLD
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(4);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        Ok(crate::protocols::common::frame(&self.header, 6, &payload))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 2 {
            return Err(Error::Decode(
                "security list old response too short".to_string(),
            ));
        }
        let count = u16::from_le_bytes([data[0], data[1]]);
        let mut list = Vec::with_capacity(count as usize);
        let mut pos = 2usize;
        for index in 0..count {
            if pos + 29 > data.len() {
                return Err(Error::Decode(format!(
                    "invalid security list old item {index}"
                )));
            }
            let legacy_unknown1 = u16::from_le_bytes([data[pos + 16], data[pos + 17]]);
            let vol = u16::from_le_bytes([data[pos + 6], data[pos + 7]]);
            let pre_close = f32::from_bits(u32::from_le_bytes([
                data[pos + 21],
                data[pos + 22],
                data[pos + 23],
                data[pos + 24],
            ]));
            list.push(Security {
                code: crate::codec::gbk_to_utf8(&data[pos..pos + 6]),
                vol,
                vol_unit: vol,
                decimal_point: data[pos + 20] as i8,
                name: crate::codec::gbk_to_utf8(&data[pos + 8..pos + 16]),
                pre_close: f64::from(pre_close),
                unknown1: f32::from(legacy_unknown1),
                legacy_unknown1,
                unknown2: u16::from_le_bytes([data[pos + 25], data[pos + 26]]),
                unknown3: u16::from_le_bytes([data[pos + 27], data[pos + 28]]),
            });
            pos += 29;
        }
        Ok(GetSecurityListOldReply { count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

/// Request for historical order-book data.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetHistoryOrdersRequest {
    pub date: u32,
    pub market: u8,
    pub code: [u8; 6],
}

/// One historical order-book level.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct HistoryOrderData {
    pub price: f64,
    pub unknown: i64,
    pub vol: i64,
}

/// Reply for historical orders.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetHistoryOrdersReply {
    pub count: u16,
    pub pre_close: f64,
    pub list: Vec<HistoryOrderData>,
}

/// Historical orders protocol.
#[derive(Debug, Clone)]
pub struct GetHistoryOrders {
    header: ReqHeader,
    request: GetHistoryOrdersRequest,
}

impl GetHistoryOrders {
    pub fn new(request: GetHistoryOrdersRequest) -> Self {
        let mut header = ReqHeader::new(crate::wire::KMSG_HISTORYORDERS);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(request: GetHistoryOrdersRequest, seq_id: u32) -> Self {
        let mut header = ReqHeader::with_seq(crate::wire::KMSG_HISTORYORDERS, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn request(&self) -> &GetHistoryOrdersRequest {
        &self.request
    }
}

impl Protocol for GetHistoryOrders {
    type Reply = GetHistoryOrdersReply;

    fn method(&self) -> u16 {
        crate::wire::KMSG_HISTORYORDERS
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(11);
        payload.extend_from_slice(&self.request.date.to_le_bytes());
        payload.push(self.request.market);
        payload.extend_from_slice(&self.request.code);
        Ok(crate::protocols::common::frame(
            &self.header,
            0x0d,
            &payload,
        ))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        let mut reader = Reader::new(data);
        let count = reader.u16()?;
        let pre_close = f64::from(reader.f32()?);
        let mut last_price: i64 = 0;
        let mut list = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let price_raw = reader.price();
            let unknown = reader.price();
            let vol = reader.price();
            last_price += price_raw;
            list.push(HistoryOrderData {
                price: last_price as f64 / 100.0,
                unknown,
                vol,
            });
        }
        Ok(GetHistoryOrdersReply {
            count,
            pre_close,
            list,
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auction_request_layout() {
        let protocol = GetAuction::with_seq(
            GetAuctionRequest {
                market: 0,
                code: *b"000001",
                start: 0,
                count: 10,
                ..Default::default()
            },
            1,
        );
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 12 + 28);
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 0x1e);
        assert_eq!(
            u16::from_le_bytes(frame[10..12].try_into().unwrap()),
            0x056a
        );
    }

    #[test]
    fn chart_sampling_is_generic_frame() {
        let protocol = GetChartSampling::with_seq(
            GetChartSamplingRequest {
                market: 0,
                code: *b"000001",
                reserved: [0; 28],
            },
            1,
        );
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 12 + 36);
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 38);
        assert_eq!(
            u16::from_le_bytes(frame[10..12].try_into().unwrap()),
            0x0fd1
        );
        assert_eq!(frame[12..14], 0u16.to_le_bytes());
    }

    #[test]
    fn top_board_request_layout() {
        let protocol = GetTopBoard::with_seq(
            GetTopBoardRequest {
                category: 6,
                ..Default::default()
            },
            1,
        );
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 12 + 10);
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 0x0c);
        assert_eq!(protocol.request().mode, 5);
        assert_eq!(protocol.request().size, 20);
        assert_eq!(protocol.request().reserved, [0, 0, 0, 0, 1, 0, 0]);
    }

    #[test]
    fn chart_sampling_parses_synthetic_curve() {
        let mut data = vec![0u8; 42 + 4];
        data[2..8].copy_from_slice(b"000001");
        data[34..36].copy_from_slice(&1u16.to_le_bytes());
        data[36..40].copy_from_slice(&12.5f32.to_le_bytes());
        data[42..46].copy_from_slice(&12.75f32.to_le_bytes());
        let protocol = GetChartSampling::with_seq(
            GetChartSamplingRequest {
                market: 0,
                code: *b"000001",
                reserved: [0; 28],
            },
            0,
        );
        let reply = protocol
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.count, 1);
        assert_eq!(reply.pre_close, 12.5);
        assert_eq!(reply.prices, vec![12.75]);
    }

    #[test]
    fn history_orders_layout() {
        let protocol = GetHistoryOrders::with_seq(
            GetHistoryOrdersRequest {
                date: 20261208,
                market: 0,
                code: *b"000001",
            },
            1,
        );
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 12 + 11);
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 0x0d);
    }
}
