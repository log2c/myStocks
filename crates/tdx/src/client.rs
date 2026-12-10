//! gotdx-backed TDX client and the myStocks-specific aggregation policy.
//!
//! All wire codecs, connection pooling, retries and reconnect loops come from
//! the vendored gotdx Rust client. This module only adds:
//! - the proxy/interface [`Connector`] installed on every pool,
//! - request-scoped cancellation and total budgets,
//! - the six public "lane" entry points kept for application compatibility,
//! - server probing/selection with protocol verification, and
//! - the DTO projections shared by the rest of the crate.
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io,
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use gotdx::client::options::Connector;
use gotdx::{Client, ClientBuilder};
use tokio::{sync::Mutex, task::JoinSet, time::Instant};
use tokio_util::sync::CancellationToken;

use crate::{
    Error, Result,
    catalog::CatalogCache,
    config::*,
    dto::*,
    map,
    network::{Context, ProxyConnector},
    projection,
};

pub(crate) struct Clients {
    /// MAC main-market client for quotes, K-lines, tick charts and boards.
    pub main: Client,
    /// Standard main-market client for the security directory (Hello1).
    pub standard: Client,
    pub extended_mac: Client,
    pub extended: Client,
}

impl Clients {
    fn build(config: &Config) -> Self {
        let connector: Arc<dyn Connector> = Arc::new(ProxyConnector::new(
            config.network.clone(),
            config.timeouts.connect,
        ));
        let (main_primary, main_pool) = split_pool(&config.main);
        let (ex_primary, ex_pool) = split_pool(&config.extended);
        let main = configure(
            Client::mac()
                .mac_tcp_address(main_primary.address())
                .mac_tcp_address_pool(main_pool.iter().map(Server::address).collect::<Vec<_>>()),
            config,
            connector.clone(),
        );
        // Standard directory protocols are gated by the Hello1 handshake, which
        // the MAC mode deliberately does not send. Keep one small standard pool
        // for security counts/lists instead of mixing the two handshakes.
        let standard = Client::main()
            .tcp_address(main_primary.address())
            .tcp_address_pool(main_pool.iter().map(Server::address).collect::<Vec<_>>())
            .timeout(config.timeouts.exchange)
            .pool_size(3)
            .max_retry_times(2)
            .empty_node_switch_disabled(true)
            .connector(connector.clone())
            .build();
        let extended_mac = configure(
            Client::mac_ex()
                .mac_ex_tcp_address(ex_primary.address())
                .mac_ex_tcp_address_pool(ex_pool.iter().map(Server::address).collect::<Vec<_>>()),
            config,
            connector.clone(),
        );
        let extended = configure(
            Client::ex()
                .ex_tcp_address(ex_primary.address())
                .ex_tcp_address_pool(ex_pool.iter().map(Server::address).collect::<Vec<_>>()),
            config,
            connector,
        );
        Self {
            main,
            standard,
            extended_mac,
            extended,
        }
    }
}

fn configure(builder: ClientBuilder, config: &Config, connector: Arc<dyn Connector>) -> Client {
    builder
        .timeout(config.timeouts.exchange)
        .pool_size(3)
        .max_retry_times(2)
        // The application treats an empty page as the end of a directory and
        // missing symbols as a partial quote result. Silent "try another node"
        // retries would duplicate pagination and hide that policy.
        .empty_node_switch_disabled(true)
        .connector(connector)
        .build()
}

fn split_pool(pool: &ServerPool) -> (Server, Vec<Server>) {
    match pool.selection {
        ServerSelection::Fixed(index) => (pool.servers[index].clone(), Vec::new()),
        ServerSelection::Auto => (
            pool.servers[0].clone(),
            pool.servers.iter().skip(1).cloned().collect(),
        ),
    }
}

fn pool_servers(config: &Config, family: MarketFamily) -> Vec<Server> {
    let pool = if family == MarketFamily::Main {
        &config.main
    } else {
        &config.extended
    };
    match pool.selection {
        ServerSelection::Fixed(index) => vec![pool.servers[index].clone()],
        ServerSelection::Auto => pool.servers.clone(),
    }
}

