/// Error type for protocol encoding/decoding.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    #[error("decode error: {0}")]
    Decode(String),
    #[error("encode error: {0}")]
    Encode(String),
    #[error("payload too large: {0} bytes")]
    TooLarge(usize),
    #[error("invalid command code: 0x{0:04x}")]
    InvalidCommand(u16),
}

/// Convenience alias used by the protocol modules.
pub type Result<T> = std::result::Result<T, Error>;
