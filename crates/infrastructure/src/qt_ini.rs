//! Qt 6 QSettings::IniFormat 编解码。
//!
//! 不使用普通 INI 库：Qt 的反斜线键、General 特例、@Variant 和带逗号列表都有独立语义。

use crate::{Error, Result};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QtColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QtRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum QtValue {
    Invalid,
    String(String),
    Bool(bool),
    Integer(i64),
    Unsigned(u64),
    Double(f64),
    StringList(Vec<String>),
    List(Vec<QtValue>),
    ByteArray(Vec<u8>),
    Color(QtColor),
    Rect(QtRect),
    /// 未被应用使用的 QVariant 原始字节必须保留，不能在迁移时丢弃。
    Variant(Vec<u8>),
    DateTime(Vec<u8>),
}

impl From<String> for QtValue {
    fn from(v: String) -> Self {
        Self::String(v)
    }
}
impl From<&str> for QtValue {
    fn from(v: &str) -> Self {
        Self::String(v.into())
    }
}
impl From<bool> for QtValue {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}
impl From<i32> for QtValue {
    fn from(v: i32) -> Self {
        Self::Integer(v.into())
    }
}
impl From<usize> for QtValue {
    fn from(v: usize) -> Self {
        Self::Unsigned(v as u64)
    }
}
impl From<f64> for QtValue {
    fn from(v: f64) -> Self {
        Self::Double(v)
    }
}

