use crate::code::{decode_stock_code, stock_prefix};
use crate::error::Error;
use crate::market::Market;

/// Classifies a security by its code prefix, mirroring Go `types.BlockType`.
#[repr(transparent)]
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BlockType(pub u8);

impl BlockType {
    /// Main board (Shanghai codes starting with 6, Shenzhen with 0).
    pub const MAIN_BOARD: Self = Self(0);
    /// STAR market (Shanghai codes starting with 688).
    pub const STAR: Self = Self(1);
    /// ChiNext (Shenzhen codes starting with 300/301).
    pub const CHI_NEXT: Self = Self(2);
    /// Beijing Stock Exchange.
    pub const BJSE: Self = Self(3);
    /// Hong Kong.
    pub const HK: Self = Self(4);
    /// US markets.
    pub const US: Self = Self(5);
    /// Anything else.
    pub const OTHER: Self = Self(6);

    /// Returns the underlying protocol/value code.
    #[inline]
    pub const fn as_u8(self) -> u8 {
        self.0
    }
}

impl From<u8> for BlockType {
    #[inline]
    fn from(value: u8) -> Self {
        Self(value)
    }
}

/// Classifies a stock code, accepting both `600000` and `600000.SH` forms.
///
/// Returns [`BlockType::OTHER`] with an error when the code cannot be parsed,
/// and [`BlockType::OTHER`] without an error for an unknown market, matching Go.
pub fn block(code: &str) -> Result<BlockType, Error> {
    let (market, symbol) = decode_stock_code(code)?;
    // The Go implementation always appends `.SH` here; block classification only
    // depends on the code prefix, so preserving that behaviour is intentional.
    let new_code = format!("{}.SH", symbol);
    Ok(match market {
        Market::SH | Market::SZ | Market::BJ => get_stock_block(&new_code),
        Market::HK => BlockType::HK,
        Market::USA => BlockType::US,
        _ => BlockType::OTHER,
    })
}

/// Classifies a six-digit A-share code by prefix, accepting optional `.SH/.SZ/.BJ`
/// suffixes. Non-six-digit input maps to [`BlockType::OTHER`].
pub fn get_stock_block(code: &str) -> BlockType {
    let code = code
        .strip_suffix(".SH")
        .or_else(|| code.strip_suffix(".SZ"))
        .or_else(|| code.strip_suffix(".BJ"))
        .unwrap_or(code);

    if code.len() != 6 {
        return BlockType::OTHER;
    }
    if code.starts_with("688") {
        return BlockType::STAR;
    }
    if code.starts_with('3') {
        return BlockType::CHI_NEXT;
    }
    if code.starts_with('9') {
        return BlockType::BJSE;
    }
    if code.starts_with('0') || code.starts_with('6') {
        return BlockType::MAIN_BOARD;
    }
    BlockType::OTHER
}

/// Returns the canonical `CODE.SUFFIX` form for a code, if the prefix rules can
/// identify a market. Mirrors Go `types.StockPrefix`.
pub fn stock_code_with_suffix(code: &str) -> String {
    stock_prefix(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_by_prefix() {
        assert_eq!(get_stock_block("600000"), BlockType::MAIN_BOARD);
        assert_eq!(get_stock_block("000001"), BlockType::MAIN_BOARD);
        assert_eq!(get_stock_block("688001"), BlockType::STAR);
        assert_eq!(get_stock_block("300750"), BlockType::CHI_NEXT);
        assert_eq!(get_stock_block("920001"), BlockType::BJSE);
        assert_eq!(get_stock_block("830799"), BlockType::OTHER);
        assert_eq!(get_stock_block("600000.SH"), BlockType::MAIN_BOARD);
        assert_eq!(get_stock_block("123"), BlockType::OTHER);
    }

    #[test]
    fn block_by_market() {
        assert_eq!(block("000001.SZ").unwrap(), BlockType::MAIN_BOARD);
        assert_eq!(block("600000").unwrap(), BlockType::MAIN_BOARD);
        assert_eq!(block("00700.HK").unwrap(), BlockType::HK);
        assert_eq!(block("AAPL.US").unwrap(), BlockType::US);
        assert!(block("bad-code").is_err());
    }
}
