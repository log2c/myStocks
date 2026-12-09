use chrono::NaiveDateTime;

use crate::codec::{base_unit, parse_ymd, Reader};
use crate::protocols::common::Protocol;
use crate::wire::{ReqHeader, RespHeader, KMSG_HISTORYTRANSACTIONDATA, KMSG_TRANSACTIONDATA};
use crate::{Error, Result};

/// Request for today's tick-by-tick transactions.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetTransactionDataRequest {
    pub market: u16,
    pub code: [u8; 6],
    pub start: u16,
    pub count: u16,
}

/// One tick-by-tick transaction.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct TransactionData {
    pub time: String,
    pub price: f64,
    pub vol: i64,
    pub num: i64,
    pub trans: i64,
    pub buy_or_sell: i64,
    pub action: String,
    pub unknown: i64,
}

/// Reply for today's transactions.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetTransactionDataReply {
    pub count: u16,
    pub list: Vec<TransactionData>,
}

/// Today's transaction protocol.
#[derive(Debug, Clone)]
pub struct GetTransactionData {
    header: ReqHeader,
    request: GetTransactionDataRequest,
}

impl GetTransactionData {
    pub fn new(request: GetTransactionDataRequest) -> Self {
        let mut header = ReqHeader::new(KMSG_TRANSACTIONDATA);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(request: GetTransactionDataRequest, seq_id: u32) -> Self {
        let mut header = ReqHeader::with_seq(KMSG_TRANSACTIONDATA, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn request(&self) -> &GetTransactionDataRequest {
        &self.request
    }
}

impl Protocol for GetTransactionData {
    type Reply = GetTransactionDataReply;

    fn method(&self) -> u16 {
        KMSG_TRANSACTIONDATA
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(12);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.code);
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        payload.extend_from_slice(&self.request.count.to_le_bytes());
        Ok(crate::protocols::common::frame(
            &self.header,
            0x0e,
            &payload,
        ))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        let mut reader = Reader::new(data);
        let count = reader.u16()?;
        let unit = base_unit(std::str::from_utf8(&self.request.code).unwrap_or(""));
        let mut last_price: i64 = 0;
        let mut list = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let (hour, minute) = reader.time_hm();
            let price_raw = reader.price();
            let vol = reader.price();
            let num = reader.price();
            let buy_or_sell = reader.price();
            let action = action_from_code(buy_or_sell);
            last_price += price_raw;
            let unknown = reader.price();
            list.push(TransactionData {
                time: format!("{hour:02}:{minute:02}"),
                price: last_price as f64 / unit,
                vol,
                num,
                trans: num,
                buy_or_sell,
                action,
                unknown,
            });
        }
        Ok(GetTransactionDataReply { count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

pub fn action_from_code(code: i64) -> String {
    match code {
        0 => "BUY".to_string(),
        1 => "SELL".to_string(),
        2 => "NEUTRAL".to_string(),
        other => other.to_string(),
    }
}

/// Request for historical tick-by-tick transactions.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetHistoryTransactionDataRequest {
    pub date: u32,
    pub market: u16,
    pub code: [u8; 6],
    pub start: u16,
    pub count: u16,
}

/// One historical transaction.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct HistoryTransactionData {
    pub time: NaiveDateTime,
    pub price: f64,
    pub vol: i64,
    pub num: i64,
    pub buy_or_sell: i64,
    pub action: String,
    pub unknown: i64,
}

/// Reply for historical transactions.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetHistoryTransactionDataReply {
    pub count: u16,
    pub list: Vec<HistoryTransactionData>,
}

/// Historical transaction protocol.
#[derive(Debug, Clone)]
pub struct GetHistoryTransactionData {
    header: ReqHeader,
    request: GetHistoryTransactionDataRequest,
}

impl GetHistoryTransactionData {
    pub fn new(request: GetHistoryTransactionDataRequest) -> Self {
        let mut header = ReqHeader::new(KMSG_HISTORYTRANSACTIONDATA);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(request: GetHistoryTransactionDataRequest, seq_id: u32) -> Self {
        let mut header = ReqHeader::with_seq(KMSG_HISTORYTRANSACTIONDATA, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn request(&self) -> &GetHistoryTransactionDataRequest {
        &self.request
    }
}

impl Protocol for GetHistoryTransactionData {
    type Reply = GetHistoryTransactionDataReply;

    fn method(&self) -> u16 {
        KMSG_HISTORYTRANSACTIONDATA
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(16);
        payload.extend_from_slice(&self.request.date.to_le_bytes());
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.code);
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        payload.extend_from_slice(&self.request.count.to_le_bytes());
        Ok(crate::protocols::common::frame(
            &self.header,
            0x12,
            &payload,
        ))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        let mut reader = Reader::new(data);
        let count = reader.u16()?;
        reader.skip(4)?;
        let date = parse_ymd(self.request.date).ok_or_else(|| {
            Error::Decode(format!(
                "invalid history transaction date: {}",
                self.request.date
            ))
        })?;
        let unit = base_unit(std::str::from_utf8(&self.request.code).unwrap_or(""));
        let mut last_price: i64 = 0;
        let mut list = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let (hour, minute) = reader.time_hm();
            let price_raw = reader.price();
            let vol = reader.price();
            let buy_or_sell = reader.price();
            let action = action_from_code(buy_or_sell);
            let unknown = reader.price();
            last_price += price_raw;
            let time = date
                .date()
                .and_hms_opt(u32::from(hour), u32::from(minute), 0)
                .ok_or_else(|| {
                    Error::Decode(format!("invalid transaction time: {hour}:{minute}"))
                })?;
            list.push(HistoryTransactionData {
                time,
                price: last_price as f64 / unit,
                vol,
                num: 0,
                buy_or_sell,
                action,
                unknown,
            });
        }
        Ok(GetHistoryTransactionDataReply { count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transaction_request_layout() {
        let protocol = GetTransactionData::with_seq(
            GetTransactionDataRequest {
                market: 0,
                code: *b"000001",
                start: 0,
                count: 10,
            },
            1,
        );
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 24);
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 0x0e);
    }

    #[test]
    fn history_transaction_request_layout() {
        let protocol = GetHistoryTransactionData::with_seq(
            GetHistoryTransactionDataRequest {
                date: 20250512,
                market: 1,
                code: *b"600000",
                start: 0,
                count: 10,
            },
            1,
        );
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 28);
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 0x12);
        assert_eq!(&frame[12..16], &20250512u32.to_le_bytes());
    }
}