/// Diagnostics contain only bounded local errors, never protocol bodies or
/// proxy credentials. Redact before truncation so a cut cannot expose a secret prefix.
fn bounded_probe_text(text: &str, network: &NetworkConfig, limit: usize) -> String {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let mut text = text.to_owned();
    let credentials = match &network.proxy {
        Proxy::Direct => None,
        Proxy::HttpConnect { credentials, .. } | Proxy::Socks5 { credentials, .. } => {
            credentials.as_ref()
        }
    };
    if let Some(credentials) = credentials {
        let username = credentials.username.expose_secret();
        let password = credentials.password.expose_secret();
        let encoded = STANDARD.encode(format!("{username}:{password}"));
        // Replace the combined form first, then longest plaintext first.
        text = text.replace(&encoded, "[REDACTED]");
        let mut secrets = [username, password];
        secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
        for secret in secrets {
            if !secret.is_empty() {
                text = text.replace(secret, "[REDACTED]");
            }
        }
    }
    let mut chars = text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch });
    let mut bounded: String = chars.by_ref().take(limit.saturating_sub(1)).collect();
    if chars.next().is_some() {
        bounded.push('…');
    }
    bounded
}

fn probe_failure(stage: &str, error: &Error, network: &NetworkConfig) -> String {
    let detail = match error {
        Error::Protocol { method, offset, .. } => {
            format!("protocol 0x{method:04x} at byte {offset}: invalid response")
        }
        Error::Data(_) => "invalid market data".into(),
        _ => error.to_string(),
    };
    bounded_probe_text(&format!("{stage}: {detail}"), network, 384)
}

fn failed_probes_error(
    family: MarketFamily,
    probes: &[ServerProbe],
    network: &NetworkConfig,
) -> Error {
    if probes.is_empty() {
        return Error::NoServers(family.label());
    }
    // Configured pools contain at most 64 nodes. Cap defensively as well as
    // bounding each endpoint and stage error, while preserving every pool node.
    let mut summary = format!("no usable server in the {} pool", family.label());
    for (index, probe) in probes.iter().take(64).enumerate() {
        let endpoint = bounded_probe_text(&probe.server.address(), network, 128);
        let detail = bounded_probe_text(
            probe
                .error
                .as_deref()
                .unwrap_or("probe: no verified response"),
            network,
            384,
        );
        summary.push_str(&format!("; node {} {endpoint}: {detail}", index + 1));
    }
    if probes.len() > 64 {
        summary.push_str(&format!("; {} additional nodes omitted", probes.len() - 64));
    }
    Error::Transport {
        operation: "prepare servers",
        source: io::Error::other(summary),
    }
}

pub(crate) struct Inner {
    config: RwLock<Config>,
    clients: RwLock<Clients>,
    epochs: [AtomicU64; 2],
    pub shutdown: CancellationToken,
    pub catalog: CatalogCache,
    pub shares: Mutex<HashMap<Symbol, (ShareCounts, Instant)>>,
    pub breadth_cache: Mutex<Option<(Breadth, Instant)>>,
    pub breadth_refresh: Mutex<()>,
    pub universe: Mutex<Option<(u32, Instant)>>,
}

/// Cloneable asynchronous TDX client. Clones share clients and caches.
#[derive(Clone)]
pub struct TdxClient {
    pub(crate) inner: Arc<Inner>,
    pub(crate) options: RequestOptions,
}

impl std::fmt::Debug for TdxClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TdxClient")
            .field("config", &self.config())
            .finish_non_exhaustive()
    }
}

impl TdxClient {
    /// Construct without network access or a running Tokio runtime.
    pub fn new(config: Config) -> Result<Self> {
        config.validate()?;
        let clients = Clients::build(&config);
        Ok(Self {
            inner: Arc::new(Inner {
                config: RwLock::new(config),
                clients: RwLock::new(clients),
                epochs: [AtomicU64::new(1), AtomicU64::new(1)],
                shutdown: CancellationToken::new(),
                catalog: CatalogCache::default(),
                shares: Mutex::new(HashMap::new()),
                breadth_cache: Mutex::new(None),
                breadth_refresh: Mutex::new(()),
                universe: Mutex::new(None),
            }),
            options: RequestOptions::default(),
        })
    }

