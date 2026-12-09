use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use futures_util::stream::{FuturesUnordered, StreamExt};
use gotdx_proto::protocols::{ExLogin, Hello1, Protocol};
use rand::seq::SliceRandom;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::conn::PooledConn;
use crate::error::{Error, Result};
use crate::guard::Guard;
use crate::hosts::HostProbeResult;
use crate::options::{ClientBuilder, ClientOptions, Mode};

const ACQUIRE_WAIT: Duration = Duration::from_secs(5);
const ACQUIRE_RETRY: Duration = Duration::from_micros(500);
const FAST_DIAL_TIMEOUT: Duration = Duration::from_millis(500);
const FAST_DIAL_MIN: Duration = Duration::from_millis(200);
const FAST_DIAL_MAX: Duration = Duration::from_secs(2);
const DIAL_SAMPLE_LIMIT: usize = 32;
const DIAL_SAMPLE_MIN: usize = 5;
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(2);
const HEALTH_DOWNGRADE_THRESHOLD: u32 = 3;

/// Cached per-market price decimal places, used by the high-level API.
#[derive(Default)]
pub(crate) struct DecimalCache {
    pub points: HashMap<(u8, String), i8>,
    pub loaded: HashSet<u8>,
}

#[derive(Default)]
struct PoolState {
    idle: Vec<Arc<PooledConn>>,
    in_use: usize,
    closed: bool,
    last_addr: Option<String>,
    last_data_addr: Option<String>,
    next: usize,
    health_empty: HashMap<String, u32>,
    addr_latency: HashMap<String, Duration>,
    dial_samples: Vec<Duration>,
    last_reachable: Vec<String>,
    last_activity: Option<Instant>,
}

pub(crate) struct ClientInner {
    pub options: ClientOptions,
    pool: Mutex<PoolState>,
    guard: Guard,
    pub decimal: Mutex<DecimalCache>,
    closed: AtomicBool,
    background_started: AtomicBool,
    shutdown: Mutex<Option<watch::Sender<bool>>>,
    background: Mutex<Vec<JoinHandle<()>>>,
    connect_lock: tokio::sync::Mutex<()>,
}

/// Async TDX client. Cloning is cheap: all clones share one connection pool.
#[derive(Clone)]
pub struct Client {
    inner: Arc<ClientInner>,
}

impl Client {
    /// Creates a main-market client builder.
    pub fn main() -> ClientBuilder {
        ClientBuilder::new(Mode::Main)
    }

    /// Creates an extended-market client builder.
    pub fn ex() -> ClientBuilder {
        ClientBuilder::new(Mode::Ex)
    }

    /// Creates a MAC main-site client builder.
    pub fn mac() -> ClientBuilder {
        ClientBuilder::new(Mode::Mac)
    }

    /// Creates a MAC extended-site client builder.
    pub fn mac_ex() -> ClientBuilder {
        ClientBuilder::new(Mode::MacEx)
    }

    pub fn from_options(options: ClientOptions) -> Self {
        let mut options = options;
        if options.pool_size == 0 {
            options.pool_size = 3;
        }
        let guard = Guard::new(
            options.guard_enabled,
            options.guard_fail_threshold,
            options.guard_open_timeout,
        );
        Self {
            inner: Arc::new(ClientInner {
                options,
                pool: Mutex::new(PoolState::default()),
                guard,
                decimal: Mutex::new(DecimalCache::default()),
                closed: AtomicBool::new(false),
                background_started: AtomicBool::new(false),
                shutdown: Mutex::new(None),
                background: Mutex::new(Vec::new()),
                connect_lock: tokio::sync::Mutex::new(()),
            }),
        }
    }

    /// Connects and builds the pool. Idempotent: returns immediately when a
    /// connection already exists.
    pub async fn connect(&self) -> Result<()> {
        self.inner.connect().await
    }

