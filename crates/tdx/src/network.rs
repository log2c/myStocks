//! Outbound sockets, proxy negotiation and the dedicated push channel.
//!
//! The ordinary quote/K-line path is dialled by `gotdx-client` through
//! [`ProxyConnector`], so proxy and interface settings apply to every pooled
//! connection. [`Connection`] remains only for the 0x0547 push socket, which
//! receives server-initiated frames and therefore cannot share the request /
//! response pool.
use std::{
    future::Future,
    io,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gotdx::client::options::Connector;
use mystocks_platform::network::{
    NetworkInterface, bind_socket, resolve_interface, select_source_address,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpSocket, TcpStream, lookup_host},
    time::{Instant, timeout_at},
};
use tokio_util::sync::CancellationToken;

use crate::{
    Error, Result, Server,
    config::*,
    wire::{FrameDecoder, Request, RequestStyle, ResponseFrame},
};

#[derive(Clone)]
pub(crate) struct Context {
    pub request_cancel: CancellationToken,
    pub shutdown: CancellationToken,
    pub deadline: Instant,
}

impl Context {
    pub fn new(
        options: &RequestOptions,
        shutdown: CancellationToken,
        default_timeout: Duration,
    ) -> Self {
        Self {
            request_cancel: options.cancellation.clone(),
            shutdown,
            deadline: Instant::now() + options.timeout.unwrap_or(default_timeout),
        }
    }

    pub async fn run<T>(
        &self,
        operation: &'static str,
        future: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        self.run_until(operation, self.deadline, future).await
    }

    pub async fn limited<T>(
        &self,
        operation: &'static str,
        duration: Duration,
        future: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        self.run_until(
            operation,
            self.deadline.min(Instant::now() + duration),
            future,
        )
        .await
    }

    async fn run_until<T>(
        &self,
        operation: &'static str,
        deadline: Instant,
        future: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        tokio::select! {
            biased;
            _ = self.shutdown.cancelled() => Err(Error::Shutdown),
            _ = self.request_cancel.cancelled() => Err(Error::Cancelled),
            result = timeout_at(deadline, future) => result.unwrap_or(Err(Error::Timeout { operation })),
        }
    }
}

/// Dials one TDX server through the configured proxy/interface.
pub(crate) async fn connect(
    server: &Server,
    network: &NetworkConfig,
    budget: Duration,
    context: &Context,
) -> Result<TcpStream> {
    context
        .limited("connect", budget, dial_server(server, network, budget))
        .await
}

pub(crate) async fn dial_server(
    server: &Server,
    network: &NetworkConfig,
    budget: Duration,
) -> Result<TcpStream> {
    tokio::time::timeout(budget, dial_server_inner(server, network))
        .await
        .map_err(|_| Error::Timeout {
            operation: "TDX connect",
        })?
}

async fn dial_server_inner(server: &Server, network: &NetworkConfig) -> Result<TcpStream> {
    let (host, port) = match &network.proxy {
        Proxy::Direct => (server.host.as_str(), server.port),
        Proxy::HttpConnect { host, port, .. } | Proxy::Socks5 { host, port, .. } => {
            (host.as_str(), *port)
        }
    };
    let mut stream = dial(host, port, network).await?;
    match &network.proxy {
        Proxy::Direct => {}
        Proxy::HttpConnect { credentials, .. } => {
            http_connect(&mut stream, server, credentials.as_ref()).await?
        }
        Proxy::Socks5 {
            credentials,
            remote_dns,
            ..
        } => socks_connect(&mut stream, server, credentials.as_ref(), *remote_dns).await?,
    }
    Ok(stream)
}

async fn dial(host: &str, port: u16, network: &NetworkConfig) -> Result<TcpStream> {
    // Resolve before DNS/dialing so an invalid explicit interface never turns
    // into either a resolver error or an unbound connection.
    let interface = network
        .interface
        .as_deref()
        .map(resolve_interface)
        .transpose()
        .map_err(interface_error)?;
    let addresses = lookup_host((host, port))
        .await
        .map_err(|error| Error::io("resolve server", error))?;
    dial_addresses(
        addresses,
        network,
        interface.as_ref(),
        |socket, iface, ipv6| bind_socket(socket, &iface.stable_id, ipv6),
        select_source_address,
    )
    .await
}

