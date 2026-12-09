#![allow(non_snake_case)]

use crate::error::{Error, Result};
use chrono::{Datelike, Duration as ChronoDuration, Local, NaiveDate, NaiveDateTime, NaiveTime};

/// Console-free, bounds-checked little-endian reader for TDX payloads.
///
/// Fixed-width reads return an error on truncation. Variable-length price reads
/// mirror the Go helper: they return `0` and do not advance when the payload is
/// truncated, because several protocols treat a missing optional tail that way.
#[derive(Debug, Clone)]
pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    #[inline]
    pub fn pos(&self) -> usize {
        self.pos
    }

    #[inline]
    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.remaining() == 0
    }

    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| Error::Decode("offset overflow".to_string()))?;
        if end > self.data.len() {
            return Err(Error::Decode(format!(
                "payload truncated: need {} bytes at {}, have {}",
                n,
                self.pos,
                self.remaining()
            )));
        }
        let out = &self.data[self.pos..end];
        self.pos = end;
        Ok(out)
    }

    pub fn skip(&mut self, n: usize) -> Result<()> {
        self.take(n).map(|_| ())
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub fn i8(&mut self) -> Result<i8> {
        Ok(self.u8()? as i8)
    }

    pub fn u16(&mut self) -> Result<u16> {
        let bytes = self.take(2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    pub fn i16(&mut self) -> Result<i16> {
        Ok(self.u16()? as i16)
    }

    pub fn u32(&mut self) -> Result<u32> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    pub fn i32(&mut self) -> Result<i32> {
        Ok(self.u32()? as i32)
    }

    pub fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_bits(self.u32()?))
    }

    /// Reads TDX's variable-length signed integer price encoding.
    ///
    /// Returns `0` without consuming input when the payload is exhausted, matching
    /// the Go `getprice` helper.
    pub fn price(&mut self) -> i64 {
        let Some(&first) = self.data.get(self.pos) else {
            return 0;
        };
        let sign = first & 0x40 != 0;
        let mut value = i64::from(first & 0x3f);
        let mut shift = 6u32;
        if first & 0x80 != 0 {
            loop {
                self.pos += 1;
                let Some(&byte) = self.data.get(self.pos) else {
                    return 0;
                };
                if shift >= 63 {
                    return 0;
                }
                value += i64::from(byte & 0x7f) << shift;
                shift += 7;
                if byte & 0x80 == 0 {
                    break;
                }
            }
        }
        self.pos += 1;
        if sign {
            -value
        } else {
            value
        }
    }

    /// Reads a variable-length price, returning `None` when the encoding is
    /// truncated instead of silently returning zero. Used by protocols that
    /// must reject truncated records.
    pub fn price_checked(&mut self) -> Option<i64> {
        let mut index = self.pos;
        loop {
            let byte = *self.data.get(index)?;
            if byte & 0x80 == 0 {
                break;
            }
            index += 1;
        }
        Some(self.price())
    }

    /// Reads a two-byte packed HH:MM value. Returns `(0, 0)` without advancing
    /// when fewer than two bytes remain, matching Go `gettime`.
    pub fn time_hm(&mut self) -> (u16, u16) {
        if self.remaining() < 2 {
            return (0, 0);
        }
        let total = u16::from_le_bytes([self.data[self.pos], self.data[self.pos + 1]]);
        self.pos += 2;
        (total / 60, total % 60)
    }
}

/// Decodes GBK to UTF-8, then removes NUL padding, a trailing replacement
/// character produced by a half-cut multi-byte char, and leading/trailing
/// control characters. Mirrors Go `proto.Utf8ToGbk`.
pub fn gbk_to_utf8(text: &[u8]) -> String {
    let (decoded, _) = encoding_rs::GBK.decode_without_bom_handling(text);
    let mut result = decoded.into_owned().replace('\0', "");
    while result.ends_with('\u{FFFD}') {
        result.pop();
    }
    result.trim_matches(|c: char| c.is_control()).to_string()
}