    /// Go-compatible alias of [`Client::connect`].
    #[allow(non_snake_case)]
    pub async fn ConnectEx(&self) -> Result<()> {
        self.connect().await
    }

    /// Go-compatible alias of [`Client::connect`] for MAC modes.
    #[allow(non_snake_case)]
    pub async fn ConnectMAC(&self) -> Result<()> {
        self.connect().await
    }

    /// Closes all pooled connections and background loops. Idempotent.
    pub async fn disconnect(&self) -> Result<()> {
        self.inner.disconnect();
        Ok(())
    }

    /// Returns the address of the most recently pooled connection.
    pub fn current_address(&self) -> Option<String> {
        self.inner.lock_pool().last_addr.clone()
    }

    /// Client connection mode.
    pub fn mode(&self) -> Mode {
        self.inner.options.mode
    }

    pub(crate) fn inner(&self) -> &Arc<ClientInner> {
        &self.inner
    }

    pub(crate) fn inner_is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::Acquire)
    }

    /// Fills the pool up to `pool_size` connections on the current address.
    ///
    /// Bursty callers (several independent UI panels) can call this once after
    /// connect so the first concurrent requests do not queue on a single socket.
    pub async fn prefill(&self) -> Result<()> {
        self.inner.prefill().await
    }

    /// Allows a caller to pre-create one connection with an explicit address.
    pub async fn connect_to(&self, address: &str) -> Result<()> {
        let conn = self
            .inner
            .build_conn(address, self.inner.options.effective_timeout())
            .await?;
        self.inner.add_idle(conn);
        self.inner.start_background();
        Ok(())
    }

    /// Probes the built-in main hosts.
    pub async fn probe_hosts(&self, timeout: Duration) -> Vec<HostProbeResult> {
        crate::hosts::probe_hosts(&crate::hosts::main_hosts(), timeout).await
    }

    /// Returns the fastest built-in main host.
    pub async fn fastest_host(&self, timeout: Duration) -> Result<HostProbeResult> {
        crate::hosts::fastest_host(&crate::hosts::main_hosts(), timeout).await
    }

    pub(crate) async fn ensure_connected(&self) -> Result<()> {
        if self.inner.total_conns() > 0 {
            return Ok(());
        }
        self.inner.connect().await
    }

    /// Executes any protocol struct directly.
    ///
    /// Convenience wrappers cover the common Go API; this entry point exists for
    /// protocol families and field filters that have no dedicated wrapper.
    pub async fn execute_protocol<P: Protocol>(&self, protocol: &P) -> Result<P::Reply> {
        self.execute(protocol).await
    }

    pub(crate) async fn execute<P: Protocol>(&self, protocol: &P) -> Result<P::Reply> {
        self.ensure_connected().await?;
        let method = protocol.method();
        if !self.inner.guard.before(method) {
            return Err(Error::CircuitOpen);
        }
        let result = self.inner.execute_plain(protocol).await;
        match &result {
            Ok(_) => self.inner.guard.success(method),
            Err(_) => self.inner.guard.failure(method),
        }
        result
    }
}

impl ClientInner {
    fn lock_pool(&self) -> MutexGuard<'_, PoolState> {
        self.pool
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn total_conns(&self) -> usize {
        let pool = self.lock_pool();
        pool.idle.len() + pool.in_use
    }

    fn addresses(&self) -> Vec<String> {
        self.options.addresses()
    }

