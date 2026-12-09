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
    let addresses = lookup_host((host, port))
        .await
        .map_err(|error| Error::io("resolve server", error))?;
    let mut last = None;
    for address in addresses {
        if network
            .bind_address
            .is_some_and(|ip| ip.is_ipv4() != address.is_ipv4())
        {
            continue;
        }
        let socket = if address.is_ipv4() {
            TcpSocket::new_v4()
        } else {
            TcpSocket::new_v6()
        }
        .map_err(|error| Error::io("create TCP socket", error))?;
        if let Some(interface) = &network.interface {
            // Platform errors contain interface/OS context, never proxy credentials.
            mystocks_platform::network::bind_socket(&socket, interface, address.is_ipv6())
                .map_err(|_| Error::Config("could not bind selected network interface".into()))?;
        }
        if let Some(ip) = network.bind_address {
            socket
                .bind(SocketAddr::new(ip, 0))
                .map_err(|error| Error::io("bind local address", error))?;
        }
        match socket.connect(address).await {
            Ok(stream) => {
                stream
                    .set_nodelay(true)
                    .map_err(|error| Error::io("configure TCP socket", error))?;
                return Ok(stream);
            }
            Err(error) => last = Some(error),
        }
    }
    Err(last
        .map(|error| Error::io("TCP connect", error))
        .unwrap_or_else(|| Error::Config("no server address matches the local binding".into())))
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