fn interface_error(error: mystocks_platform::Error) -> Error {
    Error::Config(format!(
        "could not bind selected network interface: {error}"
    ))
}

/// Address order, interface binder and route/source selector are injectable.
/// Missing families/routes may try other destinations on this same interface;
/// native binding, invalid route results and explicit source conflicts are fatal.
async fn dial_addresses(
    addresses: impl IntoIterator<Item = SocketAddr>,
    network: &NetworkConfig,
    interface: Option<&NetworkInterface>,
    mut bind_interface: impl FnMut(&TcpSocket, &NetworkInterface, bool) -> mystocks_platform::Result<()>,
    mut select_source: impl FnMut(
        &NetworkInterface,
        SocketAddr,
        Option<IpAddr>,
    ) -> mystocks_platform::Result<Option<SocketAddr>>,
) -> Result<TcpStream> {
    if let Some(iface) = interface {
        if !iface.is_up {
            return Err(interface_error(mystocks_platform::Error::InterfaceDown(
                iface.name.clone(),
            )));
        }
        if let Some(ip) = network.bind_address
            && (ip.is_unspecified() || ip.is_multicast() || !iface.addresses.contains(&ip))
        {
            return Err(Error::Config(
                "bind_address does not belong to the selected network interface".into(),
            ));
        }
    }
    let mut last = None;
    for address in addresses {
        if network
            .bind_address
            .is_some_and(|ip| ip.is_ipv4() != address.is_ipv4())
        {
            continue;
        }
        let source = if let Some(iface) = interface {
            match iface.local_address(address.is_ipv6()) {
                Ok(_) => {}
                Err(error @ mystocks_platform::Error::InterfaceAddressFamily { .. }) => {
                    last = Some(interface_error(error));
                    continue;
                }
                Err(error) => return Err(interface_error(error)),
            }
            let selected = match select_source(iface, address, network.bind_address) {
                Ok(source) => source,
                Err(error @ mystocks_platform::Error::Io { .. })
                    if matches!(&error, mystocks_platform::Error::Io { operation, source }
                        if *operation == "find route on selected interface"
                            && source.kind() == io::ErrorKind::NetworkUnreachable) =>
                {
                    last = Some(interface_error(error));
                    continue;
                }
                Err(error) => return Err(interface_error(error)),
            };
            if let Some(source) = selected {
                if source.is_ipv6() != address.is_ipv6()
                    || source.port() != 0
                    || source.ip().is_unspecified()
                    || source.ip().is_multicast()
                    || !iface.addresses.contains(&source.ip())
                    || network.bind_address.is_some_and(|ip| ip != source.ip())
                    || matches!(source, SocketAddr::V6(source)
                        if source.scope_id() != 0 && source.scope_id() != iface.ipv6_index)
                    || matches!(source, SocketAddr::V6(source)
                        if source.ip().is_unicast_link_local()
                            && source.scope_id() != iface.ipv6_index)
                {
                    return Err(Error::Config(
                        "route source conflicts with the selected interface or bind_address".into(),
                    ));
                }
            } else if cfg!(windows) {
                return Err(Error::Config(
                    "Windows selected interface route returned no source address".into(),
                ));
            }
            selected.or_else(|| {
                network.bind_address.map(|ip| {
                    let mut source = SocketAddr::new(ip, 0);
                    if let SocketAddr::V6(source) = &mut source
                        && source.ip().is_unicast_link_local()
                    {
                        source.set_scope_id(iface.ipv6_index);
                    }
                    source
                })
            })
        } else {
            network.bind_address.map(|ip| SocketAddr::new(ip, 0))
        };
        let socket = if address.is_ipv4() {
            TcpSocket::new_v4()
        } else {
            TcpSocket::new_v6()
        }
        .map_err(|error| Error::io("create TCP socket", error))?;
        if let Some(iface) = interface {
            // Keep native set+verify even when also binding a concrete source.
            bind_interface(&socket, iface, address.is_ipv6()).map_err(interface_error)?;
        }
        if let Some(source) = source {
            // Explicit and automatic sources converge here: bind exactly once.
            // A real bind failure must never retry another address or connect unbound.
            socket
                .bind(source)
                .map_err(|error| Error::io("bind local address", error))?;
        }
        match socket.connect(address).await {
            Ok(stream) => {
                stream
                    .set_nodelay(true)
                    .map_err(|error| Error::io("configure TCP socket", error))?;
                return Ok(stream);
            }
            Err(error) => last = Some(Error::io("TCP connect", error)),
        }
    }
    Err(last.unwrap_or_else(|| Error::Config("no server address matches the local binding".into())))
}