/// Decodes a variable-length unsigned-ish price delta used by some list formats.
///
/// Kept for parity with the Go helper of the same shape; callers that need the
/// signed form should use [`Reader::price`].
pub fn get_volume(val: u32) -> f64 {
    let ivol = val as i32;
    let logpoint = ivol >> 24;
    let hleax = (ivol >> 16) & 0xff;
    let lheax = (ivol >> 8) & 0xff;
    let lleax = ivol & 0xff;

    let dw_ecx = logpoint * 2 - 0x7f;
    let dw_edx = logpoint * 2 - 0x86;
    let dw_esi = logpoint * 2 - 0x8e;
    let dw_eax = logpoint * 2 - 0x96;

    let tmp_eax = dw_ecx.abs();
    let mut base = 2f64.powi(tmp_eax);
    if dw_ecx < 0 {
        base = 1.0 / base;
    }

    let middle = if hleax > 0x80 {
        2f64.powi(dw_edx) * 128.0 + f64::from(hleax & 0x7f) * 2f64.powi(dw_edx + 1)
    } else {
        2f64.powi(dw_edx) * f64::from(hleax)
    };

    let mut low1 = 2f64.powi(dw_esi) * f64::from(lheax);
    let mut low2 = 2f64.powi(dw_eax) * f64::from(lleax);
    if hleax & 0x80 != 0 {
        low1 *= 2.0;
        low2 *= 2.0;
    }
    base + middle + low1 + low2
}

fn days_in_month(year: i32, month: u32) -> Option<u32> {
    let first = NaiveDate::from_ymd_opt(year, month, 1)?;
    let next = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)?
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)?
    };
    Some((next - first).num_days() as u32)
}

