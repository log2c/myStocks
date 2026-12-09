use crate::protocols::common::Protocol;
use crate::wire::{
    ReqHeader, RespHeader, KMSG_CLIENT264B, KMSG_CLIENT26AC, KMSG_CLIENT26AD, KMSG_CLIENT26AE,
    KMSG_CLIENT26B1, KMSG_TODOB, KMSG_TODOFDE,
};
use crate::{Error, Result};

/// Raw response container, preserving bytes and lowercase hex.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct RawDataReply {
    pub length: usize,
    pub data: Vec<u8>,
    pub hex: String,
}

/// Generic raw protocol used by the experimental message numbers.
#[derive(Debug, Clone)]
pub struct RawMainProtocol {
    header: ReqHeader,
    method: u16,
    payload: Vec<u8>,
    generic: bool,
}

impl RawMainProtocol {
    pub fn new(method: u16, payload: Vec<u8>) -> Self {
        let mut header = ReqHeader::new(method);
        header.packet_type = 0x01;
        Self {
            header,
            method,
            payload,
            generic: false,
        }
    }

    pub fn generic(method: u16, payload: Vec<u8>) -> Self {
        let mut header = ReqHeader::with_seq(method, 0);
        header.packet_type = 0x01;
        Self {
            header,
            method,
            payload,
            generic: true,
        }
    }

    pub fn with_seq(method: u16, payload: Vec<u8>, seq_id: u32) -> Self {
        let mut header = ReqHeader::with_seq(method, seq_id);
        header.packet_type = 0x01;
        Self {
            header,
            method,
            payload,
            generic: false,
        }
    }

    pub fn payload(&self) -> &[u8] {
        &self.payload
    }
}

impl Protocol for RawMainProtocol {
    type Reply = RawDataReply;

    fn method(&self) -> u16 {
        self.method
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        if self.generic {
            crate::protocols::common::generic_frame(0x0c, 0, 0x01, self.method, &self.payload)
        } else {
            Ok(crate::protocols::common::frame(
                &self.header,
                2 + self.payload.len() as u16,
                &self.payload,
            ))
        }
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        Ok(RawDataReply {
            length: data.len(),
            data: data.to_vec(),
            hex: hex_encode(data),
        })
    }
}

pub(crate) fn hex_encode(data: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(data.len() * 2);
    for byte in data {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn todo_b() -> RawMainProtocol {
    RawMainProtocol::new(KMSG_TODOB, decode_hex(TODO_B_HEX))
}

pub fn todo_fde() -> RawMainProtocol {
    RawMainProtocol::new(KMSG_TODOFDE, Vec::new())
}

pub fn client_264b() -> RawMainProtocol {
    RawMainProtocol::generic(KMSG_CLIENT264B, vec![0x00, 0x64])
}

pub fn client_26ae() -> RawMainProtocol {
    RawMainProtocol::generic(KMSG_CLIENT26AE, vec![0x00, 0x64])
}

pub fn client_26b1() -> RawMainProtocol {
    RawMainProtocol::generic(KMSG_CLIENT26B1, vec![0x00, 0x64, 0x00])
}

pub fn client_26ac() -> RawMainProtocol {
    let mut payload = Vec::new();
    payload.push(0);
    payload.push(100);
    payload.extend_from_slice(&1234u16.to_le_bytes());
    payload.extend_from_slice(&[0u8; 24]);
    payload.extend_from_slice(&[192, 168, 0, 1]);
    payload.extend_from_slice(b"macadd");
    payload.extend_from_slice(&40u16.to_le_bytes());
    payload.extend_from_slice(&1864u16.to_le_bytes());
    payload.extend_from_slice(&0u16.to_le_bytes());
    RawMainProtocol::generic(KMSG_CLIENT26AC, payload)
}

pub fn client_26ad() -> RawMainProtocol {
    let mut payload = Vec::new();
    payload.push(0);
    payload.push(100);
    let mut tag = [0u8; 16];
    tag[..4].copy_from_slice(b"TDXW");
    payload.extend_from_slice(&tag);
    payload.extend_from_slice(&[0u8; 24]);
    payload.extend_from_slice(&[192, 168, 0, 1]);
    payload.extend_from_slice(b"macadd");
    payload.extend_from_slice(&tag);
    payload.extend_from_slice(&40u16.to_le_bytes());
    payload.extend_from_slice(&1864u16.to_le_bytes());
    payload.extend_from_slice(&0u16.to_le_bytes());
    payload.extend_from_slice(&1234u16.to_le_bytes());
    payload.push(1);
    let mut token = [0u8; 17];
    token[..16].copy_from_slice(b"OPr2IHZ5r3luK9Ka");
    payload.extend_from_slice(&token);
    payload.push(2);
    payload.push(1);
    RawMainProtocol::generic(KMSG_CLIENT26AD, payload)
}

fn decode_hex(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut index = 0;
    while index + 1 < bytes.len() {
        let high = hex_value(bytes[index]);
        let low = hex_value(bytes[index + 1]);
        out.push((high << 4) | low);
        index += 2;
    }
    out
}

fn hex_value(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        _ => 0,
    }
}

const TODO_B_HEX: &str = concat!(
    "e53878ee8bd8dbb8",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "901a1266bd9f62d9",
    "6810db2bdf3e50a1",
    "9e93269128ddf91f",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "27fd50435e32ca0d",
    "8872a27c327343f1",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "749933ae27700357",
    "7c8810a76fd73daf",
);

/// Feature452 protocol request.
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetSecurityFeature452Request {
    pub start: u32,
    pub count: u32,
    pub one: u32,
    pub zero: u16,
}

/// One feature452 item.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct SecurityFeature452Item {
    pub market: u8,
    pub code: String,
    pub p1: f64,
    pub p2: f64,
}