    pub fn config(&self) -> Config {
        self.inner
            .config
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Set cancellation and total timeout for a view of the same client.
    pub fn with_request_options(&self, options: RequestOptions) -> Self {
        Self {
            inner: self.inner.clone(),
            options,
        }
    }

    pub(crate) fn context(&self) -> Context {
        Context::new(
            &self.options,
            self.inner.shutdown.clone(),
            self.config().timeouts.request,
        )
    }

    pub(crate) fn epoch(&self, family: MarketFamily) -> u64 {
        self.inner.epochs[family.index()].load(Ordering::Acquire)
    }

    pub(crate) fn config_epoch(&self, family: MarketFamily) -> (Config, u64) {
        let config = self
            .inner
            .config
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let epoch = self.inner.epochs[family.index()].load(Ordering::Acquire);
        (config.clone(), epoch)
    }

    pub(crate) async fn run<T>(
        &self,
        context: &Context,
        operation: &'static str,
        future: impl std::future::Future<Output = gotdx::Result<T>>,
    ) -> Result<T> {
        context
            .run(operation, async { future.await.map_err(map_gotdx_error) })
            .await
    }

    /// One transport retry keeps the previous "failed node, try again" behavior
    /// without retrying protocol/data errors, which are deterministic.
    pub(crate) async fn retry_transport<T, F, Fut>(
        &self,
        context: &Context,
        operation: &'static str,
        mut call: F,
    ) -> Result<T>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = gotdx::Result<T>>,
    {
        match self.run(context, operation, call()).await {
            Ok(value) => Ok(value),
            Err(error) if error.is_transport() => {
                tokio::time::sleep(Duration::from_millis(50)).await;
                self.run(context, operation, call()).await
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) fn client(&self, family: MarketFamily) -> Client {
        let clients = self
            .inner
            .clients
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if family == MarketFamily::Main {
            clients.main.clone()
        } else {
            clients.extended_mac.clone()
        }
    }

    pub(crate) fn standard_client(&self) -> Client {
        self.inner
            .clients
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .standard
            .clone()
    }

    pub(crate) fn extended_client(&self) -> Client {
        self.inner
            .clients
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .extended
            .clone()
    }

    /// Commit settings quickly. In-flight requests keep the old pools; new
    /// requests use freshly built pools under a new epoch.
    pub async fn reconfigure(&self, config: Config) -> Result<()> {
        config.validate()?;
        let (main_changed, extended_changed, network_changed) = {
            let current = self
                .inner
                .config
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let network_changed = current.network != config.network;
            let common_changed = network_changed || current.timeouts != config.timeouts;
            (
                common_changed || current.main != config.main,
                common_changed || current.extended != config.extended,
                network_changed,
            )
        };
        let rebuild = main_changed || extended_changed;
        let replacement = rebuild.then(|| Clients::build(&config));
        {
            let mut current = self
                .inner
                .config
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if main_changed {
                self.inner.epochs[0].fetch_add(1, Ordering::AcqRel);
            }
            if extended_changed {
                self.inner.epochs[1].fetch_add(1, Ordering::AcqRel);
            }
            *current = config;
        }
        if let Some(replacement) = replacement {
            let old = {
                let mut clients = self
                    .inner
                    .clients
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                std::mem::replace(&mut *clients, replacement)
            };
            let _ = old.main.disconnect().await;
            let _ = old.standard.disconnect().await;
            let _ = old.extended_mac.disconnect().await;
            let _ = old.extended.disconnect().await;
        }
        if network_changed {
            self.inner.catalog.clear().await;
            *self.inner.universe.lock().await = None;
            *self.inner.breadth_cache.lock().await = None;
            self.inner.shares.lock().await.clear();
        }
        Ok(())
    }

    pub async fn shutdown(&self) {
        self.inner.shutdown.cancel();
        let clients = {
            let current = self
                .inner
                .clients
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (
                current.main.clone(),
                current.standard.clone(),
                current.extended_mac.clone(),
                current.extended.clone(),
            )
        };
        let _ = clients.0.disconnect().await;
        let _ = clients.1.disconnect().await;
        let _ = clients.2.disconnect().await;
        let _ = clients.3.disconnect().await;
    }

    /// Compatibility view of the six lanes. gotdx pools connections itself, so
    /// every lane reports the pool's current address.
    pub async fn lane_status(&self) -> Vec<LaneStatus> {
        let mut result = Vec::with_capacity(6);
        for family in [MarketFamily::Main, MarketFamily::Extended] {
            let server = self
                .client(family)
                .current_address()
                .and_then(|address| Server::parse(&address).ok());
            for lane in [LaneKind::Hot, LaneKind::Bulk, LaneKind::Scan] {
                result.push(LaneStatus {
                    family,
                    lane,
                    server: server.clone(),
                    epoch: self.epoch(family),
                    busy: false,
                });
            }
        }
        result
    }

    /// TCP probes use the same network configuration; they never alter the pools.
    pub async fn probe_servers(
        &self,
        family: MarketFamily,
        verify_protocol: bool,
    ) -> Result<Vec<ServerProbe>> {
        let context = self.context();
        let config = self.config();
        self.probe_pool(
            pool_servers(&config, family),
            family,
            verify_protocol,
            &config,
            &context,
        )
        .await
    }

    async fn probe_pool(
        &self,
        servers: Vec<Server>,
        family: MarketFamily,
        verify: bool,
        config: &Config,
        context: &Context,
    ) -> Result<Vec<ServerProbe>> {
        let mut tasks = JoinSet::new();
        let semaphore = Arc::new(tokio::sync::Semaphore::new(8));
        for server in servers {
            let context = context.clone();
            let config = config.clone();
            let semaphore = semaphore.clone();
            tasks.spawn(async move {
                let permit = context
                    .run("wait server probe", async {
                        semaphore.acquire_owned().await.map_err(|_| Error::Shutdown)
                    })
                    .await;
                if let Err(error) = permit {
                    return ServerProbe {
                        server,
                        reachable: false,
                        latency_ms: None,
                        protocol_verified: false,
                        error_class: Some(error.class()),
                        error: Some(probe_failure("wait server probe", &error, &config.network)),
                    };
                }
                let _permit = permit.unwrap();
                Self::probe_one(server, family, verify, &config, &context).await
            });
        }
        let mut results = Vec::new();
        while let Some(result) = context
            .run("server probes", async { Ok(tasks.join_next().await) })
            .await?
        {
            results.push(result.map_err(|_| Error::Data("server probe task stopped".into()))?);
        }
        results.sort_by(|a, b| {
            b.reachable.cmp(&a.reachable).then_with(|| {
                a.latency_ms
                    .unwrap_or(f64::MAX)
                    .total_cmp(&b.latency_ms.unwrap_or(f64::MAX))
            })
        });
        Ok(results)
    }

    async fn probe_one(
        server: Server,
        family: MarketFamily,
        verify: bool,
        config: &Config,
        context: &Context,
    ) -> ServerProbe {
        let started = Instant::now();
        let client = single_client(config, family, &server);
        let mut stage = "connect";
        let result = context
            .run("server probe", async {
                client.connect().await.map_err(map_gotdx_error)?;
                if verify {
                    stage = "protocol verification";
                    let (market, code) = if family == MarketFamily::Main {
                        (1u8, "000001")
                    } else {
                        (27u8, "HSI")
                    };
                    let bitmap = FieldBitmap::new(&[Field::Close]);
                    let reply = client
                        .get_mac_symbol_quotes(&[market], &[code], bitmap.0)
                        .await
                        .map_err(map_gotdx_error)?;
                    let value = reply
                        .stocks
                        .iter()
                        .flat_map(|stock| stock.values.values())
                        .find_map(|value| match value {
                            gotdx::proto::MacDynamicValue::Float(price) if price.is_finite() => {
                                Some(*price)
                            }
                            _ => None,
                        });
                    if !value.is_some_and(|price| price > 0.0) {
                        return Err(Error::NoData("protocol validation quote"));
                    }
                }
                Ok(())
            })
            .await;
        let latency = started.elapsed().as_secs_f64() * 1000.0;
        client.disconnect().await.ok();
        match result {
            Ok(()) => ServerProbe {
                server,
                reachable: true,
                latency_ms: Some(latency),
                protocol_verified: verify,
                error_class: None,
                error: None,
            },
            Err(error) => ServerProbe {
                server,
                reachable: false,
                latency_ms: None,
                protocol_verified: false,
                error_class: Some(error.class()),
                error: Some(probe_failure(stage, &error, &config.network)),
            },
        }
    }

    /// Rank the explicit pool, verify a real MAC quote and pre-create its socket.
    pub async fn prepare_servers(&self, family: MarketFamily) -> Result<PreparedServer> {
        let context = self.context();
        let (config, epoch) = self.config_epoch(family);
        let probes = self
            .probe_pool(
                pool_servers(&config, family),
                family,
                true,
                &config,
                &context,
            )
            .await?;
        let client = self.client(family);
        let previous = client
            .current_address()
            .and_then(|address| Server::parse(&address).ok());
        let mut last_error = None;
        for mut probe in probes
            .iter()
            .filter(|probe| probe.reachable && probe.protocol_verified)
            .cloned()
        {
            if epoch != self.epoch(family) {
                return Err(Error::Cancelled);
            }
            match context
                .run("install verified server", async {
                    client
                        .connect_to(&probe.server.address())
                        .await
                        .map_err(map_gotdx_error)
                })
                .await
            {
                Ok(()) => {
                    let _ = context
                        .run("prefill TDX pool", async {
                            client.prefill().await.map_err(map_gotdx_error)
                        })
                        .await;
                    probe.protocol_verified = true;
                    return Ok(PreparedServer {
                        switched: previous.as_ref() != Some(&probe.server),
                        previous,
                        probe,
                    });
                }
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or_else(|| failed_probes_error(family, &probes, &config.network)))
    }

    /// Raw pages are grouped by family, deduplicated, and capped at 80 symbols.
    /// Transport retries operate only on the failed page; successful items are retained.
    pub async fn raw_quotes(
        &self,
        symbols: &[Symbol],
        bitmap: FieldBitmap,
    ) -> Result<RawQuoteBatch> {
        self.raw_quotes_in_lane(symbols, bitmap, LaneKind::Hot, &self.context())
            .await
    }

    pub(crate) async fn raw_quotes_in_lane(
        &self,
        symbols: &[Symbol],
        bitmap: FieldBitmap,
        _kind: LaneKind,
        context: &Context,
    ) -> Result<RawQuoteBatch> {
        let mut unique = Vec::new();
        let mut seen = HashSet::new();
        for symbol in symbols {
            symbol.validate()?;
            if seen.insert(symbol.clone()) {
                unique.push(symbol.clone());
            }
        }
        let mut collected = BTreeMap::new();
        let mut failures = Vec::new();
        for family in [MarketFamily::Main, MarketFamily::Extended] {
            let group: Vec<_> = unique
                .iter()
                .filter(|symbol| symbol.family == family)
                .cloned()
                .collect();
            let client = self.client(family);
            for chunk in group.chunks(80) {
                let result = async {
                    let markets = chunk
                        .iter()
                        .map(|symbol| {
                            u8::try_from(symbol.market).map_err(|_| {
                                Error::InvalidRequest("quote market exceeds one byte".into())
                            })
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let codes: Vec<&str> =
                        chunk.iter().map(|symbol| symbol.code.as_str()).collect();
                    self.retry_transport(context, "TDX quotes", || {
                        client.get_mac_symbol_quotes(&markets, &codes, bitmap.0)
                    })
                    .await
                    .and_then(|reply| map::raw_quotes(family, bitmap, &reply))
                }
                .await;
                match result {
                    Ok(reply) => {
                        let expected: HashSet<Symbol> = chunk.iter().cloned().collect();
                        for item in reply.items {
                            if expected.contains(&item.symbol) {
                                collected.entry(item.symbol.clone()).or_insert(item);
                            }
                        }
                    }
                    Err(error) => {
                        if matches!(error, Error::Cancelled | Error::Shutdown) {
                            return Err(error);
                        }
                        failures.push(RequestFailure {
                            symbols: chunk.to_vec(),
                            class: error.class(),
                            message: error.to_string(),
                        });
                    }
                }
            }
        }
        let missing: Vec<_> = unique
            .iter()
            .filter(|symbol| !collected.contains_key(*symbol))
            .cloned()
            .collect();
        let items = unique
            .into_iter()
            .filter_map(|symbol| collected.remove(&symbol))
            .collect();
        Ok(RawQuoteBatch {
            items,
            missing,
            failures,
        })
    }

    pub async fn quotes(&self, symbols: &[Symbol]) -> Result<QuoteBatch> {
        let raw = self.raw_quotes(symbols, FieldBitmap::quotes()).await?;
        let now = projection::china_now();
        Ok(QuoteBatch {
            items: raw
                .items
                .iter()
                .map(|quote| projection::quote(quote, now))
                .collect(),
            missing: raw.missing,
            failures: raw.failures,
        })
    }

    pub async fn raw_timeline(
        &self,
        symbol: &Symbol,
        query: TimelineRequest,
    ) -> Result<RawTimeline> {
        self.raw_timeline_in_lane(symbol, query, LaneKind::Hot, &self.context())
            .await
    }

    pub(crate) async fn raw_timeline_in_lane(
        &self,
        symbol: &Symbol,
        query: TimelineRequest,
        _lane: LaneKind,
        context: &Context,
    ) -> Result<RawTimeline> {
        symbol.validate()?;
        if query.days == 0 || query.days > 5 {
            return Err(Error::InvalidRequest("timeline days must be 1..=5".into()));
        }
        if query.date != 0 && map::date(query.date).is_none() {
            return Err(Error::InvalidRequest("invalid timeline date".into()));
        }
        let market = u8::try_from(symbol.market)
            .map_err(|_| Error::InvalidRequest("timeline market exceeds one byte".into()))?;
        let client = self.client(symbol.family);
        let reply = self
            .retry_transport(context, "TDX timeline", || {
                client.get_mac_tick_charts(market, &symbol.code, query.date, query.days)
            })
            .await?;
        if reply.market != symbol.market || !reply.code.eq_ignore_ascii_case(&symbol.code) {
            return Err(Error::Data(
                "timeline response belongs to another symbol".into(),
            ));
        }
        map::timeline(symbol, &reply)
    }

    pub async fn timeline(&self, symbol: &Symbol) -> Result<Timeline> {
        let raw = self
            .raw_timeline(symbol, TimelineRequest::default())
            .await?;
        if crate::calendar::is_domestic_future(symbol) {
            // SQLite decompression/deserialization happens once, outside Tokio's
            // network workers. Subsequent projections use the immutable cache.
            let context = self.context();
            return context
                .run("project futures timeline", async move {
                    tokio::task::spawn_blocking(move || projection::timeline(&raw))
                        .await
                        .map_err(|error| {
                            Error::Data(format!("futures timeline projection task failed: {error}"))
                        })?
                })
                .await;
        }
        projection::timeline(&raw)
    }

    /// Fetch the latest 1..=5 available trading sessions, oldest first.
    /// Request options cover both transport and projection; missing sessions
    /// are not synthesized and a reply with no usable sessions returns an empty vector.
    pub async fn timeline_days(&self, symbol: &Symbol, days: u16) -> Result<Vec<Timeline>> {
        let context = self.context();
        let raw = self
            .raw_timeline_in_lane(
                symbol,
                TimelineRequest { date: 0, days },
                LaneKind::Hot,
                &context,
            )
            .await?;
        context
            .run("project timeline days", async move {
                if crate::calendar::is_domestic_future(symbol) {
                    // Keep the embedded calendar's first load off Tokio's workers.
                    tokio::task::spawn_blocking(move || {
                        projection::timeline_days(&raw, usize::from(days))
                    })
                    .await
                    .map_err(|error| {
                        Error::Data(format!("futures timeline projection task failed: {error}"))
                    })?
                } else {
                    projection::timeline_days(&raw, usize::from(days))
                }
            })
            .await
    }

    pub async fn raw_klines(&self, symbol: &Symbol, query: KlineRequest) -> Result<RawKlines> {
        self.raw_klines_with_context(symbol, query, &self.context())
            .await
    }

    async fn raw_klines_with_context(
        &self,
        symbol: &Symbol,
        query: KlineRequest,
        context: &Context,
    ) -> Result<RawKlines> {
        symbol.validate()?;
        if query.count == 0 || query.count > 1049 {
            return Err(Error::InvalidRequest(
                "K-line count must be 1..=1049".into(),
            ));
        }
        let market = u8::try_from(symbol.market)
            .map_err(|_| Error::InvalidRequest("K-line market exceeds one byte".into()))?;
        let client = self.client(symbol.family);
        let mut result = RawKlines {
            symbol: symbol.clone(),
            period: query.period as u8,
            start: query.start,
            bars: Vec::new(),
            snapshot: None,
        };
        let mut offset = 0;
        let mut seen = HashSet::new();
        while offset < query.count {
            // Live MAC servers cap the entire reply at 700 rows, including the
            // leading previous-close row. Request at most 699 usable bars.
            let count = (query.count - offset).min(699);
            let start = query
                .start
                .checked_add(offset)
                .ok_or_else(|| Error::InvalidRequest("K-line offset overflow".into()))?;
            let reply = self
                .retry_transport(context, "TDX K-lines", || {
                    client.get_mac_symbol_bars(
                        market,
                        &symbol.code,
                        query.period as u16,
                        1,
                        start,
                        count as u16,
                        query.adjustment as u16,
                    )
                })
                .await?;
            if reply.market != symbol.market
                || !reply.code.eq_ignore_ascii_case(&symbol.code)
                || reply.period as u16 != query.period as u16
            {
                return Err(Error::Data(
                    "K-line response identity does not match request".into(),
                ));
            }
            let page = map::klines(symbol, &reply)?;
            let received = page.bars.len() as u32;
            if received > count {
                return Err(Error::Data(
                    "K-line server exceeded requested page size".into(),
                ));
            }
            let before = result.bars.len();
            for bar in page.bars {
                if seen.insert((bar.date, bar.seconds)) {
                    result.bars.push(bar);
                }
            }
            if page.snapshot.is_some() {
                result.snapshot = page.snapshot;
            }
            if received == 0 {
                break;
            }
            if result.bars.len() == before {
                return Err(Error::Data("K-line server repeated a page".into()));
            }
            // A short page can be a server cap, not the end of history.
            offset += received;
        }
        result.bars.sort_by_key(|bar| (bar.date, bar.seconds));
        result.bars.dedup_by_key(|bar| (bar.date, bar.seconds));
        Ok(result)
    }

    pub async fn share_counts(&self, symbol: &Symbol) -> Result<ShareCounts> {
        self.share_counts_with_context(symbol, &self.context())
            .await
    }

    async fn share_counts_with_context(
        &self,
        symbol: &Symbol,
        context: &Context,
    ) -> Result<ShareCounts> {
        if let Some((counts, at)) = self.inner.shares.lock().await.get(symbol).cloned()
            && at.elapsed() < Duration::from_secs(1800)
        {
            return Ok(counts);
        }
        let reply = self
            .raw_quotes_in_lane(
                std::slice::from_ref(symbol),
                FieldBitmap::new(&[
                    Field::TotalShares,
                    Field::FloatShares,
                    Field::TotalMarketCap,
                ]),
                LaneKind::Hot,
                context,
            )
            .await?;
        let raw = reply.items.first().ok_or(Error::NoData("share counts"))?;
        let counts = ShareCounts {
            total: raw.value(Field::TotalShares).filter(|value| *value > 0.0),
            float: raw.value(Field::FloatShares).filter(|value| *value > 0.0),
            market_cap: raw
                .value(Field::TotalMarketCap)
                .filter(|value| *value > 0.0),
        };
        if counts.total.is_some() || counts.float.is_some() {
            self.inner
                .shares
                .lock()
                .await
                .insert(symbol.clone(), (counts.clone(), Instant::now()));
        }
        Ok(counts)
    }

    pub async fn klines(&self, symbol: &Symbol, query: KlineRequest) -> Result<KlineSeries> {
        let context = self.context();
        let raw = self
            .raw_klines_with_context(symbol, query, &context)
            .await?;
        let shares = match self.share_counts_with_context(symbol, &context).await {
            Ok(value) => value,
            Err(error) if matches!(error, Error::Cancelled | Error::Shutdown) => return Err(error),
            Err(_) => ShareCounts::default(),
        };
        if crate::calendar::is_domestic_future(symbol) {
            return context
                .run("project futures K-lines", async move {
                    tokio::task::spawn_blocking(move || {
                        projection::klines(raw, query.period, shares)
                    })
                    .await
                    .map_err(|error| {
                        Error::Data(format!("futures K-line projection task failed: {error}"))
                    })?
                })
                .await;
        }
        projection::klines(raw, query.period, shares)
    }
}

fn single_client(config: &Config, family: MarketFamily, server: &Server) -> Client {
    let connector: Arc<dyn Connector> = Arc::new(ProxyConnector::new(
        config.network.clone(),
        config.timeouts.connect,
    ));
    let builder = if family == MarketFamily::Main {
        Client::mac()
            .mac_tcp_address(server.address())
            .mac_tcp_address_pool(std::iter::empty())
    } else {
        Client::mac_ex()
            .mac_ex_tcp_address(server.address())
            .mac_ex_tcp_address_pool(std::iter::empty())
    };
    builder
        .timeout(config.timeouts.exchange)
        .single_connection_mode()
        .empty_node_switch_disabled(true)
        .connector(connector)
        .build()
}

pub(crate) fn map_gotdx_error(error: gotdx::Error) -> Error {
    use gotdx::Error as Gotdx;
    match error {
        Gotdx::Io(source) => Error::Transport {
            operation: "TDX I/O",
            source,
        },
        Gotdx::Timeout(detail) => Error::Transport {
            operation: "TDX timeout",
            source: io::Error::new(io::ErrorKind::TimedOut, detail),
        },
        Gotdx::Protocol(source) => Error::Protocol {
            method: 0,
            offset: 0,
            message: source.to_string(),
        },
        Gotdx::CircuitOpen => Error::Transport {
            operation: "TDX circuit",
            source: io::Error::other("circuit open"),
        },
        Gotdx::NoAvailableConnection => Error::Transport {
            operation: "TDX pool",
            source: io::Error::other("no available connection"),
        },
        Gotdx::NoTcpAddress | Gotdx::NoReachableHosts => Error::NoServers("TDX"),
        Gotdx::ClientClosed => Error::Shutdown,
        Gotdx::MarketCodeCount => Error::InvalidRequest("market/code count mismatch".into()),
        Gotdx::UnsupportedMode(mode) => {
            Error::InvalidRequest(format!("unsupported TDX mode: {mode}"))
        }
        Gotdx::InvalidInput(message) => Error::InvalidRequest(message),
        _ => Error::Data("unexpected TDX client error".into()),
    }
}

#[cfg(test)]
mod probe_diagnostic_tests {
    use super::*;

    fn failed_probe(index: usize, error: String) -> ServerProbe {
        ServerProbe {
            server: Server::new(format!("node-{index}.invalid"), 7709),
            reachable: false,
            latency_ms: None,
            protocol_verified: false,
            error_class: Some(crate::ErrorClass::Configuration),
            error: Some(error),
        }
    }

    #[test]
    fn all_failed_summary_preserves_nodes_and_transport_class_but_empty_pool_stays_no_servers() {
        let network = NetworkConfig::default();
        let probes = vec![
            failed_probe(1, "connect: bind local address: permission denied".into()),
            failed_probe(
                2,
                "connect: find route on selected interface: no route".into(),
            ),
        ];
        let error = failed_probes_error(MarketFamily::Main, &probes, &network);
        assert_eq!(error.class(), crate::ErrorClass::Transport);
        let summary = error.to_string();
        assert!(summary.contains("node-1.invalid:7709: connect: bind local address"));
        assert!(summary.contains("node-2.invalid:7709: connect: find route on selected interface"));
        assert!(matches!(
            failed_probes_error(MarketFamily::Main, &[], &network),
            Error::NoServers(_)
        ));
    }

    #[test]
    fn diagnostic_limits_redact_credentials_before_unicode_truncation_and_drop_raw_bodies() {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        let username = "diagnostic-user";
        let password = "diagnostic-password";
        let encoded = STANDARD.encode(format!("{username}:{password}"));
        let network = NetworkConfig {
            proxy: Proxy::HttpConnect {
                host: "127.0.0.1".into(),
                port: 1,
                credentials: Some(Credentials {
                    username: SecretString::new(username),
                    password: SecretString::new(password),
                }),
            },
            ..Default::default()
        };
        let raw = format!("{username}\r\n{password} {encoded} {}", "路由".repeat(2000));
        let detail = probe_failure("connect", &Error::Config(raw), &network);
        assert!(detail.chars().count() <= 384);
        assert!(!detail.chars().any(char::is_control));
        for secret in [username, password, encoded.as_str()] {
            assert!(!detail.contains(secret));
        }
        for error in [
            Error::Protocol {
                method: 0x122b,
                offset: 6,
                message: "raw-body-marker".into(),
            },
            Error::Data("raw-body-marker".into()),
        ] {
            let text = probe_failure("protocol verification", &error, &network);
            assert!(text.contains("protocol verification:"));
            assert!(!text.contains("raw-body-marker"));
        }
        let probes = (0..64)
            .map(|index| failed_probe(index, detail.clone()))
            .collect::<Vec<_>>();
        let summary = failed_probes_error(MarketFamily::Main, &probes, &network).to_string();
        for index in 0..64 {
            assert!(summary.contains(&format!("node-{index}.invalid:7709")));
        }
        assert!(summary.chars().count() < 35_000);
        for secret in [username, password, encoded.as_str()] {
            assert!(!summary.contains(secret));
        }
    }
}