    async fn connect(self: &Arc<Self>) -> Result<()> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Error::ClientClosed);
        }
        if self.total_conns() > 0 {
            return Ok(());
        }
        let _guard = self.connect_lock.lock().await;
        if self.total_conns() > 0 {
            return Ok(());
        }
        let addresses = self.addresses();
        if addresses.is_empty() {
            return Err(Error::NoTcpAddress);
        }

        let fast_timeout = self.fast_dial_timeout();
        let mut last_error = None;

        // Concurrent fast path using borrowed futures.
        {
            let mut dials = FuturesUnordered::new();
            let mut selected: Vec<usize> = (0..addresses.len()).collect();
            selected.shuffle(&mut rand::thread_rng());
            for index in selected.into_iter().take(3) {
                let addr = addresses[index].clone();
                dials.push(async move {
                    let started = Instant::now();
                    let result = self.build_conn(&addr, fast_timeout).await;
                    (addr, started.elapsed(), result)
                });
            }
            while let Some((addr, elapsed, result)) = dials.next().await {
                match result {
                    Ok(conn) => {
                        self.record_dial_sample(elapsed);
                        self.lock_pool().addr_latency.insert(addr.clone(), elapsed);
                        self.add_idle(conn);
                        self.start_background();
                        return Ok(());
                    }
                    Err(error) => last_error = Some(error),
                }
            }
        }
        let probe_timeout = self.options.effective_timeout().min(Duration::from_secs(5));
        for addr in &addresses {
            match self.build_conn(addr, probe_timeout).await {
                Ok(conn) => {
                    self.add_idle(conn);
                    self.start_background();
                    return Ok(());
                }
                Err(error) => last_error = Some(error),
            }
        }
        // Explicit connectors carry actionable proxy/interface errors. Preserve
        // the last full-budget failure without changing the default TCP API.
        if self.options.connector.is_some() {
            return Err(last_error.unwrap_or(Error::NoReachableHosts));
        }
        Err(Error::NoReachableHosts)
    }

    async fn prefill(self: &Arc<Self>) -> Result<()> {
        self.connect().await?;
        let addr = self
            .lock_pool()
            .last_addr
            .clone()
            .or_else(|| self.addresses().first().cloned())
            .ok_or(Error::NoTcpAddress)?;
        let missing = self.options.pool_size.saturating_sub(self.total_conns());
        if missing == 0 {
            return Ok(());
        }
        let timeout = self.options.effective_timeout();
        let mut dials = FuturesUnordered::new();
        for _ in 0..missing {
            dials.push(self.build_conn(&addr, timeout));
        }
        while let Some(result) = dials.next().await {
            if let Ok(conn) = result {
                self.add_idle(conn);
            }
        }
        Ok(())
    }

    async fn build_conn(&self, addr: &str, dial_timeout: Duration) -> Result<Arc<PooledConn>> {
        let conn = PooledConn::connect(addr, dial_timeout, self.options.connector.as_ref()).await?;
        match self.options.mode {
            Mode::Main => {
                let protocol = Hello1::new();
                let request = protocol.build_request()?;
                let (header, payload) = conn
                    .exchange(
                        &request,
                        self.options.effective_timeout(),
                        self.options.max_retry_times,
                    )
                    .await?;
                let _reply = protocol.parse_response(&header, &payload)?;
            }
            Mode::Mac | Mode::MacEx => {}
            Mode::Ex => {
                let protocol = ExLogin::new();
                let request = protocol.build_request()?;
                let (header, payload) = conn
                    .exchange(
                        &request,
                        self.options.effective_timeout(),
                        self.options.max_retry_times,
                    )
                    .await?;
                let _reply = protocol.parse_response(&header, &payload)?;
            }
        }
        Ok(Arc::new(conn))
    }

    fn disconnect(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(sender) = self
            .shutdown
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = sender.send(true);
        }
        let handles =
            std::mem::take(&mut *self.background.lock().unwrap_or_else(|e| e.into_inner()));
        for handle in handles {
            handle.abort();
        }
        let mut pool = self.lock_pool();
        pool.closed = true;
        pool.idle.clear();
        pool.last_data_addr = None;
    }

    fn add_idle(&self, conn: Arc<PooledConn>) {
        let mut pool = self.lock_pool();
        if pool.closed {
            return;
        }
        pool.last_addr = Some(conn.addr.clone());
        pool.idle.push(conn);
    }

    fn fast_dial_timeout(&self) -> Duration {
        let pool = self.lock_pool();
        if pool.dial_samples.len() < DIAL_SAMPLE_MIN {
            return FAST_DIAL_TIMEOUT;
        }
        let mut samples = pool.dial_samples.clone();
        samples.sort_unstable();
        let median = samples[samples.len() / 2];
        (median.mul_f64(1.5)).clamp(FAST_DIAL_MIN, FAST_DIAL_MAX)
    }

    fn record_dial_sample(&self, elapsed: Duration) {
        if elapsed.is_zero() {
            return;
        }
        let mut pool = self.lock_pool();
        pool.dial_samples.push(elapsed);
        if pool.dial_samples.len() > DIAL_SAMPLE_LIMIT {
            let overflow = pool.dial_samples.len() - DIAL_SAMPLE_LIMIT;
            pool.dial_samples.drain(..overflow);
        }
    }

    async fn acquire(self: &Arc<Self>) -> Result<Lease> {
        let deadline = Instant::now() + ACQUIRE_WAIT;
        loop {
            if self.closed.load(Ordering::Acquire) {
                return Err(Error::ClientClosed);
            }
            if let Some(conn) = self.take_conn() {
                return Ok(Lease {
                    conn,
                    inner: self.clone(),
                    discard: false,
                });
            }
            if Instant::now() >= deadline {
                return Err(Error::NoAvailableConnection);
            }
            tokio::time::sleep(ACQUIRE_RETRY).await;
        }
    }

    fn take_conn(&self) -> Option<Arc<PooledConn>> {
        let mut pool = self.lock_pool();
        if pool.idle.is_empty() {
            return None;
        }
        let health = pool.health_empty.clone();
        let degraded =
            |addr: &str| health.get(addr).copied().unwrap_or(0) >= HEALTH_DOWNGRADE_THRESHOLD;
        let mut chosen = None;
        if let Some(last) = pool.last_data_addr.clone() {
            if !degraded(&last) {
                chosen = pool.idle.iter().position(|conn| conn.addr == last);
            }
        }
        if chosen.is_none() {
            let mut candidates: Vec<usize> = pool
                .idle
                .iter()
                .enumerate()
                .filter(|(_, conn)| !degraded(&conn.addr))
                .map(|(index, _)| index)
                .collect();
            if candidates.is_empty() {
                candidates = (0..pool.idle.len()).collect();
            }
            let pick = pool.next % candidates.len();
            pool.next = pool.next.wrapping_add(1);
            chosen = Some(candidates[pick]);
        }
        let index = chosen?;
        let conn = pool.idle.remove(index);
        pool.in_use += 1;
        pool.last_activity = Some(Instant::now());
        conn.touch();
        Some(conn)
    }

    fn return_conn(&self, conn: &Arc<PooledConn>) {
        let mut pool = self.lock_pool();
        pool.in_use = pool.in_use.saturating_sub(1);
        if pool.closed || pool.idle.len() + pool.in_use >= self.options.pool_size {
            return;
        }
        pool.last_addr = Some(conn.addr.clone());
        pool.idle.push(conn.clone());
    }

    fn discard_conn(&self, _conn: &Arc<PooledConn>) {
        let mut pool = self.lock_pool();
        pool.in_use = pool.in_use.saturating_sub(1);
    }

    fn claim_conn(&self, target: &Arc<PooledConn>) -> bool {
        let mut pool = self.lock_pool();
        if let Some(index) = pool.idle.iter().position(|conn| Arc::ptr_eq(conn, target)) {
            pool.idle.remove(index);
            pool.in_use += 1;
            true
        } else {
            false
        }
    }

    fn record_empty(&self, addr: &str) {
        let mut pool = self.lock_pool();
        *pool.health_empty.entry(addr.to_string()).or_insert(0) += 1;
    }

    fn record_success(&self, addr: &str) {
        let mut pool = self.lock_pool();
        pool.health_empty.remove(addr);
        pool.last_data_addr = Some(addr.to_string());
    }

    fn clear_data_addr(&self, addr: &str) {
        let mut pool = self.lock_pool();
        if pool.last_data_addr.as_deref() == Some(addr) {
            pool.last_data_addr = None;
        }
    }

    async fn execute_plain<P: Protocol>(self: &Arc<Self>, protocol: &P) -> Result<P::Reply> {
        let request = protocol.build_request()?;
        let (reply, addr) = self.execute_once(protocol, &request).await?;
        if !P::is_empty_reply(&reply) {
            self.record_success(&addr);
            return Ok(reply);
        }
        if self.options.disable_empty_node_switch {
            return Ok(reply);
        }
        self.clear_data_addr(&addr);
        self.record_empty(&addr);
        if let Some((non_empty, non_empty_addr)) =
            self.parallel_empty_retry(protocol, &request).await
        {
            self.record_success(&non_empty_addr);
            return Ok(non_empty);
        }
        Ok(reply)
    }

    async fn execute_once<P: Protocol>(
        self: &Arc<Self>,
        protocol: &P,
        request: &[u8],
    ) -> Result<(P::Reply, String)> {
        let mut lease = self.acquire().await?;
        // A caller may cancel or time out this future while the frame is on the
        // wire. Dropping a lease now returns the connection to the pool, so mark
        // it for discard up front and clear the flag only after a parsed reply.
        lease.discard = true;
        let conn = lease.conn.clone();
        let result = conn
            .exchange(
                request,
                self.options.effective_timeout(),
                self.options.max_retry_times,
            )
            .await;
        match result {
            Ok((header, payload)) => match protocol.parse_response(&header, &payload) {
                Ok(reply) => {
                    let addr = conn.addr.clone();
                    lease.discard = false;
                    drop(lease);
                    Ok((reply, addr))
                }
                Err(err) => {
                    lease.mark_discard();
                    drop(lease);
                    Err(err.into())
                }
            },
            Err(err) => {
                lease.mark_discard();
                drop(lease);
                Err(err)
            }
        }
    }

    async fn parallel_empty_retry<P: Protocol>(
        self: &Arc<Self>,
        protocol: &P,
        request: &[u8],
    ) -> Option<(P::Reply, String)> {
        let mut futures = FuturesUnordered::new();
        for _ in 0..2 {
            futures.push(self.execute_once(protocol, request));
        }
        while let Some(result) = futures.next().await {
            if let Ok((reply, addr)) = result {
                if !P::is_empty_reply(&reply) {
                    return Some((reply, addr));
                }
                self.record_empty(&addr);
            }
        }
        None
    }

    fn start_background(self: &Arc<Self>) {
        if self
            .background_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let (tx, rx) = watch::channel(false);
        *self.shutdown.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);

        let mut handles = Vec::new();

        let inner = self.clone();
        let mut stop = rx.clone();
        handles.push(tokio::spawn(async move {
            let mut ticker = tokio::time::interval_at(
                tokio::time::Instant::now() + Duration::from_secs(1),
                Duration::from_secs(1),
            );
            loop {
                tokio::select! {
                    _ = stop.changed() => break,
                    _ = ticker.tick() => inner.refill_once().await,
                }
            }
        }));

        let inner = self.clone();
        let mut stop = rx.clone();
        handles.push(tokio::spawn(async move {
            let mut ticker = tokio::time::interval_at(
                tokio::time::Instant::now() + Duration::from_secs(30),
                Duration::from_secs(30),
            );
            loop {
                tokio::select! {
                    _ = stop.changed() => break,
                    _ = ticker.tick() => inner.heartbeat_once().await,
                }
            }
        }));

        let inner = self.clone();
        let mut stop = rx;
        handles.push(tokio::spawn(async move {
            let mut ticker = tokio::time::interval_at(
                tokio::time::Instant::now() + Duration::from_secs(60),
                Duration::from_secs(60),
            );
            loop {
                tokio::select! {
                    _ = stop.changed() => break,
                    _ = ticker.tick() => inner.rebalance_once().await,
                }
            }
        }));

        *self.background.lock().unwrap_or_else(|e| e.into_inner()) = handles;
    }

    async fn refill_once(&self) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        if self.total_conns() >= self.options.pool_size {
            return;
        }
        let addresses = {
            let pool = self.lock_pool();
            if pool.last_reachable.is_empty() {
                self.addresses()
            } else {
                pool.last_reachable.clone()
            }
        };
        if addresses.is_empty() {
            return;
        }
        let index = rand::Rng::gen_range(&mut rand::thread_rng(), 0..addresses.len());
        let addr = addresses[index].clone();
        let timeout = self.fast_dial_timeout();
        if let Ok(conn) = self.build_conn(&addr, timeout).await {
            self.add_idle(conn);
        }
    }

    async fn heartbeat_once(&self) {
        if self.closed.load(Ordering::Acquire) || self.options.mode != Mode::Main {
            return;
        }
        let snapshot: Vec<Arc<PooledConn>> = self.lock_pool().idle.clone();
        for conn in snapshot {
            if conn.last_used().elapsed() < Duration::from_secs(30) {
                continue;
            }
            if !self.claim_conn(&conn) {
                continue;
            }
            let protocol = Hello1::new();
            let result = match protocol.build_request() {
                Ok(request) => {
                    conn.exchange(&request, HEARTBEAT_TIMEOUT, self.options.max_retry_times)
                        .await
                }
                Err(_) => Err(Error::InvalidInput("hello1 request".to_string())),
            };
            match result {
                Ok((header, payload)) => {
                    if protocol.parse_response(&header, &payload).is_ok() {
                        self.return_conn(&conn);
                    } else {
                        self.discard_conn(&conn);
                    }
                }
                Err(_) => self.discard_conn(&conn),
            }
        }
    }

    /// Re-probes candidates and remembers the reachable set. A full live
    /// switch is intentionally left for later parity work; refill uses the
    /// reachable set as its candidate source.
    async fn rebalance_once(&self) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let addresses = self.addresses();
        if addresses.is_empty() {
            return;
        }
        let mut selected: Vec<usize> = (0..addresses.len()).collect();
        selected.shuffle(&mut rand::thread_rng());
        let candidates: Vec<_> = selected
            .into_iter()
            .take(3)
            .map(|index| addresses[index].clone())
            .collect();
        let probe_timeout = Duration::from_secs(1);
        let mut measured: Vec<(String, Duration)> = if self.options.connector.is_some() {
            // Background probes must honor the same proxy/interface connector as
            // pool dials; probing direct TCP would bypass an explicit route.
            let mut probes = FuturesUnordered::new();
            for addr in candidates {
                probes.push(async move {
                    let started = Instant::now();
                    PooledConn::connect(&addr, probe_timeout, self.options.connector.as_ref())
                        .await
                        .ok()
                        .map(|_| (addr, started.elapsed()))
                });
            }
            let mut reachable = Vec::new();
            while let Some(result) = probes.next().await {
                if let Some(probe) = result {
                    reachable.push(probe);
                }
            }
            reachable
        } else {
            crate::hosts::probe_addresses(&candidates, probe_timeout)
                .await
                .into_iter()
                .filter(|probe| probe.reachable)
                .map(|probe| (probe.address, probe.latency))
                .collect()
        };
        measured.sort_by_key(|(_, latency)| *latency);
        if measured.is_empty() {
            return;
        }
        let mut pool = self.lock_pool();
        for (address, latency) in &measured {
            pool.addr_latency.insert(address.clone(), *latency);
        }
        pool.last_reachable = measured.into_iter().map(|(address, _)| address).collect();
    }
}

