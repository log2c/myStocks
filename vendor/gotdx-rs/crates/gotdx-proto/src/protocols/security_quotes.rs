use crate::codec::{format_server_time, gbk_to_utf8, Reader};
use crate::protocols::common::{code6, Level, Protocol, Stock};
use crate::wire::{ReqHeader, RespHeader, KMSG_SECURITYQUOTES};
use crate::{Error, Result};

/// Full five-level quote snapshot for one security.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct SecurityQuote {
    pub market: u8,
    pub code: String,
    pub active1: u16,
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
    pub s_vol: i64,
    pub b_vol: i64,
    pub s_amount: i64,
    pub open_amount: i64,
    pub bid_levels: Vec<Level>,
    pub ask_levels: Vec<Level>,
    pub bid1: f64,
    pub ask1: f64,
    pub bid_vol1: i64,
    pub ask_vol1: i64,
    pub bid2: f64,
    pub ask2: f64,
    pub bid_vol2: i64,
    pub ask_vol2: i64,
    pub bid3: f64,
    pub ask3: f64,
    pub bid_vol3: i64,
    pub ask_vol3: i64,
    pub bid4: f64,
    pub ask4: f64,
    pub bid_vol4: i64,
    pub ask_vol4: i64,
    pub bid5: f64,
    pub ask5: f64,
    pub bid_vol5: i64,
    pub ask_vol5: i64,
    pub unknown: i16,
    pub rate: f64,
    pub turnover: f64,
    pub active2: u16,
}

/// Request for five-level quotes.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetSecurityQuotesRequest {
    pub stock_list: Vec<Stock>,
}

/// Reply for five-level quotes.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetSecurityQuotesReply {
    pub count: u16,
    pub list: Vec<SecurityQuote>,
}

/// Five-level quote protocol.
#[derive(Debug, Clone)]
pub struct GetSecurityQuotes {
    header: ReqHeader,
    request: GetSecurityQuotesRequest,
}

impl GetSecurityQuotes {
    pub fn new(request: GetSecurityQuotesRequest) -> Self {
        Self {
            header: ReqHeader::new(KMSG_SECURITYQUOTES),
            request,
        }
    }

    pub fn with_seq(request: GetSecurityQuotesRequest, seq_id: u32) -> Self {
        Self {
            header: ReqHeader::with_seq(KMSG_SECURITYQUOTES, seq_id),
            request,
        }
    }

    pub fn request(&self) -> &GetSecurityQuotesRequest {
        &self.request
    }
}

impl Protocol for GetSecurityQuotes {
    type Reply = GetSecurityQuotesReply;

    fn method(&self) -> u16 {
        KMSG_SECURITYQUOTES
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(10 + self.request.stock_list.len() * 7);
        payload.extend_from_slice(&5u16.to_le_bytes());
        payload.extend_from_slice(&[0u8; 6]);
        payload.extend_from_slice(&(self.request.stock_list.len() as u16).to_le_bytes());
        for stock in &self.request.stock_list {
            payload.push(stock.market);
            payload.extend_from_slice(&code6(&stock.code));
        }
        let pkg_len = 12u16
            .checked_add((self.request.stock_list.len() as u16).saturating_mul(7))
            .ok_or_else(|| Error::Encode("too many stocks".to_string()))?;
        Ok(crate::protocols::common::frame(
            &self.header,
            pkg_len,
            &payload,
        ))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        let mut reader = Reader::new(data);
        reader.skip(2)?;
        let count = reader.u16()?;
        let mut list = Vec::with_capacity(count as usize);
        for index in 0..count {
            list.push(parse_security_quote(&mut reader).map_err(|err| {
                Error::Decode(format!("invalid security quotes item {index}: {err}"))
            })?);
        }
        Ok(GetSecurityQuotesReply { count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

fn parse_security_quote(reader: &mut Reader<'_>) -> Result<SecurityQuote> {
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
    let s_vol = reader.price();
    let b_vol = reader.price();
    let s_amount = reader.price();
    let open_amount = reader.price();

    let mut bid_levels = Vec::with_capacity(5);
    let mut ask_levels = Vec::with_capacity(5);
    for _ in 0..5 {
        let bid = reader.price() + base_price;
        let ask = reader.price() + base_price;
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

    let unknown = reader.i16()?;
    reader.skip(4)?;
    let rate = f64::from(reader.i16()?) / 100.0;
    let active2 = reader.u16()?;

    let bid1 = bid_levels[0].price;
    let ask1 = ask_levels[0].price;
    let bid_vol1 = bid_levels[0].vol;
    let ask_vol1 = ask_levels[0].vol;
    let bid2 = bid_levels[1].price;
    let ask2 = ask_levels[1].price;
    let bid_vol2 = bid_levels[1].vol;
    let ask_vol2 = ask_levels[1].vol;
    let bid3 = bid_levels[2].price;
    let ask3 = ask_levels[2].price;
    let bid_vol3 = bid_levels[2].vol;
    let ask_vol3 = ask_levels[2].vol;
    let bid4 = bid_levels[3].price;
    let ask4 = ask_levels[3].price;
    let bid_vol4 = bid_levels[3].vol;
    let ask_vol4 = ask_levels[3].vol;
    let bid5 = bid_levels[4].price;
    let ask5 = ask_levels[4].price;
    let bid_vol5 = bid_levels[4].vol;
    let ask_vol5 = ask_levels[4].vol;

    Ok(SecurityQuote {
        market,
        code,
        active1,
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
        s_vol,
        b_vol,
        s_amount,
        open_amount,
        bid_levels,
        ask_levels,
        bid1,
        ask1,
        bid_vol1,
        ask_vol1,
        bid2,
        ask2,
        bid_vol2,
        ask_vol2,
        bid3,
        ask3,
        bid_vol3,
        ask_vol3,
        bid4,
        ask4,
        bid_vol4,
        ask_vol4,
        bid5,
        ask5,
        bid_vol5,
        ask_vol5,
        unknown,
        rate,
        turnover: 0.0,
        active2,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocols::common::Protocol;

    #[test]
    fn request_layout() {
        let protocol = GetSecurityQuotes::with_seq(
            GetSecurityQuotesRequest {
                stock_list: vec![Stock {
                    market: 0,
                    code: "000001".into(),
                }],
            },
            1,
        );
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 12 + 10 + 7);
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 19);
        assert_eq!(
            u16::from_le_bytes(frame[10..12].try_into().unwrap()),
            0x053e
        );
        assert_eq!(u16::from_le_bytes(frame[12..14].try_into().unwrap()), 5);
        assert_eq!(u16::from_le_bytes(frame[20..22].try_into().unwrap()), 1);
        assert_eq!(frame[22], 0);
        assert_eq!(&frame[23..29], b"000001");
    }
}
