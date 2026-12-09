use crate::codec::{format_server_time, gbk_to_utf8, Reader};
use crate::protocols::common::{code6, Level, Protocol, Stock};
use crate::wire::{ReqHeader, RespHeader, KMSG_QUOTES, KMSG_QUOTESLIST};
use crate::{Error, Result};

/// One quote-list / batch-quote snapshot item.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct QuoteListItem {
    pub market: u8,
    pub code: String,
    pub active1: u16,
    pub active2: u16,
    pub close: f64,
    pub price: f64,
    pub pre_close: f64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub server_time: String,
    pub neg_price: f64,
    pub vol: i64,
    pub cur_vol: i64,
    pub amount: f64,
    pub in_vol: i64,
    pub out_vol: i64,
    pub s_amount: i64,
    pub open_amount: i64,
    pub bid_levels: Vec<Level>,
    pub ask_levels: Vec<Level>,
    pub unknown: u16,
    pub rise_speed: f64,
    pub short_turnover: f64,
    pub min2_amount: f64,
    pub opening_rush: f64,
    pub vol_rise_speed: f64,
    pub depth: f64,
    pub turnover: f64,
}

pub(crate) fn parse_quote_list_item(reader: &mut Reader<'_>) -> Result<QuoteListItem> {
    let market = reader.u8()?;
    let code = gbk_to_utf8(reader.take(6)?);
    let active1 = reader.u16()?;

    let base_price = reader.price();
    let pre_close_diff = reader.price();
    let open_diff = reader.price();
    let high_diff = reader.price();
    let low_diff = reader.price();
    let server_time_raw = reader.price();
    let neg_price_raw = reader.price();
    let vol = reader.price();
    let cur_vol = reader.price();
    let amount = f64::from(reader.f32()?);
    let in_vol = reader.price();
    let out_vol = reader.price();
    let s_amount = reader.price();
    let open_amount = reader.price();

    let bid = reader.price() + base_price;
    let ask = reader.price() + base_price;
    let bid_vol = reader.price();
    let ask_vol = reader.price();

    let unknown = reader.u16()?;
    let rise_speed_raw = reader.i16()?;
    let short_turnover_raw = reader.i16()?;
    let min2_amount = f64::from(reader.f32()?);
    let opening_rush_raw = reader.i16()?;
    reader.skip(10)?;
    let vol_rise_speed = f64::from(reader.f32()?);
    let depth = f64::from(reader.f32()?);
    reader.skip(24)?;
    let active2 = reader.u16()?;

    Ok(QuoteListItem {
        market,
        code,
        active1,
        active2,
        close: base_price as f64 / 100.0,
        price: base_price as f64 / 100.0,
        pre_close: (base_price + pre_close_diff) as f64 / 100.0,
        open: (base_price + open_diff) as f64 / 100.0,
        high: (base_price + high_diff) as f64 / 100.0,
        low: (base_price + low_diff) as f64 / 100.0,
        server_time: format_server_time(server_time_raw),
        neg_price: neg_price_raw as f64 / 100.0,
        vol,
        cur_vol,
        amount,
        in_vol,
        out_vol,
        s_amount,
        open_amount,
        bid_levels: vec![Level {
            price: bid as f64 / 100.0,
            vol: bid_vol,
        }],
        ask_levels: vec![Level {
            price: ask as f64 / 100.0,
            vol: ask_vol,
        }],
        unknown,
        rise_speed: f64::from(rise_speed_raw) / 100.0,
        short_turnover: f64::from(short_turnover_raw) / 100.0,
        min2_amount,
        opening_rush: f64::from(opening_rush_raw) / 100.0,
        vol_rise_speed,
        depth,
        turnover: 0.0,
    })
}

/// Request for a sorted quote list.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetQuotesListRequest {
    pub category: u16,
    pub sort_type: u16,
    pub start: u16,
    pub count: u16,
    pub sort_reverse: u16,
    pub mode: u16,
    pub filter: u16,
    pub one: u16,
    pub zero: u16,
}

/// Reply for a sorted quote list.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetQuotesListReply {
    pub block: u16,
    pub count: u16,
    pub list: Vec<QuoteListItem>,
}

/// Sorted quote-list protocol.
#[derive(Debug, Clone)]
pub struct GetQuotesList {
    header: ReqHeader,
    request: GetQuotesListRequest,
}

impl GetQuotesList {
    pub fn new(mut request: GetQuotesListRequest) -> Self {
        Self::normalize(&mut request);
        Self {
            header: ReqHeader::new(KMSG_QUOTESLIST),
            request,
        }
    }

