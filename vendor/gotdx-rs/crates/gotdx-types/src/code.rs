use crate::error::Error;
use crate::market::Market;

/// Detects the market from a `CODE.SUFFIX` style symbol.
///
/// The input is trimmed and upper-cased first. The returned pair is the market
/// and the bare code without the suffix. Unlike the Go implementation (which
/// panics on too-short input), this returns an error for malformed input.
pub fn detect_market(symbol: &str) -> Result<(Market, String), Error> {
    let symbol = symbol.trim().to_ascii_uppercase();
    let bytes = symbol.as_bytes();
    if bytes.len() < 4 {
        return Err(Error::InvalidStockCode);
    }
    let dot = bytes.len() - 3;
    if bytes[dot] != b'.' {
        return Err(Error::InvalidStockCode);
    }
    let code = &symbol[..dot];
    if code.is_empty() {
        return Err(Error::EmptyStockCode);
    }
    let suffix = &symbol[dot + 1..];
    let market = match suffix {
        "SZ" => Market::SZ,
        "SH" => Market::SH,
        "BJ" => Market::BJ,
        "HK" => Market::HK,
        "US" => Market::USA,
        _ => return Err(Error::InvalidStockCode),
    };
    Ok((market, code.to_string()))
}

/// Accepts both a bare code and a suffixed code, returning the market and bare
/// code. Mirrors Go `types.DecodeStockCode`.
pub fn decode_stock_code(code: &str) -> Result<(Market, String), Error> {
    let code = stock_prefix(&clean_code(code));
    detect_market(&code)
}

/// Adds an exchange suffix according to stock/ETF/index prefix rules.
///
/// Returns the cleaned code unchanged when no rule matches.
pub fn stock_prefix(code: &str) -> String {
    let code = clean_code(code);
    let suffix = if is_sh_stock_code(&code) {
        Some("SH")
    } else if is_sz_stock_code(&code) {
        Some("SZ")
    } else if is_bj_stock_code(&code) {
        Some("BJ")
    } else if is_hk_stock_code(&code) {
        Some("HK")
    } else if is_usa_stock_code(&code) {
        Some("US")
    } else if is_sh_etf_code(&code) {
        Some("SH")
    } else if is_sz_etf_code(&code) {
        Some("SZ")
    } else if is_sh_index_code(&code) {
        Some("SH")
    } else if is_sz_index_code(&code) {
        Some("SZ")
    } else if is_bj_index_code(&code) {
        Some("BJ")
    } else {
        None
    };
    match suffix {
        Some(suffix) => format!("{code}.{suffix}"),
        None => code,
    }
}

/// Adds a suffix for index codes only. Mirrors Go `types.IndexPrefix`.
pub fn index_prefix(code: &str) -> String {
    let code = clean_code(code);
    let suffix = if is_sh_index_code(&code) {
        Some("SH")
    } else if is_sz_index_code(&code) {
        Some("SZ")
    } else if is_bj_index_code(&code) {
        Some("BJ")
    } else {
        None
    };
    match suffix {
        Some(suffix) => format!("{code}.{suffix}"),
        None => code,
    }
}

/// Returns true for A-share stock codes (Shanghai, Shenzhen or Beijing).
pub fn is_stock(symbol: &str) -> bool {
    is_sz_stock(symbol) || is_sh_stock(symbol) || is_bj_stock(symbol)
}

/// Returns true for `CODE.SZ` shaped Shenzhen stock codes.
pub fn is_sz_stock(symbol: &str) -> bool {
    let symbol = symbol.trim().to_ascii_uppercase();
    if symbol.len() != 9 {
        return false;
    }
    let market = &symbol[7..];
    let code = &symbol[..6];
    market == "SZ" && is_sz_stock_code(code)
}

/// Returns true for `CODE.SH` shaped Shanghai stock codes.
pub fn is_sh_stock(symbol: &str) -> bool {
    let symbol = symbol.trim().to_ascii_uppercase();
    if symbol.len() != 9 {
        return false;
    }
    let market = &symbol[7..];
    let code = &symbol[..6];
    market == "SH" && is_sh_stock_code(code)
}

/// Returns true for `CODE.BJ` shaped Beijing stock codes.
pub fn is_bj_stock(symbol: &str) -> bool {
    let symbol = symbol.trim().to_ascii_uppercase();
    if symbol.len() != 9 {
        return false;
    }
    let market = &symbol[7..];
    let code = &symbol[..6];
    market == "BJ" && is_bj_stock_code(code)
}

/// Returns true for Shanghai or Shenzhen ETF codes.
pub fn is_etf(symbol: &str) -> bool {
    if symbol.len() != 9 {
        return false;
    }
    let symbol = symbol.trim().to_ascii_uppercase();
    let market = &symbol[7..];
    let code = symbol[..6].to_ascii_lowercase();
    (market == "SH" && is_sh_etf_code(&code)) || (market == "SZ" && is_sz_etf_code(&code))
}

