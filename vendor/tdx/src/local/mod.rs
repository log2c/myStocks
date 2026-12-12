//! Readers and byte encoders for TDX `.day`, `.lc1`, and `.lc5` files.
//!
//! Records are 32 little-endian bytes. Readers process complete records and
//! deliberately ignore a trailing 1–31 bytes, matching the Go implementation.
//! Timestamps are interpreted in UTC+08:00, independent of the host timezone;
//! writers also convert timestamps to that offset before selecting the date.
//! Writers return bytes only and never create or modify files. Non-finite or
//! unrepresentable float32 monetary fields return `Error::InvalidData` rather
//! than relying on Go's implementation-dependent float-to-integer overflow.

use std::{fs, path::Path};

use chrono::{DateTime, Datelike, Duration, FixedOffset, TimeZone, Timelike};

use crate::types::{is_index as classify_index, market_timezone as china_offset, Kline, Price};
use crate::{Error, Result};

const RECORD_LEN: usize = 32;
const TAIL_MINUTE: u16 = 898;

/// Read daily bars from `<dir>/vipdoc/<market>/lday/<code>.day`.
///
/// `dir` is the TDX installation directory, and `code` must have an explicit
/// `sh`, `sz`, or `bj` prefix followed by six ASCII digits (case-insensitive).
pub fn read_day(dir: impl AsRef<Path>, code: &str) -> Result<Vec<Kline>> {
    let (code, bytes) = read_local(dir.as_ref(), code, "lday", "day")?;
    read_day_bytes(&code, &bytes)
}

/// Read one-minute bars from `<dir>/vipdoc/<market>/minline/<code>.lc1`.
///
/// Zero-amount, zero-volume records at or after 14:58 are omitted. Incomplete
/// trailing records are ignored, as in [`read_day_bytes`].
pub fn read_minute1(dir: impl AsRef<Path>, code: &str) -> Result<Vec<Kline>> {
    let (code, bytes) = read_local(dir.as_ref(), code, "minline", "lc1")?;
    read_minute1_bytes(&code, &bytes)
}

/// Read five-minute bars from `<dir>/vipdoc/<market>/fzline/<code>.lc5`.
///
/// No placeholder filtering is applied, including to zero-volume records.
pub fn read_minute5(dir: impl AsRef<Path>, code: &str) -> Result<Vec<Kline>> {
    let (code, bytes) = read_local(dir.as_ref(), code, "fzline", "lc5")?;
    read_minute5_bytes(&code, &bytes)
}

/// Decode complete 32-byte daily records, ignoring any partial final record.
///
/// OHLC fields are integer hundredths of a yuan, converted to internal
/// thousandths. Amount is float32 yuan, rounded to the nearest thousandth;
/// stock volume is shares divided by 100 (truncated), index volume is lots.
/// Reserved bytes are ignored. Like Go's `time.Date`, calendar components are
/// normalized; dates outside chrono's supported range return `InvalidData`.
pub fn read_day_bytes(code: &str, bytes: &[u8]) -> Result<Vec<Kline>> {
    let code = validate_code(code)?;
    let index = classify_index(&code);
    let mut bars = Vec::with_capacity(bytes.len() / RECORD_LEN);
    for record in bytes.chunks_exact(RECORD_LEN) {
        let date = get_u32(record, 0);
        let time = local_time((date / 10000) as i32, date / 100 % 100, date % 100, 0)?;
        bars.push(bar(
            time,
            [4, 8, 12, 16].map(|offset| Price(i64::from(get_u32(record, offset)) * 10)),
            amount_price(get_f32(record, 20))?,
            from_file_volume(get_u32(record, 24), index),
        ));
    }
    Ok(bars)
}

