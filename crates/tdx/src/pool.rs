//! Small connection pools over `tdx` transports.
//!
//! `tdx` deliberately owns no pooling: each `StandardClient` is one socket with
//! its own request/response correlation. myStocks still needs a few sockets per
//! market family because the hot list, the floating window and probe requests
//! refresh concurrently. [`Pool`] therefore keeps a fixed number of lazily
//! opened transports and round-robins them.
//!
//! Failure policy:
//! - a transport error discards the leased socket, so the next request opens a
//!   fresh one instead of reusing a half-read stream;
//! - the request itself is then retried once on a fresh socket (on the next
//!   node when more than one is configured), because a server that dropped an
//!   idle keep-alive connection answers immediately on a new one. Without this
//!   the chart and quote refreshes showed a failure for a whole refresh cycle;
//! - protocol, data and cancellation errors are never retried: they would fail
//!   the same way and the caller needs the real error.
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use tdx::client::{
    ExtendedClient, StandardClient, exhq::Client as ExhqClient, mac::Client as MacClient,
};
use tokio::sync::Mutex;

use crate::{Error, Result, Server, config::*, network};

/// Number of pooled sockets per market family.
pub(crate) const POOL_SIZE: usize = 3;

pub(crate) struct Pool {
    /// Every address this pool may dial, primary first.
    nodes: Vec<Server>,
    /// Index of the node new sockets are dialled on.
    current: AtomicUsize,
    /// Idle sockets in round-robin order.
    idle: [Mutex<Option<StandardClient>>; POOL_SIZE],
    next: AtomicUsize,
    network: NetworkConfig,
    timeout: Duration,
    /// Whether this pool serves the extended family.
    ///
    /// Live extended servers close a connection whose header starts with the
    /// standard `0x0c` prefix, so every frame from this pool must use the
    /// extended dialect instead.
    extended: bool,
    /// Server currently serving this pool, e.g. `"1.2.3.4:7709"`.
    address: std::sync::RwLock<String>,
}

impl Pool {
    pub(crate) fn new(
        nodes: Vec<Server>,
        network: NetworkConfig,
        timeout: Duration,
        extended: bool,
    ) -> Arc<Self> {
        let address = nodes.first().map(Server::address).unwrap_or_default();
        Arc::new(Self {
            nodes,
            current: AtomicUsize::new(0),
            idle: std::array::from_fn(|_| Mutex::new(None)),
            next: AtomicUsize::new(0),
            network,
            timeout,
            extended,
            address: std::sync::RwLock::new(address),
        })
    }

    /// Address of the node new sockets are dialled on.
    pub(crate) fn address(&self) -> Option<String> {
        let address = self
            .address
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        (!address.is_empty()).then_some(address)
    }

    /// Pin the pool to `server` and drop every socket elsewhere.
    pub(crate) async fn connect_to(&self, server: &Server) -> Result<()> {
        match self
            .nodes
            .iter()
            .position(|node| node.host == server.host && node.port == server.port)
        {
            Some(index) => self.current.store(index, Ordering::Release),
            None => {
                return Err(Error::Config(
                    "requested server is not part of this pool".into(),
                ));
            }
        }
        *self
            .address
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = server.address();
        for slot in &self.idle {
            let taken = slot.lock().await.take();
            if let Some(client) = taken {
                let _ = client.close().await;
            }
        }
        Ok(())
    }

    /// Run one request on a leased transport.
    ///
    /// A transport failure discards the socket and retries once on a fresh
    /// socket (next node when several are configured); any other failure is
    /// returned unchanged.
    pub(crate) async fn mac_request<T, F, Fut>(
        &self,
        context: &network::Context,
        operation: &'static str,
        call: F,
    ) -> Result<T>
    where
        F: FnMut(MacClient) -> Fut,
        Fut: std::future::Future<Output = std::result::Result<T, tdx::Error>>,
    {
        self.request_with(context, operation, call, |lease| lease.mac())
            .await
    }

    /// Run one ExHq request on a leased transport with the same failover rule.
    pub(crate) async fn exhq_request<T, F, Fut>(
        &self,
        context: &network::Context,
        operation: &'static str,
        call: F,
    ) -> Result<T>
    where
        F: FnMut(ExhqClient) -> Fut,
        Fut: std::future::Future<Output = std::result::Result<T, tdx::Error>>,
    {
        self.request_with(context, operation, call, |lease| lease.exhq())
            .await
    }

