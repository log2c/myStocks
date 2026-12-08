use std::io;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{capability} is unsupported on {platform}")]
    Unsupported {
        capability: &'static str,
        platform: &'static str,
    },
    #[error("{operation} must run on the application's main/UI thread")]
    WrongThread { operation: &'static str },
    #[error("invalid {field}: {message}")]
    InvalidInput {
        field: &'static str,
        message: String,
    },
    #[error("invalid native window: {0}")]
    InvalidWindow(String),
    #[error("network interface {0:?} does not exist")]
    InterfaceNotFound(String),
    #[error("network interface {0:?} is not operational")]
    InterfaceDown(String),
    #[error("network interface {interface:?} has no usable {family} configuration")]
    InterfaceAddressFamily {
        interface: String,
        family: &'static str,
    },
    #[error("{operation}: {source}")]
    Io {
        operation: &'static str,
        #[source]
        source: io::Error,
    },
    #[error("{operation}: {message}")]
    Native {
        operation: &'static str,
        message: String,
    },
    #[error("another instance owns {0}")]
    AlreadyRunning(String),
}

impl Error {
    pub(crate) fn unsupported(capability: &'static str) -> Self {
        Self::Unsupported {
            capability,
            platform: std::env::consts::OS,
        }
    }

    pub(crate) fn io(operation: &'static str, source: io::Error) -> Self {
        Self::Io { operation, source }
    }

    pub(crate) fn native(operation: &'static str, error: impl std::fmt::Display) -> Self {
        Self::Native {
            operation,
            message: error.to_string(),
        }
    }

    pub(crate) fn invalid(field: &'static str, message: impl Into<String>) -> Self {
        Self::InvalidInput {
            field,
            message: message.into(),
        }
    }
}