async fn http_connect(
    stream: &mut TcpStream,
    server: &Server,
    credentials: Option<&Credentials>,
) -> Result<()> {
    let address = server.address();
    let mut request = format!(
        "CONNECT {address} HTTP/1.1\r\nHost: {address}\r\nProxy-Connection: Keep-Alive\r\n"
    );
    if let Some(credentials) = credentials {
        let auth = STANDARD.encode(format!(
            "{}:{}",
            credentials.username.expose_secret(),
            credentials.password.expose_secret()
        ));
        request.push_str("Proxy-Authorization: Basic ");
        request.push_str(&auth);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|error| Error::io("HTTP CONNECT write", error))?;
    // Do not overread any bytes belonging to the tunneled TDX response.
    let mut response = Vec::with_capacity(512);
    while !response.ends_with(b"\r\n\r\n") {
        if response.len() >= 16384 {
            return Err(Error::Proxy {
                kind: "http header too large",
                status: 0,
            });
        }
        response.push(
            stream
                .read_u8()
                .await
                .map_err(|error| Error::io("HTTP CONNECT read", error))?,
        );
    }
    let first = response
        .split(|byte| *byte == b'\n')
        .next()
        .unwrap_or_default();
    let first = std::str::from_utf8(first).map_err(|_| Error::Proxy {
        kind: "http invalid status",
        status: 0,
    })?;
    let mut parts = first.split_ascii_whitespace();
    let version = parts.next().unwrap_or_default();
    let status = parts
        .next()
        .and_then(|part| part.parse::<u16>().ok())
        .unwrap_or_default();
    if !version.starts_with("HTTP/1.") || !(200..300).contains(&status) {
        return Err(if status == 407 {
            Error::ProxyAuthentication
        } else {
            Error::Proxy {
                kind: "http",
                status,
            }
        });
    }
    Ok(())
}

