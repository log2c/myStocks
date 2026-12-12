//! Tokio transports for standard (7709) and extended (7727) market-data servers.
//!
//! Connections are explicit: no handshake, reconnect, heartbeat, or retry is sent.
//! Each request gets a connection-local identifier; caller-supplied identifiers
//! and prefixes are replaced by the transport's identifier and dialect prefix.

pub mod exhq;
pub mod mac;
pub mod standard;

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    net::{tcp::OwnedReadHalf, tcp::OwnedWriteHalf, TcpStream, ToSocketAddrs},
    sync::{oneshot, watch, Mutex as AsyncMutex},
    task::JoinHandle,
    time::timeout,
};

use crate::{
    protocol::{
        Frame, Response, MAX_FRAME_LENGTH, PREFIX, RESPONSE_HEADER_LENGTH, RESPONSE_MARKER,
    },
    Error, Result,
};

const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
type Reply = oneshot::Sender<Result<Response>>;

#[derive(Default)]
struct Pending {
    closed: bool,
    replies: HashMap<u32, Reply>,
}

struct State {
    pending: Mutex<Pending>,
    next_id: AtomicU32,
    request_timeout: Mutex<Duration>,
    closed: watch::Sender<bool>,
}

impl State {
    fn allocate_id(&self) -> Result<u32> {
        // Never reuse an ID on this connection: a very late response must not
        // satisfy an unrelated request after the counter wraps.
        let mut current = self.next_id.load(Ordering::Relaxed);
        loop {
            let next = current.checked_add(1).ok_or_else(|| {
                Error::InvalidData("connection message identifiers exhausted".into())
            })?;
            match self.next_id.compare_exchange_weak(
                current,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Ok(next),
                Err(actual) => current = actual,
            }
        }
    }

    fn is_closed(&self) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .closed
    }

    fn disconnect(&self) {
        let replies = {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            pending.closed = true;
            std::mem::take(&mut pending.replies)
        };
        self.closed.send_replace(true);
        for (_, reply) in replies {
            let _ = reply.send(Err(Error::Disconnected));
        }
    }
}

// Synchronous removal also handles callers dropping/aborting a request future.
struct PendingGuard {
    state: Arc<State>,
    id: u32,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        self.state
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replies
            .remove(&self.id);
    }
}

// Cancelling write_all after a partial write leaves the stream unusable. A
// timeout/cancellation during a write therefore disconnects the whole transport.
struct DisconnectGuard {
    state: Arc<State>,
    armed: bool,
}

impl Drop for DisconnectGuard {
    fn drop(&mut self) {
        if self.armed {
            self.state.disconnect();
        }
    }
}

/// One live connection. Cloning shares the socket, its reader task and its
/// pending-reply table, so clones may issue concurrent requests and see each
/// other's replies; the connection closes when the last clone is dropped.
pub struct Transport {
    state: Arc<State>,
    writer: Arc<AsyncMutex<OwnedWriteHalf>>,
    reader: Arc<JoinHandle<()>>,
    prefix: u8,
    /// Number of live clones. `Arc::strong_count` cannot be used here because
    /// the reader task also holds the state, so a detached handle would keep
    /// the socket open after every client was dropped.
    handles: Arc<std::sync::atomic::AtomicUsize>,
}