/// Returns true for Shanghai, Shenzhen or Beijing index codes.
pub fn is_index(symbol: &str) -> bool {
    if symbol.len() != 9 {
        return false;
    }
    let symbol = symbol.trim().to_ascii_uppercase();
    let market = &symbol[7..];
    let code = &symbol[..6];
    match market {
        "SH" => is_sh_index_code(code),
        "SZ" => is_sz_index_code(code),
        "BJ" => is_bj_index_code(code),
        _ => false,
    }
}

/// Removes everything from the first `.` onward, without validating the result.
pub fn clean_code(code: &str) -> String {
    match code.find('.') {
        Some(idx) => code[..idx].to_string(),
        None => code.to_string(),
    }
}

fn is_sh_stock_code(code: &str) -> bool {
    let code = clean_code(code);
    code.len() == 6 && code.starts_with('6')
}

fn is_sz_stock_code(code: &str) -> bool {
    let code = clean_code(code);
    code.len() == 6 && (code.starts_with('0') || code.starts_with("30"))
}

fn is_bj_stock_code(code: &str) -> bool {
    let code = clean_code(code);
    code.len() == 6 && code.starts_with("92")
}

fn is_hk_stock_code(code: &str) -> bool {
    let code = clean_code(code);
    code.len() == 5 && code.bytes().all(|b| b.is_ascii_digit())
}

fn is_usa_stock_code(code: &str) -> bool {
    let code = clean_code(code);
    (1..=5).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_alphabetic())
}

fn is_sh_etf_code(code: &str) -> bool {
    if code.len() != 6 {
        return false;
    }
    matches!(&code[..2], "50" | "51" | "52" | "53" | "56" | "58")
}

fn is_sz_etf_code(code: &str) -> bool {
    code.len() == 6 && (code.starts_with("15") || code.starts_with("16"))
}

fn is_sh_index_code(code: &str) -> bool {
    code.len() == 6 && (code.starts_with("000") || code == "999999")
}

fn is_sz_index_code(code: &str) -> bool {
    code.len() == 6 && code.starts_with("399")
}

fn is_bj_index_code(code: &str) -> bool {
    code.len() == 6 && code.starts_with("899")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_market_roundtrip() {
        assert_eq!(
            detect_market("000001.SZ").unwrap(),
            (Market::SZ, "000001".to_string())
        );
        assert_eq!(
            detect_market(" 600000.sh ").unwrap(),
            (Market::SH, "600000".to_string())
        );
        assert_eq!(
            detect_market("AAPL.US").unwrap(),
            (Market::USA, "AAPL".to_string())
        );
        assert!(detect_market("600000").is_err());
        assert!(detect_market("600000.XX").is_err());
        assert!(detect_market(".SH").is_err());
    }

    #[test]
    fn decode_accepts_bare_codes() {
        assert_eq!(
            decode_stock_code("600000").unwrap(),
            (Market::SH, "600000".to_string())
        );
        assert_eq!(
            decode_stock_code("000001").unwrap(),
            (Market::SZ, "000001".to_string())
        );
        assert_eq!(
            decode_stock_code("920001").unwrap(),
            (Market::BJ, "920001".to_string())
        );
        assert_eq!(
            decode_stock_code("00700").unwrap(),
            (Market::HK, "00700".to_string())
        );
        assert_eq!(
            decode_stock_code("AAPL").unwrap(),
            (Market::USA, "AAPL".to_string())
        );
        assert!(decode_stock_code("???").is_err());
    }

    #[test]
    fn prefix_helpers() {
        assert_eq!(stock_prefix("600000"), "600000.SH");
        assert_eq!(stock_prefix("000001"), "000001.SZ");
        assert_eq!(stock_prefix("510300"), "510300.SH");
        assert_eq!(stock_prefix("159915"), "159915.SZ");
        assert_eq!(stock_prefix("000300"), "000300.SZ");
        assert_eq!(stock_prefix("399001"), "399001.SZ");
        assert_eq!(stock_prefix("899050"), "899050.BJ");
        assert_eq!(index_prefix("000300"), "000300.SH");
        assert_eq!(index_prefix("600000"), "600000");
    }

    #[test]
    fn predicates() {
        assert!(is_sh_stock("600000.SH"));
        assert!(!is_sh_stock("600000"));
        assert!(is_sz_stock("300750.SZ"));
        assert!(is_bj_stock("920001.BJ"));
        assert!(is_etf("510300.SH"));
        assert!(is_etf("159915.SZ"));
        assert!(!is_etf("600000.SH"));
        assert!(is_index("000001.SH"));
        assert!(is_index("399001.SZ"));
        assert!(is_index("899050.BJ"));
        assert!(is_stock("600000.SH"));
        assert!(!is_stock("510300.SH"));
    }

    #[test]
    fn short_inputs_do_not_panic() {
        for input in ["", ".", "S", ".SH", "600000.", "😀.SH"] {
            let _ = detect_market(input);
            let _ = decode_stock_code(input);
            let _ = is_stock(input);
            let _ = is_etf(input);
            let _ = is_index(input);
        }
    }
}
