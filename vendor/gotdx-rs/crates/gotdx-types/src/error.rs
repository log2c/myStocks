/// Error type for the `types` package.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The supplied code is not a `CODE.SUFFIX` shaped stock code.
    #[error("股票代码错误,例如:000001.SZ")]
    InvalidStockCode,
    /// The supplied code does not contain a code segment before `.`.
    #[error("empty stock code")]
    EmptyStockCode,
}

/// Error value mirroring Go `types.ErrBadData`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadData;

impl std::fmt::Display for BadData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("more than 8M data")
    }
}

impl std::error::Error for BadData {}

/// Go-compatible exported error value.
#[allow(non_upper_case_globals)]
pub static ErrBadData: BadData = BadData;
