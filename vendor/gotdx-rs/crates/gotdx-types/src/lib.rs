//! Market/type constants and stock-code helpers, mirroring the Go `types` package.
//!
//! This crate is pure data/utility code: no network or async runtime is required.

#![deny(unsafe_code)]

pub mod block;
pub mod code;
pub mod constants;
pub mod error;
pub mod kline;
pub mod market;

pub use block::{block, get_stock_block, BlockType};
pub use code::{
    clean_code, decode_stock_code, detect_market, index_prefix, is_bj_stock, is_etf, is_index,
    is_sh_stock, is_stock, is_sz_stock, stock_prefix,
};
pub use error::Error;
pub use kline::{Adjust, KLineType};
pub use market::Market;

/// Returns the raw `u8` value of a market, as used by protocol request fields.
pub const fn market_u8(market: Market) -> u8 {
    market.as_u8()
}