impl QtValue {
    pub fn as_string(&self) -> Option<String> {
        match self {
            Self::String(v) => Some(v.clone()),
            Self::Bool(v) => Some(v.to_string()),
            Self::Integer(v) => Some(v.to_string()),
            Self::Unsigned(v) => Some(v.to_string()),
            Self::Double(v) => Some(v.to_string()),
            Self::ByteArray(v) => String::from_utf8(v.clone()).ok(),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(v) => Some(*v),
            Self::Integer(v) => Some(*v != 0),
            Self::Unsigned(v) => Some(*v != 0),
            Self::String(v) => {
                let s = v.trim();
                Some(!s.is_empty() && s != "0" && !s.eq_ignore_ascii_case("false"))
            }
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Integer(v) => Some(*v),
            Self::Unsigned(v) => i64::try_from(*v).ok(),
            Self::Bool(v) => Some(i64::from(*v)),
            Self::String(v) => v.trim().parse().ok(),
            Self::Double(v) if v.is_finite() && *v >= i64::MIN as f64 && *v <= i64::MAX as f64 => {
                Some(*v as i64)
            }
            _ => None,
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        let value = match self {
            Self::Double(v) => *v,
            Self::Integer(v) => *v as f64,
            Self::Unsigned(v) => *v as f64,
            Self::String(v) => v.trim().parse().ok()?,
            _ => return None,
        };
        value.is_finite().then_some(value)
    }
    pub fn as_strings(&self) -> Option<Vec<String>> {
        match self {
            Self::StringList(v) => Some(v.clone()),
            Self::List(v) => v.iter().map(Self::as_string).collect(),
            Self::String(v) => Some(vec![v.clone()]),
            Self::Invalid => Some(vec![]),
            _ => None,
        }
    }
    pub fn as_list(&self) -> Option<Vec<QtValue>> {
        match self {
            Self::List(v) => Some(v.clone()),
            Self::StringList(v) => Some(v.iter().cloned().map(Self::String).collect()),
            Self::Invalid => Some(vec![]),
            _ => None,
        }
    }
    pub fn as_color(&self) -> Option<QtColor> {
        match self {
            Self::Color(v) => Some(*v),
            Self::String(v) => parse_hex_color(v),
            _ => None,
        }
    }
    pub fn as_rect(&self) -> Option<QtRect> {
        if let Self::Rect(r) = self {
            Some(*r)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct QtIniDocument {
    values: BTreeMap<String, QtValue>,
}

impl QtIniDocument {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let text = std::str::from_utf8(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes))
            .map_err(|_| Error::Ini {
                line: 1,
                reason: "文件不是有效 UTF-8".into(),
            })?;
        let mut document = Self::default();
        let mut group = String::new();
        for (line_number, line) in logical_lines(text)? {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
                continue;
            }
            if trimmed.starts_with('[') {
                let close = trimmed
                    .find(']')
                    .ok_or_else(|| ini_error(line_number, "分组缺少右方括号"))?;
                let tail = trimmed[close + 1..].trim();
                if !tail.is_empty() && !tail.starts_with(';') && !tail.starts_with('#') {
                    return Err(ini_error(line_number, "分组后出现无效内容"));
                }
                let section = trimmed[1..close].trim();
                group = if section.eq_ignore_ascii_case("general") {
                    String::new()
                } else if section.eq_ignore_ascii_case("%general") {
                    section[1..].to_owned()
                } else {
                    unescape_key(section)
                };
                continue;
            }
            let equal = line
                .find('=')
                .ok_or_else(|| ini_error(line_number, "配置项缺少等号"))?;
            let key = unescape_key(line[..equal].trim());
            if key.is_empty() {
                return Err(ini_error(line_number, "配置键为空"));
            }
            let key = if group.is_empty() {
                key
            } else {
                format!("{group}/{key}")
            };
            let (parts, list) = unescape_parts(&line[equal + 1..], line_number)?;
            let value = if list {
                if parts
                    .iter()
                    .any(|s| s.starts_with('@') && !s.starts_with("@@"))
                {
                    QtValue::List(
                        parts
                            .iter()
                            .map(|s| decode_value(s, line_number))
                            .collect::<Result<_>>()?,
                    )
                } else {
                    QtValue::StringList(
                        parts
                            .into_iter()
                            .map(|s| s.strip_prefix("@@").map(|t| format!("@{t}")).unwrap_or(s))
                            .collect(),
                    )
                }
            } else {
                decode_value(parts.first().map(String::as_str).unwrap_or(""), line_number)?
            };
            document.values.insert(key, value);
        }
        Ok(document)
    }

    pub fn get(&self, key: &str) -> Option<&QtValue> {
        self.values.get(key)
    }
    pub fn contains(&self, key: &str) -> bool {
        self.values.contains_key(key)
    }
    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<QtValue>) {
        self.values.insert(key.into(), value.into());
    }
    pub fn remove(&mut self, key: &str) {
        self.values.remove(key);
    }
    pub fn remove_group(&mut self, group: &str) {
        let prefix = format!("{group}/");
        self.values
            .retain(|k, _| k != group && !k.starts_with(&prefix));
    }
    pub fn iter(&self) -> impl Iterator<Item = (&String, &QtValue)> {
        self.values.iter()
    }

    /// cfg 优先；literal general、General 是旧分组，最后兼容原始 [General] 根键。
    pub fn config_value(&self, leaf: &str) -> Option<&QtValue> {
        [
            format!("cfg/{leaf}"),
            format!("general/{leaf}"),
            format!("General/{leaf}"),
            leaf.to_owned(),
        ]
        .iter()
        .find_map(|key| self.values.get(key))
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut groups: BTreeMap<String, Vec<(String, &QtValue)>> = BTreeMap::new();
        for (key, value) in &self.values {
            let (group, leaf) = key.split_once('/').unwrap_or(("", key));
            groups
                .entry(group.to_owned())
                .or_default()
                .push((leaf.to_owned(), value));
        }
        let mut output = String::new();
        for (group, values) in groups {
            if !output.is_empty() {
                output.push('\n');
            }
            let section = if group.is_empty() {
                "General".into()
            } else if group.eq_ignore_ascii_case("general") {
                format!("%{group}")
            } else {
                escape_key(&group)
            };
            output.push_str(&format!("[{section}]\n"));
            for (key, value) in values {
                output.push_str(&format!("{}={}\n", escape_key(&key), encode_value(value)));
            }
        }
        output.into_bytes()
    }
}

fn ini_error(line: usize, reason: impl Into<String>) -> Error {
    Error::Ini {
        line,
        reason: reason.into(),
    }
}

