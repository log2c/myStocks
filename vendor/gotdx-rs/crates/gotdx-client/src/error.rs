/// Error type for the async client.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("timeout: {0}")]
    Timeout(String),
    #[error("protocol error: {0}")]
    Protocol(#[from] gotdx_proto::Error),
    #[error("circuit open")]
    CircuitOpen,
    #[error("no available connection")]
    NoAvailableConnection,
    #[error("client closed")]
    ClientClosed,
    #[error("no tcp address configured")]
    NoTcpAddress,
    #[error("no reachable hosts")]
    NoReachableHosts,
    #[error("market/code count mismatch")]
    MarketCodeCount,
    #[error("unsupported client mode for this operation: {0}")]
    UnsupportedMode(&'static str),
    #[error("invalid input: {0}")]
    InvalidInput(String),
}

pub type Result<T> = std::result::Result<T, Error>;
