//! Runtime-independent request encoding and response framing.

use std::io::Read;

use flate2::read::ZlibDecoder;

use crate::{Error, Result};

/// Default request prefix for standard market-data servers.
pub const PREFIX: u8 = 0x0c;
/// Little-endian value of the fixed response marker.
pub const RESPONSE_PREFIX: u32 = 0x0074_cbb1;
/// Fixed response marker as it appears on the wire.
pub const RESPONSE_MARKER: [u8; 4] = RESPONSE_PREFIX.to_le_bytes();
/// Number of bytes preceding a request's data.
pub const FRAME_HEADER_LENGTH: usize = 12;
/// Number of bytes preceding a response's data.
pub const RESPONSE_HEADER_LENGTH: usize = 16;
/// Hard limit for a wire frame and its decoded representation, including header.
///
/// Current wire lengths are `u16`, so the protocol itself imposes a smaller limit.
pub const MAX_FRAME_LENGTH: usize = 16 * 1024 * 1024;

/// A TDX request. All multi-byte fields are encoded little-endian.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Frame {
    /// Request identifier, echoed by the server.
    pub msg_id: u32,
    /// Protocol control byte.
    pub control: u8,
    /// Request type.
    pub r#type: u16,
    /// Request payload, excluding the request type.
    pub data: Vec<u8>,
    /// Explicit packet length for the header, when it differs from the payload.
    ///
    /// `None` declares `data.len() + 2`. A few legacy directory requests either
    /// advertise more bytes than they write or more payload than they send; the
    /// servers only answer the exact lengths they were captured with.
    pub declared_length: Option<u16>,
    /// Request prefix: normally `0x0c`, or `0x01` for extended market data.
    /// A zero value also selects `0x0c`, matching the Go codec.
    pub prefix: u8,
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            msg_id: 0,
            control: 0,
            r#type: 0,
            data: Vec::new(),
            declared_length: None,
            prefix: PREFIX,
        }
    }
}

impl Frame {
    /// Encode the request, rejecting a payload whose length cannot fit the wire.
    pub fn encode(&self) -> Result<Vec<u8>> {
        encode(self)
    }
}

/// A response header and its uncompressed data.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Response {
    /// Fixed marker, equal to [`RESPONSE_PREFIX`].
    pub prefix: u32,
    /// Response control byte; a missing success bit is not rejected by this codec.
    pub control: u8,
    /// Identifier of the corresponding request.
    pub msg_id: u32,
    /// Additional server control byte with undocumented meaning.
    pub unknown: u8,
    /// Response type, corresponding to the request type.
    pub r#type: u16,
    /// Number of body bytes on the wire.
    pub zip_length: u16,
    /// Expected number of uncompressed body bytes.
    pub raw_length: u16,
    /// Uncompressed response payload.
    pub data: Vec<u8>,
}

impl Response {
    /// Decode exactly one complete response, rejecting trailing or missing bytes.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        decode(bytes)
    }

    /// Read and decode one response without consuming bytes from the next frame.
    pub fn read_from<R: Read + ?Sized>(reader: &mut R) -> Result<Self> {
        Self::decode(&read_from(reader)?)
    }
}