async fn socks_connect(
    stream: &mut TcpStream,
    server: &Server,
    credentials: Option<&Credentials>,
    remote_dns: bool,
) -> Result<()> {
    let greeting: &[u8] = if credentials.is_some() {
        &[5, 2, 0, 2]
    } else {
        &[5, 1, 0]
    };
    stream
        .write_all(greeting)
        .await
        .map_err(|error| Error::io("SOCKS5 greeting write", error))?;
    let mut selection = [0; 2];
    stream
        .read_exact(&mut selection)
        .await
        .map_err(|error| Error::io("SOCKS5 greeting read", error))?;
    if selection[0] != 5 {
        return Err(Error::Proxy {
            kind: "socks version",
            status: selection[0] as u16,
        });
    }
    match selection[1] {
        0 => {}
        2 => {
            let credentials = credentials.ok_or(Error::ProxyAuthentication)?;
            let username = credentials.username.expose_secret().as_bytes();
            let password = credentials.password.expose_secret().as_bytes();
            let mut auth = vec![1, username.len() as u8];
            auth.extend_from_slice(username);
            auth.push(password.len() as u8);
            auth.extend_from_slice(password);
            stream
                .write_all(&auth)
                .await
                .map_err(|error| Error::io("SOCKS5 authentication write", error))?;
            let mut reply = [0; 2];
            stream
                .read_exact(&mut reply)
                .await
                .map_err(|error| Error::io("SOCKS5 authentication read", error))?;
            if reply != [1, 0] {
                return Err(Error::ProxyAuthentication);
            }
        }
        _ => return Err(Error::ProxyAuthentication),
    }
    let ip = if let Ok(ip) = server.host.parse::<IpAddr>() {
        Some(ip)
    } else if remote_dns {
        None
    } else {
        Some(
            lookup_host((server.host.as_str(), server.port))
                .await
                .map_err(|error| Error::io("resolve SOCKS5 destination", error))?
                .next()
                .ok_or_else(|| Error::Config("SOCKS5 destination has no address".into()))?
                .ip(),
        )
    };
    let mut request = vec![5, 1, 0];
    match ip {
        Some(IpAddr::V4(ip)) => {
            request.push(1);
            request.extend_from_slice(&ip.octets());
        }
        Some(IpAddr::V6(ip)) => {
            request.push(4);
            request.extend_from_slice(&ip.octets());
        }
        None => {
            if server.host.len() > 255 {
                return Err(Error::Config("SOCKS5 hostname exceeds 255 bytes".into()));
            }
            request.extend_from_slice(&[3, server.host.len() as u8]);
            request.extend_from_slice(server.host.as_bytes());
        }
    }
    request.extend_from_slice(&server.port.to_be_bytes());
    stream
        .write_all(&request)
        .await
        .map_err(|error| Error::io("SOCKS5 connect write", error))?;
    let mut reply = [0; 4];
    stream
        .read_exact(&mut reply)
        .await
        .map_err(|error| Error::io("SOCKS5 connect read", error))?;
    if reply[0] != 5 || reply[1] != 0 || reply[2] != 0 {
        return Err(Error::Proxy {
            kind: "socks",
            status: reply[1] as u16,
        });
    }
    let length = match reply[3] {
        1 => 4,
        4 => 16,
        3 => stream
            .read_u8()
            .await
            .map_err(|error| Error::io("SOCKS5 bound address", error))? as usize,
        _ => {
            return Err(Error::Proxy {
                kind: "socks address",
                status: reply[3] as u16,
            });
        }
    };
    let mut bound = vec![0; length + 2];
    stream
        .read_exact(&mut bound)
        .await
        .map_err(|error| Error::io("SOCKS5 bound address", error))?;
    Ok(())
}

/// Connector installed on every `gotdx-client` pool.
#[derive(Debug)]
pub(crate) struct ProxyConnector {
    network: NetworkConfig,
    timeout: Duration,
}

impl ProxyConnector {
    pub fn new(network: NetworkConfig, timeout: Duration) -> Self {
        Self { network, timeout }
    }
}

impl Connector for ProxyConnector {
    fn connect<'a>(
        &'a self,
        addr: &'a str,
    ) -> Pin<Box<dyn Future<Output = gotdx::Result<TcpStream>> + Send + 'a>> {
        Box::pin(async move {
            let server = Server::parse(addr).map_err(|error| {
                gotdx::Error::Io(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    error.to_string(),
                ))
            })?;
            dial_server(&server, &self.network, self.timeout)
                .await
                .map_err(|error| match error {
                    Error::Timeout { .. } => gotdx::Error::Timeout(format!("dial {addr}")),
                    Error::Config(message) => gotdx::Error::InvalidInput(message),
                    other => gotdx::Error::Io(io::Error::other(other.to_string())),
                })
        })
    }
}

pub(crate) struct Connection {
    pub stream: TcpStream,
    pub decoder: FrameDecoder,
    sequence: u32,
}

impl Connection {
    pub fn new(stream: TcpStream, max_response: usize) -> Self {
        Self {
            stream,
            decoder: FrameDecoder::new(max_response),
            sequence: 0,
        }
    }

