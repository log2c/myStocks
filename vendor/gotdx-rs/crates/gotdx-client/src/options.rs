use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpStream;

use crate::hosts::{
    ex_host_addresses, mac_ex_host_addresses, mac_host_addresses, main_host_addresses,
};

/// Client connection mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Main,
    Ex,
    Mac,
    MacEx,
}

impl Mode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Mode::Main => "main",
            Mode::Ex => "ex",
            Mode::Mac => "mac",
            Mode::MacEx => "mac_ex",
        }
    }
}

/// Pluggable TCP connector.
///
/// The default dialer is [`tokio::net::TcpStream::connect`]. Applications that
/// need an HTTP CONNECT / SOCKS5 proxy or a bound network interface install a
/// connector on the builder. The connector receives the target `host:port`
/// chosen by the pool and must return a connected stream.
pub trait Connector: Send + Sync + std::fmt::Debug {
    fn connect<'a>(
        &'a self,
        addr: &'a str,
    ) -> Pin<Box<dyn Future<Output = crate::Result<TcpStream>> + Send + 'a>>;
}

/// Cloneable handle passed to the connection pool.
#[derive(Clone)]
pub struct ConnectorHandle(pub Arc<dyn Connector>);

impl std::fmt::Debug for ConnectorHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ConnectorHandle(..)")
    }
}

/// Mutable client configuration.
#[derive(Debug, Clone)]
pub struct ClientOptions {
    pub mode: Mode,
    pub tcp_address: String,
    pub tcp_address_pool: Vec<String>,
    pub ex_tcp_address: String,
    pub ex_tcp_address_pool: Vec<String>,
    pub mac_tcp_address: String,
    pub mac_tcp_address_pool: Vec<String>,
    pub mac_ex_tcp_address: String,
    pub mac_ex_tcp_address_pool: Vec<String>,
    pub max_retry_times: usize,
    pub timeout: Duration,
    pub pool_size: usize,
    pub disable_empty_node_switch: bool,
    pub guard_enabled: bool,
    pub guard_fail_threshold: u32,
    pub guard_open_timeout: Duration,
    pub futures_calendar_path: Option<String>,
    /// Optional custom dialer; `None` uses direct TCP.
    pub connector: Option<ConnectorHandle>,
}

impl ClientOptions {
    /// Builds the defaults for a mode: first built-in host as the primary address,
    /// the remainder as the address pool.
    pub fn for_mode(mode: Mode) -> Self {
        let (address, pool) = match mode {
            Mode::Main => split_defaults(main_host_addresses()),
            Mode::Ex => split_defaults(ex_host_addresses()),
            Mode::Mac => split_defaults(mac_host_addresses()),
            Mode::MacEx => split_defaults(mac_ex_host_addresses()),
        };
        let mut options = Self {
            mode,
            tcp_address: address.clone(),
            tcp_address_pool: pool.clone(),
            ex_tcp_address: String::new(),
            ex_tcp_address_pool: Vec::new(),
            mac_tcp_address: String::new(),
            mac_tcp_address_pool: Vec::new(),
            mac_ex_tcp_address: String::new(),
            mac_ex_tcp_address_pool: Vec::new(),
            max_retry_times: 3,
            timeout: Duration::from_secs(2),
            pool_size: 3,
            disable_empty_node_switch: false,
            guard_enabled: true,
            guard_fail_threshold: 5,
            guard_open_timeout: Duration::from_secs(5),
            futures_calendar_path: None,
            connector: None,
        };
        match mode {
            Mode::Main => {}
            Mode::Ex => {
                options.ex_tcp_address = address;
                options.ex_tcp_address_pool = pool;
                let (a, p) = split_defaults(main_host_addresses());
                options.tcp_address = a;
                options.tcp_address_pool = p;
            }
            Mode::Mac => {
                options.mac_tcp_address = address;
                options.mac_tcp_address_pool = pool;
            }
            Mode::MacEx => {
                options.mac_ex_tcp_address = address;
                options.mac_ex_tcp_address_pool = pool;
            }
        }
        options
    }

    /// All candidate addresses for the configured mode, primary first.
    pub fn addresses(&self) -> Vec<String> {
        let (primary, pool) = match self.mode {
            Mode::Main => (&self.tcp_address, &self.tcp_address_pool),
            Mode::Ex => (&self.ex_tcp_address, &self.ex_tcp_address_pool),
            Mode::Mac => (&self.mac_tcp_address, &self.mac_tcp_address_pool),
            Mode::MacEx => (&self.mac_ex_tcp_address, &self.mac_ex_tcp_address_pool),
        };
        let mut out = Vec::with_capacity(1 + pool.len());
        if !primary.is_empty() {
            out.push(primary.clone());
        }
        out.extend(pool.iter().cloned());
        out
    }

