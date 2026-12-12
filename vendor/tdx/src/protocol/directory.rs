//! Standard-market directory protocols: security count and paginated list.
//!
//! Ported from the Go `GetSecurityCount`/`GetSecurityList` models. Both carry a
//! legacy-length quirk (the header declares two bytes more than the payload);
//! the quirk is preserved because servers echo those lengths.

use crate::protocol::common::{f32_at, frame, gbk, u16_at, u32_at, STANDARD_PREFIX};
use crate::protocol::Frame;
use crate::Result;

/// Security-count request type.
pub const TYPE_COUNT: u16 = 0x044e;
/// Security-list request type.
pub const TYPE_LIST: u16 = 0x044d;

/// A standard-market security from a directory page.
///
/// Prices are in yuan; `volume_unit` is the vendor's own per-security volume
/// scale, which the caller must interpret per market.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SecurityEntry {
    /// Six-digit code.
    pub code: String,
    /// Volume scale reported for this security.
    pub volume_unit: u16,
    /// Price decimals, as sent on the wire (may be negative).
    pub decimal_point: i8,
    /// GBK name.
    pub name: String,
    /// Previous close in yuan.
    pub previous_close: f64,
    /// Undocumented float at offset 30 of the record.
    pub unknown_float: f32,
    /// Undocumented word at offset 33.
    pub unknown_a: u16,
    /// Undocumented word starting at the record's last two bytes.
    pub unknown_b: u16,
}

/// One page of a standard-market directory.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SecurityPage {
    /// Records returned by the server, which may be fewer than requested.
    pub list: Vec<SecurityEntry>,
}

/// Encodes a security-count request for `market` (`1` Shanghai, `0` Shenzhen).
pub fn frame_count(market: u8, date: u32) -> Result<Frame> {
    // Wire layout of live servers: market, a zero byte, the four-byte date word
    // and one flag byte. The header declares eight bytes regardless of that
    // seventh payload byte; the Go model stores the flag inside the length
    // instead, and a request that declares nine is answered with silence.
    let mut payload: Vec<u8> = Vec::with_capacity(7);
    payload.push(market);
    payload.push(0);
    payload.extend_from_slice(&date.to_le_bytes());
    payload.push(1);
    let mut frame = frame(STANDARD_PREFIX, 0x01, TYPE_COUNT, &payload)?;
    // The declared length covers the method word and six payload bytes.
    frame.declared_length = Some(8);
    Ok(frame)
}

/// Encodes a directory page request.
pub fn frame_list(market: u8, start: u32, count: u32) -> Result<Frame> {
    let mut payload = Vec::with_capacity(14);
    payload.extend_from_slice(&u16::from(market).to_le_bytes());
    payload.extend_from_slice(&start.to_le_bytes());
    payload.extend_from_slice(&count.to_le_bytes());
    payload.extend_from_slice(&0u32.to_le_bytes());
    let mut frame = frame(STANDARD_PREFIX, 0x01, TYPE_LIST, &payload)?;
    // Go declares sixteen bytes although the payload is fourteen.
    frame.declared_length = Some(16);
    Ok(frame)
}

/// Decodes the total security count for one market.
pub fn decode_count(data: &[u8]) -> Result<u16> {
    u16_at(data, 0)
}

/// Decodes a directory page.
///
/// Live servers return 37-byte records: six code bytes, a `u16` volume unit,
/// sixteen GBK name bytes, a `u32`, one decimal byte, a `f32` previous close
/// and three trailing bytes. The Go model's 40-byte stride does not match
/// those replies; a page of five rows is `2 + 5 * 37` bytes.
pub fn decode_list(data: &[u8]) -> Result<SecurityPage> {
    let count = usize::from(u16_at(data, 0)?);
    let mut list = Vec::with_capacity(count);
    for index in 0..count {
        let base = 2 + index * RECORD_LEN;
        if base + RECORD_LEN > data.len() {
            return Err(crate::Error::InvalidData(format!(
                "truncated security record {index}"
            )));
        }
        let record = &data[base..base + RECORD_LEN];
        list.push(SecurityEntry {
            code: String::from_utf8_lossy(&record[0..6]).into_owned(),
            volume_unit: u16_at(record, 6)?,
            name: gbk(&record[8..24]),
            unknown_float: f32::from_bits(u32_at(record, 24)?),
            decimal_point: u32_at(record, 28)?.to_le_bytes()[0] as i8,
            previous_close: f32_at(record, 29)?,
            unknown_a: u16_at(record, 33)?,
            // The record's last byte is the low half of this word; the high
            // half is padding and is left zero instead of read out of bounds.
            unknown_b: u16::from(record[RECORD_LEN - 1]),
        });
    }
    Ok(SecurityPage { list })
}

/// Wire size of one directory record.
pub const RECORD_LEN: usize = 37;

#[cfg(test)]
mod tests {
    use super::*;

    fn record(code: &str, name: &[u8], decimals: i8, previous_close: f32) -> Vec<u8> {
        let mut out = vec![0u8; RECORD_LEN];
        out[..6].copy_from_slice(code.as_bytes());
        out[6..8].copy_from_slice(&100u16.to_le_bytes());
        out[8..8 + name.len()].copy_from_slice(name);
        out[24..28].copy_from_slice(&1.5f32.to_le_bytes());
        out[28] = decimals as u8;
        out[29..33].copy_from_slice(&previous_close.to_le_bytes());
        // Bytes 33 and 35 are the two undocumented trailing words.
        out[33] = 7;
        out[RECORD_LEN - 1] = 8;
        out
    }

    #[test]
    fn count_and_list_decode_from_wire_bodies() {
        assert_eq!(decode_count(&3u16.to_le_bytes()).unwrap(), 3);

        let mut body = 1u16.to_le_bytes().to_vec();
        body.extend_from_slice(&record("000001", &[0xC6, 0xD6, 0xB7, 0xA2], 2, 9.75));
        let page = decode_list(&body).unwrap();
        assert_eq!(page.list.len(), 1);
        let entry = &page.list[0];
        assert_eq!(entry.code, "000001");
        assert_eq!(entry.name, "浦发");
        assert_eq!(entry.volume_unit, 100);
        assert_eq!(entry.decimal_point, 2);
        assert_eq!(entry.previous_close, 9.75);
        assert_eq!(entry.unknown_a, 7);
        assert_eq!(entry.unknown_b, 8);
    }

    #[test]
    fn truncated_or_overlong_counts_are_rejected() {
        let body = 2u16.to_le_bytes().to_vec();
        assert!(decode_list(&body).is_err());
        assert!(decode_count(&[]).is_err());
    }

    #[test]
    fn list_requests_use_the_standard_dialect() {
        let frame = frame_list(1, 1000, 1000).unwrap();
        assert_eq!(frame.prefix, STANDARD_PREFIX);
        assert_eq!(frame.r#type, TYPE_LIST);
        assert_eq!(frame.data.len(), 14);
        assert_eq!(frame_count(0, 20_261_212).unwrap().data.len(), 7);
    }
}