/// Decode one-minute records, skipping only tail placeholders.
///
/// A placeholder has encoded minute >= 898, float32 amount == 0, and decoded
/// volume == 0. The volume comparison is after shares-to-lots truncation,
/// matching Go. Earlier zero-amount/zero-volume minutes are retained.
/// Float32 OHLC yuan is truncated to thousandths, not rounded; amount is
/// rounded. Any partial final record is ignored.
pub fn read_minute1_bytes(code: &str, bytes: &[u8]) -> Result<Vec<Kline>> {
    read_minute_bytes(code, bytes, true)
}

/// Decode five-minute records without filtering placeholders or zero trades.
///
/// Numeric conversion and partial-tail behavior match [`read_minute1_bytes`].
pub fn read_minute5_bytes(code: &str, bytes: &[u8]) -> Result<Vec<Kline>> {
    read_minute_bytes(code, bytes, false)
}

/// Encode daily bars to 32-byte records without writing to disk.
///
/// Prices truncate from thousandths to hundredths. Stock lots are multiplied
/// by 100 to store shares; indexes store lots unchanged. Integer narrowing
/// retains low bits, matching Go casts. Reserved bytes are zero.
pub fn write_day(code: &str, bars: &[Kline]) -> Result<Vec<u8>> {
    let code = validate_code(code)?;
    let index = classify_index(&code);
    let mut bytes = Vec::with_capacity(bars.len() * RECORD_LEN);
    for bar in bars {
        bytes.extend_from_slice(&encode_day(bar, index));
    }
    Ok(bytes)
}

/// Encode one-minute bars, adding a 14:59 placeholder when needed.
///
/// Contiguous records of the same UTC+08:00 date form a day. Unless that day
/// already contains a minute >= 898 with zero amount and volume, a placeholder
/// is inserted immediately before its final input record (even for a partial
/// day). All four placeholder prices equal that final record's close. Input
/// records are neither sorted nor removed.
pub fn write_minute1(code: &str, bars: &[Kline]) -> Result<Vec<u8>> {
    write_minute(code, bars, true)
}

/// Encode five-minute bars unchanged, without inserting placeholders.
pub fn write_minute5(code: &str, bars: &[Kline]) -> Result<Vec<u8>> {
    write_minute(code, bars, false)
}

fn validate_code(code: &str) -> Result<String> {
    let code = code.to_ascii_lowercase();
    if code.len() != 8
        || !(code.starts_with("sh") || code.starts_with("sz") || code.starts_with("bj"))
        || !code.as_bytes()[2..].iter().all(u8::is_ascii_digit)
    {
        return Err(Error::InvalidCode(code));
    }
    Ok(code)
}

fn read_local(dir: &Path, code: &str, folder: &str, extension: &str) -> Result<(String, Vec<u8>)> {
    let code = validate_code(code)?;
    let path = dir
        .join("vipdoc")
        .join(&code[..2])
        .join(folder)
        .join(format!("{code}.{extension}"));
    let bytes = fs::read(&path).map_err(|error| {
        Error::Io(std::io::Error::new(
            error.kind(),
            format!("failed to read local TDX file {}: {error}", path.display()),
        ))
    })?;
    Ok((code, bytes))
}

fn local_time(year: i32, month: u32, day: u32, minute: u16) -> Result<DateTime<FixedOffset>> {
    // Go time.Date normalizes month/day/time overflow rather than rejecting it.
    let zero_month = i64::from(month) - 1;
    let normalized_year = i64::from(year) + zero_month.div_euclid(12);
    let normalized_month = (zero_month.rem_euclid(12) + 1) as u32;
    let error = || {
        Error::InvalidData(format!(
            "local-file date out of range: {year}-{month}-{day}, minute {minute}"
        ))
    };
    let normalized_year = i32::try_from(normalized_year).map_err(|_| error())?;
    let first = china_offset()
        .with_ymd_and_hms(normalized_year, normalized_month, 1, 0, 0, 0)
        .single()
        .ok_or_else(error)?;
    first
        .checked_add_signed(Duration::days(i64::from(day) - 1))
        .and_then(|time| time.checked_add_signed(Duration::minutes(i64::from(minute))))
        .ok_or_else(error)
}