fn logical_lines(text: &str) -> Result<Vec<(usize, String)>> {
    let mut output = Vec::new();
    let mut current = String::new();
    let mut start = 1;
    for (index, line) in text.split('\n').enumerate() {
        if current.is_empty() {
            start = index + 1;
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        current.push_str(line);
        let slashes = line.chars().rev().take_while(|c| *c == '\\').count();
        if slashes % 2 == 1 {
            current.pop();
            continue;
        }
        output.push((start, std::mem::take(&mut current)));
    }
    if !current.is_empty() {
        return Err(ini_error(start, "未完成的续行"));
    }
    Ok(output)
}

pub fn unescape_key(value: &str) -> String {
    let input: Vec<char> = value.chars().collect();
    let mut output: Vec<u16> = Vec::new();
    let mut index = 0;
    while index < input.len() {
        if input[index] == '%' {
            let unicode = input.get(index + 1) == Some(&'U');
            let count = if unicode { 4 } else { 2 };
            let start = index + if unicode { 2 } else { 1 };
            if start + count <= input.len() {
                let digits: String = input[start..start + count].iter().collect();
                if let Ok(unit) = u16::from_str_radix(&digits, 16) {
                    output.push(unit);
                    index = start + count;
                    continue;
                }
            }
        }
        let c = if input[index] == '\\' {
            '/'
        } else {
            input[index]
        };
        output.extend(c.encode_utf16(&mut [0; 2]).iter().copied());
        index += 1;
    }
    String::from_utf16_lossy(&output)
}

pub fn escape_key(value: &str) -> String {
    let mut output = String::new();
    for c in value.encode_utf16() {
        if c == b'/' as u16 {
            output.push('\\');
        } else if c < 128
            && ((c as u8).is_ascii_alphanumeric() || matches!(c as u8, b'_' | b'-' | b'.'))
        {
            output.push(char::from(c as u8));
        } else if c <= 255 {
            output.push_str(&format!("%{c:02X}"));
        } else {
            output.push_str(&format!("%U{c:04X}"));
        }
    }
    output
}

fn unescape_parts(value: &str, line: usize) -> Result<(Vec<String>, bool)> {
    let input: Vec<char> = value.chars().collect();
    let mut index = 0;
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut had_quote = false;
    let mut list = false;
    while index < input.len() && matches!(input[index], ' ' | '\t') {
        index += 1;
    }
    while index < input.len() {
        let c = input[index];
        index += 1;
        match c {
            '"' => {
                quoted = !quoted;
                had_quote = true;
                if !quoted {
                    while index < input.len() && matches!(input[index], ' ' | '\t') {
                        index += 1;
                    }
                }
            }
            ',' if !quoted => {
                list = true;
                if !had_quote {
                    current = current.trim_end_matches([' ', '\t']).into();
                }
                parts.push(std::mem::take(&mut current));
                had_quote = false;
                while index < input.len() && matches!(input[index], ' ' | '\t') {
                    index += 1;
                }
            }
            '\\' => {
                let escaped = *input
                    .get(index)
                    .ok_or_else(|| ini_error(line, "字符串以未转义的反斜线结尾"))?;
                index += 1;
                let literal = match escaped {
                    'a' => Some('\x07'),
                    'b' => Some('\x08'),
                    'f' => Some('\x0c'),
                    'n' => Some('\n'),
                    'r' => Some('\r'),
                    't' => Some('\t'),
                    'v' => Some('\x0b'),
                    '"' | '\\' | '?' | '\'' => Some(escaped),
                    'x' => {
                        let mut unit = 0u16;
                        let start = index;
                        while index < input.len() {
                            if let Some(v) = input[index].to_digit(16) {
                                unit = unit.wrapping_mul(16).wrapping_add(v as u16);
                                index += 1;
                            } else {
                                break;
                            }
                        }
                        if start == index {
                            return Err(ini_error(line, "十六进制转义缺少数字"));
                        }
                        Some(char::from_u32(unit as u32).unwrap_or('\u{fffd}'))
                    }
                    '0'..='7' => {
                        let mut unit = escaped.to_digit(8).unwrap() as u16;
                        while index < input.len() {
                            if let Some(v) = input[index].to_digit(8) {
                                unit = unit.wrapping_mul(8).wrapping_add(v as u16);
                                index += 1;
                            } else {
                                break;
                            }
                        }
                        Some(char::from_u32(unit as u32).unwrap_or('\u{fffd}'))
                    }
                    _ => None,
                };
                if let Some(c) = literal {
                    current.push(c);
                }
            }
            _ => current.push(c),
        }
    }
    if quoted {
        return Err(ini_error(line, "字符串引号未闭合"));
    }
    if !had_quote {
        current = current.trim_end_matches([' ', '\t']).into();
    }
    parts.push(current);
    Ok((parts, list))
}

fn decode_value(value: &str, line: usize) -> Result<QtValue> {
    if let Some(value) = value.strip_prefix("@@") {
        return Ok(QtValue::String(format!("@{value}")));
    }
    if value == "@Invalid()" {
        return Ok(QtValue::Invalid);
    }
    if [
        "@Variant(",
        "@DateTime(",
        "@ByteArray(",
        "@Rect(",
        "@String(",
    ]
    .iter()
    .any(|prefix| value.starts_with(prefix))
        && !value.ends_with(')')
    {
        return Err(ini_error(line, "Qt 类型值缺少结束括号"));
    }
    if let Some(inner) = wrapped(value, "@String(") {
        return Ok(QtValue::String(inner.to_owned()));
    }
    if let Some(inner) = wrapped(value, "@ByteArray(") {
        return Ok(QtValue::ByteArray(latin1_bytes(inner, line)?));
    }
    if let Some(inner) = wrapped(value, "@DateTime(") {
        return Ok(QtValue::DateTime(latin1_bytes(inner, line)?));
    }
    if let Some(inner) = wrapped(value, "@Variant(") {
        let bytes = latin1_bytes(inner, line)?;
        let mut reader = VariantReader::new(&bytes);
        return match reader.value() {
            Ok(Some(value)) if reader.remaining() == 0 => Ok(value),
            Ok(_) => Ok(QtValue::Variant(bytes)),
            Err(_) => Err(ini_error(line, "QVariant 二进制数据被截断或格式错误")),
        };
    }
    if let Some(inner) = wrapped(value, "@Rect(") {
        let values: Vec<i32> = inner
            .split_whitespace()
            .map(str::parse)
            .collect::<std::result::Result<_, _>>()
            .map_err(|_| ini_error(line, "QRect 参数不是整数"))?;
        if values.len() != 4 {
            return Err(ini_error(line, "QRect 必须包含四个参数"));
        }
        return Ok(QtValue::Rect(QtRect {
            x: values[0],
            y: values[1],
            width: values[2],
            height: values[3],
        }));
    }
    Ok(QtValue::String(value.into()))
}
fn wrapped<'a>(value: &'a str, marker: &str) -> Option<&'a str> {
    value.strip_prefix(marker)?.strip_suffix(')')
}
fn latin1_bytes(value: &str, line: usize) -> Result<Vec<u8>> {
    value
        .chars()
        .map(|c| {
            u8::try_from(c as u32)
                .map_err(|_| ini_error(line, "二进制 QVariant 含有非 Latin-1 字符"))
        })
        .collect()
}

