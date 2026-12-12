//! Shared errors for protocol, transport, and local-data operations.

use std::{error, fmt, io};

/// Errors shared by all TDX modules.
#[derive(Debug)]
pub enum Error {
    /// An underlying I/O failure. The original error is preserved as the source.
    Io(io::Error),
    /// A malformed or inconsistent protocol frame.
    InvalidFrame(String),
    /// Invalid decoded data, numeric input, or local-file contents.
    InvalidData(String),
    /// A security code that cannot be validated or assigned to a market.
    InvalidCode(String),
    /// An operation exceeded its deadline.
    Timeout,
    /// The transport is no longer connected.
    Disconnected,
    /// A recognized but unsupported operation, market, or wire value.
    Unsupported(String),
}

/// The result type used throughout the crate.
pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "I/O error: {err}"),
            Self::InvalidFrame(message) => write!(f, "invalid frame: {message}"),
            Self::InvalidData(message) => write!(f, "invalid data: {message}"),
            Self::InvalidCode(code) => write!(f, "invalid security code: {code}"),
            Self::Timeout => f.write_str("operation timed out"),
            Self::Disconnected => f.write_str("transport disconnected"),
            Self::Unsupported(message) => write!(f, "unsupported: {message}"),
        }
    }
}

impl error::Error for Error {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error as _;

    #[test]
    fn io_conversion_preserves_kind_and_source() {
        let err = Error::from(io::Error::new(io::ErrorKind::UnexpectedEof, "short read"));
        assert!(err.source().is_some());
        assert!(err.to_string().contains("short read"));
        match err {
            Error::Io(source) => assert_eq!(source.kind(), io::ErrorKind::UnexpectedEof),
            other => panic!("expected I/O error, got {other:?}"),
        }
    }

    #[test]
    fn domain_errors_have_messages_and_no_source() {
        let errors = [
            Error::InvalidFrame("length mismatch".into()),
            Error::InvalidData("invalid date".into()),
            Error::InvalidCode("bad".into()),
            Error::Timeout,
            Error::Disconnected,
            Error::Unsupported("market".into()),
        ];
        for err in errors {
            assert!(!err.to_string().is_empty());
            assert!(err.source().is_none());
        }
    }
}
