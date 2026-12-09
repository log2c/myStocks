use crate::codec::{format_server_time, gbk_to_utf8, Reader};
use crate::protocols::common::{Level, Protocol};
use crate::wire::{ReqHeader, RespHeader, KMSG_INDEXINFO, KMSG_INDEXMOMENTUM, KMSG_VOLUMEPROFILE};
use crate::{Error, Result};

/// Request for index real-time info.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetIndexInfoRequest {
    pub market: u16,
    pub code: [u8; 6],
    pub zero: u32,
}

/// One order-book level inside an index-info reply.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct IndexInfoOrder {
    pub price: f64,
    pub unknown: i64,
    pub vol: i64,
}

/// Index real-time info reply.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetIndexInfoReply {
    pub order_count: u32,
    pub market: u8,
    pub code: String,
    pub active: u16,
    pub close: f64,
    pub pre_close: f64,
    pub diff: f64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub server_time: String,
    pub after_hour: i64,
    pub vol: i64,
    pub cur_vol: i64,
    pub amount: f64,
    pub open_amount: i64,
    pub up_count: i64,
    pub down_count: i64,
    pub orders: Vec<IndexInfoOrder>,
}

/// Index real-time info protocol.
#[derive(Debug, Clone)]
pub struct GetIndexInfo {
    header: ReqHeader,
    request: GetIndexInfoRequest,
}

impl GetIndexInfo {
    pub fn new(request: GetIndexInfoRequest) -> Self {
        let mut header = ReqHeader::new(KMSG_INDEXINFO);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(request: GetIndexInfoRequest, seq_id: u32) -> Self {
        let mut header = ReqHeader::with_seq(KMSG_INDEXINFO, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn request(&self) -> &GetIndexInfoRequest {
        &self.request
    }
}

impl Protocol for GetIndexInfo {
    type Reply = GetIndexInfoReply;

    fn method(&self) -> u16 {
        KMSG_INDEXINFO
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(12);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.code);
        payload.extend_from_slice(&self.request.zero.to_le_bytes());
        Ok(crate::protocols::common::frame(
            &self.header,
            0x0e,
            &payload,
        ))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        let mut reader = Reader::new(data);
        let order_count = reader.u32()?;
        let market = reader.u8()?;
        let code = gbk_to_utf8(reader.take(6)?);
        let active = reader.u16()?;

        let close_raw = reader.price();
        let pre_close_diff = reader.price();
        let open_diff = reader.price();
        let high_diff = reader.price();
        let low_diff = reader.price();
        let server_time_raw = reader.price();
        let after_hour = reader.price();
        let vol = reader.price();
        let cur_vol = reader.price();
        let amount = if reader.remaining() >= 4 {
            f64::from(reader.f32()?)
        } else {
            0.0
        };

        let mut open_amount = 0;
        let mut up_count = 0;
        let mut down_count = 0;
        for index in 0..18 {
            let value = reader.price();
            match index {
                2 => open_amount = value,
                6 => up_count = value,
                7 => down_count = value,
                _ => {}
            }
        }

        let mut last_price: i64 = 0;
        let mut orders = Vec::with_capacity(order_count as usize);
        for _ in 0..order_count {
            let price_raw = reader.price();
            let unknown = reader.price();
            let vol = reader.price();
            last_price += price_raw;
            orders.push(IndexInfoOrder {
                price: last_price as f64 / 100.0,
                unknown,
                vol,
            });
        }

        Ok(GetIndexInfoReply {
            order_count,
            market,
            code,
            active,
            close: close_raw as f64 / 100.0,
            pre_close: (close_raw + pre_close_diff) as f64 / 100.0,
            diff: -pre_close_diff as f64 / 100.0,
            open: (close_raw + open_diff) as f64 / 100.0,
            high: (close_raw + high_diff) as f64 / 100.0,
            low: (close_raw + low_diff) as f64 / 100.0,
            server_time: format_server_time(server_time_raw),
            after_hour,
            vol,
            cur_vol,
            amount,
            open_amount,
            up_count,
            down_count,
            orders,
        })
    }
}

/// Request for index momentum.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetIndexMomentumRequest {
    pub market: u16,
    pub code: [u8; 6],
}

/// Reply for index momentum.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetIndexMomentumReply {
    pub count: u16,
    pub values: Vec<i64>,
}

/// Index momentum protocol.
#[derive(Debug, Clone)]
pub struct GetIndexMomentum {
    header: ReqHeader,
    request: GetIndexMomentumRequest,
}

