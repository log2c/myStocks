use crate::codec::{gbk_to_utf8, Reader};
use crate::protocols::common::Protocol;
use crate::wire::{ReqHeader, RespHeader, KMSG_SECURITYCOUNT, KMSG_SECURITYLIST};
use crate::Result;

/// Request for the security-count protocol.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetSecurityCountRequest {
    pub market: u16,
    pub date: u32,
}

/// Reply for the security-count protocol.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetSecurityCountReply {
    pub count: u16,
}

/// Security-count protocol.
#[derive(Debug, Clone)]
pub struct GetSecurityCount {
    header: ReqHeader,
    request: GetSecurityCountRequest,
}

impl GetSecurityCount {
    pub fn new(mut request: GetSecurityCountRequest) -> Self {
        Self::normalize(&mut request);
        Self {
            header: ReqHeader::new(KMSG_SECURITYCOUNT),
            request,
        }
    }

    pub fn with_seq(mut request: GetSecurityCountRequest, seq_id: u32) -> Self {
        Self::normalize(&mut request);
        Self {
            header: ReqHeader::with_seq(KMSG_SECURITYCOUNT, seq_id),
            request,
        }
    }

    fn normalize(request: &mut GetSecurityCountRequest) {
        if request.date == 0 {
            request.date = crate::codec::today_date();
        }
    }

    pub fn request(&self) -> &GetSecurityCountRequest {
        &self.request
    }
}

impl Protocol for GetSecurityCount {
    type Reply = GetSecurityCountReply;

    fn method(&self) -> u16 {
        KMSG_SECURITYCOUNT
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(6);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.date.to_le_bytes());
        // The wire length field is 8 although the payload is 6 bytes; mirror Go.
        Ok(crate::protocols::common::frame(&self.header, 8, &payload))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        let mut reader = Reader::new(data);
        Ok(GetSecurityCountReply {
            count: reader.u16()?,
        })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

/// Request for the paginated security-list protocol.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetSecurityListRequest {
    pub market: u16,
    pub start: u32,
    pub count: u32,
    pub zero: u32,
}

/// One security entry from a security-list reply.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct Security {
    pub code: String,
    pub vol: u16,
    pub vol_unit: u16,
    pub decimal_point: i8,
    pub name: String,
    pub pre_close: f64,
    pub unknown1: f32,
    pub legacy_unknown1: u16,
    pub unknown2: u16,
    pub unknown3: u16,
}

/// Reply for the security-list protocol.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetSecurityListReply {
    pub count: u16,
    pub list: Vec<Security>,
}

/// Security-list protocol.
#[derive(Debug, Clone)]
pub struct GetSecurityList {
    header: ReqHeader,
    request: GetSecurityListRequest,
}

impl GetSecurityList {
    pub fn new(mut request: GetSecurityListRequest) -> Self {
        Self::normalize(&mut request);
        Self {
            header: ReqHeader::new(KMSG_SECURITYLIST),
            request,
        }
    }

    pub fn with_seq(mut request: GetSecurityListRequest, seq_id: u32) -> Self {
        Self::normalize(&mut request);
        Self {
            header: ReqHeader::with_seq(KMSG_SECURITYLIST, seq_id),
            request,
        }
    }

    fn normalize(request: &mut GetSecurityListRequest) {
        if request.count == 0 {
            request.count = u32::from(gotdx_types::constants::DefaultSecurityListCount);
        }
    }

    pub fn request(&self) -> &GetSecurityListRequest {
        &self.request
    }
}

impl Protocol for GetSecurityList {
    type Reply = GetSecurityListReply;

    fn method(&self) -> u16 {
        KMSG_SECURITYLIST
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(14);
        payload.extend_from_slice(&self.request.market.to_le_bytes());
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        payload.extend_from_slice(&self.request.count.to_le_bytes());
        payload.extend_from_slice(&self.request.zero.to_le_bytes());
        // The wire length field is 16 although the payload is 14 bytes; mirror Go.
        Ok(crate::protocols::common::frame(&self.header, 16, &payload))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        let mut reader = Reader::new(data);
        let count = reader.u16()?;
        let mut list = Vec::with_capacity(count as usize);
        for index in 0..count {
            let code = String::from_utf8_lossy(reader.take(6)?).into_owned();
            let vol = reader.u16()?;
            let name = gbk_to_utf8(reader.take(16)?);
            let unknown1 = reader.f32()?;
            let decimal_point = reader.i8()?;
            let pre_close = f64::from(reader.f32()?);
            let unknown2 = reader.u16()?;
            let unknown3 = reader.u16()?;
            list.push(Security {
                code,
                vol,
                vol_unit: vol,
                decimal_point,
                name,
                pre_close,
                unknown1,
                legacy_unknown1: 0,
                unknown2,
                unknown3,
            });
            let _ = index;
        }
        Ok(GetSecurityListReply { count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocols::common::Protocol;

    #[test]
    fn count_request_layout() {
        let protocol = GetSecurityCount::with_seq(
            GetSecurityCountRequest {
                market: 1,
                date: 20250512,
            },
            9,
        );
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 18);
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 8);
        assert_eq!(&frame[12..14], &1u16.to_le_bytes());
        assert_eq!(&frame[14..18], &20250512u32.to_le_bytes());
    }

    #[test]
    fn count_reply() {
        let protocol = GetSecurityCount::with_seq(GetSecurityCountRequest::default(), 1);
        let reply = protocol
            .parse_response(&RespHeader::default(), &1234u16.to_le_bytes())
            .unwrap();
        assert_eq!(reply.count, 1234);
    }

    #[test]
    fn list_request_defaults_and_layout() {
        let protocol = GetSecurityList::with_seq(
            GetSecurityListRequest {
                market: 0,
                start: 0,
                ..Default::default()
            },
            1,
        );
        assert_eq!(protocol.request().count, 1600);
        let frame = protocol.build_request().unwrap();
        assert_eq!(frame.len(), 26);
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 16);
    }

    #[test]
    fn list_reply_parses_one_item() {
        let mut data = Vec::new();
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(b"000001");
        data.extend_from_slice(&100u16.to_le_bytes());
        let mut name = [0u8; 16];
        name[..4].copy_from_slice(&[0xC6, 0xD6, 0xB7, 0xA2]); // 浦发
        data.extend_from_slice(&name);
        data.extend_from_slice(&1.5f32.to_le_bytes());
        data.push(2);
        data.extend_from_slice(&9.75f32.to_le_bytes());
        data.extend_from_slice(&7u16.to_le_bytes());
        data.extend_from_slice(&8u16.to_le_bytes());
        let protocol = GetSecurityList::with_seq(GetSecurityListRequest::default(), 1);
        let reply = protocol
            .parse_response(&RespHeader::default(), &data)
            .unwrap();
        assert_eq!(reply.count, 1);
        let item = &reply.list[0];
        assert_eq!(item.code, "000001");
        assert_eq!(item.vol, 100);
        assert_eq!(item.decimal_point, 2);
        assert_eq!(item.pre_close, 9.75);
        assert_eq!(item.unknown1, 1.5);
        assert!(item.name.starts_with('浦'));
    }
}