fn bar(time: DateTime<FixedOffset>, prices: [Price; 4], amount: Price, volume: i64) -> Kline {
    let [open, high, low, close] = prices;
    Kline {
        time,
        open,
        high,
        low,
        close,
        last: Price(0),
        amount,
        volume,
        order: 0,
    }
}

fn read_minute_bytes(code: &str, bytes: &[u8], skip_tail: bool) -> Result<Vec<Kline>> {
    let code = validate_code(code)?;
    let index = classify_index(&code);
    let mut bars = Vec::with_capacity(bytes.len() / RECORD_LEN);
    for record in bytes.chunks_exact(RECORD_LEN) {
        let date = get_u16(record, 0);
        let minute = get_u16(record, 2);
        let amount = get_f32(record, 20);
        let volume = from_file_volume(get_u32(record, 24), index);
        if skip_tail && minute >= TAIL_MINUTE && amount == 0.0 && volume == 0 {
            continue;
        }
        let time = local_time(
            i32::from(date / 2048) + 2004,
            u32::from(date % 2048 / 100),
            u32::from(date % 2048 % 100),
            minute,
        )?;
        let prices = [
            Price::try_from_yuan(f64::from(get_f32(record, 4)))?,
            Price::try_from_yuan(f64::from(get_f32(record, 8)))?,
            Price::try_from_yuan(f64::from(get_f32(record, 12)))?,
            Price::try_from_yuan(f64::from(get_f32(record, 16)))?,
        ];
        bars.push(bar(time, prices, amount_price(amount)?, volume));
    }
    Ok(bars)
}

fn amount_price(yuan: f32) -> Result<Price> {
    let scaled = (f64::from(yuan) * 1000.0).round();
    if !scaled.is_finite() || scaled < i64::MIN as f64 || scaled >= -(i64::MIN as f64) {
        return Err(Error::InvalidData(format!(
            "local-file amount out of range: {yuan}"
        )));
    }
    Ok(Price(scaled as i64))
}

fn from_file_volume(volume: u32, index: bool) -> i64 {
    if index {
        i64::from(volume)
    } else {
        i64::from(volume) / 100
    }
}

fn to_file_volume(volume: i64, index: bool) -> u32 {
    if index {
        volume as u32
    } else {
        volume.wrapping_mul(100) as u32
    }
}

fn encode_day(bar: &Kline, index: bool) -> [u8; RECORD_LEN] {
    let mut record = [0; RECORD_LEN];
    let time = bar.time.with_timezone(&china_offset());
    let date =
        i64::from(time.year()) * 10000 + i64::from(time.month()) * 100 + i64::from(time.day());
    put_u32(&mut record, 0, date as u32);
    for (offset, price) in [(4, bar.open), (8, bar.high), (12, bar.low), (16, bar.close)] {
        put_u32(&mut record, offset, (price.0 / 10) as u32);
    }
    put_f32(&mut record, 20, (bar.amount.0 as f64 / 1000.0) as f32);
    put_u32(&mut record, 24, to_file_volume(bar.volume, index));
    record
}

fn write_minute(code: &str, bars: &[Kline], placeholder: bool) -> Result<Vec<u8>> {
    let code = validate_code(code)?;
    let index = classify_index(&code);
    let mut bytes = Vec::with_capacity(bars.len() * RECORD_LEN);
    let mut start = 0;
    while start < bars.len() {
        let date = bars[start].time.with_timezone(&china_offset()).date_naive();
        let mut end = start + 1;
        while end < bars.len() && bars[end].time.with_timezone(&china_offset()).date_naive() == date
        {
            end += 1;
        }
        let day = &bars[start..end];
        let needs_placeholder = placeholder
            && !day.iter().any(|bar| {
                let time = bar.time.with_timezone(&china_offset());
                time.hour() * 60 + time.minute() >= u32::from(TAIL_MINUTE)
                    && bar.amount.0 == 0
                    && bar.volume == 0
            });
        for (position, bar) in day.iter().enumerate() {
            if needs_placeholder && position == day.len() - 1 {
                bytes.extend_from_slice(&encode_minute(bar, index, true));
            }
            bytes.extend_from_slice(&encode_minute(bar, index, false));
        }
        start = end;
    }
    Ok(bytes)
}

