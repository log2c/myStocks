//! Errors are separated by transport, framing, decoding and business semantics.
use std::io;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorClass {
    Transport,
    Protocol,
    Data,
    Configuration,
    Cancelled,
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("{operation}: {source}")]
    Transport {
        operation: &'static str,
        #[source]
        source: io::Error,
    },
    #[error("{operation} timed out")]
    Timeout { operation: &'static str },
    #[error("request cancelled")]
    Cancelled,
    #[error("TDX client has shut down")]
    Shutdown,
    #[error("invalid configuration: {0}")]
    Config(String),
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("protocol 0x{method:04x} at byte {offset}: {message}")]
    Protocol {
        method: u16,
        offset: usize,
        message: String,
    },
    #[error("proxy rejected connection ({kind}, status {status})")]
    Proxy { kind: &'static str, status: u16 },
    #[error("proxy authentication failed")]
    ProxyAuthentication,
    #[error("TDX returned no {0}")]
    NoData(&'static str),
    #[error("incomplete {operation}: received {received}, expected {expected}")]
    Incomplete {
        operation: &'static str,
        received: usize,
        expected: usize,
    },
    #[error("invalid market data: {0}")]
    Data(String),
    #[error("no usable server in the {0} pool")]
    NoServers(&'static str),
}

impl Error {
    pub fn class(&self) -> ErrorClass {
        match self {
            Self::Transport { .. } | Self::Timeout { .. } | Self::NoServers(_) => {
                ErrorClass::Transport
            }
            Self::Protocol { .. } => ErrorClass::Protocol,
            Self::Config(_)
            | Self::InvalidRequest(_)
            | Self::ProxyAuthentication
            | Self::Proxy { .. } => ErrorClass::Configuration,
            Self::Cancelled | Self::Shutdown => ErrorClass::Cancelled,
            Self::NoData(_) | Self::Incomplete { .. } | Self::Data(_) => ErrorClass::Data,
        }
    }

    /// Only these errors may penalize a node and trigger automatic failover.
    pub fn is_transport(&self) -> bool {
        self.class() == ErrorClass::Transport
    }

    pub(crate) fn io(operation: &'static str, source: io::Error) -> Self {
        Self::Transport { operation, source }
    }

    pub(crate) fn protocol(method: u16, offset: usize, message: impl Into<String>) -> Self {
        Self::Protocol {
            method,
            offset,
            message: message.into(),
        }
    }
}
