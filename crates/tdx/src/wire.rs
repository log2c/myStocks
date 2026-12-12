//! Framing for the dedicated 0x0547 push channel.
//!
//! Ordinary request/response traffic goes through `tdx` transports; this
//! module only keeps the incremental frame decoder and request encoder that the
//! push socket needs, because push replies arrive without a matching request.
use std::io::Read;

use flate2::read::ZlibDecoder;

use crate::{Error, Result};

pub const HELLO: u16 = 0x000d;
pub const PUSH: u16 = 0x0547;
pub const RESPONSE_HEADER_SIZE: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestStyle {
    Mac,
    Standard,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub style: RequestStyle,
    pub method: u16,
    pub payload: Vec<u8>,
}

impl Request {
    pub fn standard(method: u16, payload: Vec<u8>) -> Self {
        Self {
            style: RequestStyle::Standard,
            method,
            payload,
        }
    }

    pub fn encode(&self, sequence: u32) -> Result<Vec<u8>> {
        let length = self
            .payload
            .len()
            .checked_add(2)
            .and_then(|value| u16::try_from(value).ok())
            .ok_or_else(|| Error::InvalidRequest("request is too large".into()))?;
        let mut frame = Vec::with_capacity(self.payload.len() + 12);
        frame.push(if self.style == RequestStyle::Mac {
            0x01
        } else {
            0x0c
        });
        frame.extend_from_slice(
            &if self.style == RequestStyle::Mac {
                0
            } else {
                sequence
            }
            .to_le_bytes(),
        );
        frame.push(0x01);
        frame.extend_from_slice(&length.to_le_bytes());
        frame.extend_from_slice(&length.to_le_bytes());
        frame.extend_from_slice(&self.method.to_le_bytes());
        frame.extend_from_slice(&self.payload);
        Ok(frame)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseFrame {
    pub sequence: u32,
    pub method: u16,
    pub body: Vec<u8>,
}

/// Incremental assembly retains partial headers and bodies across refresh timers.
#[derive(Debug)]
pub struct FrameDecoder {
    buffer: Vec<u8>,
    max_response_bytes: usize,
}

impl FrameDecoder {
    pub fn new(max_response_bytes: usize) -> Self {
        Self {
            buffer: Vec::new(),
            max_response_bytes,
        }
    }

    pub fn feed(&mut self, data: &[u8]) -> Result<()> {
        if self.buffer.len().saturating_add(data.len())
            > self
                .max_response_bytes
                .saturating_mul(2)
                .saturating_add(65536)
        {
            return Err(Error::protocol(
                0,
                0,
                "pending frame buffer exceeds its bound",
            ));
        }
        self.buffer.extend_from_slice(data);
        Ok(())
    }

    pub fn next_frame(&mut self) -> Result<Option<ResponseFrame>> {
        if self.buffer.len() < RESPONSE_HEADER_SIZE {
            return Ok(None);
        }
        let header = &self.buffer[..RESPONSE_HEADER_SIZE];
        let sequence = u32::from_le_bytes(header[5..9].try_into().unwrap());
        let method = u16::from_le_bytes(header[10..12].try_into().unwrap());
        let compressed = u16::from_le_bytes(header[12..14].try_into().unwrap()) as usize;
        let uncompressed = u16::from_le_bytes(header[14..16].try_into().unwrap()) as usize;
        if compressed > self.max_response_bytes || uncompressed > self.max_response_bytes {
            return Err(Error::protocol(
                method,
                12,
                "response exceeds configured size bound",
            ));
        }
        let end = RESPONSE_HEADER_SIZE + compressed;
        if self.buffer.len() < end {
            return Ok(None);
        }
        let payload = &self.buffer[RESPONSE_HEADER_SIZE..end];
        let body = if compressed == uncompressed {
            payload.to_vec()
        } else {
            let mut decoder = ZlibDecoder::new(payload).take(self.max_response_bytes as u64 + 1);
            let mut output = Vec::with_capacity(uncompressed);
            decoder.read_to_end(&mut output).map_err(|_| {
                Error::protocol(method, RESPONSE_HEADER_SIZE, "invalid zlib response")
            })?;
            if output.len() > self.max_response_bytes || output.len() != uncompressed {
                return Err(Error::protocol(
                    method,
                    RESPONSE_HEADER_SIZE,
                    "decompressed length does not match header",
                ));
            }
            output
        };
        self.buffer.drain(..end);
        Ok(Some(ResponseFrame {
            sequence,
            method,
            body,
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::{Compression, write::ZlibEncoder};

    use super::*;

    fn frame(method: u16, body: &[u8], compress: bool) -> Vec<u8> {
        let payload = if compress {
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(body).unwrap();
            encoder.finish().unwrap()
        } else {
            body.to_vec()
        };
        let mut bytes = vec![0; 16];
        bytes[5..9].copy_from_slice(&7u32.to_le_bytes());
        bytes[10..12].copy_from_slice(&method.to_le_bytes());
        bytes[12..14].copy_from_slice(&(payload.len() as u16).to_le_bytes());
        bytes[14..16].copy_from_slice(&(body.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&payload);
        bytes
    }

    #[test]
    fn fragmented_compressed_and_coalesced_frames_are_reassembled() {
        let body = vec![0x51; 2500];
        for compressed in [false, true] {
            let wire = frame(PUSH, &body, compressed);
            for split in 0..wire.len() {
                let mut decoder = FrameDecoder::new(1024 * 1024);
                decoder.feed(&wire[..split]).unwrap();
                assert!(decoder.next_frame().unwrap().is_none());
                decoder.feed(&wire[split..]).unwrap();
                let row = decoder.next_frame().unwrap().unwrap();
                assert_eq!(row.body, body);
                assert_eq!(row.method, PUSH);
                assert_eq!(row.sequence, 7);
                assert!(decoder.next_frame().unwrap().is_none());
            }
            let mut both = wire.clone();
            both.extend_from_slice(&wire);
            let mut decoder = FrameDecoder::new(1024 * 1024);
            decoder.feed(&both).unwrap();
            assert!(decoder.next_frame().unwrap().is_some());
            assert!(decoder.next_frame().unwrap().is_some());
            assert!(decoder.next_frame().unwrap().is_none());
        }
    }

    #[test]
    fn oversized_declared_lengths_are_rejected() {
        let wire = frame(PUSH, &vec![0; 2500], true);
        let mut decoder = FrameDecoder::new(1024);
        decoder.feed(&wire).unwrap();
        assert!(decoder.next_frame().is_err());
    }
}