    /// Shared request loop for both dialects.
    ///
    /// `build` turns a lease into the dialect-specific client; keeping it a
    /// closure lets the retry construct a fresh client over the second socket.
    /// The retry reuses the same [`network::Context`], so it still honours the
    /// caller's cancellation and the original deadline instead of doubling the
    /// time a stalled request can burn.
    async fn request_with<T, C, F, B, Fut>(
        &self,
        context: &network::Context,
        operation: &'static str,
        mut call: F,
        build: B,
    ) -> Result<T>
    where
        F: FnMut(C) -> Fut,
        B: Fn(&Lease<'_>) -> C,
        Fut: std::future::Future<Output = std::result::Result<T, tdx::Error>>,
    {
        context
            .run(operation, async {
                // At most two attempts: the original and one retry.
                for attempt in 0..2 {
                    let lease = self.lease(context).await?;
                    match call(build(&lease)).await {
                        Ok(value) => {
                            lease.release().await;
                            return Ok(value);
                        }
                        Err(error) => {
                            let mapped = crate::client::map_tdx_error(error);
                            self.failover(lease, &mapped).await;
                            if attempt > 0 || !mapped.is_transport() {
                                return Err(mapped);
                            }
                        }
                    }
                }
                unreachable!("the retry loop returns on every path")
            })
            .await
    }

    /// Discard a failed lease and, when another node exists, advance so the
    /// retry (or the next request) dials elsewhere.
    async fn failover(&self, lease: Lease<'_>, error: &Error) {
        lease.discard().await;
        if error.is_transport() && self.nodes.len() > 1 {
            self.advance_node();
        }
    }

    /// Open a dedicated socket for a long-lived directory scan.
    ///
    /// The returned transport is not tracked by the pool and closes on drop.
    /// A directory scan pages over one socket and the servers drop sockets they
    /// have already served, so reusing a pooled slot across scans is wrong.
    pub(crate) async fn dedicated(&self, context: &network::Context) -> Result<StandardClient> {
        self.open_with(context).await
    }

    /// Check out a transport for one request.
    ///
    /// Callers build the request future only after leasing, so a transport
    /// retry really re-sends on another connection. See [`Lease`]. A lease
    /// owns its socket until released, so concurrent callers on the same pool
    /// use different sockets and never interleave their frames.
    pub(crate) async fn lease<'a>(&'a self, context: &network::Context) -> Result<Lease<'a>> {
        let slot = self.next.fetch_add(1, Ordering::Relaxed) % POOL_SIZE;
        let client = {
            let mut idle = self.idle[slot].lock().await;
            match idle.take() {
                Some(client) => client,
                None => self.open_with(context).await?,
            }
        };
        Ok(Lease {
            pool: self,
            slot,
            client: Some(client),
        })
    }

    /// Pre-open one socket so the first refresh does not pay for the dial.
    pub(crate) async fn prefill(&self) -> Result<()> {
        let slot = self.next.fetch_add(1, Ordering::Relaxed) % POOL_SIZE;
        let mut idle = self.idle[slot].lock().await;
        if idle.is_none() {
            *idle = Some(self.open().await?);
        }
        Ok(())
    }

    /// Close every idle socket.
    pub(crate) async fn shutdown(&self) {
        for slot in &self.idle {
            let taken = slot.lock().await.take();
            if let Some(client) = taken {
                let _ = client.close().await;
            }
        }
    }

    async fn release(&self, slot: usize, client: StandardClient) {
        let mut idle = self.idle[slot].lock().await;
        if idle.is_none() {
            *idle = Some(client);
        } else {
            let _ = client.close().await;
        }
    }

    fn advance_node(&self) {
        if self.nodes.is_empty() {
            return;
        }
        let next = (self.current.load(Ordering::Acquire) + 1) % self.nodes.len();
        self.current.store(next, Ordering::Release);
        *self
            .address
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = self.nodes[next].address();
    }

    /// Open a socket on the current node.
    async fn open(&self) -> Result<StandardClient> {
        let context = network::Context::new(
            &RequestOptions::default(),
            tokio_util::sync::CancellationToken::new(),
            self.timeout,
        );
        self.open_with(&context).await
    }

    /// Open a socket on the current node, honouring `context`'s cancel tokens.
    async fn open_with(&self, context: &network::Context) -> Result<StandardClient> {
        let index = self.current.load(Ordering::Acquire);
        let server = match self.nodes.get(index).or(self.nodes.first()) {
            Some(server) => server,
            None => return Err(Error::NoServers("pool has no configured node")),
        };
        let stream = network::connect(server, &self.network, self.timeout, context).await?;
        // Live extended servers close a socket whose first request starts with
        // the standard 0x0c prefix, so extended pools are always born as
        // extended transports (prefix 0x01). Both dialects then share the very
        // same transport; the request type, not the client wrapper, chooses the
        // protocol.
        let client = if self.extended {
            let extended = ExtendedClient::from_stream(stream);
            extended.set_request_timeout(self.timeout);
            // Real extended servers expect the setup frame once per connection
            // before any ExHq request; MAC requests work without it, but the
            // directory protocols do not.
            let _ = ExhqClient::new(extended.clone()).login().await;
            StandardClient::from_transport(extended.into_inner())
        } else {
            let standard = StandardClient::from_stream(stream);
            standard.set_request_timeout(self.timeout);
            // The standard directory protocols (security count/list) are only
            // answered after the Hello1 handshake; quotes and K-lines do not
            // depend on it, so a failed handshake is not fatal here.
            let hello = tdx::protocol::standard::Request::Connect.frame();
            if let Ok(hello) = hello {
                let _ = standard.request(&hello).await;
            }
            standard
        };
        client.set_request_timeout(self.timeout);
        Ok(client)
    }
}

/// One checked-out socket.
///
/// Dropping a lease without [`Lease::release`] closes its socket, which is what
/// happens when a request future is dropped or times out mid-read.
pub(crate) struct Lease<'a> {
    pool: &'a Pool,
    slot: usize,
    client: Option<StandardClient>,
}

impl Lease<'_> {
    /// Borrow the leased transport.
    pub(crate) fn client(&self) -> &StandardClient {
        self.client
            .as_ref()
            .expect("a lease owns its transport until it is released")
    }

    /// A MAC client over this lease.
    fn mac(&self) -> MacClient {
        MacClient::new(self.client().clone())
    }

    /// An ExHq client over this lease.
    ///
    /// The extended family speaks the same frame format and differs only in its
    /// request types, so the standard transport serves both dialects.
    fn exhq(&self) -> ExhqClient {
        ExhqClient::new(tdx::client::ExtendedClient::from_standard(
            self.client().clone(),
        ))
    }

    /// Return the socket to its slot.
    pub(crate) async fn release(mut self) {
        if let Some(client) = self.client.take() {
            self.pool.release(self.slot, client).await;
        }
    }

    async fn discard(mut self) {
        if let Some(client) = self.client.take() {
            let _ = client.close().await;
        }
    }
}