impl GetIndexMomentum {
    pub fn new(request: GetIndexMomentumRequest) -> Self {
        let mut header = ReqHeader::new(KMSG_INDEXMOMENTUM);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(request: GetIndexMomentumRequest, seq_id: u32) -> Self {
        let mut header = ReqHeader::with_seq(KMSG_INDEXMOMENTUM, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn request(&self) -> &GetIndexMomentumRequest {
        &self.request
    }
}

impl Protocol for GetIndexMomentum {
    type Reply = GetIndexMomentumReply;

    fn method(&self) -> u16 {
        KMSG_INDEXMOMENTUM
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(8);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.code);
        Ok(crate::protocols::common::frame(
            &self.header,
            0x0a,
            &payload,
        ))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        let mut reader = Reader::new(data);
        let count = reader.u16()?;
        let mut running: i64 = 0;
        let mut values = Vec::with_capacity(count as usize);
        for _ in 0..count {
            running += reader.price();
            values.push(running);
        }
        Ok(GetIndexMomentumReply { count, values })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

/// Request for volume profile.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetVolumeProfileRequest {
    pub market: u16,
    pub code: [u8; 6],
}

/// One price bucket in the volume profile.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct VolumeProfileItem {
    pub price: f64,
    pub vol: i64,
    pub buy: i64,
    pub sell: i64,
}

/// Volume-profile reply, including the embedded snapshot fields.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetVolumeProfileReply {
    pub count: u16,
    pub market: u8,
    pub code: String,
    pub active: u16,
    pub close: f64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub pre_close: f64,
    pub server_time: String,
    pub neg_price: f64,
    pub vol: i64,
    pub cur_vol: i64,
    pub amount: f64,
    pub in_vol: i64,
    pub out_vol: i64,
    pub s_amount: i64,
    pub open_amount: i64,
    pub turnover: f64,
    pub bid_levels: Vec<Level>,
    pub ask_levels: Vec<Level>,
    pub unknown: u16,
    pub vol_profiles: Vec<VolumeProfileItem>,
}

/// Volume-profile protocol.
#[derive(Debug, Clone)]
pub struct GetVolumeProfile {
    header: ReqHeader,
    request: GetVolumeProfileRequest,
}

impl GetVolumeProfile {
    pub fn new(request: GetVolumeProfileRequest) -> Self {
        let mut header = ReqHeader::new(KMSG_VOLUMEPROFILE);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(request: GetVolumeProfileRequest, seq_id: u32) -> Self {
        let mut header = ReqHeader::with_seq(KMSG_VOLUMEPROFILE, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn request(&self) -> &GetVolumeProfileRequest {
        &self.request
    }
}

fn decode_volume_profile_price_delta(value: i64) -> i64 {
    if value >= 1 << 31 {
        i64::from(value as u32 as i32)
    } else {
        value
    }
}

impl Protocol for GetVolumeProfile {
    type Reply = GetVolumeProfileReply;

    fn method(&self) -> u16 {
        KMSG_VOLUMEPROFILE
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(8);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.code);
        Ok(crate::protocols::common::frame(
            &self.header,
            0x0a,
            &payload,
        ))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 11 {
            return Err(Error::Decode(format!(
                "invalid volume profile response length: {}",
                data.len()
            )));
        }
        let mut reader = Reader::new(data);
        let count = reader.u16()?;
        let market = reader.u8()?;
        let code = gbk_to_utf8(reader.take(6)?);
        let active = reader.u16()?;

        let base_price = reader.price();
        let pre_close_diff = reader.price();
        let open_diff = reader.price();
        let high_diff = reader.price();
        let low_diff = reader.price();
        let server_time_raw = reader.price();
        let neg_price_raw = reader.price();
        let vol = reader.price();
        let cur_vol = reader.price();
        let amount = if reader.remaining() >= 4 {
            f64::from(reader.f32()?)
        } else {
            0.0
        };
        let in_vol = reader.price();
        let out_vol = reader.price();
        let s_amount = reader.price();
        let open_amount = reader.price();

        let mut bid_levels = Vec::with_capacity(3);
        let mut ask_levels = Vec::with_capacity(3);
        for _ in 0..3 {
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
        let unknown = if reader.remaining() >= 2 {
            reader.u16()?
        } else {
            0
        };

        let mut profile_price: i64 = 0;
        let mut vol_profiles = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let price_delta = decode_volume_profile_price_delta(reader.price());
            let vol = reader.price();
            let buy = reader.price();
            let sell = reader.price();
            profile_price += price_delta;
            vol_profiles.push(VolumeProfileItem {
                price: profile_price as f64 / 100.0,
                vol,
                buy,
                sell,
            });
        }

        Ok(GetVolumeProfileReply {
            count,
            market,
            code,
            active,
            close: base_price as f64 / 100.0,
            open: (base_price + open_diff) as f64 / 100.0,
            high: (base_price + high_diff) as f64 / 100.0,
            low: (base_price + low_diff) as f64 / 100.0,
            pre_close: (base_price + pre_close_diff) as f64 / 100.0,
            server_time: format_server_time(server_time_raw),
            neg_price: neg_price_raw as f64 / 100.0,
            vol,
            cur_vol,
            amount,
            in_vol,
            out_vol,
            s_amount,
            open_amount,
            turnover: 0.0,
            bid_levels,
            ask_levels,
            unknown,
            vol_profiles,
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
    fn momentum_request_layout() {
        let protocol = GetIndexMomentum::with_seq(
            GetIndexMomentumRequest {
                market: 1,
                code: *b"000001",
            },
            1,
        );
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 20);
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 0x0a);
    }

    #[test]
    fn volume_profile_request_layout() {
        let protocol = GetVolumeProfile::with_seq(
            GetVolumeProfileRequest {
                market: 0,
                code: *b"000001",
            },
            1,
        );
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 20);
        assert_eq!(
            u16::from_le_bytes(frame[10..12].try_into().unwrap()),
            0x051a
        );
    }

    #[test]
    fn volume_profile_delta_normalization() {
        assert_eq!(decode_volume_profile_price_delta(5), 5);
        assert_eq!(decode_volume_profile_price_delta(i64::from(u32::MAX)), -1);
    }
}