fn encode_minute(bar: &Kline, index: bool, placeholder: bool) -> [u8; RECORD_LEN] {
    let mut record = [0; RECORD_LEN];
    let time = bar.time.with_timezone(&china_offset());
    let date = (i64::from(time.year()) - 2004) * 2048
        + i64::from(time.month()) * 100
        + i64::from(time.day());
    put_u16(&mut record, 0, date as u16);
    let minute = if placeholder {
        899
    } else {
        (time.hour() * 60 + time.minute()) as u16
    };
    put_u16(&mut record, 2, minute);
    let prices = if placeholder {
        [bar.close; 4]
    } else {
        [bar.open, bar.high, bar.low, bar.close]
    };
    for (offset, price) in [4, 8, 12, 16].into_iter().zip(prices) {
        put_f32(&mut record, offset, (price.0 as f64 / 1000.0) as f32);
    }
    if !placeholder {
        put_f32(&mut record, 20, (bar.amount.0 as f64 / 1000.0) as f32);
        put_u32(&mut record, 24, to_file_volume(bar.volume, index));
    }
    record
}

fn get_u16(record: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([record[offset], record[offset + 1]])
}

fn get_u32(record: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        record[offset],
        record[offset + 1],
        record[offset + 2],
        record[offset + 3],
    ])
}

fn get_f32(record: &[u8], offset: usize) -> f32 {
    f32::from_bits(get_u32(record, offset))
}