fn encode_value(value: &QtValue) -> String {
    match value {
        QtValue::StringList(items) => {
            if items.is_empty() {
                "@Invalid()".into()
            } else {
                items
                    .iter()
                    .map(|s| escape_string(&string_marker(s), false))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        }
        QtValue::List(items) if items.len() != 1 => {
            if items.is_empty() {
                "@Invalid()".into()
            } else {
                items
                    .iter()
                    .map(encode_value)
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        }
        QtValue::List(_) | QtValue::Color(_) => binary_marker("@Variant(", &encode_variant(value)),
        QtValue::Variant(bytes) => binary_marker("@Variant(", bytes),
        QtValue::DateTime(bytes) => binary_marker("@DateTime(", bytes),
        QtValue::ByteArray(bytes) => binary_marker("@ByteArray(", bytes),
        QtValue::Rect(v) => format!("@Rect({} {} {} {})", v.x, v.y, v.width, v.height),
        QtValue::Invalid => "@Invalid()".into(),
        QtValue::String(v) => escape_string(&string_marker(v), false),
        QtValue::Bool(v) => v.to_string(),
        QtValue::Integer(v) => v.to_string(),
        QtValue::Unsigned(v) => v.to_string(),
        QtValue::Double(v) => v.to_string(),
    }
}
fn string_marker(value: &str) -> String {
    if value.contains('\0') {
        format!("@String({value})")
    } else if value.starts_with('@') {
        format!("@{value}")
    } else {
        value.into()
    }
}
fn binary_marker(prefix: &str, bytes: &[u8]) -> String {
    let data: String = bytes.iter().map(|b| char::from(*b)).collect();
    escape_string(&format!("{prefix}{data})"), true)
}
fn escape_string(value: &str, binary: bool) -> String {
    let mut output = String::new();
    let mut escape_next_hex = false;
    for c in value.chars() {
        if escape_next_hex && c.is_ascii_hexdigit() {
            output.push_str(&format!("\\x{:x}", c as u32));
            continue;
        }
        escape_next_hex = false;
        match c {
            '\0' => {
                output.push_str("\\0");
                escape_next_hex = true;
            }
            '\x07' => output.push_str("\\a"),
            '\x08' => output.push_str("\\b"),
            '\x0c' => output.push_str("\\f"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\x0b' => output.push_str("\\v"),
            '\\' => output.push_str("\\\\"),
            '"' => output.push_str("\\\""),
            c if c < '\x20' || (binary && c >= '\x7f') => {
                output.push_str(&format!("\\x{:x}", c as u32));
                escape_next_hex = true;
            }
            _ => output.push(c),
        }
    }
    if value.contains([';', ',', '=']) || output.starts_with(' ') || output.ends_with(' ') {
        format!("\"{output}\"")
    } else {
        output
    }
}

fn parse_hex_color(value: &str) -> Option<QtColor> {
    let digits = value.strip_prefix('#')?;
    let number = u32::from_str_radix(digits, 16).ok()?;
    match digits.len() {
        3 => Some(QtColor {
            r: (((number >> 8) & 15) * 17) as u8,
            g: (((number >> 4) & 15) * 17) as u8,
            b: ((number & 15) * 17) as u8,
            a: 255,
        }),
        6 => Some(QtColor {
            r: (number >> 16) as u8,
            g: (number >> 8) as u8,
            b: number as u8,
            a: 255,
        }),
        8 => Some(QtColor {
            a: (number >> 24) as u8,
            r: (number >> 16) as u8,
            g: (number >> 8) as u8,
            b: number as u8,
        }),
        _ => None,
    }
}

struct VariantReader<'a> {
    bytes: &'a [u8],
    position: usize,
    depth: usize,
}
impl<'a> VariantReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            position: 0,
            depth: 0,
        }
    }
    fn remaining(&self) -> usize {
        self.bytes.len() - self.position
    }
    fn take(&mut self, n: usize) -> std::result::Result<&'a [u8], ()> {
        if n > self.remaining() {
            return Err(());
        }
        let bytes = &self.bytes[self.position..self.position + n];
        self.position += n;
        Ok(bytes)
    }
    fn u32(&mut self) -> std::result::Result<u32, ()> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn string(&mut self) -> std::result::Result<String, ()> {
        let length = self.u32()?;
        if length == u32::MAX {
            return Ok(String::new());
        }
        if length % 2 != 0 {
            return Err(());
        }
        let bytes = self.take(length as usize)?;
        String::from_utf16(
            &bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_be_bytes([b[0], b[1]]))
                .collect::<Vec<_>>(),
        )
        .map_err(|_| ())
    }
    fn value(&mut self) -> std::result::Result<Option<QtValue>, ()> {
        if self.depth > 32 {
            return Err(());
        }
        self.depth += 1;
        // QSettings 使用 Qt_4_0：quint32 type 后没有 Qt_4_2 新增的 isNull 字节。
        let value = match self.u32()? {
            0 => Some(QtValue::Invalid),
            1 => Some(QtValue::Bool(self.take(1)?[0] != 0)),
            2 => Some(QtValue::Integer(self.u32()? as i32 as i64)),
            3 => Some(QtValue::Unsigned(self.u32()? as u64)),
            4 => Some(QtValue::Integer(i64::from_be_bytes(
                self.take(8)?.try_into().unwrap(),
            ))),
            5 => Some(QtValue::Unsigned(u64::from_be_bytes(
                self.take(8)?.try_into().unwrap(),
            ))),
            6 => Some(QtValue::Double(f64::from_be_bytes(
                self.take(8)?.try_into().unwrap(),
            ))),
            9 => {
                let count = self.u32()? as usize;
                if count > 100_000 || count > self.remaining() / 4 {
                    return Err(());
                }
                let mut values = Vec::with_capacity(count);
                for _ in 0..count {
                    let Some(value) = self.value()? else {
                        return Ok(None);
                    };
                    values.push(value);
                }
                Some(QtValue::List(values))
            }
            10 => Some(QtValue::String(self.string()?)),
            11 => {
                let count = self.u32()? as usize;
                if count > 100_000 || count > self.remaining() / 4 {
                    return Err(());
                }
                let mut values = Vec::with_capacity(count);
                for _ in 0..count {
                    values.push(self.string()?);
                }
                Some(QtValue::StringList(values))
            }
            12 => {
                let length = self.u32()?;
                Some(QtValue::ByteArray(if length == u32::MAX {
                    vec![]
                } else {
                    self.take(length as usize)?.to_vec()
                }))
            }
            19 => {
                let x = self.u32()? as i32;
                let y = self.u32()? as i32;
                let right = self.u32()? as i32;
                let bottom = self.u32()? as i32;
                Some(QtValue::Rect(QtRect {
                    x,
                    y,
                    width: right.wrapping_sub(x).wrapping_add(1),
                    height: bottom.wrapping_sub(y).wrapping_add(1),
                }))
            }
            67 => {
                let bytes = self.take(11)?;
                decode_color(bytes).map(QtValue::Color)
            }
            _ => None,
        };
        self.depth -= 1;
        Ok(value)
    }
}