/// Feature452 reply.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetSecurityFeature452Reply {
    pub count: u16,
    pub list: Vec<SecurityFeature452Item>,
}

/// Feature452 protocol.
#[derive(Debug, Clone)]
pub struct GetSecurityFeature452 {
    header: ReqHeader,
    request: GetSecurityFeature452Request,
}

impl GetSecurityFeature452 {
    pub fn new(mut request: GetSecurityFeature452Request) -> Self {
        Self::normalize(&mut request);
        Self {
            header: ReqHeader::new(crate::wire::KMSG_SECURITYFEATURE452),
            request,
        }
    }

    pub fn with_seq(mut request: GetSecurityFeature452Request, seq_id: u32) -> Self {
        Self::normalize(&mut request);
        Self {
            header: ReqHeader::with_seq(crate::wire::KMSG_SECURITYFEATURE452, seq_id),
            request,
        }
    }

    fn normalize(request: &mut GetSecurityFeature452Request) {
        if request.count == 0 {
            request.count = 2000;
        }
        if request.one == 0 {
            request.one = 1;
        }
    }

    pub fn request(&self) -> &GetSecurityFeature452Request {
        &self.request
    }
}

impl Protocol for GetSecurityFeature452 {
    type Reply = GetSecurityFeature452Reply;

    fn method(&self) -> u16 {
        crate::wire::KMSG_SECURITYFEATURE452
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(14);
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        payload.extend_from_slice(&self.request.count.to_le_bytes());
        payload.extend_from_slice(&self.request.one.to_le_bytes());
        payload.extend_from_slice(&self.request.zero.to_le_bytes());
        Ok(crate::protocols::common::frame(&self.header, 16, &payload))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 2 {
            return Err(Error::Decode("feature452 response too short".to_string()));
        }
        let count = u16::from_le_bytes([data[0], data[1]]);
        let mut list = Vec::with_capacity(count as usize);
        let mut pos = 2usize;
        for index in 0..count {
            if pos + 13 > data.len() {
                return Err(Error::Decode(format!("invalid feature452 item {index}")));
            }
            let code_num =
                u32::from_le_bytes([data[pos + 1], data[pos + 2], data[pos + 3], data[pos + 4]]);
            let p1 = f32::from_bits(u32::from_le_bytes([
                data[pos + 5],
                data[pos + 6],
                data[pos + 7],
                data[pos + 8],
            ]));
            let p2 = f32::from_bits(u32::from_le_bytes([
                data[pos + 9],
                data[pos + 10],
                data[pos + 11],
                data[pos + 12],
            ]));
            list.push(SecurityFeature452Item {
                market: data[pos],
                code: code_num.to_string(),
                p1: f64::from(p1),
                p2: f64::from(p2),
            });
            pos += 13;
        }
        Ok(GetSecurityFeature452Reply { count, list })
    }

    fn is_empty_reply(reply: &Self::Reply) -> bool {
        reply.count == 0
    }
}
