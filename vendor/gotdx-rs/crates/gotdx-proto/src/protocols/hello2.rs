use crate::codec::gbk_to_utf8;
use crate::protocols::common::Protocol;
use crate::wire::{ReqHeader, RespHeader, KMSG_CMD2};
use crate::{Error, Result};

/// Second handshake request (no parameters).
#[derive(Debug, Clone, Default)]
pub struct Hello2Request;

/// Second handshake reply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct Hello2Reply {
    pub info: String,
    pub had: u8,
    pub unknown2: u16,
    pub tips: String,
    pub link: String,
    pub msg: String,
    #[cfg_attr(feature = "serde", serde(rename = "Unknown5Hex"))]
    pub unknown5_hex: String,
}

/// Second handshake protocol.
#[derive(Debug, Clone)]
pub struct Hello2 {
    header: ReqHeader,
}

impl Hello2 {
    pub fn new() -> Self {
        Self {
            header: ReqHeader::new(KMSG_CMD2),
        }
    }

    pub fn with_seq(seq_id: u32) -> Self {
        Self {
            header: ReqHeader::with_seq(KMSG_CMD2, seq_id),
        }
    }
}

impl Default for Hello2 {
    fn default() -> Self {
        Self::new()
    }
}

const HELLO2_PAYLOAD: &[u8] = &[
    0xd5, 0xd0, 0xc9, 0xcc, 0xd6, 0xa4, 0xa8, 0xaf, 0x00, 0x00, 0x00, 0x8f, 0xc2, 0x25, 0x40, 0x13,
    0x00, 0x00, 0xd5, 0x00, 0xc9, 0xcc, 0xbd, 0xf0, 0xd7, 0xea, 0x00, 0x00, 0x00, 0x02,
];

impl Protocol for Hello2 {
    type Reply = Hello2Reply;

    fn method(&self) -> u16 {
        KMSG_CMD2
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        Ok(crate::protocols::common::frame(
            &self.header,
            2 + HELLO2_PAYLOAD.len() as u16,
            HELLO2_PAYLOAD,
        ))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 178 {
            return Err(Error::Decode("hello2 response too short".to_string()));
        }
        let had = data[0];
        let unknown2 = u16::from_le_bytes([data[1], data[2]]);
        let tips = gbk_to_utf8(&data[3..53]);
        let unknown5_hex = hex_encode(&data[53..58]);
        let link = gbk_to_utf8(&data[58..178]);
        let msg = if had == 0x01 && data.len() > 178 {
            gbk_to_utf8(&data[178..])
        } else {
            String::new()
        };
        Ok(Hello2Reply {
            info: gbk_to_utf8(&data[58..]),
            had,
            unknown2,
            tips,
            link,
            msg,
            unknown5_hex,
        })
    }
}

fn hex_encode(data: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(data.len() * 2);
    for byte in data {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}
