//! Bounded, in-memory decoding of the report ZIP used for Beijing code lists.
//!
//! Mirrors Go's `GetZHBFiles` and `ParseTdxBjMore`, without transport or disk I/O.
//! Only ZIP extraction requires the optional `zip` dependency; gate this module
//! with the crate's `zhb` feature. No other report formats are parsed here.

#![cfg(feature = "zhb")]

use std::{
    borrow::Cow,
    collections::BTreeMap,
    io::{Cursor, Read},
};

use crate::{Error, Result};

/// Report archive containing the Beijing security list.
pub const REPORT_ZHB: &str = "zhb.zip";
/// Beijing code/name/market configuration within [`REPORT_ZHB`].
pub const FILE_TDXBJMORE: &str = "tdxbjmore.cfg";
/// Maximum compressed ZIP input size (64 MiB).
pub const MAX_ZHB_ZIP_SIZE: usize = 64 * 1024 * 1024;
/// Maximum uncompressed size of any one file (32 MiB).
pub const MAX_ZHB_FILE_SIZE: usize = 32 * 1024 * 1024;
/// Maximum combined uncompressed file size (128 MiB).
pub const MAX_ZHB_TOTAL_SIZE: usize = 128 * 1024 * 1024;
/// Maximum number of ZIP entries, including directories.
pub const MAX_ZHB_ENTRIES: usize = 4096;

/// Minimal security record from `tdxbjmore.cfg`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Security {
    /// Six ASCII digits, retaining leading zeroes and without an exchange prefix.
    pub code: String,
    /// Decoded security name.
    pub name: String,
    /// Original market byte (0 = Shenzhen, 1 = Shanghai, 2 = Beijing).
    pub market: u8,
}

/// Extracts report ZIP files into a deterministic filename-to-bytes map.
///
/// No paths are opened or written. Directory entries are omitted. Names must
/// be UTF-8 relative paths without traversal, backslashes, colons, or controls;
/// paths are preserved rather than flattened. Unsupported/encrypted entries,
/// malformed headers, corrupt data/CRC, unsafe names and size-limit violations
/// return an error rather than a partial result. Non-regular Unix entries are
/// rejected. File contents remain raw bytes (and may, for example, be GBK).
///
/// Both declared and actually read sizes are bounded, independently of ZIP
/// metadata; extraction never reserves memory based on an untrusted file size.
pub fn extract_zhb_zip(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>> {
    extract_zip(bytes, MAX_ZHB_FILE_SIZE, MAX_ZHB_TOTAL_SIZE)
}

fn extract_zip(
    bytes: &[u8],
    max_file_size: usize,
    max_total_size: usize,
) -> Result<BTreeMap<String, Vec<u8>>> {
    if bytes.len() > MAX_ZHB_ZIP_SIZE {
        return Err(invalid("report ZIP exceeds compressed size limit"));
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|err| invalid(format!("invalid report ZIP: {err}")))?;
    if archive.len() > MAX_ZHB_ENTRIES {
        return Err(invalid("report ZIP exceeds entry count limit"));
    }

    let mut files = BTreeMap::new();
    let mut total = 0;
    for index in 0..archive.len() {
        let mut file = archive
            .by_index(index)
            .map_err(|err| invalid(format!("cannot open ZIP entry {index}: {err}")))?;
        // Do not use zip's potentially lossy/CP437-decoded filename as a key.
        let name = std::str::from_utf8(file.name_raw())
            .map_err(|_| invalid("ZIP entry name is not UTF-8"))?
            .to_owned();
        let path = name.strip_suffix('/').unwrap_or(&name);
        if path.is_empty()
            || name
                .chars()
                .any(|ch| ch.is_control() || matches!(ch, '\\' | ':'))
            || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(invalid("unsafe ZIP entry name"));
        }
        if file.is_dir() {
            if file.size() != 0 {
                return Err(invalid("ZIP directory contains file data"));
            }
            continue;
        }
        if let Some(mode) = file.unix_mode() {
            let kind = mode & 0o170000;
            if kind != 0 && kind != 0o100000 {
                return Err(invalid("ZIP entry is not a regular file"));
            }
        }
        // total is updated only after checking this same bound below.
        let limit = max_file_size.min(max_total_size - total);
        let declared_size = file.size();
        if declared_size > limit as u64 {
            return Err(invalid(
                "ZIP entry exceeds file or total extracted size limit",
            ));
        }
        let mut data = Vec::new();
        // One extra byte detects misleading size metadata without unbounded reads.
        (&mut file)
            .take(limit as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|err| invalid(format!("cannot read ZIP entry {index}: {err}")))?;
        if data.len() > limit {
            return Err(invalid(
                "ZIP entry exceeds file or total extracted size limit",
            ));
        }
        if data.len() as u64 != declared_size {
            return Err(invalid("ZIP entry size does not match its contents"));
        }
        total += data.len();
        if files.insert(name, data).is_some() {
            return Err(invalid("duplicate ZIP entry name"));
        }
    }
    Ok(files)
}

