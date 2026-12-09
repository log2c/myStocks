use crate::wire::{encode_frame, ReqHeader, RespHeader};
use crate::Result;

/// Pads/truncates a security code to the protocol's fixed six bytes.
pub fn code6(code: &str) -> [u8; 6] {
    let mut out = [0u8; 6];
    let bytes = code.as_bytes();
    let n = bytes.len().min(6);
    out[..n].copy_from_slice(&bytes[..n]);
    out
}

/// A market + code pair used by batch quote requests.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Stock {
    pub market: u8,
    pub code: String,
}

/// One order-book level.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct Level {
    pub price: f64,
    pub vol: i64,
}

/// Go-compatible request builder alias trait.
pub trait RequestBuilder {
    fn build_request(&self) -> Result<Vec<u8>>;
}

/// Go-compatible response parser alias trait.
pub trait ResponseParser {
    type Reply;
    fn parse_response(&self, header: &RespHeader, data: &[u8]) -> Result<Self::Reply>;
}

impl<T: Protocol> RequestBuilder for T {
    fn build_request(&self) -> Result<Vec<u8>> {
        Protocol::build_request(self)
    }
}

impl<T: Protocol> ResponseParser for T {
    type Reply = T::Reply;
    fn parse_response(&self, header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        Protocol::parse_response(self, header, data)
    }
}

/// A single TDX request/response protocol.
pub trait Protocol {
    type Reply;

    /// Command code written into the request header.
    fn method(&self) -> u16;

    /// Encodes the full request frame (header + payload).
    fn build_request(&self) -> Result<Vec<u8>>;

    /// Parses a response payload into a typed reply.
    fn parse_response(&self, header: &RespHeader, data: &[u8]) -> Result<Self::Reply>;

    /// Returns true when the reply carries no records, mirroring Go `isEmptyReply`.
    fn is_empty_reply(_reply: &Self::Reply) -> bool {
        false
    }
}

pub(crate) fn frame(header: &ReqHeader, pkg_len: u16, payload: &[u8]) -> Vec<u8> {
    encode_frame(header, pkg_len, payload)
}

/// Builds the "generic" request layout used by chart sampling and encrypted
/// quotes: head/customize/packet/lengths/method followed by the payload, with
/// the declared length covering the method word as well.
pub(crate) fn generic_frame(
    head: u8,
    customize: u32,
    packet_type: u8,
    method: u16,
    payload: &[u8],
) -> Result<Vec<u8>> {
    let body_len = u16::try_from(2 + payload.len())
        .map_err(|_| crate::Error::Encode("generic payload too large".to_string()))?;
    let header = ReqHeader {
        zip: head,
        seq_id: customize,
        packet_type,
        pkg_len1: body_len,
        pkg_len2: body_len,
        method,
    };
    let mut out = Vec::with_capacity(12 + payload.len());
    out.extend_from_slice(&header.to_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}