/// Decodes a K-line date/time number for the given category.
///
/// Minute categories pack a bit-compressed date in the low 16 bits and total
/// minutes in the high 16 bits; day-and-higher categories pack `YYYYMMDD`.
/// Returns `None` for out-of-range years/months/days/times, mirroring Go.
pub fn decode_date_num(category: u16, num: u32) -> Option<NaiveDateTime> {
    let minute_category = category < 4 || category == 7 || category == 8;
    let is_second = category == 13;
    if is_second {
        return decode_second(num);
    }

    let (year, month, day, hour, minute) = if minute_category {
        let zip_data = num & 0xFFFF;
        let year = (zip_data >> 11) + 2004;
        let month = (zip_data % 2048) / 100;
        let day = (zip_data % 2048) % 100;
        let total_minutes = num >> 16;
        (
            year as i32,
            month,
            day,
            total_minutes / 60,
            total_minutes % 60,
        )
    } else {
        ((num / 10000) as i32, (num % 10000) / 100, num % 100, 15, 0)
    };

    if !(1992..=Local::now().year() + 1).contains(&year) {
        return None;
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    if hour > 23 || minute > 59 {
        return None;
    }
    if day > days_in_month(year, month)? {
        return None;
    }
    NaiveDate::from_ymd_opt(year, month, day)?.and_hms_opt(hour, minute, 0)
}

/// Builds a local wall-clock datetime with Go `time.Date`-style normalization
/// (out-of-range months/days roll over) rather than rejecting the input.
pub fn local_datetime_normalized(
    year: i32,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
) -> Option<NaiveDateTime> {
    let total_months = i64::from(year) * 12 + (month - 1);
    let normalized_year = total_months.div_euclid(12);
    let normalized_month = total_months.rem_euclid(12) as u32 + 1;
    let year = i32::try_from(normalized_year).ok()?;
    let base = NaiveDate::from_ymd_opt(year, normalized_month, 1)?;
    let date = base.checked_add_signed(ChronoDuration::days(day - 1))?;
    date.and_hms_opt(
        hour.rem_euclid(24) as u32,
        minute.rem_euclid(60) as u32,
        second.rem_euclid(60) as u32,
    )
}

/// Decodes seconds since the TDX epoch (2003-12-31 local midnight).
pub fn decode_second(num: u32) -> Option<NaiveDateTime> {
    let epoch = NaiveDate::from_ymd_opt(2003, 12, 31)?.and_hms_opt(0, 0, 0)?;
    Some(epoch + ChronoDuration::seconds(i64::from(num)))
}

/// Formats TDX's packed server time integer as `HH:MM:SS.mmm`.
pub fn format_server_time(raw: i64) -> String {
    if raw == 0 || raw == 100 {
        return "00:00:00.000".to_string();
    }
    let ts = raw;
    let minutes_field = (ts / 10000) % 100;
    if minutes_field < 60 {
        let hours = ts / 1_000_000;
        let minutes = minutes_field;
        let seconds_millis = (ts % 10000) as f64 * 60.0 / 10000.0;
        let seconds = seconds_millis as i64;
        let millis = ((seconds_millis - seconds as f64) * 1000.0) as i64;
        return format_time(hours, minutes, seconds, millis);
    }
    let total = (ts % 1_000_000) as f64 * 60.0 / 1_000_000.0;
    let hours = ts / 1_000_000;
    let minutes = (total / 60.0) as i64;
    let seconds_millis = total - (minutes * 60) as f64;
    let seconds = seconds_millis as i64;
    let millis = ((seconds_millis - seconds as f64) * 1000.0) as i64;
    format_time(hours, minutes, seconds, millis)
}

fn format_time(hours: i64, minutes: i64, seconds: i64, millis: i64) -> String {
    let time = NaiveTime::from_hms_milli_opt(
        hours.rem_euclid(24) as u32,
        minutes.rem_euclid(60) as u32,
        seconds.rem_euclid(60) as u32,
        millis.rem_euclid(1000) as u32,
    )
    .unwrap_or_else(|| NaiveTime::from_hms_opt(0, 0, 0).expect("valid"));
    time.format("%H:%M:%S%.3f").to_string()
}

/// Parses `YYYYMMDD` into a local date at midnight; returns `None` on invalid
/// or out-of-range values (Go returns an error).
pub fn parse_ymd(raw: u32) -> Option<NaiveDateTime> {
    let year = (raw / 10000) as i32;
    let month = (raw % 10000) / 100;
    let day = raw % 100;
    if !(1900..=2100).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    if day > days_in_month(year, month)? {
        return None;
    }
    NaiveDate::from_ymd_opt(year, month, day)?.and_hms_opt(0, 0, 0)
}

/// Returns today's local date packed as `YYYYMMDD`.
pub fn today_date() -> u32 {
    let now = Local::now().date_naive();
    now.year() as u32 * 10000 + now.month() * 100 + now.day()
}

/// Reads the packed date/time used by K-line and tick protocols.
///
/// Returns `(year, month, day, hour, minute)`; hour defaults to 15 for
/// day-and-higher categories. Truncated payloads yield an error.
pub fn read_datetime(reader: &mut Reader<'_>, category: u16) -> Result<(i32, u32, u32, u32, u32)> {
    if category < 4 || category == 7 || category == 8 {
        let zip_day = reader.u16()?;
        let total_minutes = reader.u16()?;
        Ok((
            i32::from((zip_day >> 11) + 2004),
            u32::from((zip_day % 2048) / 100),
            u32::from((zip_day % 2048) % 100),
            u32::from(total_minutes / 60),
            u32::from(total_minutes % 60),
        ))
    } else {
        let zip_day = reader.u32()?;
        Ok((
            (zip_day / 10000) as i32,
            (zip_day % 10000) / 100,
            zip_day % 100,
            15,
            0,
        ))
    }
}

/// Returns the price divisor used by minute/tick protocols for a stock code.
///
/// Go slices the code to two bytes without a length check; this returns the
/// default divisor for short codes instead of panicking.
pub fn base_unit(code: &str) -> f64 {
    match code.get(0..2) {
        Some("60" | "30" | "68" | "00" | "39") => 100.0,
        Some("51" | "56" | "58" | "15") => 1000.0,
        _ => 100.0,
    }
}

/// Go-compatible GBK helper alias.
pub fn Utf8ToGbk(data: &[u8]) -> String {
    gbk_to_utf8(data)
}

/// Reverses a byte slice.
pub fn Reverse(data: &[u8]) -> Vec<u8> {
    data.iter().rev().copied().collect()
}

/// Left-pads and decodes a big-endian u64 (Go `Uint64`).
pub fn Uint64(data: &[u8]) -> u64 {
    let mut buf = [0u8; 8];
    let start = 8usize.saturating_sub(data.len());
    buf[start..].copy_from_slice(&data[data.len().saturating_sub(8)..]);
    u64::from_be_bytes(buf)
}

/// Go-compatible `Uint32` helper.
pub fn Uint32(data: &[u8]) -> u32 {
    Uint64(data) as u32
}

/// Go-compatible `Uint16` helper.
pub fn Uint16(data: &[u8]) -> u16 {
    Uint64(data) as u16
}

/// Go-compatible `Int64` helper.
pub fn Int64(data: &[u8]) -> i64 {
    Uint64(data) as i64
}

/// Go-compatible `Int` helper.
pub fn Int(data: &[u8]) -> i64 {
    Int64(data)
}

/// Go-compatible `GetPrice` helper. Returns the remaining bytes and value.
pub fn GetPrice(data: &[u8]) -> (Vec<u8>, i64) {
    for index in 0..data.len() {
        if data[index] & 0x80 == 0 {
            let mut reader = Reader::new(&data[..=index]);
            let value = reader.price();
            return (data[index + 1..].to_vec(), value);
        }
    }
    (data.to_vec(), 0)
}

/// Go-compatible `GetTime` helper.
pub fn GetTime(data: [u8; 4], category: u16) -> Option<NaiveDateTime> {
    let num = Uint32(&data);
    if category < 4 || category == 7 || category == 8 {
        let year_month_day = Uint16(&data[..2]);
        let hour_minute = Uint16(&data[2..]);
        let year = i32::from((year_month_day >> 11) + 2004);
        let month = i64::from((year_month_day % 2048) / 100);
        let day = i64::from((year_month_day % 2048) % 100);
        let hour = i64::from(hour_minute / 60);
        let minute = i64::from(hour_minute % 60);
        return local_datetime_normalized(year, month, day, hour, minute, 0);
    }
    decode_date_num(category, num)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn price_roundtrip_vectors() {
        let vectors: &[(&[u8], i64)] = &[
            (&[0x05], 5),
            (&[0x45], -5),
            (&[0x85, 0x01], 0x45),
            (&[0xC5, 0x01], -0x45),
            (&[0xBF, 0x7F], (0x3f + (0x7f << 6))),
        ];
        for (bytes, expected) in vectors {
            let mut reader = Reader::new(bytes);
            assert_eq!(reader.price(), *expected, "bytes={bytes:?}");
        }
    }

    #[test]
    fn price_truncated_returns_zero() {
        let mut reader = Reader::new(&[0x80]);
        assert_eq!(reader.price(), 0);
        // Go advances one byte before detecting the truncated continuation.
        assert_eq!(reader.pos(), 1);
    }

    #[test]
    fn gbk_decoding_matches_go_cleanup() {
        // GBK for "浦发银行" plus NUL padding and a half-cut trailing byte.
        let bytes = [
            0xC6, 0xD6, 0xB7, 0xA2, 0xD2, 0xF8, 0xD0, 0xD0, 0x00, 0x00, 0xB0,
        ];
        let text = gbk_to_utf8(&bytes);
        assert_eq!(text, "浦发银行");
    }

    #[test]
    fn date_decoding() {
        // 2025-05-12 packed as YYYYMMDD for daily category.
        let dt = decode_date_num(4, 20250512).unwrap();
        assert_eq!(dt.format("%Y-%m-%d %H:%M").to_string(), "2025-05-12 15:00");

        // Minute category: bit-packed date + 570 minutes (09:30).
        let zip_day: u32 = ((2025 - 2004) << 11) | (5 * 100 + 12);
        let num = (570u32 << 16) | zip_day;
        let dt = decode_date_num(0, num).unwrap();
        assert_eq!(dt.format("%Y-%m-%d %H:%M").to_string(), "2025-05-12 09:30");

        assert!(decode_date_num(4, 19900101).is_none());
        assert!(decode_date_num(4, 20251301).is_none());
        assert!(decode_date_num(4, 20250230).is_none());
    }

    #[test]
    fn server_time_formatting() {
        assert_eq!(format_server_time(0), "00:00:00.000");
        assert_eq!(format_server_time(100), "00:00:00.000");
        // 09:30:00.000 packed as HHMMSSmmm-ish value used by the protocol.
        assert_eq!(format_server_time(9_300_000), "09:30:00.000");
    }

    #[test]
    fn ymd_validation() {
        assert_eq!(
            parse_ymd(20250512).unwrap().format("%Y-%m-%d").to_string(),
            "2025-05-12"
        );
        assert!(parse_ymd(0).is_none());
        assert!(parse_ymd(20250230).is_none());
    }

    #[test]
    fn base_units() {
        assert_eq!(base_unit("600000"), 100.0);
        assert_eq!(base_unit("510300"), 1000.0);
        assert_eq!(base_unit("159915"), 1000.0);
        assert_eq!(base_unit(""), 100.0);
        assert_eq!(base_unit("6"), 100.0);
    }
}
