use crate::codec::{base_unit, Reader};
use crate::protocols::common::Protocol;
use crate::wire::{ReqHeader, RespHeader, KMSG_HISTORYMINUTETIMEDATE, KMSG_MINUTETIMEDATA};
use crate::{Error, Result};

/// Request for today's minute/tick data.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetMinuteTimeDataRequest {
    pub market: u16,
    pub code: [u8; 6],
    pub start: u16,
    pub count: u16,
}

/// One minute/tick sample.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct MinuteTimeData {
    pub price: f64,
    pub avg: f64,
    pub vol: i64,
}

/// Reply for today's minute/tick data.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetMinuteTimeDataReply {
    pub count: u16,
    pub list: Vec<MinuteTimeData>,
}

/// Today's minute/tick protocol.
#[derive(Debug, Clone)]
pub struct GetMinuteTimeData {
    header: ReqHeader,
    request: GetMinuteTimeDataRequest,
}

impl GetMinuteTimeData {
    pub fn new(request: GetMinuteTimeDataRequest) -> Self {
        let mut header = ReqHeader::new(KMSG_MINUTETIMEDATA);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(request: GetMinuteTimeDataRequest, seq_id: u32) -> Self {
        let mut header = ReqHeader::with_seq(KMSG_MINUTETIMEDATA, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn request(&self) -> &GetMinuteTimeDataRequest {
        &self.request
    }
}

impl Protocol for GetMinuteTimeData {
    type Reply = GetMinuteTimeDataReply;

    fn method(&self) -> u16 {
        KMSG_MINUTETIMEDATA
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
        let _reserved = reader.u16()?;
        let unit = base_unit(std::str::from_utf8(&self.request.code).unwrap_or(""));
        let mut start_price: i64 = 0;
        let mut start_avg: i64 = 0;
        let mut list = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let mut price = reader.price();
            let mut avg = reader.price();
            let vol = reader.price();
            if start_price != 0 {
                price += start_price;
            }
            if start_avg != 0 {
                avg += start_avg;
            }
            list.push(MinuteTimeData {
                price: price as f64 / unit,
                avg: avg as f64 / (unit * 100.0),
                vol,
            });
            if start_price == 0 {
                start_price = price;
            }
            if start_avg == 0 {
                start_avg = avg;
            }
        }
        Ok(GetMinuteTimeDataReply { count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

/// Request for historical minute data.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetHistoryMinuteTimeDataRequest {
    pub date: i32,
    pub market: u8,
    pub code: [u8; 6],
}

/// One historical minute sample.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct HistoryMinuteTimeData {
    pub price: f64,
    pub avg: f64,
    pub vol: i64,
}

/// Reply for historical minute data.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetHistoryMinuteTimeDataReply {
    pub count: u16,
    pub list: Vec<HistoryMinuteTimeData>,
}

/// Historical minute protocol.
#[derive(Debug, Clone)]
pub struct GetHistoryMinuteTimeData {
    header: ReqHeader,
    request: GetHistoryMinuteTimeDataRequest,
}

impl GetHistoryMinuteTimeData {
    pub fn new(mut request: GetHistoryMinuteTimeDataRequest) -> Self {
        Self::normalize(&mut request);
        let mut header = ReqHeader::new(KMSG_HISTORYMINUTETIMEDATE);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(mut request: GetHistoryMinuteTimeDataRequest, seq_id: u32) -> Self {
        Self::normalize(&mut request);
        let mut header = ReqHeader::with_seq(KMSG_HISTORYMINUTETIMEDATE, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    fn normalize(request: &mut GetHistoryMinuteTimeDataRequest) {
        if request.date > 0 {
            request.date = -request.date;
        }
    }

    pub fn request(&self) -> &GetHistoryMinuteTimeDataRequest {
        &self.request
    }
}

impl Protocol for GetHistoryMinuteTimeData {
    type Reply = GetHistoryMinuteTimeDataReply;

    fn method(&self) -> u16 {
        KMSG_HISTORYMINUTETIMEDATE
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
        if data.len() < 10 {
            return Err(Error::Decode(format!(
                "invalid history minute response length: {}",
                data.len()
            )));
        }
        let mut reader = Reader::new(data);
        let count = reader.u16()?;
        reader.skip(8)?;
        let unit = base_unit(std::str::from_utf8(&self.request.code).unwrap_or(""));
        let mut start_price: i64 = 0;
        let mut start_avg: i64 = 0;
        let mut list = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let mut price = read_price_field(&mut reader)?;
            let mut avg = read_price_field(&mut reader)?;
            let vol = read_price_field(&mut reader)?;
            if start_price != 0 {
                price += start_price;
            }
            if start_avg != 0 {
                avg += start_avg;
            }
            list.push(HistoryMinuteTimeData {
                price: price as f64 / unit,
                avg: avg as f64 / (unit * 100.0),
                vol,
            });
            if start_price == 0 {
                start_price = price;
            }
            if start_avg == 0 {
                start_avg = avg;
            }
        }
        Ok(GetHistoryMinuteTimeDataReply { count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

fn read_price_field(reader: &mut Reader<'_>) -> Result<i64> {
    reader.price_checked().ok_or_else(|| {
        Error::Decode(format!(
            "truncated history minute response: pos={} len={}",
            reader.pos(),
            reader.pos() + reader.remaining()
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minute_request_layout() {
        let protocol = GetMinuteTimeData::with_seq(
            GetMinuteTimeDataRequest {
                market: 0,
                code: *b"000001",
                start: 0,
                count: 100,
            },
            1,
        );
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 24);
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 0x0e);
    }

    #[test]
    fn history_request_negates_date() {
        let protocol = GetHistoryMinuteTimeData::with_seq(
            GetHistoryMinuteTimeDataRequest {
                date: 20250512,
                market: 0,
                code: *b"000001",
            },
            1,
        );
        assert_eq!(protocol.request().date, -20250512);
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 23);
        assert_eq!(
            i32::from_le_bytes(frame[12..16].try_into().unwrap()),
            -20250512
        );
    }
}