pub(crate) struct Lease {
    pub conn: Arc<PooledConn>,
    inner: Arc<ClientInner>,
    discard: bool,
}

impl Lease {
    pub fn mark_discard(&mut self) {
        self.discard = true;
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if self.discard {
            self.inner.discard_conn(&self.conn);
            // Dropping the last Arc closes the socket; the refill loop replaces it.
        } else {
            self.inner.return_conn(&self.conn);
        }
    }
}

#[cfg(test)]
mod connector_tests {
    use super::*;
    use crate::options::Connector;
    use std::{future::Future, io, pin::Pin, sync::atomic::AtomicUsize};
    use tokio::net::{TcpListener, TcpStream};

    #[derive(Debug)]
    struct RejectConnector {
        calls: AtomicUsize,
        fast_timeouts: usize,
        failure: fn(&str) -> Error,
    }

    impl Connector for RejectConnector {
        fn connect<'a>(
            &'a self,
            addr: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<TcpStream>> + Send + 'a>> {
            Box::pin(async move {
                if self.calls.fetch_add(1, Ordering::SeqCst) < self.fast_timeouts {
                    Err(Error::Timeout("fast dial".into()))
                } else {
                    Err((self.failure)(addr))
                }
            })
        }
    }

    #[tokio::test]
    async fn explicit_connector_keeps_last_full_budget_error_and_type() {
        let failures: [fn(&str) -> Error; 3] = [
            |addr| {
                Error::Io(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("proxy authentication failed for {addr}"),
                ))
            },
            |addr| Error::InvalidInput(format!("selected interface bind failed for {addr}")),
            |addr| Error::Timeout(format!("proxy dial {addr}")),
        ];
        for (index, failure) in failures.into_iter().enumerate() {
            let connector = Arc::new(RejectConnector {
                calls: AtomicUsize::new(0),
                fast_timeouts: 2,
                failure,
            });
            let client = Client::mac()
                .mac_tcp_address("127.0.0.1:1")
                .mac_tcp_address_pool(["127.0.0.1:2".to_owned()])
                .connector(connector.clone())
                .build();
            let error = client.connect().await.unwrap_err();
            assert_eq!(connector.calls.load(Ordering::SeqCst), 4);
            assert!(error.to_string().contains("127.0.0.1:2"));
            match (index, error) {
                (0, Error::Io(error)) => assert_eq!(error.kind(), io::ErrorKind::PermissionDenied),
                (1, Error::InvalidInput(_)) | (2, Error::Timeout(_)) => {}
                (_, error) => panic!("connector error was replaced: {error}"),
            }
            assert_eq!(client.current_address(), None);
            client.disconnect().await.unwrap();
        }
    }

    #[tokio::test]
    async fn no_connector_keeps_no_reachable_hosts_after_all_handshakes_fail() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let peer = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                drop(stream);
            }
        });
        let client = Client::main()
            .tcp_address(address)
            .tcp_address_pool(std::iter::empty())
            .timeout(Duration::from_secs(1))
            .max_retry_times(0)
            .build();
        let result = tokio::time::timeout(Duration::from_secs(3), client.connect())
            .await
            .unwrap();
        peer.abort();
        assert!(matches!(result, Err(Error::NoReachableHosts)));
        client.disconnect().await.unwrap();
    }

    #[tokio::test]
    async fn rebalance_probe_honors_rejecting_connector_without_direct_tcp() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let connector = Arc::new(RejectConnector {
            calls: AtomicUsize::new(0),
            fast_timeouts: 0,
            failure: |_| {
                Error::Io(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "proxy rejected connection",
                ))
            },
        });
        let client = Client::mac()
            .mac_tcp_address(address)
            .mac_tcp_address_pool(std::iter::empty())
            .connector(connector.clone())
            .build();
        // Exercise the exact callback of the 60-second background interval,
        // without a real-time wait or any remote destination.
        client.inner.rebalance_once().await;
        assert_eq!(connector.calls.load(Ordering::SeqCst), 1);
        assert!(client.inner.lock_pool().last_reachable.is_empty());
        assert!(
            tokio::time::timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
        client.disconnect().await.unwrap();
    }
}
