//! Shared helpers for request bodies and bounded response readers.

use chrono::{NaiveDate, NaiveDateTime};
use encoding_rs::GBK;

use crate::{Error, Result};

/// Request prefix for standard quotation (TCP 7709).
pub const STANDARD_PREFIX: u8 = 0x0c;
/// Request prefix used by MAC (0x12xx), ExHq and report-file requests.
pub const EXTENDED_PREFIX: u8 = 0x01;

/// Decodes a NUL-terminated GBK field, dropping control characters.
///
/// Trailing U+FFFD produced by a truncated multi-byte sequence is removed, so a
/// fixed-width field never leaks half a character into a symbol or name.
pub fn gbk(text: &[u8]) -> String {
    let (decoded, _) = GBK.decode_without_bom_handling(text);
    let mut result = decoded.into_owned().replace('\0', "");
    while result.ends_with('\u{FFFD}') {
        result.pop();
    }
    result.trim_matches(char::is_control).to_string()
}

/// Returns a fixed-width byte array holding the ASCII code, zero padded.
pub fn code_fixed<const N: usize>(code: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let bytes = code.as_bytes();
    let len = bytes.len().min(N);
    out[..len].copy_from_slice(&bytes[..len]);
    out
}

/// Reads a little-endian `u16` and rejects a truncated buffer.
pub fn u16_at(data: &[u8], offset: usize) -> Result<u16> {
    let bytes = data
        .get(offset..offset + 2)
        .ok_or_else(|| truncated(offset, 2, data.len()))?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

/// Reads a little-endian `u32` and rejects a truncated buffer.
pub fn u32_at(data: &[u8], offset: usize) -> Result<u32> {
    let bytes = data
        .get(offset..offset + 4)
        .ok_or_else(|| truncated(offset, 4, data.len()))?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// Reads a little-endian `i32` and rejects a truncated buffer.
pub fn i32_at(data: &[u8], offset: usize) -> Result<i32> {
    Ok(u32_at(data, offset)? as i32)
}

/// Reads a little-endian `f32` and widens it, preserving the wire bits exactly.
pub fn f32_at(data: &[u8], offset: usize) -> Result<f64> {
    Ok(f64::from(f32::from_bits(u32_at(data, offset)?)))
}

/// Reads an unsigned varint of at most `bits` bits, used by the push stream.
pub fn varint(data: &[u8], offset: &mut usize) -> Result<u64> {
    let mut value = 0u64;
    let mut shift = 0u32;
    loop {
        let byte = *data
            .get(*offset)
            .ok_or_else(|| Error::InvalidData("truncated varint".into()))?;
        *offset += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
        if shift >= 64 {
            return Err(Error::InvalidData("varint is too long".into()));
        }
    }
}

/// Converts `YYYYMMDD` to a date.
pub fn parse_date(raw: u32) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt((raw / 10_000) as i32, raw / 100 % 100, raw % 100)
}

/// Converts a `YYYYMMDD` / `HHMMSS` pair to a naive market-local time.
pub fn parse_date_time(date: u32, clock: u32) -> Option<NaiveDateTime> {
    parse_date(date)?.and_hms_opt(clock / 10_000, clock / 100 % 100, clock % 100)
}

/// Builds a generic request layout: prefix/control/lengths/method + payload.
///
/// The declared length covers the two-byte method word, matching both the MAC
/// and ExHq dialects.
pub fn frame(prefix: u8, control: u8, method: u16, payload: &[u8]) -> Result<super::Frame> {
    Ok(super::Frame {
        msg_id: 0,
        control,
        r#type: method,
        data: payload.to_vec(),
        declared_length: None,
        prefix,
    })
}

fn truncated(offset: usize, want: usize, len: usize) -> Error {
    Error::InvalidData(format!(
        "truncated body: need {want} bytes at offset {offset}, body is {len} bytes"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gbk_drops_nul_padding_and_truncated_tails() {
        assert_eq!(gbk(b"600519\0\0"), "600519");
        // 0xC6 0xD6 is 浦; a lone lead byte at the end must not survive.
        assert_eq!(gbk(&[0xC6, 0xD6, 0xC6]), "浦");
        assert_eq!(gbk(b""), "");
    }

    #[test]
    fn truncated_reads_are_errors_not_panics() {
        assert!(u32_at(&[0, 1, 2], 0).is_err());
        assert!(f32_at(&[0, 1, 2], 1).is_err());
        let mut offset = 0;
        assert!(varint(&[0x80], &mut offset).is_err());
    }
}