/// Parses `44|code|market|name|flag|` rows from UTF-8 or GBK configuration bytes.
///
/// UTF-8 (with an optional BOM) is preferred; non-UTF-8 input is decoded as GBK
/// without replacement characters. A UTF-8 BOM explicitly selects UTF-8, so
/// malformed BOM-marked text is never retried as GBK. Unmarked byte sequences
/// valid in both encodings necessarily use UTF-8. Invalid encoding, NUL bytes,
/// and input larger than [`MAX_ZHB_FILE_SIZE`] are errors.
///
/// Like the Go reference, blank/comment lines and malformed rows are skipped;
/// additionally a row needs a six-digit ASCII code, a nonempty name and a
/// decimal market fitting `u8`. Surrounding field whitespace is trimmed. Extra
/// columns are ignored; valid records retain source order, duplicate codes, and
/// their original market (it is not inferred from the code or forced to 2).
pub fn parse_tdxbjmore_cfg(bytes: &[u8]) -> Result<Vec<Security>> {
    if bytes.len() > MAX_ZHB_FILE_SIZE {
        return Err(invalid("Beijing config exceeds size limit"));
    }
    let text = decode_config(bytes)?;
    if text.contains('\0') {
        return Err(invalid("Beijing config contains NUL bytes"));
    }
    let mut securities = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split('|');
        let _tag = fields.next();
        let (Some(code), Some(market), Some(name)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let (code, market, name) = (code.trim(), market.trim(), name.trim());
        if code.len() != 6
            || !code.bytes().all(|byte| byte.is_ascii_digit())
            || name.is_empty()
            || name.chars().any(char::is_control)
            || market.is_empty()
            || !market.bytes().all(|byte| byte.is_ascii_digit())
        {
            continue;
        }
        let Ok(market) = market.parse::<u8>() else {
            continue;
        };
        securities.push(Security {
            code: code.to_owned(),
            name: name.to_owned(),
            market,
        });
    }
    Ok(securities)
}

fn decode_config(bytes: &[u8]) -> Result<Cow<'_, str>> {
    if let Some(utf8) = bytes.strip_prefix(b"\xef\xbb\xbf") {
        return std::str::from_utf8(utf8)
            .map(Cow::Borrowed)
            .map_err(|_| invalid("invalid BOM-marked UTF-8 Beijing config"));
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Ok(Cow::Borrowed(text));
    }
    encoding_rs::GBK
        .decode_without_bom_handling_and_without_replacement(bytes)
        .ok_or_else(|| invalid("Beijing config is neither valid UTF-8 nor valid GBK"))
}

fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidData(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

    fn archive(entries: &[(&str, &[u8])], compression: CompressionMethod) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(compression);
        for (name, contents) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(contents).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn central_header(bytes: &[u8]) -> usize {
        bytes
            .windows(4)
            .position(|part| part == b"PK\x01\x02")
            .unwrap()
    }

    #[test]
    fn extracts_stored_and_deflated_files_in_memory() {
        for compression in [CompressionMethod::Stored, CompressionMethod::Deflated] {
            let bytes = archive(
                &[
                    ("z.bin", b"\0\xff"),
                    (FILE_TDXBJMORE, b"44|920000|2|name|1|\n"),
                ],
                compression,
            );
            let files = extract_zhb_zip(&bytes).unwrap();
            assert_eq!(files["z.bin"], b"\0\xff");
            assert_eq!(files[FILE_TDXBJMORE], b"44|920000|2|name|1|\n");
            assert_eq!(files.keys().next().unwrap(), FILE_TDXBJMORE);
        }
    }

    #[test]
    fn directories_are_omitted_and_nested_paths_are_preserved() {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .add_directory("cfg/", SimpleFileOptions::default())
            .unwrap();
        writer
            .start_file("cfg/list", SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"data").unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        let files = extract_zhb_zip(&bytes).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files["cfg/list"], b"data");
    }

    #[test]
    fn empty_archive_is_valid_but_empty_or_malformed_input_is_not() {
        assert!(extract_zhb_zip(&archive(&[], CompressionMethod::Stored))
            .unwrap()
            .is_empty());
        for bytes in [b"".as_slice(), b"not a ZIP", b"PK\x03\x04"] {
            assert!(extract_zhb_zip(bytes).is_err());
        }
    }

    #[test]
    fn rejects_truncated_or_corrupt_archive() {
        let mut bytes = archive(&[("a", b"payload")], CompressionMethod::Stored);
        assert!(extract_zhb_zip(&bytes[..bytes.len() / 2]).is_err());
        let payload = bytes
            .windows(7)
            .position(|part| part == b"payload")
            .unwrap();
        bytes[payload] ^= 1;
        assert!(extract_zhb_zip(&bytes).is_err());
    }

    #[test]
    fn enforces_per_file_and_total_output_bounds() {
        let bytes = archive(
            &[("a", b"1234"), ("b", b"5678")],
            CompressionMethod::Deflated,
        );
        assert!(extract_zip(&bytes, 3, 100).is_err());
        assert!(extract_zip(&bytes, 4, 7).is_err());
        assert_eq!(extract_zip(&bytes, 4, 8).unwrap().len(), 2);
    }

    #[test]
    fn rejects_forged_uncompressed_size() {
        let original = archive(&[("a", b"12345678")], CompressionMethod::Deflated);
        let header = central_header(&original);
        let mut too_large = original.clone();
        too_large[header + 24..header + 28].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(extract_zhb_zip(&too_large).is_err());
        let mut too_small = original;
        too_small[header + 24..header + 28].copy_from_slice(&1_u32.to_le_bytes());
        assert!(extract_zip(&too_small, 4, 4).is_err());
    }

    #[test]
    fn rejects_too_many_entries() {
        let names: Vec<_> = (0..=MAX_ZHB_ENTRIES).map(|n| format!("{n}.cfg")).collect();
        let entries: Vec<_> = names
            .iter()
            .map(|name| (name.as_str(), b"".as_slice()))
            .collect();
        assert!(extract_zhb_zip(&archive(&entries, CompressionMethod::Stored)).is_err());
    }

    #[test]
    fn rejects_unsafe_or_non_utf8_names() {
        for name in ["../x", "/x", "a/../x", "a\\x", "C:x", "./x", "a//x"] {
            let bytes = archive(&[(name, b"x")], CompressionMethod::Stored);
            assert!(extract_zhb_zip(&bytes).is_err(), "{name}");
        }
        let mut bytes = archive(&[("a", b"x")], CompressionMethod::Stored);
        let header = central_header(&bytes);
        bytes[header + 46] = 0xff;
        assert!(extract_zhb_zip(&bytes).is_err());
    }

    #[test]
    fn parses_utf8_bom_crlf_comments_extra_fields_and_markets() {
        let bytes = "\u{feff}# comment\r\n\r\n44|920000|2|安徽凤凰|1|extra\r\n44|000001|0|平安银行|1|\n44|920000|2|重复|1|\n";
        let records = parse_tdxbjmore_cfg(bytes.as_bytes()).unwrap();
        assert_eq!(records.len(), 3);
        assert_eq!(
            records[0],
            Security {
                code: "920000".into(),
                name: "安徽凤凰".into(),
                market: 2
            }
        );
        assert_eq!(records[1].code, "000001");
        assert_eq!(records[1].market, 0);
        assert_eq!(records[2].name, "重复");
    }

    #[test]
    fn parses_gbk_without_lossy_replacement() {
        let (bytes, _, had_errors) = encoding_rs::GBK.encode("44|920000|2|安徽凤凰|1|\r\n");
        assert!(!had_errors);
        let records = parse_tdxbjmore_cfg(&bytes).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].name, "安徽凤凰");
        assert_eq!(records[0].market, 2);
    }

    #[test]
    fn skips_malformed_rows_and_trims_fields() {
        let bytes = b"#comment\nmissing fields\n44||2|empty code|\n44|12345|2|short|\n44|12345x|2|bad code|\n44|920000|256|bad market|\n44|920000|+2|signed market|\n44|920000|2||\n 44 | 920001 | 2 | name | ignored\n";
        assert_eq!(
            parse_tdxbjmore_cfg(bytes).unwrap(),
            vec![Security {
                code: "920001".into(),
                name: "name".into(),
                market: 2
            }]
        );
        assert!(parse_tdxbjmore_cfg(b"").unwrap().is_empty());
    }

    #[test]
    fn rejects_invalid_text_encoding_and_nuls() {
        for bytes in [
            b"44|920000|2|\x81".as_slice(),   // Incomplete GBK lead byte.
            b"\xef\xbb\xbf44|920000|2|\xff|", // Explicit UTF-8 cannot fall back.
            b"44|920000|2|name\0|",
        ] {
            assert!(parse_tdxbjmore_cfg(bytes).is_err());
        }
    }

    #[test]
    fn extracted_gbk_config_can_be_parsed_directly() {
        let (config, _, _) = encoding_rs::GBK.encode("44|920000|2|安徽凤凰|1|\n");
        let bytes = archive(&[(FILE_TDXBJMORE, &config)], CompressionMethod::Deflated);
        let files = extract_zhb_zip(&bytes).unwrap();
        let records = parse_tdxbjmore_cfg(&files[FILE_TDXBJMORE]).unwrap();
        assert_eq!(records[0].code, "920000");
        assert_eq!(records[0].name, "安徽凤凰");
        assert_eq!(records[0].market, 2);
    }
}