fn decode_color(bytes: &[u8]) -> Option<QtColor> {
    let fields: Vec<u16> = bytes[1..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_be_bytes([b[0], b[1]]))
        .collect();
    let u8_channel = |v: u16| ((u32::from(v) + 128) / 257) as u8;
    let rgba = |r: f64, g: f64, b: f64, a: f64| QtColor {
        r: (r.clamp(0., 1.) * 255.).round() as u8,
        g: (g.clamp(0., 1.) * 255.).round() as u8,
        b: (b.clamp(0., 1.) * 255.).round() as u8,
        a: (a.clamp(0., 1.) * 255.).round() as u8,
    };
    let a = fields[0] as f64 / 65535.;
    match bytes[0] {
        1 => Some(QtColor {
            a: u8_channel(fields[0]),
            r: u8_channel(fields[1]),
            g: u8_channel(fields[2]),
            b: u8_channel(fields[3]),
        }),
        2 | 4 => {
            let h = if fields[1] == u16::MAX {
                0.
            } else {
                fields[1] as f64 / 6000.
            };
            let s = fields[2] as f64 / 65535.;
            let value = fields[3] as f64 / 65535.;
            let chroma = if bytes[0] == 2 {
                value * s
            } else {
                (1. - (2. * value - 1.).abs()) * s
            };
            let x = chroma * (1. - (h % 2. - 1.).abs());
            let (r, g, b) = match h as u32 {
                0 => (chroma, x, 0.),
                1 => (x, chroma, 0.),
                2 => (0., chroma, x),
                3 => (0., x, chroma),
                4 => (x, 0., chroma),
                _ => (chroma, 0., x),
            };
            let m = if bytes[0] == 2 {
                value - chroma
            } else {
                value - chroma / 2.
            };
            Some(rgba(r + m, g + m, b + m, a))
        }
        3 => {
            let k = fields[4] as f64 / 65535.;
            Some(rgba(
                (1. - fields[1] as f64 / 65535.) * (1. - k),
                (1. - fields[2] as f64 / 65535.) * (1. - k),
                (1. - fields[3] as f64 / 65535.) * (1. - k),
                a,
            ))
        }
        5 => Some(rgba(
            half_float(fields[1]),
            half_float(fields[2]),
            half_float(fields[3]),
            half_float(fields[0]),
        )),
        _ => None,
    }
}
fn half_float(bits: u16) -> f64 {
    let sign = if bits & 0x8000 != 0 { -1. } else { 1. };
    let exponent = ((bits >> 10) & 31) as i32;
    let fraction = (bits & 1023) as f64;
    match exponent {
        0 => sign * fraction * 2f64.powi(-24),
        31 => {
            if fraction == 0. {
                sign * f64::INFINITY
            } else {
                f64::NAN
            }
        }
        _ => sign * (1. + fraction / 1024.) * 2f64.powi(exponent - 15),
    }
}

