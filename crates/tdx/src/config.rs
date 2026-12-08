use std::{fmt, net::IpAddr, time::Duration};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::{Error, Result};

/// Sensitive text is never printed by `Debug` and is omitted from serialized configs.
#[derive(Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}
impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

#[derive(Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Credentials {
    pub username: SecretString,
    pub password: SecretString,
}
impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credentials([REDACTED])")
    }
}

/// Proxy credentials are intentionally excluded from serialization and all diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Proxy {
    #[default]
    Direct,
    HttpConnect {
        host: String,
        port: u16,
        #[serde(default, skip_serializing)]
        credentials: Option<Credentials>,
    },
    Socks5 {
        host: String,
        port: u16,
        #[serde(default, skip_serializing)]
        credentials: Option<Credentials>,
        /// Resolve the destination at the proxy, preserving proxy DNS routing.
        #[serde(default = "yes")]
        remote_dns: bool,
    },
}
fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkConfig {
    pub proxy: Proxy,
    /// Bind the outbound socket before connecting, including the proxy hop.
    pub bind_address: Option<IpAddr>,
    /// Native network interface name. Applied by the platform socket binder.
    pub interface: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Server {
    pub name: String,
    pub host: String,
    pub port: u16,
}
impl Server {
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            name: String::new(),
            host: host.into(),
            port,
        }
    }
    pub fn address(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
    pub fn parse(address: &str) -> Result<Self> {
        let address = address.trim();
        let (host, port) = if address.starts_with('[') {
            let end = address
                .find(']')
                .ok_or_else(|| Error::Config("invalid server address".into()))?;
            (
                &address[1..end],
                address[end + 1..].strip_prefix(':').unwrap_or(""),
            )
        } else {
            address
                .rsplit_once(':')
                .ok_or_else(|| Error::Config("server needs host:port".into()))?
        };
        let port = port
            .parse::<u16>()
            .map_err(|_| Error::Config("invalid server port".into()))?;
        let server = Self::new(host.to_ascii_lowercase(), port);
        server.validate()?;
        Ok(server)
    }
    pub(crate) fn validate(&self) -> Result<()> {
        if self.port == 0
            || self.host.is_empty()
            || self.host.chars().any(char::is_control)
            || (self.host.contains(':') && self.host.parse::<IpAddr>().is_err())
            || self
                .host
                .chars()
                .any(|c| c.is_whitespace() || matches!(c, '/' | '@' | '?' | '#' | '\\' | '[' | ']'))
        {
            return Err(Error::Config(
                "server must have a valid host and nonzero port".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ServerSelection {
    #[default]
    Auto,
    /// An index into this pool; a fixed node never falls back to hidden defaults.
    Fixed(usize),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerPool {
    pub servers: Vec<Server>,
    pub selection: ServerSelection,
}
impl ServerPool {
    pub fn custom(servers: Vec<Server>) -> Self {
        Self {
            servers,
            selection: ServerSelection::Auto,
        }
    }
    pub fn fixed(server: Server) -> Self {
        Self {
            servers: vec![server],
            selection: ServerSelection::Fixed(0),
        }
    }
    pub(crate) fn validate(&self) -> Result<()> {
        if self.servers.is_empty() || self.servers.len() > 64 {
            return Err(Error::Config(
                "server pool must contain 1..=64 entries".into(),
            ));
        }
        for server in &self.servers {
            server.validate()?;
        }
        if let ServerSelection::Fixed(index) = self.selection
            && index >= self.servers.len()
        {
            return Err(Error::Config("fixed server is outside its pool".into()));
        }
        Ok(())
    }
}

/// The verified MAC pools used by the source SDK. No HTTP or other fallback hosts.
pub fn default_main_servers() -> Vec<Server> {
    [
        ("行情主站1", "121.36.248.138"),
        ("行情主站2", "123.60.47.136"),
        ("行情主站3", "121.37.207.165"),
    ]
    .into_iter()
    .map(|(name, host)| Server {
        name: name.into(),
        host: host.into(),
        port: 7709,
    })
    .collect()
}
pub fn default_extended_servers() -> Vec<Server> {
    [
        ("扩展行情1", "116.205.135.205"),
        ("扩展行情2", "121.37.232.167"),
    ]
    .into_iter()
    .map(|(name, host)| Server {
        name: name.into(),
        host: host.into(),
        port: 7727,
    })
    .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Timeouts {
    pub connect: Duration,
    pub exchange: Duration,
    pub request: Duration,
    pub idle_probe: Duration,
    pub probe: Duration,
}
impl Default for Timeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(4),
            exchange: Duration::from_secs(5),
            request: Duration::from_secs(30),
            idle_probe: Duration::from_secs(2),
            probe: Duration::from_secs(3),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeepaliveConfig {
    pub enabled: bool,
    pub interval: Duration,
    pub idle_probe_after: Duration,
}
impl Default for KeepaliveConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            interval: Duration::from_secs(20),
            idle_probe_after: Duration::from_secs(20),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PushConfig {
    pub refresh_interval: Duration,
    pub minimum_backoff: Duration,
    pub maximum_backoff: Duration,
}
impl Default for PushConfig {
    fn default() -> Self {
        Self {
            refresh_interval: Duration::from_secs(1),
            minimum_backoff: Duration::from_secs(1),
            maximum_backoff: Duration::from_secs(15),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub main: ServerPool,
    pub extended: ServerPool,
    pub network: NetworkConfig,
    pub timeouts: Timeouts,
    pub keepalive: KeepaliveConfig,
    pub push: PushConfig,
    pub route_cache_ttl: Duration,
    pub failed_node_cooldown: Duration,
    pub catalog_ttl: Duration,
    pub max_response_bytes: usize,
}
impl Config {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn validate(&self) -> Result<()> {
        self.main.validate()?;
        self.extended.validate()?;
        match &self.network.proxy {
            Proxy::Direct => {}
            Proxy::HttpConnect {
                host,
                port,
                credentials,
            }
            | Proxy::Socks5 {
                host,
                port,
                credentials,
                ..
            } => {
                Server::new(host, *port).validate()?;
                if let Some(c) = credentials {
                    if c.username.expose_secret().len() > 255
                        || c.password.expose_secret().len() > 255
                    {
                        return Err(Error::Config("proxy credentials exceed 255 bytes".into()));
                    }
                    if c.username.expose_secret().contains(['\r', '\n'])
                        || c.password.expose_secret().contains(['\r', '\n'])
                    {
                        return Err(Error::Config(
                            "proxy credentials contain invalid characters".into(),
                        ));
                    }
                }
            }
        }
        if let Some(interface) = &self.network.interface
            && (interface.is_empty() || interface.as_bytes().contains(&0))
        {
            return Err(Error::Config("invalid interface name".into()));
        }
        if [
            self.timeouts.connect,
            self.timeouts.exchange,
            self.timeouts.request,
            self.timeouts.idle_probe,
            self.timeouts.probe,
            self.keepalive.interval,
            self.keepalive.idle_probe_after,
            self.push.minimum_backoff,
        ]
        .iter()
        .any(Duration::is_zero)
        {
            return Err(Error::Config(
                "timeouts and intervals must be positive".into(),
            ));
        }
        if self.push.maximum_backoff < self.push.minimum_backoff
            || self.max_response_bytes < 16
            || self.max_response_bytes > 16 * 1024 * 1024
        {
            return Err(Error::Config(
                "invalid backoff or response size bound".into(),
            ));
        }
        Ok(())
    }
}
impl Default for Config {
    fn default() -> Self {
        Self {
            main: ServerPool::custom(default_main_servers()),
            extended: ServerPool::custom(default_extended_servers()),
            network: NetworkConfig::default(),
            timeouts: Timeouts::default(),
            keepalive: KeepaliveConfig::default(),
            push: PushConfig::default(),
            route_cache_ttl: Duration::from_secs(300),
            failed_node_cooldown: Duration::from_secs(60),
            catalog_ttl: Duration::from_secs(1800),
            max_response_bytes: 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RequestOptions {
    pub cancellation: CancellationToken,
    /// Total operation budget, including lane wait, dialing and all pages/retries.
    pub timeout: Option<Duration>,
}
