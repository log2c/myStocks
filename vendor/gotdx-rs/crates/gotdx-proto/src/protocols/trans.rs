use chrono::NaiveDateTime;

use crate::codec::{base_unit, parse_ymd, Reader};
use crate::protocols::common::Protocol;
use crate::protocols::transaction::{action_from_code, GetHistoryTransactionDataRequest};
use crate::wire::{ReqHeader, RespHeader, KMSG_TRANSACTIONDATA_TRANS};
use crate::{Error, Result};

/// One historical transaction with an explicit direction.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct HistoryTransactionDataWithTrans {
    pub time: NaiveDateTime,
    pub price: f64,
    pub vol: i64,
    pub num: i64,
    pub action: String,
}

/// Reply for direction-aware historical transactions.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetHistoryTransactionDataWithTransReply {
    pub count: u16,
    pub pre_close: f64,
    pub list: Vec<HistoryTransactionDataWithTrans>,
}

/// Direction-aware historical transaction protocol.
#[derive(Debug, Clone)]
pub struct GetHistoryTransactionDataWithTrans {
    header: ReqHeader,
    request: GetHistoryTransactionDataRequest,
}

impl GetHistoryTransactionDataWithTrans {
    pub fn new(request: GetHistoryTransactionDataRequest) -> Self {
        let mut header = ReqHeader::new(KMSG_TRANSACTIONDATA_TRANS);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(request: GetHistoryTransactionDataRequest, seq_id: u32) -> Self {
        let mut header = ReqHeader::with_seq(KMSG_TRANSACTIONDATA_TRANS, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn request(&self) -> &GetHistoryTransactionDataRequest {
        &self.request
    }
}

impl Protocol for GetHistoryTransactionDataWithTrans {
    type Reply = GetHistoryTransactionDataWithTransReply;

    fn method(&self) -> u16 {
        KMSG_TRANSACTIONDATA_TRANS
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
        if data.len() < 6 {
            return Err(Error::Decode(
                "history transaction with trans too short".to_string(),
            ));
        }
        let mut reader = Reader::new(data);
        let count = reader.u16()?;
        let pre_close = f64::from(reader.f32()?);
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
            let price_diff = reader.price();
            let vol = reader.price();
            let num = reader.price();
            let action_code = reader.u16()?;
            last_price += price_diff;
            let time = date
                .date()
                .and_hms_opt(u32::from(hour), u32::from(minute), 0)
                .ok_or_else(|| Error::Decode(format!("invalid time: {hour}:{minute}")))?;
            list.push(HistoryTransactionDataWithTrans {
                time,
                price: last_price as f64 / unit,
                vol,
                num,
                action: match action_code {
                    0 => "BUY".to_string(),
                    1 => "SELL".to_string(),
                    2 => "NEUTRAL".to_string(),
                    other => other.to_string(),
                },
            });
            let _ = action_from_code;
        }
        Ok(GetHistoryTransactionDataWithTransReply {
            count,
            pre_close,
            list,
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}