fn put_u16(record: &mut [u8], offset: usize, value: u16) {
    record[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(record: &mut [u8], offset: usize, value: u32) {
    record[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_f32(record: &mut [u8], offset: usize, value: f32) {
    put_u32(record, offset, value.to_bits());
}

#[cfg(test)]
mod tests {
    use super::*;

    // Independent fixtures: built from the file-format fields, never via the
    // production encoders. Deliberately set nonzero reserved bytes.
    fn day_fixture(volume: u32) -> Vec<u8> {
        let fields = [
            20261211_u32,
            1234,
            1250,
            1200,
            1245,
            12345.625_f32.to_bits(),
            volume,
            0xdeadbeef,
        ];
        fields.into_iter().flat_map(u32::to_le_bytes).collect()
    }

    fn minute_fixture(minute: u16, amount: f32, volume: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&((2026_u16 - 2004) * 2048 + 1211).to_le_bytes());
        bytes.extend_from_slice(&minute.to_le_bytes());
        for value in [11.2_f32, 11.3, 11.1, 11.25, amount] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&volume.to_le_bytes());
        bytes.extend_from_slice(&0xdeadbeef_u32.to_le_bytes());
        bytes
    }

    fn sample(day: u32, minute: u32) -> Kline {
        bar(
            china_offset()
                .with_ymd_and_hms(2026, 12, day, minute / 60, minute % 60, 0)
                .single()
                .unwrap(),
            [Price(11200), Price(11300), Price(11100), Price(11250)],
            Price(12345625),
            123,
        )
    }

    #[test]
    fn daily_fixture_prices_amount_and_stock_volume() {
        let bars = read_day_bytes("SZ000001", &day_fixture(12345)).unwrap();
        assert_eq!(bars.len(), 1);
        let bar = &bars[0];
        assert_eq!(
            [bar.open.0, bar.high.0, bar.low.0, bar.close.0],
            [12340, 12500, 12000, 12450]
        );
        assert_eq!(bar.amount.0, 12345625);
        assert_eq!(bar.volume, 123);
        assert_eq!(bar.time.to_rfc3339(), "2026-12-11T00:00:00+08:00");
        assert_eq!(bar.last.0, 0);
        assert_eq!(bar.order, 0);
    }

    #[test]
    fn index_classification_and_volume_match_go() {
        for code in [
            "sh000001", "sh999999", "sh880741", "sh881001", "sz399001", "bj899050",
        ] {
            assert_eq!(
                read_day_bytes(code, &day_fixture(12345)).unwrap()[0].volume,
                12345,
                "{code}"
            );
            assert_eq!(
                read_minute5_bytes(code, &minute_fixture(575, 1.0, 12345)).unwrap()[0].volume,
                12345,
                "{code}"
            );
            assert_eq!(
                get_u32(&write_day(code, &[sample(11, 900)]).unwrap(), 24),
                123,
                "{code}"
            );
            assert_eq!(
                get_u32(&write_minute5(code, &[sample(11, 900)]).unwrap(), 24),
                123,
                "{code}"
            );
        }
        for code in ["sz000001", "sh600000", "bj920001", "sz880741"] {
            assert_eq!(
                read_day_bytes(code, &day_fixture(12345)).unwrap()[0].volume,
                123,
                "{code}"
            );
            assert_eq!(
                get_u32(&write_day(code, &[sample(11, 900)]).unwrap(), 24),
                12300,
                "{code}"
            );
        }
    }

    #[test]
    fn minute_float_prices_truncate_but_amount_rounds() {
        let bars = read_minute5_bytes("sz000001", &minute_fixture(571, 0.0006, 12345)).unwrap();
        assert_eq!(
            [
                bars[0].open.0,
                bars[0].high.0,
                bars[0].low.0,
                bars[0].close.0
            ],
            [11199, 11300, 11100, 11250]
        );
        assert_eq!(bars[0].amount.0, 1);
        assert_eq!(bars[0].volume, 123);
        assert_eq!(bars[0].time.to_rfc3339(), "2026-12-11T09:31:00+08:00");
    }

    #[test]
    fn partial_final_records_are_ignored_in_all_formats() {
        for tail in 0..RECORD_LEN {
            let mut daily = day_fixture(100);
            daily.extend(std::iter::repeat(0xff).take(tail));
            assert_eq!(read_day_bytes("sz000001", &daily).unwrap().len(), 1);
            let mut minute = minute_fixture(571, 1.0, 100);
            minute.extend(std::iter::repeat(0xff).take(tail));
            assert_eq!(read_minute1_bytes("sz000001", &minute).unwrap().len(), 1);
            assert_eq!(read_minute5_bytes("sz000001", &minute).unwrap().len(), 1);
            assert!(read_day_bytes("sz000001", &daily[..tail])
                .unwrap()
                .is_empty());
        }
    }

    #[test]
    fn lc1_filters_only_tail_placeholders_after_volume_conversion() {
        let mut bytes = Vec::new();
        for (minute, amount, volume) in [
            (571, 1.0, 100),
            (897, 0.0, 0),
            (898, 0.0, 0),
            (899, 0.0, 99),
            (900, 1.0, 100),
            (901, 0.0, 100),
        ] {
            bytes.extend(minute_fixture(minute, amount, volume));
        }
        let stock = read_minute1_bytes("sz000001", &bytes).unwrap();
        assert_eq!(
            stock
                .iter()
                .map(|bar| bar.time.hour() * 60 + bar.time.minute())
                .collect::<Vec<_>>(),
            [571, 897, 900, 901]
        );
        assert_eq!(read_minute1_bytes("sh000001", &bytes).unwrap().len(), 5);
        assert_eq!(read_minute5_bytes("sz000001", &bytes).unwrap().len(), 6);
    }

    #[test]
    fn writer_daily_layout_and_integer_truncation() {
        let mut bar = sample(11, 900);
        bar.open = Price(12349);
        let bytes = write_day("sz000001", &[bar]).unwrap();
        assert_eq!(bytes.len(), 32);
        assert_eq!(get_u32(&bytes, 0), 20261211);
        assert_eq!(get_u32(&bytes, 4), 1234);
        assert_eq!(get_f32(&bytes, 20), 12345.625);
        assert_eq!(get_u32(&bytes, 24), 12300);
        assert_eq!(&bytes[28..], &[0, 0, 0, 0]);
    }

    #[test]
    fn lc1_writer_adds_close_price_placeholder_before_each_daily_last_record() {
        let bars = [
            sample(10, 571),
            sample(10, 900),
            sample(11, 571),
            sample(11, 900),
        ];
        let bytes = write_minute1("sz000001", &bars).unwrap();
        assert_eq!(bytes.len(), 6 * RECORD_LEN);
        for record in [1, 4] {
            let placeholder = &bytes[record * RECORD_LEN..(record + 1) * RECORD_LEN];
            assert_eq!(get_u16(placeholder, 2), 899);
            for offset in [4, 8, 12, 16] {
                assert_eq!(get_f32(placeholder, offset), 11.25);
            }
            assert_eq!(get_u32(placeholder, 20), 0);
            assert_eq!(get_u32(placeholder, 24), 0);
        }
        assert_eq!(get_u16(&bytes[2 * RECORD_LEN..], 2), 900);
        assert_eq!(read_minute1_bytes("sz000001", &bytes).unwrap().len(), 4);
        assert_eq!(
            write_minute5("sz000001", &bars).unwrap().len(),
            4 * RECORD_LEN
        );
    }

    #[test]
    fn lc1_writer_keeps_existing_tail_but_not_intraday_zero_as_placeholder() {
        for minute in [898, 899, 900] {
            let mut zero = sample(11, minute);
            zero.amount = Price(0);
            zero.volume = 0;
            let bars = [sample(11, 571), zero, sample(11, 901)];
            assert_eq!(
                write_minute1("sz000001", &bars).unwrap().len(),
                3 * RECORD_LEN
            );
        }
        let mut zero = sample(11, 600);
        zero.amount = Price(0);
        zero.volume = 0;
        let bars = [zero, sample(11, 900)];
        assert_eq!(
            write_minute1("sz000001", &bars).unwrap().len(),
            3 * RECORD_LEN
        );
        assert_eq!(
            read_minute1_bytes("sz000001", &write_minute1("sz000001", &bars).unwrap())
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            write_minute1("sz000001", &[sample(11, 571)]).unwrap().len(),
            2 * RECORD_LEN
        );
    }

    #[test]
    fn normalized_calendar_components_match_go_time_date() {
        let mut bytes = day_fixture(0);
        bytes[..4].copy_from_slice(&20260230_u32.to_le_bytes());
        assert_eq!(
            read_day_bytes("sz000001", &bytes).unwrap()[0]
                .time
                .to_rfc3339(),
            "2026-03-02T00:00:00+08:00"
        );
        let bytes = minute_fixture(1441, 1.0, 100);
        assert_eq!(
            read_minute5_bytes("sz000001", &bytes).unwrap()[0]
                .time
                .to_rfc3339(),
            "2026-12-12T00:01:00+08:00"
        );
    }

    #[test]
    fn writer_uses_china_date_even_when_input_is_utc() {
        let mut bar = sample(11, 1);
        bar.time = bar.time.with_timezone(&FixedOffset::east_opt(0).unwrap());
        assert_eq!(bar.time.day(), 10);
        assert_eq!(
            get_u32(&write_day("sz000001", &[bar.clone()]).unwrap(), 0),
            20261211
        );
        let bytes = write_minute5("sz000001", &[bar]).unwrap();
        assert_eq!(get_u16(&bytes, 0), (2026 - 2004) * 2048 + 1211);
        assert_eq!(get_u16(&bytes, 2), 1);
    }

    #[test]
    fn integer_narrowing_matches_go_including_overflow() {
        let mut bar = sample(11, 900);
        bar.open = Price(-15);
        bar.volume = i64::MAX;
        let bytes = write_day("sz000001", &[bar]).unwrap();
        assert_eq!(get_u32(&bytes, 4), u32::MAX);
        assert_eq!(get_u32(&bytes, 24), (i64::MAX as u32).wrapping_mul(100));
    }

    #[test]
    fn path_readers_use_installation_layout_and_canonical_lowercase_codes() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("output/local-files")
            .join(format!("{}-{unique}", std::process::id()));
        for (folder, name, bytes) in [
            ("lday", "sz000001.day", day_fixture(12300)),
            ("minline", "sz000001.lc1", minute_fixture(571, 1.0, 12300)),
            ("fzline", "sz000001.lc5", minute_fixture(575, 1.0, 12300)),
        ] {
            let directory = root.join("vipdoc/sz").join(folder);
            fs::create_dir_all(&directory).unwrap();
            fs::write(directory.join(name), bytes).unwrap();
        }
        let daily = read_day(&root, "SZ000001").unwrap();
        let minute1 = read_minute1(&root, "SZ000001").unwrap();
        let minute5 = read_minute5(&root, "SZ000001").unwrap();
        assert_eq!(daily[0].volume, 123);
        assert_eq!(minute1[0].volume, 123);
        assert_eq!(minute5[0].volume, 123);
        match read_day(&root, "sh600000") {
            Err(Error::Io(error)) => {
                assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
                assert!(error.to_string().contains("sh600000.day"));
            }
            other => panic!("expected missing-file I/O error, got {other:?}"),
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn malformed_float_fields_return_errors_instead_of_saturating() {
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX] {
            let mut daily = day_fixture(100);
            daily[20..24].copy_from_slice(&value.to_le_bytes());
            assert!(matches!(
                read_day_bytes("sz000001", &daily),
                Err(Error::InvalidData(_))
            ));
            let mut minute = minute_fixture(571, 1.0, 100);
            minute[4..8].copy_from_slice(&value.to_le_bytes());
            assert!(matches!(
                read_minute5_bytes("sz000001", &minute),
                Err(Error::InvalidData(_))
            ));
            let minute = minute_fixture(571, value, 100);
            assert!(matches!(
                read_minute1_bytes("sz000001", &minute),
                Err(Error::InvalidData(_))
            ));
        }
    }

    #[test]
    fn invalid_codes_fail_even_for_empty_input_and_paths() {
        for code in [
            "",
            "000001",
            "hk000001",
            "sh12345",
            "sz00000x",
            "../00001",
            "sh000001/../../x",
            "sh零001",
        ] {
            assert!(matches!(
                read_day_bytes(code, &[]),
                Err(Error::InvalidCode(_))
            ));
            assert!(matches!(
                read_minute1_bytes(code, &[]),
                Err(Error::InvalidCode(_))
            ));
            assert!(matches!(
                read_minute5_bytes(code, &[]),
                Err(Error::InvalidCode(_))
            ));
            assert!(matches!(write_day(code, &[]), Err(Error::InvalidCode(_))));
            assert!(matches!(
                write_minute1(code, &[]),
                Err(Error::InvalidCode(_))
            ));
            assert!(matches!(
                write_minute5(code, &[]),
                Err(Error::InvalidCode(_))
            ));
            assert!(matches!(read_day("", code), Err(Error::InvalidCode(_))));
        }
        assert!(read_day_bytes("sh000001", &[]).unwrap().is_empty());
        assert!(write_minute1("sz000001", &[]).unwrap().is_empty());
    }
}