/// Encode a request with a 12-byte header and two identical payload lengths.
///
/// The lengths include the two-byte request type, but not the preceding header.
pub fn encode(frame: &Frame) -> Result<Vec<u8>> {
    let length = match frame.declared_length {
        Some(length) => length,
        None => frame
            .data
            .len()
            .checked_add(2)
            .and_then(|length| u16::try_from(length).ok())
            .ok_or_else(|| {
                Error::InvalidData("request payload exceeds the u16 wire length".into())
            })?,
    };

    let mut bytes = Vec::with_capacity(FRAME_HEADER_LENGTH + frame.data.len());
    bytes.push(if frame.prefix == 0 {
        PREFIX
    } else {
        frame.prefix
    });
    bytes.extend_from_slice(&frame.msg_id.to_le_bytes());
    bytes.push(frame.control);
    bytes.extend_from_slice(&length.to_le_bytes());
    bytes.extend_from_slice(&length.to_le_bytes());
    bytes.extend_from_slice(&frame.r#type.to_le_bytes());
    bytes.extend_from_slice(&frame.data);
    Ok(bytes)
}

/// Decode one response and, when the two body lengths differ, decompress zlib.
///
/// The wire size must match exactly. Decompression is limited to the advertised
/// raw length plus one byte, allowing overlong output to be detected without
/// allocating for an unbounded compressed stream.
pub fn decode(bytes: &[u8]) -> Result<Response> {
    if bytes.len() < RESPONSE_HEADER_LENGTH {
        return Err(Error::InvalidData(format!(
            "response header is truncated: expected {RESPONSE_HEADER_LENGTH} bytes, got {}",
            bytes.len()
        )));
    }
    if bytes.len() > MAX_FRAME_LENGTH {
        return Err(Error::InvalidData(
            "response exceeds the frame size limit".into(),
        ));
    }

    let prefix = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    if prefix != RESPONSE_PREFIX {
        return Err(Error::InvalidData(format!(
            "invalid response prefix: {prefix:#010x}"
        )));
    }

    let zip_length = u16::from_le_bytes([bytes[12], bytes[13]]);
    let raw_length = u16::from_le_bytes([bytes[14], bytes[15]]);
    let expected_length = checked_response_length(zip_length, raw_length)?;
    if bytes.len() != expected_length {
        return Err(Error::InvalidData(format!(
            "response wire length mismatch: expected {expected_length}, got {}",
            bytes.len()
        )));
    }

    let body = &bytes[RESPONSE_HEADER_LENGTH..];
    let data = if zip_length == raw_length {
        body.to_vec()
    } else {
        let decoder = ZlibDecoder::new(body);
        let mut limited = decoder.take(u64::from(raw_length) + 1);
        let mut data = Vec::with_capacity(usize::from(raw_length));
        limited
            .read_to_end(&mut data)
            .map_err(|error| Error::InvalidData(format!("invalid zlib response body: {error}")))?;
        data
    };
    if data.len() != usize::from(raw_length) {
        return Err(Error::InvalidData(format!(
            "response raw length mismatch: expected {raw_length}, got {}",
            data.len()
        )));
    }

    Ok(Response {
        prefix,
        control: bytes[4],
        msg_id: u32::from_le_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]),
        unknown: bytes[9],
        r#type: u16::from_le_bytes([bytes[10], bytes[11]]),
        zip_length,
        raw_length,
        data,
    })
}

/// Scan for the response marker and read exactly one raw wire frame.
///
/// Unlike an aligned four-byte scan, the sliding window finds a marker after any
/// amount of leading noise. No internal buffering or speculative reads consume
/// subsequent frames. Callers may pass a long-lived `std::io::BufReader` for
/// efficiency. EOF and truncated reads retain their original I/O error kinds.
/// Use [`Response::read_from`] to additionally validate and decompress the body.
pub fn read_from<R: Read + ?Sized>(reader: &mut R) -> Result<Vec<u8>> {
    let mut header = [0u8; RESPONSE_HEADER_LENGTH];
    reader.read_exact(&mut header[..4])?;
    while header[..4] != RESPONSE_MARKER {
        header.copy_within(1..4, 0);
        reader.read_exact(&mut header[3..4])?;
    }
    reader.read_exact(&mut header[4..])?;

    let zip_length = u16::from_le_bytes([header[12], header[13]]);
    let raw_length = u16::from_le_bytes([header[14], header[15]]);
    let length = checked_response_length(zip_length, raw_length)?;
    let mut bytes = vec![0u8; length];
    bytes[..RESPONSE_HEADER_LENGTH].copy_from_slice(&header);
    reader.read_exact(&mut bytes[RESPONSE_HEADER_LENGTH..])?;
    Ok(bytes)
}

fn checked_response_length(zip_length: u16, raw_length: u16) -> Result<usize> {
    let wire_length = RESPONSE_HEADER_LENGTH + usize::from(zip_length);
    let decoded_length = RESPONSE_HEADER_LENGTH + usize::from(raw_length);
    if wire_length > MAX_FRAME_LENGTH || decoded_length > MAX_FRAME_LENGTH {
        return Err(Error::InvalidData(
            "response exceeds the frame size limit".into(),
        ));
    }
    Ok(wire_length)
}