impl Transport {
    fn from_stream(stream: TcpStream, prefix: u8) -> Self {
        let (read, write) = stream.into_split();
        let (closed, mut shutdown) = watch::channel(false);
        let state = Arc::new(State {
            pending: Mutex::new(Pending::default()),
            next_id: AtomicU32::new(0),
            request_timeout: Mutex::new(DEFAULT_REQUEST_TIMEOUT),
            closed,
        });
        let reader_state = Arc::clone(&state);
        let reader = tokio::spawn(async move {
            let _disconnect = DisconnectGuard {
                state: Arc::clone(&reader_state),
                armed: true,
            };
            let mut read = BufReader::new(read);
            loop {
                let bytes = tokio::select! {
                    biased;
                    _ = shutdown.changed() => break,
                    result = read_wire_frame(&mut read) => match result {
                        Ok(bytes) => bytes,
                        Err(_) => break,
                    },
                };
                let id = u32::from_le_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]);
                let response = Response::decode(&bytes);
                let reply = reader_state
                    .pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .replies
                    .remove(&id);
                if let Some(reply) = reply {
                    let _ = reply.send(response);
                }
                // A malformed body has a known wire boundary. Fail only its
                // request and continue reading subsequent independent frames.
            }
        });
        Self {
            state,
            writer: Arc::new(AsyncMutex::new(write)),
            reader: Arc::new(reader),
            prefix,
            handles: Arc::new(std::sync::atomic::AtomicUsize::new(1)),
        }
    }

    fn encode(&self, frame: &Frame) -> Result<Vec<u8>> {
        // Validate before copying: Frame::encode rejects oversized payloads.
        let mut bytes = frame.encode()?;
        bytes[0] = self.prefix;
        Ok(bytes)
    }

    async fn write(&self, bytes: &[u8]) -> Result<()> {
        let mut shutdown = self.state.closed.subscribe();
        if self.state.is_closed() {
            return Err(Error::Disconnected);
        }
        tokio::select! {
            biased;
            _ = shutdown.changed() => Err(Error::Disconnected),
            result = async {
                let mut writer = self.writer.lock().await;
                if self.state.is_closed() {
                    return Err(Error::Disconnected);
                }
                let mut guard = DisconnectGuard {
                    state: Arc::clone(&self.state),
                    armed: true,
                };
                writer.write_all(bytes).await?;
                guard.armed = false;
                Ok(())
            } => result,
        }
    }

    async fn request(&self, frame: &Frame) -> Result<Response> {
        let mut bytes = self.encode(frame)?;
        let (reply, receiver) = oneshot::channel();
        let id = {
            let mut pending = self.state.pending.lock().unwrap_or_else(|e| e.into_inner());
            if pending.closed {
                return Err(Error::Disconnected);
            }
            let id = self.state.allocate_id()?;
            pending.replies.insert(id, reply);
            id
        };
        let _pending = PendingGuard {
            state: Arc::clone(&self.state),
            id,
        };
        bytes[1..5].copy_from_slice(&id.to_le_bytes());
        let duration = self.request_timeout();
        timeout(duration, async {
            self.write(&bytes).await?;
            receiver.await.map_err(|_| Error::Disconnected)?
        })
        .await
        .map_err(|_| Error::Timeout)?
    }

    /// Send a frame without awaiting its reply.
    ///
    /// The written identifier is always the transport's own freshly allocated
    /// one. Forcing another value (for example the extended dialect's
    /// `seq_id` 1) would leave the real reply unmatched: live extended
    /// servers answer a setup frame with `msg_id` 0.
    async fn write_untracked(&self, frame: &Frame) -> Result<u32> {
        let mut bytes = self.encode(frame)?;
        let id = self.state.allocate_id()?;
        bytes[1..5].copy_from_slice(&id.to_le_bytes());
        timeout(self.request_timeout(), self.write(&bytes))
            .await
            .map_err(|_| Error::Timeout)??;
        Ok(id)
    }

    /// Forget a reply that no request is waiting for.
    ///
    /// Untracked writes and setup handshakes still receive an answer on some
    /// servers; dropping the registration keeps it from satisfying a later
    /// request whose identifier happens to match.
    fn drop_pending(&self, msg_id: u32) {
        let mut pending = self.state.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.replies.remove(&msg_id);
    }

    fn request_timeout(&self) -> Duration {
        *self
            .state
            .request_timeout
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn set_request_timeout(&self, duration: Duration) {
        *self
            .state
            .request_timeout
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = duration;
    }

    async fn close(&self) -> Result<()> {
        self.state.disconnect();
        self.reader.abort();
        self.writer.lock().await.shutdown().await?;
        Ok(())
    }
}

impl ExtendedClient {
    /// Reuse a standard-port transport for the extended dialect.
    ///
    /// Both dialects share the frame layout and differ only in request types and
    /// the header prefix, which a caller may override. This is used when one
    /// server address serves directory protocols of both families.
    pub fn from_standard(inner: StandardClient) -> Self {
        // The prefix follows the original transport, never the type name.
        Self::from_transport(inner.into_inner())
    }
}

impl Clone for Transport {
    fn clone(&self) -> Self {
        self.handles
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Self {
            state: Arc::clone(&self.state),
            writer: Arc::clone(&self.writer),
            reader: Arc::clone(&self.reader),
            prefix: self.prefix,
            handles: Arc::clone(&self.handles),
        }
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        // A clone handed to another owner must not close the shared socket.
        if self
            .handles
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel)
            != 1
        {
            return;
        }
        self.state.disconnect();
        self.reader.abort();
    }
}

async fn read_wire_frame(read: &mut BufReader<OwnedReadHalf>) -> Result<Vec<u8>> {
    let mut header = [0u8; RESPONSE_HEADER_LENGTH];
    read.read_exact(&mut header[..4]).await?;
    while header[..4] != RESPONSE_MARKER {
        header.copy_within(1..4, 0);
        read.read_exact(&mut header[3..4]).await?;
    }
    read.read_exact(&mut header[4..]).await?;
    let wire_length =
        RESPONSE_HEADER_LENGTH + usize::from(u16::from_le_bytes([header[12], header[13]]));
    let raw_length =
        RESPONSE_HEADER_LENGTH + usize::from(u16::from_le_bytes([header[14], header[15]]));
    if wire_length > MAX_FRAME_LENGTH || raw_length > MAX_FRAME_LENGTH {
        return Err(Error::InvalidFrame(
            "response exceeds frame size limit".into(),
        ));
    }
    // Both lengths are bounded by the u16 header fields, even if a peer lies.
    let mut bytes = vec![0; wire_length];
    bytes[..RESPONSE_HEADER_LENGTH].copy_from_slice(&header);
    read.read_exact(&mut bytes[RESPONSE_HEADER_LENGTH..])
        .await?;
    Ok(bytes)
}