    pub async fn exchange(
        &mut self,
        request: &Request,
        budget: Duration,
        context: &Context,
    ) -> Result<Vec<u8>> {
        self.sequence = self.sequence.wrapping_add(1);
        let sequence = self.sequence;
        let bytes = request.encode(sequence)?;
        context
            .limited("TDX exchange", budget, async {
                self.stream
                    .write_all(&bytes)
                    .await
                    .map_err(|error| Error::io("write TDX request", error))?;
                let response = self.read_frame().await?;
                if response.method != request.method {
                    return Err(Error::protocol(
                        response.method,
                        10,
                        "response method does not match request",
                    ));
                }
                if request.style == RequestStyle::Standard
                    && response.sequence != 0
                    && response.sequence != sequence
                {
                    return Err(Error::protocol(
                        response.method,
                        5,
                        "response sequence does not match request",
                    ));
                }
                Ok(response.body)
            })
            .await
    }

    pub async fn read_frame(&mut self) -> Result<ResponseFrame> {
        loop {
            if let Some(frame) = self.decoder.next_frame()? {
                return Ok(frame);
            }
            let mut bytes = [0; 8192];
            let count = self
                .stream
                .read(&mut bytes)
                .await
                .map_err(|error| Error::io("read TDX frame", error))?;
            if count == 0 {
                return Err(Error::io(
                    "read TDX frame",
                    io::ErrorKind::UnexpectedEof.into(),
                ));
            }
            self.decoder.feed(&bytes[..count])?;
        }
    }

