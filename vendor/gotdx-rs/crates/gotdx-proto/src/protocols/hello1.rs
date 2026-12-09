use crate::codec::{gbk_to_utf8, local_datetime_normalized};
use crate::protocols::common::Protocol;
use crate::wire::{ReqHeader, RespHeader, KMSG_CMD1};
use crate::{Error, Result};

/// First handshake request (no parameters).
#[derive(Debug, Clone, Default)]
pub struct Hello1Request;

/// First handshake reply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct Hello1Reply {
    pub info: String,
    pub date_time: String,
    pub server_name: String,
    pub website: String,
    pub category: String,
}

/// First handshake protocol.
#[derive(Debug, Clone)]
pub struct Hello1 {
    header: ReqHeader,
}

impl Hello1 {
    pub fn new() -> Self {
        Self {
            header: ReqHeader::new(KMSG_CMD1),
        }
    }

    /// Builds a request with a fixed sequence id (used by fixtures/tests).
    pub fn with_seq(seq_id: u32) -> Self {
        Self {
            header: ReqHeader::with_seq(KMSG_CMD1, seq_id),
        }
    }

    pub fn request(&self) -> &Hello1Request {
        &Hello1Request
    }
}

impl Default for Hello1 {
    fn default() -> Self {
        Self::new()
    }
}

impl Protocol for Hello1 {
    type Reply = Hello1Reply;

    fn method(&self) -> u16 {
        KMSG_CMD1
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        // The fixed handshake payload is a single byte 0x01.
        Ok(crate::protocols::common::frame(&self.header, 3, &[0x01]))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 189 {
            return Err(Error::Decode(format!(
                "invalid hello1 response length: {}",
                data.len()
            )));
        }
        let year = u16::from_le_bytes([data[1], data[2]]);
        let day = i64::from(data[3]);
        let month = i64::from(data[4]);
        let minute = i64::from(data[5]);
        let hour = i64::from(data[6]);
        let second = i64::from(data[8]);
        let dt = local_datetime_normalized(i32::from(year), month, day, hour, minute, second)
            .ok_or_else(|| Error::Decode("invalid hello1 datetime".to_string()))?;
        Ok(Hello1Reply {
            info: gbk_to_utf8(&data[67..]),
            date_time: dt.format("%Y-%m-%d %H:%M:%S").to_string(),
            server_name: gbk_to_utf8(&data[67..89]),
            website: gbk_to_utf8(&data[89..153]),
            category: gbk_to_utf8(&data[159..189]),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocols::common::Protocol;

    #[test]
    fn request_is_fixed_three_byte_payload() {
        let frame = Hello1::with_seq(1).build_request().unwrap();
        assert_eq!(frame.len(), 13);
        assert_eq!(&frame[12..], &[0x01]);
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 3);
    }

    #[test]
    fn parses_known_layout() {
        let mut data = vec![0u8; 189];
        data[1..3].copy_from_slice(&2025u16.to_le_bytes());
        data[3] = 12;
        data[4] = 5;
        data[5] = 30;
        data[6] = 9;
        data[8] = 15;
        data[67..77].copy_from_slice(b"TDX-SERVER");
        data[89..107].copy_from_slice(b"http://example.com");
        data[159..172].copy_from_slice(b"category-text");
        let reply = Hello1::with_seq(1)
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.date_time, "2025-05-12 09:30:15");
        assert_eq!(reply.server_name, "TDX-SERVER");
        assert_eq!(reply.website, "http://example.com");
        assert_eq!(reply.category, "category-text");
    }
}