macro_rules! client {
    ($name:ident, $prefix:expr, $description:literal) => {
        #[doc = $description]
        #[derive(Clone)]
        pub struct $name {
            transport: Transport,
        }

        impl $name {
            /// Open one TCP connection, without a handshake or retries.
            pub async fn connect(addr: impl ToSocketAddrs) -> Result<Self> {
                Ok(Self::from_stream(TcpStream::connect(addr).await?))
            }

            /// Wrap an already-connected stream and start its reader task.
            ///
            /// Must be called inside a Tokio runtime. The default timeout is ten
            /// seconds. No setup request is sent automatically.
            pub fn from_stream(stream: TcpStream) -> Self {
                Self::adopt_stream(stream)
            }

            /// Adopt an existing transport as-is.
            ///
            /// The transport's prefix is already the prefix its peer expects, so
            /// it is not restamped here: a live extended server closes the socket
            /// the moment a request starts with the standard `0x0c`. Use this to
            /// view one connection through either dialect's client type; the
            /// dialects differ in request types, not in the transport.
            pub fn from_transport(transport: Transport) -> Self {
                Self { transport }
            }

            /// Open one connection and stamp this dialect's prefix.
            ///
            /// Unlike [`Self::from_transport`] this always writes `$prefix`, so it
            /// is the constructor to use for a fresh socket of this dialect.
            pub fn adopt_stream(stream: TcpStream) -> Self {
                let mut transport = Transport::from_stream(stream, $prefix);
                transport.prefix = $prefix;
                Self { transport }
            }

            /// Unwrap the transport.
            pub fn into_inner(self) -> Transport {
                self.transport
            }

            /// Set the timeout for future requests and untracked writes.
            ///
            /// The deadline includes waiting for the writer and sending bytes.
            /// Timing out during a partial write closes the connection; timing
            /// out while awaiting a response leaves it available for reuse.
            pub fn set_request_timeout(&self, duration: Duration) {
                self.transport.set_request_timeout(duration);
            }

            /// Configure the timeout while constructing a client.
            pub fn with_request_timeout(self, duration: Duration) -> Self {
                self.set_request_timeout(duration);
                self
            }

            /// Return the timeout used by newly started operations.
            pub fn request_timeout(&self) -> Duration {
                self.transport.request_timeout()
            }

            /// Send a request and await the matching response.
            ///
            /// The input is not modified. Its identifier and prefix are replaced
            /// on the wire. Concurrent requests may complete in any order.
            /// Dropping this future removes its pending response registration.
            pub async fn request(&self, frame: &Frame) -> Result<Response> {
                self.transport.request(frame).await
            }

            /// Send a frame without registering or waiting for its response.
            ///
            /// Useful for explicit setup handshakes. As with `request`, a fresh
            /// identifier and this client's prefix replace the supplied values;
            /// any response to this identifier is ignored.
            pub async fn write_untracked(&self, frame: &Frame) -> Result<()> {
                let _ = self.transport.write_untracked(frame).await?;
                Ok(())
            }

            /// Send a frame without awaiting a reply and return the identifier
            /// written on the wire, so a later reply can be discarded.
            ///
            /// Unlike [`Self::write_untracked`] this reports the wire identifier
            /// even when the dialect overrides it.
            pub async fn send_untracked(&self, frame: &Frame) -> Result<u32> {
                self.transport.write_untracked(frame).await
            }

            /// Forget the reply to `identifier` once it has arrived unrequested.
            ///
            /// Call this after a [`Self::send_untracked`] write whose reply the
            /// caller does not want, so it can never satisfy a later request.
            pub fn discard_reply(&self, identifier: u32) {
                self.transport.drop_pending(identifier);
            }

            /// Fail pending requests, stop the reader, and shut down writes.
            ///
            /// Closing is idempotent. No reconnect is attempted afterward.
            pub async fn close(&self) -> Result<()> {
                self.transport.close().await
            }
        }
    };
}

client!(
    StandardClient,
    PREFIX,
    "Async client for standard TDX market-data servers (prefix `0x0c`)."
);
client!(
    ExtendedClient,
    0x01,
    "Async client for extended TDX market-data servers (prefix `0x01`)."
);