    pub async fn write(
        &mut self,
        request: &Request,
        sequence: u32,
        budget: Duration,
        context: &Context,
    ) -> Result<()> {
        let bytes = request.encode(sequence)?;
        context
            .limited("write TDX frame", budget, async {
                self.stream
                    .write_all(&bytes)
                    .await
                    .map_err(|error| Error::io("write TDX frame", error))
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{net::TcpListener, time::timeout};

    fn ipv4_interface() -> NetworkInterface {
        NetworkInterface {
            name: "local-test-interface".into(),
            stable_id: "local-test-id".into(),
            index: 4,
            ipv6_index: 0,
            addresses: vec!["127.0.0.1".parse().unwrap()],
            is_up: true,
            is_loopback: true,
        }
    }

    #[tokio::test]
    async fn ipv6_first_ipv4_only_interface_tries_next_address_with_same_binding() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let interface = ipv4_interface();
        let network = NetworkConfig {
            interface: Some(interface.stable_id.clone()),
            ..Default::default()
        };
        let mut bindings = Vec::new();
        let stream = timeout(
            Duration::from_secs(1),
            dial_addresses(
                [
                    SocketAddr::new("::1".parse().unwrap(), address.port()),
                    address,
                ],
                &network,
                Some(&interface),
                |_, iface, ipv6| {
                    bindings.push((iface.stable_id.clone(), ipv6));
                    Ok(())
                },
                |iface, destination, _| {
                    Ok(Some(SocketAddr::new(
                        iface.local_address(destination.is_ipv6())?,
                        0,
                    )))
                },
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(stream.peer_addr().unwrap(), address);
        assert_eq!(bindings, vec![(interface.stable_id, false)]);
        let local = stream.local_addr().unwrap();
        assert_eq!(local.ip(), "127.0.0.1".parse::<IpAddr>().unwrap());
        let (_, source) = timeout(Duration::from_secs(1), listener.accept())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(source, local);
    }

    #[tokio::test]
    async fn real_interface_binding_failure_stops_before_any_connect_or_retry() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let interface = ipv4_interface();
        let mut attempts = 0;
        let error = dial_addresses(
            [address, address],
            &NetworkConfig::default(),
            Some(&interface),
            |_, _, _| {
                attempts += 1;
                Err(mystocks_platform::Error::Io {
                    operation: "bind socket to selected interface",
                    source: io::Error::new(io::ErrorKind::PermissionDenied, "local bind denied"),
                })
            },
            |_, _, _| Ok(Some("127.0.0.1:0".parse().unwrap())),
        )
        .await
        .unwrap_err();
        assert!(matches!(error, Error::Config(_)));
        assert!(error.to_string().contains("local bind denied"));
        assert_eq!(attempts, 1);
        assert!(
            timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn unsupported_interface_families_never_reach_the_binder() {
        let mut interface = ipv4_interface();
        for zero_index in [false, true] {
            if zero_index {
                interface.index = 0;
            } else {
                interface.addresses.clear();
            }
            let error = dial_addresses(
                ["[::1]:1".parse().unwrap(), "127.0.0.1:1".parse().unwrap()],
                &NetworkConfig::default(),
                Some(&interface),
                |_, _, _| panic!("unsupported families must be skipped before binding"),
                |_, _, _| panic!("unsupported families must be skipped before source selection"),
            )
            .await
            .unwrap_err();
            assert!(matches!(error, Error::Config(_)));
            assert!(error.to_string().contains("no usable IPv4"));
            interface = ipv4_interface();
        }
    }

    #[tokio::test]
    async fn down_interface_is_fatal_even_when_the_address_family_is_unsupported() {
        let mut interface = ipv4_interface();
        interface.is_up = false;
        let error = dial_addresses(
            ["[::1]:1".parse().unwrap()],
            &NetworkConfig::default(),
            Some(&interface),
            |_, _, _| panic!("a down interface cannot be bound"),
            |_, _, _| panic!("a down interface cannot select a source"),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("not operational"));
    }

    #[tokio::test]
    async fn explicit_interface_is_validated_before_target_dns() {
        let network = NetworkConfig {
            interface: Some("myStocks-interface-that-does-not-exist".into()),
            ..Default::default()
        };
        let error = dial("invalid host with spaces", 7709, &network)
            .await
            .unwrap_err();
        assert!(matches!(error, Error::Config(_)));
        assert!(
            error
                .to_string()
                .contains("could not bind selected network interface")
        );
    }

    #[tokio::test]
    async fn route_selection_uses_second_source_and_explicit_source_binds_only_once() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut interface = ipv4_interface();
        // The first address is deliberately unusable; source selection, rather
        // than enumeration order (including APIPA), decides which source to bind.
        interface.addresses.insert(0, "192.0.2.1".parse().unwrap());
        for explicit in [None, Some("127.0.0.1".parse().unwrap())] {
            let network = NetworkConfig {
                bind_address: explicit,
                ..Default::default()
            };
            let mut bindings = 0;
            let stream = timeout(
                Duration::from_secs(1),
                dial_addresses(
                    [address],
                    &network,
                    Some(&interface),
                    |socket, _, _| {
                        // Interface options must be set before the source bind.
                        assert!(
                            socket
                                .local_addr()
                                .map_or(true, |addr| addr.ip().is_unspecified())
                        );
                        bindings += 1;
                        Ok(())
                    },
                    |_, target, requested| {
                        assert_eq!(target, address);
                        assert_eq!(requested, explicit);
                        Ok(Some("127.0.0.1:0".parse().unwrap()))
                    },
                ),
            )
            .await
            .unwrap()
            .unwrap();
            let (_, peer) = timeout(Duration::from_secs(1), listener.accept())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(bindings, 1);
            assert_eq!(stream.local_addr().unwrap(), peer);
            assert_eq!(peer.ip(), "127.0.0.1".parse::<IpAddr>().unwrap());
        }
    }

    #[tokio::test]
    async fn missing_route_tries_other_addresses_on_same_interface_and_retains_reason() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut interface = ipv4_interface();
        interface.ipv6_index = 7;
        interface.addresses.push("::1".parse().unwrap());
        let no_route = || mystocks_platform::Error::Io {
            operation: "find route on selected interface",
            source: io::Error::new(
                io::ErrorKind::NetworkUnreachable,
                "selected IPv6 route unavailable",
            ),
        };
        let mut selected = Vec::new();
        let mut bound = Vec::new();
        let stream = timeout(
            Duration::from_secs(1),
            dial_addresses(
                [
                    SocketAddr::new("::1".parse().unwrap(), address.port()),
                    address,
                ],
                &NetworkConfig::default(),
                Some(&interface),
                |_, iface, ipv6| {
                    bound.push((iface.stable_id.clone(), ipv6));
                    Ok(())
                },
                |iface, target, _| {
                    selected.push((iface.stable_id.clone(), target.is_ipv6()));
                    if target.is_ipv6() {
                        Err(no_route())
                    } else {
                        Ok(Some("127.0.0.1:0".parse().unwrap()))
                    }
                },
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            selected,
            vec![
                (interface.stable_id.clone(), true),
                (interface.stable_id.clone(), false)
            ]
        );
        assert_eq!(bound, vec![(interface.stable_id.clone(), false)]);
        let (_, peer) = listener.accept().await.unwrap();
        assert_eq!(peer, stream.local_addr().unwrap());
        let error = dial_addresses(
            [address, address],
            &NetworkConfig::default(),
            Some(&interface),
            |_, _, _| panic!("no route must never connect or bind"),
            |_, _, _| Err(no_route()),
        )
        .await
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("selected IPv6 route unavailable")
        );
        assert!(
            timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn source_conflicts_and_invalid_selections_never_connect_or_fall_back() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut interface = ipv4_interface();
        interface.addresses.push("192.0.2.1".parse().unwrap());
        for (explicit, selected) in [
            (Some("127.0.0.2"), "127.0.0.1:0"), // not owned by the selected interface
            (Some("0.0.0.0"), "127.0.0.1:0"),
            (Some("127.0.0.1"), "192.0.2.1:0"), // owned, but conflicts with explicit source
            (None, "0.0.0.0:0"),
            (None, "127.0.0.2:0"),
            (None, "[::1]:0"),
            (None, "127.0.0.1:1"),
        ] {
            let network = NetworkConfig {
                bind_address: explicit.map(|ip| ip.parse().unwrap()),
                ..Default::default()
            };
            let error = dial_addresses(
                [address, address],
                &network,
                Some(&interface),
                |_, _, _| panic!("invalid source must fail before native binding"),
                |_, _, _| Ok(Some(selected.parse().unwrap())),
            )
            .await
            .unwrap_err();
            assert!(matches!(error, Error::Config(_)));
        }
        assert!(
            timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn native_source_bind_and_route_validation_failures_stop_before_retry() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut interface = ipv4_interface();
        // Pre-bind the test socket to force the helper's real source bind to
        // fail, without relying on external routing or an unavailable local IP.
        for failure_in_binder in [false, true] {
            let mut selections = 0;
            let error = dial_addresses(
                [address, address],
                &NetworkConfig::default(),
                Some(&interface),
                |socket, _, _| {
                    if failure_in_binder {
                        return Err(mystocks_platform::Error::Native {
                            operation: "verify socket interface binding",
                            message: "kernel did not retain the selected interface".into(),
                        });
                    }
                    // The subsequent source bind must fail rather than be ignored.
                    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
                    Ok(())
                },
                |_, _, _| {
                    selections += 1;
                    Ok(Some("127.0.0.1:0".parse().unwrap()))
                },
            )
            .await
            .unwrap_err();
            assert_eq!(selections, 1);
            if failure_in_binder {
                assert!(error.to_string().contains("kernel did not retain"));
            } else {
                assert!(error.to_string().contains("bind local address"));
            }
        }
        let mut selections = 0;
        let error = dial_addresses(
            [address, address],
            &NetworkConfig::default(),
            Some(&interface),
            |_, _, _| panic!("route verification failure is fatal"),
            |_, _, _| {
                selections += 1;
                Err(mystocks_platform::Error::Native {
                    operation: "validate selected interface route",
                    message: "route index mismatch".into(),
                })
            },
        )
        .await
        .unwrap_err();
        assert_eq!(selections, 1);
        assert!(error.to_string().contains("route index mismatch"));
        interface.index = 0;
        let error = dial_addresses(
            [address],
            &NetworkConfig::default(),
            Some(&interface),
            |_, _, _| panic!("zero index must not mean the default interface"),
            |_, _, _| panic!("zero index cannot select a source"),
        )
        .await
        .unwrap_err();
        assert!(matches!(error, Error::Config(_)));
        assert!(
            timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn no_automatic_source_preserves_native_device_binding() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let interface = ipv4_interface();
        let mut bindings = 0;
        let stream = dial_addresses(
            [address],
            &NetworkConfig::default(),
            Some(&interface),
            |_, _, _| {
                bindings += 1;
                Ok(())
            },
            |_, _, _| Ok(None),
        )
        .await
        .unwrap();
        assert_eq!(bindings, 1);
        let (_, peer) = listener.accept().await.unwrap();
        assert_eq!(peer, stream.local_addr().unwrap());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_real_available_interfaces_bind_best_route_source_before_connect() {
        let interfaces = mystocks_platform::network::interfaces().unwrap();
        let mut checked = 0;
        for interface in interfaces.iter().filter(|iface| iface.is_up) {
            for ipv6 in [false, true] {
                let Ok(ip) = interface.local_address(ipv6) else {
                    continue;
                };
                let mut target = SocketAddr::new(ip, 0);
                if let SocketAddr::V6(target) = &mut target
                    && target.ip().is_unicast_link_local()
                {
                    target.set_scope_id(interface.ipv6_index);
                }
                let listener = TcpListener::bind(target).await.unwrap();
                let target = listener.local_addr().unwrap();
                let expected = select_source_address(interface, target, None)
                    .unwrap()
                    .unwrap();
                for explicit in [None, Some(expected.ip())] {
                    let network = NetworkConfig {
                        interface: Some(interface.stable_id.clone()),
                        bind_address: explicit,
                        ..Default::default()
                    };
                    let stream = timeout(
                        Duration::from_secs(2),
                        dial_addresses(
                            [target],
                            &network,
                            Some(interface),
                            |socket, iface, ipv6| bind_socket(socket, &iface.stable_id, ipv6),
                            select_source_address,
                        ),
                    )
                    .await
                    .unwrap()
                    .unwrap();
                    let (_, peer) = timeout(Duration::from_secs(1), listener.accept())
                        .await
                        .unwrap()
                        .unwrap();
                    assert_eq!(stream.local_addr().unwrap().ip(), expected.ip());
                    assert_eq!(peer, stream.local_addr().unwrap());
                    assert!(interface.addresses.contains(&peer.ip()));
                    checked += 1;
                }
            }
        }
        assert!(checked > 0, "Windows has an operational local IP interface");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_invalid_interface_or_missing_source_never_connects() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let interface = ipv4_interface();
        let network = NetworkConfig {
            interface: Some("myStocks-stale-interface-no-fallback".into()),
            ..Default::default()
        };
        assert!(dial("127.0.0.1", address.port(), &network).await.is_err());
        assert!(
            dial_addresses(
                [address, address],
                &NetworkConfig::default(),
                Some(&interface),
                |_, _, _| panic!("Windows source cannot be absent"),
                |_, _, _| Ok(None),
            )
            .await
            .is_err()
        );
        assert!(
            timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_ipv6_first_uses_real_ipv4_interface_binding_to_local_peer() {
        let mut interface = mystocks_platform::network::interfaces()
            .unwrap()
            .into_iter()
            .find(|iface| iface.is_loopback && iface.local_address(false).is_ok())
            .expect("Windows must expose an operational IPv4 loopback interface");
        // Model a DNS IPv6-first result on an IPv4-only selection, while using
        // the real adapter GUID/index and native socket binder for the IPv4 hop.
        interface.ipv6_index = 0;
        interface.addresses.retain(IpAddr::is_ipv4);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let network = NetworkConfig {
            interface: Some(interface.stable_id.clone()),
            ..Default::default()
        };
        let stream = timeout(
            Duration::from_secs(1),
            dial_addresses(
                [
                    SocketAddr::new("::1".parse().unwrap(), address.port()),
                    address,
                ],
                &network,
                Some(&interface),
                |socket, iface, ipv6| bind_socket(socket, &iface.stable_id, ipv6),
                select_source_address,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(stream.peer_addr().unwrap(), address);
        let expected = select_source_address(&interface, address, None)
            .unwrap()
            .unwrap();
        assert_eq!(stream.local_addr().unwrap().ip(), expected.ip());
        let (_, peer) = timeout(Duration::from_secs(1), listener.accept())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(peer, stream.local_addr().unwrap());
        assert!(bind_socket(&stream, &interface.stable_id, false).is_err());
    }
}