fn encode_variant(value: &QtValue) -> Vec<u8> {
    let mut bytes = Vec::new();
    let id: u32 = match value {
        QtValue::Invalid => 0,
        QtValue::Bool(_) => 1,
        QtValue::Integer(v) if i32::try_from(*v).is_ok() => 2,
        QtValue::Integer(_) => 4,
        QtValue::Unsigned(_) => 5,
        QtValue::Double(_) => 6,
        QtValue::List(_) => 9,
        QtValue::String(_) => 10,
        QtValue::StringList(_) => 11,
        QtValue::ByteArray(_) => 12,
        QtValue::Rect(_) => 19,
        QtValue::Color(_) => 67,
        QtValue::Variant(v) | QtValue::DateTime(v) => return v.clone(),
    };
    bytes.extend(id.to_be_bytes());
    match value {
        QtValue::Bool(v) => bytes.push(u8::from(*v)),
        QtValue::Integer(v) if id == 2 => bytes.extend((*v as i32).to_be_bytes()),
        QtValue::Integer(v) => bytes.extend(v.to_be_bytes()),
        QtValue::Unsigned(v) => bytes.extend(v.to_be_bytes()),
        QtValue::Double(v) => bytes.extend(v.to_be_bytes()),
        QtValue::String(v) => write_qstring(&mut bytes, v),
        QtValue::StringList(v) => {
            bytes.extend((v.len() as u32).to_be_bytes());
            for s in v {
                write_qstring(&mut bytes, s);
            }
        }
        QtValue::List(v) => {
            bytes.extend((v.len() as u32).to_be_bytes());
            for item in v {
                bytes.extend(encode_variant(item));
            }
        }
        QtValue::ByteArray(v) => {
            bytes.extend((v.len() as u32).to_be_bytes());
            bytes.extend(v);
        }
        QtValue::Color(c) => {
            bytes.push(1);
            for v in [c.a, c.r, c.g, c.b] {
                bytes.extend((u16::from(v) * 257).to_be_bytes());
            }
            bytes.extend(0u16.to_be_bytes());
        }
        QtValue::Rect(r) => {
            for v in [
                r.x,
                r.y,
                r.x.wrapping_add(r.width).wrapping_sub(1),
                r.y.wrapping_add(r.height).wrapping_sub(1),
            ] {
                bytes.extend(v.to_be_bytes());
            }
        }
        _ => {}
    }
    bytes
}
fn write_qstring(bytes: &mut Vec<u8>, value: &str) {
    let units: Vec<u16> = value.encode_utf16().collect();
    bytes.extend((units.len() as u32 * 2).to_be_bytes());
    for unit in units {
        bytes.extend(unit.to_be_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn qt_generated_color_rect_columns_and_unicode_lists() {
        let ini = b"[ui]\nbgColor=@Variant(\\0\\0\\0\\x43\\x1\\xbe\\xbe\\x12\\x12\\x12\\x12\\x12\\x12\\0\\0)\nwindowRect=@Rect(-120 30 760 280)\ncolumnOrder=0, 2, 1\n";
        let document = QtIniDocument::parse(ini).unwrap();
        assert_eq!(
            document.get("ui/bgColor").unwrap().as_color(),
            Some(QtColor {
                r: 18,
                g: 18,
                b: 18,
                a: 190
            })
        );
        assert_eq!(
            document.get("ui/windowRect").unwrap().as_rect().unwrap().x,
            -120
        );
        assert_eq!(
            document
                .get("ui/columnOrder")
                .unwrap()
                .as_strings()
                .unwrap(),
            ["0", "2", "1"]
        );
        let mut out = QtIniDocument::default();
        out.insert(
            "watch/indexes",
            QtValue::StringList(vec![
                "1.000680\t科创综指".into(),
                "tdx:main:1:000688\t科创50".into(),
            ]),
        );
        out.insert(
            "ui/bgColor",
            QtValue::Color(QtColor {
                r: 255,
                g: 64,
                b: 64,
                a: 80,
            }),
        );
        out.insert("ui/columnOrder", QtValue::List(vec![QtValue::Integer(2)]));
        let decoded = QtIniDocument::parse(&out.to_bytes()).unwrap();
        assert_eq!(decoded.get("ui/bgColor"), out.get("ui/bgColor"));
        assert_eq!(decoded.get("ui/columnOrder"), out.get("ui/columnOrder"));
        assert_eq!(decoded.get("watch/indexes"), out.get("watch/indexes"));
    }
    #[test]
    fn qt_general_escaping_and_priority() {
        let ini = "[General]\npollMs=4000\n[%General]\npollMs=3000\n[%general]\npollMs=2000\n[cfg]\npollMs=1000\n[ui]\ncolumns\\2=true\n%U4E2D%U6587=\"a,b;= c\"\n";
        let mut document = QtIniDocument::parse(ini.as_bytes()).unwrap();
        assert_eq!(
            document.config_value("pollMs").unwrap().as_i64(),
            Some(1000)
        );
        document.remove_group("cfg");
        assert_eq!(
            document.config_value("pollMs").unwrap().as_i64(),
            Some(2000)
        );
        document.remove_group("general");
        assert_eq!(
            document.config_value("pollMs").unwrap().as_i64(),
            Some(3000)
        );
        assert_eq!(document.get("ui/columns/2").unwrap().as_bool(), Some(true));
        assert_eq!(
            document.get("ui/中文").unwrap().as_string().unwrap(),
            "a,b;= c"
        );
        let again = QtIniDocument::parse(&document.to_bytes()).unwrap();
        assert_eq!(again.get("General/pollMs"), document.get("General/pollMs"));
    }
    #[test]
    fn typed_strings_binary_and_empty_lists() {
        let mut document = QtIniDocument::default();
        for (key, value) in [
            ("at", QtValue::String("@Rect(1 2 3 4)".into())),
            ("null", QtValue::String("a\0f".into())),
            ("binary", QtValue::ByteArray(vec![0, b'a', 255, b',', b')'])),
            ("empty", QtValue::StringList(vec![])),
            (
                "commas",
                QtValue::StringList(vec![" spaced ".into(), "a,b".into(), "@thing".into()]),
            ),
        ] {
            document.insert(format!("cfg/{key}"), value);
        }
        let again = QtIniDocument::parse(&document.to_bytes()).unwrap();
        for key in ["at", "null", "binary", "commas"] {
            assert_eq!(
                again.get(&format!("cfg/{key}")),
                document.get(&format!("cfg/{key}"))
            );
        }
        assert_eq!(again.get("cfg/empty").unwrap().as_strings(), Some(vec![]));
        assert!(QtIniDocument::parse(b"[ui]\nwindowRect=@Rect(1 2)\n").is_err());
        assert!(QtIniDocument::parse(b"[ui\nx=1").is_err());
    }
}