    pub fn with_seq(mut request: GetQuotesListRequest, seq_id: u32) -> Self {
        Self::normalize(&mut request);
        let mut header = ReqHeader::with_seq(KMSG_QUOTESLIST, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    fn normalize(request: &mut GetQuotesListRequest) {
        if request.mode == 0 {
            request.mode = 5;
        }
        if request.one == 0 {
            request.one = 1;
        }
    }

    pub fn request(&self) -> &GetQuotesListRequest {
        &self.request
    }
}

impl Protocol for GetQuotesList {
    type Reply = GetQuotesListReply;

    fn method(&self) -> u16 {
        KMSG_QUOTESLIST
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(18);
        for value in [
            self.request.category,
            self.request.sort_type,
            self.request.start,
            self.request.count,
            self.request.sort_reverse,
            self.request.mode,
            self.request.filter,
            self.request.one,
            self.request.zero,
        ] {
            payload.extend_from_slice(&value.to_le_bytes());
        }
        Ok(crate::protocols::common::frame(&self.header, 20, &payload))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        let mut reader = Reader::new(data);
        let block = reader.u16()?;
        let count = reader.u16()?;
        let mut list = Vec::with_capacity(count as usize);
        for _ in 0..count {
            list.push(parse_quote_list_item(&mut reader)?);
        }
        Ok(GetQuotesListReply { block, count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

/// Request for a batch of stocks.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetQuotesRequest {
    pub stocks: Vec<Stock>,
}

/// Reply for a batch of stocks.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetQuotesReply {
    pub block: u16,
    pub count: u16,
    pub list: Vec<QuoteListItem>,
}

/// Batch quote protocol.
#[derive(Debug, Clone)]
pub struct GetQuotes {
    header: ReqHeader,
    request: GetQuotesRequest,
}

impl GetQuotes {
    pub fn new(request: GetQuotesRequest) -> Self {
        let mut header = ReqHeader::new(KMSG_QUOTES);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(request: GetQuotesRequest, seq_id: u32) -> Self {
        let mut header = ReqHeader::with_seq(KMSG_QUOTES, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn request(&self) -> &GetQuotesRequest {
        &self.request
    }
}

impl Protocol for GetQuotes {
    type Reply = GetQuotesReply;

    fn method(&self) -> u16 {
        KMSG_QUOTES
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(10 + self.request.stocks.len() * 7);
        payload.extend_from_slice(&5u16.to_le_bytes());
        payload.extend_from_slice(&[0u8; 6]);
        payload.extend_from_slice(&(self.request.stocks.len() as u16).to_le_bytes());
        for stock in &self.request.stocks {
            payload.push(stock.market);
            payload.extend_from_slice(&code6(&stock.code));
        }
        let pkg_len = 12u16
            .checked_add((self.request.stocks.len() as u16).saturating_mul(7))
            .ok_or_else(|| Error::Encode("too many stocks".to_string()))?;
        Ok(crate::protocols::common::frame(
            &self.header,
            pkg_len,
            &payload,
        ))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        let mut reader = Reader::new(data);
        let block = reader.u16()?;
        let count = reader.u16()?;
        let mut list = Vec::with_capacity(count as usize);
        for _ in 0..count {
            list.push(parse_quote_list_item(&mut reader)?);
        }
        Ok(GetQuotesReply { block, count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_list_request_defaults() {
        let protocol = GetQuotesList::with_seq(GetQuotesListRequest::default(), 1);
        assert_eq!(protocol.request().mode, 5);
        assert_eq!(protocol.request().one, 1);
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 30);
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 20);
        assert_eq!(u16::from_le_bytes(frame[12..14].try_into().unwrap()), 0);
        assert_eq!(u16::from_le_bytes(frame[22..24].try_into().unwrap()), 5);
    }

    #[test]
    fn quotes_request_layout() {
        let protocol = GetQuotes::with_seq(
            GetQuotesRequest {
                stocks: vec![
                    Stock {
                        market: 0,
                        code: "000001".into(),
                    },
                    Stock {
                        market: 1,
                        code: "600000".into(),
                    },
                ],
            },
            1,
        );
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 12 + 10 + 14);
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 26);
        assert_eq!(u16::from_le_bytes(frame[20..22].try_into().unwrap()), 2);
        assert_eq!(frame[22], 0);
        assert_eq!(&frame[23..29], b"000001");
        assert_eq!(frame[29], 1);
        assert_eq!(&frame[30..36], b"600000");
    }

    #[test]
    fn empty_reply_is_detected() {
        let protocol = GetQuotesList::with_seq(GetQuotesListRequest::default(), 1);
        let reply = protocol
            .parse_response(&RespHeader::default(), &[0, 0, 0, 0])
            .unwrap();
        assert!(GetQuotesList::is_empty_reply(&reply));
    }
}
