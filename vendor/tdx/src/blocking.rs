//! Blocking clients, available with the `blocking` feature.
//!
//! Each client owns one persistent Tokio runtime on a dedicated background
//! thread. Reader tasks keep running between calls, and concurrent calls share
//! the async client's request tracking. No runtime is entered on the caller's
//! thread. These methods still block that thread; prefer the async clients from
//! asynchronous code, especially on a single-threaded executor.
//!
//! Connections perform no automatic handshake, heartbeat, reconnect, or retry.
//! Dropping a client stops its runtime and joins its background thread.

use std::{
    future::Future,
    net::{TcpStream, ToSocketAddrs},
    sync::{mpsc, Arc},
    thread::{self, JoinHandle},
    time::Duration,
};

use tokio::{
    net::TcpStream as AsyncTcpStream,
    runtime::{Builder, Handle},
    sync::oneshot,
};

use crate::{
    client::{ExtendedClient, StandardClient},
    protocol::{Frame, Response},
    Error, Result,
};

struct RuntimeThread {
    handle: Handle,
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl RuntimeThread {
    fn new(name: &str) -> Result<Self> {
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let thread = thread::Builder::new().name(name.into()).spawn(move || {
            // Construct and destroy the runtime here, never within a caller's
            // Tokio context. block_on keeps I/O and timers alive between calls.
            let runtime = match Builder::new_current_thread().enable_all().build() {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = ready_tx.send(Err(Error::from(error)));
                    return;
                }
            };
            if ready_tx.send(Ok(runtime.handle().clone())).is_ok() {
                runtime.block_on(async {
                    let _ = shutdown_rx.await;
                });
            }
        })?;

        match ready_rx.recv() {
            Ok(Ok(handle)) => Ok(Self {
                handle,
                shutdown: Some(shutdown_tx),
                thread: Some(thread),
            }),
            result => {
                let _ = thread.join();
                match result {
                    Ok(Err(error)) => Err(error),
                    _ => Err(Error::Disconnected),
                }
            }
        }
    }

    fn execute<T, F>(&self, future: F) -> Result<T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.handle.spawn(async move {
            let _ = reply_tx.send(future.await);
        });
        reply_rx.recv().map_err(|_| Error::Disconnected)?
    }
}

impl Drop for RuntimeThread {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(thread) = self.thread.take() {
            // A worker failure must not cause a second panic during unwinding.
            let _ = thread.join();
        }
    }
}

macro_rules! blocking_client {
    ($name:ident, $client:ident, $description:literal) => {
        #[doc = $description]
        pub struct $name {
            // Drop the transport before shutting down its runtime.
            client: Arc<$client>,
            runtime: RuntimeThread,
        }

        impl $name {
            /// Connect using standard-library socket addresses.
            ///
            /// DNS resolution and TCP connection establishment block the caller.
            /// The request timeout does not apply to connection establishment.
            /// No setup requests or retries are sent.
            pub fn connect(addr: impl ToSocketAddrs) -> Result<Self> {
                Self::from_stream(TcpStream::connect(addr)?)
            }

            /// Take ownership of a connected standard-library TCP stream.
            ///
            /// Sets the stream to nonblocking mode, then registers it and starts
            /// the async client's reader on this client's background runtime.
            /// No ambient Tokio runtime is required. To use a Tokio stream,
            /// first transfer ownership with `tokio::net::TcpStream::into_std`.
            pub fn from_stream(stream: TcpStream) -> Result<Self> {
                stream.set_nonblocking(true)?;
                let runtime = RuntimeThread::new(concat!("tdx-", stringify!($name)))?;
                let client = runtime.execute(async move {
                    let stream = AsyncTcpStream::from_std(stream)?;
                    Ok(Arc::new($client::from_stream(stream)))
                })?;
                Ok(Self { client, runtime })
            }

            /// Send a request and block until its matching response arrives.
            ///
            /// The input is unchanged. The async transport assigns a fresh
            /// identifier and the appropriate protocol prefix. Concurrent calls
            /// may complete out of order, just like the async client.
            pub fn request(&self, frame: &Frame) -> Result<Response> {
                let client = Arc::clone(&self.client);
                let frame = frame.clone();
                self.runtime
                    .execute(async move { client.request(&frame).await })
            }

            /// Send a frame without waiting for or tracking its response.
            ///
            /// The transport assigns a fresh identifier and protocol prefix.
            /// Useful for explicit setup handshakes; any response is ignored.
            pub fn write_untracked(&self, frame: &Frame) -> Result<()> {
                let client = Arc::clone(&self.client);
                let frame = frame.clone();
                self.runtime
                    .execute(async move { client.write_untracked(&frame).await })
            }

            /// Set the timeout for newly started requests and untracked writes.
            ///
            /// Defaults to ten seconds and includes waiting for the writer and
            /// sending bytes. A timeout during a partial write disconnects the
            /// transport; a timeout awaiting a response permits reuse.
            pub fn set_request_timeout(&self, duration: Duration) {
                self.client.set_request_timeout(duration);
            }

            /// Configure the request timeout while constructing the client.
            pub fn with_request_timeout(self, duration: Duration) -> Self {
                self.set_request_timeout(duration);
                self
            }

            /// Return the timeout used by newly started operations.
            pub fn request_timeout(&self) -> Duration {
                self.client.request_timeout()
            }

            /// Fail pending requests, stop the reader, and shut down writes.
            ///
            /// Closing is idempotent; no reconnect is attempted. The background
            /// runtime remains alive until this wrapper is dropped.
            pub fn close(&self) -> Result<()> {
                let client = Arc::clone(&self.client);
                self.runtime.execute(async move { client.close().await })
            }
        }
    };
}

blocking_client!(
    BlockingStandardClient,
    StandardClient,
    "Blocking client for standard TDX market-data servers (prefix `0x0c`)."
);
blocking_client!(
    BlockingExtendedClient,
    ExtendedClient,
    "Blocking client for extended TDX market-data servers (prefix `0x01`)."
);
