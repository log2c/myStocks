use std::io::Read;
use std::time::{Duration, Instant};

use flate2::read::ZlibDecoder;
use gotdx_proto::wire::{RespHeader, MESSAGE_HEADER_BYTES, MESSAGE_MAX_BYTES};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Mutex;

use crate::error::{Error, Result};
use crate::options::ConnectorHandle;

/// One pooled TCP connection with a per-connection serialization lock.
pub(crate) struct PooledConn {
    pub addr: String,
    stream: Mutex<TcpStream>,
    last_used: std::sync::Mutex<Instant>,
}

impl PooledConn {
    pub async fn connect(
        addr: &str,
        timeout: Duration,
        connector: Option<&ConnectorHandle>,
    ) -> Result<Self> {
        let stream = match connector {
            Some(connector) => tokio::time::timeout(timeout, connector.0.connect(addr))
                .await
                .map_err(|_| Error::Timeout(format!("dial {addr}")))??,
            None => tokio::time::timeout(timeout, TcpStream::connect(addr))
                .await
                .map_err(|_| Error::Timeout(format!("dial {addr}")))??,
        };
        stream.set_nodelay(true).ok();
        enable_keepalive(&stream);
        Ok(Self {
            addr: addr.to_string(),
            stream: Mutex::new(stream),
            last_used: std::sync::Mutex::new(Instant::now()),
        })
    }

    pub async fn exchange(
        &self,
        request: &[u8],
        timeout: Duration,
        max_retry_times: usize,
    ) -> Result<(RespHeader, Vec<u8>)> {
        let mut stream = self.stream.lock().await;
        let result = tokio::time::timeout(timeout, async {
            write_all_with_retry(&mut stream, request, max_retry_times).await?;
            let mut header_bytes = [0u8; MESSAGE_HEADER_BYTES];
            stream.read_exact(&mut header_bytes).await?;
            let header = RespHeader::parse(&header_bytes)?;
            let size = usize::from(header.zip_size);
            if size > MESSAGE_MAX_BYTES {
                return Err(Error::Protocol(gotdx_proto::Error::TooLarge(size)));
            }
            let mut payload = vec![0u8; size];
            stream.read_exact(&mut payload).await?;
            if header.zip_size != header.un_zip_size {
                payload = unzip_payload(&payload, header.un_zip_size)?;
            }
            Ok::<_, Error>((header, payload))
        })
        .await;

        match result {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(err)) => Err(err),
            Err(_) => Err(Error::Timeout(format!("exchange with {}", self.addr))),
        }
    }

    pub fn touch(&self) {
        if let Ok(mut last_used) = self.last_used.lock() {
            *last_used = Instant::now();
        }
    }

    pub fn last_used(&self) -> Instant {
        self.last_used
            .lock()
            .map(|value| *value)
            .unwrap_or_else(|poisoned| *poisoned.into_inner())
    }
}

async fn write_all_with_retry(
    stream: &mut TcpStream,
    request: &[u8],
    max_retry_times: usize,
) -> Result<()> {
    let mut written = 0usize;
    let mut retries = 0usize;
    while written < request.len() {
        match stream.write(&request[written..]).await {
            Ok(0) => {
                retries += 1;
                if retries > max_retry_times {
                    return Err(Error::Io(std::io::Error::new(
                        std::io::ErrorKind::WriteZero,
                        "short write",
                    )));
                }
            }
            Ok(n) => {
                written += n;
                retries = 0;
            }
            Err(err) => {
                retries += 1;
                if retries > max_retry_times {
                    return Err(Error::Io(err));
                }
            }
        }
    }
    Ok(())
}

fn unzip_payload(payload: &[u8], unzip_size: u16) -> Result<Vec<u8>> {
    let max_size = MESSAGE_MAX_BYTES * 8;
    if usize::from(unzip_size) > max_size {
        return Err(Error::Protocol(gotdx_proto::Error::TooLarge(usize::from(
            unzip_size,
        ))));
    }
    let decoder = ZlibDecoder::new(payload);
    let mut limited = decoder.take((max_size + 1) as u64);
    let mut out = Vec::with_capacity(usize::from(unzip_size));
    limited
        .read_to_end(&mut out)
        .map_err(|err| Error::Protocol(gotdx_proto::Error::Decode(format!("zlib: {err}"))))?;
    if out.len() > max_size {
        return Err(Error::Protocol(gotdx_proto::Error::TooLarge(out.len())));
    }
    Ok(out)
}

fn enable_keepalive(stream: &TcpStream) {
    // Best-effort parity with Go: 15s idle, 5s interval, 3 probes.
    let sock = socket2::SockRef::from(stream);
    let keepalive = socket2::TcpKeepalive::new()
        .with_time(Duration::from_secs(15))
        .with_interval(Duration::from_secs(5));
    // `with_retries` is only exposed by socket2 on Unix targets.
    #[cfg(not(target_os = "windows"))]
    let keepalive = keepalive.with_retries(3);
    let _ = sock.set_keepalive(true);
    let _ = sock.set_tcp_keepalive(&keepalive);
}