    pub fn effective_timeout(&self) -> Duration {
        if self.timeout.is_zero() {
            Duration::from_secs(2)
        } else {
            self.timeout
        }
    }
}

fn split_defaults(addresses: Vec<String>) -> (String, Vec<String>) {
    let mut iter = addresses.into_iter();
    let primary = iter.next().unwrap_or_default();
    (primary, iter.collect())
}

/// Builder returned by [`crate::Client::main`] and friends.
#[derive(Debug, Clone)]
pub struct ClientBuilder {
    options: ClientOptions,
}

impl ClientBuilder {
    pub fn new(mode: Mode) -> Self {
        Self {
            options: ClientOptions::for_mode(mode),
        }
    }

    pub fn with_options(options: ClientOptions) -> Self {
        Self { options }
    }

    pub fn options(&self) -> &ClientOptions {
        &self.options
    }

    pub fn tcp_address(mut self, address: impl Into<String>) -> Self {
        self.options.tcp_address = address.into();
        self
    }

    pub fn tcp_address_pool(mut self, addresses: impl IntoIterator<Item = String>) -> Self {
        self.options.tcp_address_pool = addresses.into_iter().collect();
        self
    }

    pub fn ex_tcp_address(mut self, address: impl Into<String>) -> Self {
        self.options.ex_tcp_address = address.into();
        self
    }

    pub fn ex_tcp_address_pool(mut self, addresses: impl IntoIterator<Item = String>) -> Self {
        self.options.ex_tcp_address_pool = addresses.into_iter().collect();
        self
    }

    pub fn mac_tcp_address(mut self, address: impl Into<String>) -> Self {
        self.options.mac_tcp_address = address.into();
        self
    }

    pub fn mac_tcp_address_pool(mut self, addresses: impl IntoIterator<Item = String>) -> Self {
        self.options.mac_tcp_address_pool = addresses.into_iter().collect();
        self
    }

    pub fn mac_ex_tcp_address(mut self, address: impl Into<String>) -> Self {
        self.options.mac_ex_tcp_address = address.into();
        self
    }

    pub fn mac_ex_tcp_address_pool(mut self, addresses: impl IntoIterator<Item = String>) -> Self {
        self.options.mac_ex_tcp_address_pool = addresses.into_iter().collect();
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        if !timeout.is_zero() {
            self.options.timeout = timeout;
        }
        self
    }

    pub fn timeout_secs(self, seconds: u64) -> Self {
        self.timeout(Duration::from_secs(seconds))
    }

    /// Go-compatible alias of [`ClientBuilder::timeout_secs`].
    #[allow(non_snake_case)]
    pub fn WithTimeoutSec(self, seconds: u64) -> Self {
        self.timeout_secs(seconds)
    }

    /// Sets the SQLite futures trade-calendar path used by MAC K-lines.
    pub fn futures_calendar_path(mut self, path: impl Into<String>) -> Self {
        let path = path.into();
        if !path.trim().is_empty() {
            self.options.futures_calendar_path = Some(path);
        }
        self
    }

    /// Go-compatible alias of [`ClientBuilder::futures_calendar_path`].
    #[allow(non_snake_case)]
    pub fn WithFuturesCalendarPath(self, path: impl Into<String>) -> Self {
        self.futures_calendar_path(path)
    }

    pub fn pool_size(mut self, size: usize) -> Self {
        if size > 0 {
            self.options.pool_size = size;
        }
        self
    }

    /// Installs a custom TCP connector used for every pooled dial.
    pub fn connector(mut self, connector: Arc<dyn Connector>) -> Self {
        self.options.connector = Some(ConnectorHandle(connector));
        self
    }

    pub fn max_retry_times(mut self, retries: usize) -> Self {
        self.options.max_retry_times = retries;
        self
    }

    /// Enables single-connection mode: pool size 1 and empty-node switching off.
    pub fn single_connection_mode(mut self) -> Self {
        self.options.pool_size = 1;
        self.options.disable_empty_node_switch = true;
        self
    }

    pub fn empty_node_switch_disabled(mut self, disabled: bool) -> Self {
        self.options.disable_empty_node_switch = disabled;
        self
    }

    pub fn guard_disabled(mut self, disabled: bool) -> Self {
        self.options.guard_enabled = !disabled;
        self
    }

    pub fn guard_config(mut self, fail_threshold: u32, open_timeout: Duration) -> Self {
        if fail_threshold > 0 {
            self.options.guard_fail_threshold = fail_threshold;
        }
        if !open_timeout.is_zero() {
            self.options.guard_open_timeout = open_timeout;
        }
        self
    }

    pub fn build(self) -> crate::Client {
        crate::Client::from_options(self.options)
    }
}
