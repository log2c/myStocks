//! Six independent serial lanes: main/extended × hot/bulk/scan.
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use tokio::{sync::Mutex, task::JoinSet, time::Instant};
use tokio_util::sync::CancellationToken;

use crate::{
    Error, Result,
    catalog::CatalogCache,
    config::*,
    dto::*,
    network::{self, Connection, Context},
    projection,
    protocol::{self, Request},
};

pub(crate) struct Lane {
    pub connection: Option<Connection>,
    pub epoch: u64,
    pub last_used: Option<Instant>,
}
impl Lane {
    fn new() -> Self {
        Self {
            connection: None,
            epoch: 0,
            last_used: None,
        }
    }
}
#[derive(Default)]
pub(crate) struct Route {
    ordered: Vec<Server>,
    expires: Option<Instant>,
    failed: HashMap<String, Instant>,
    epoch: u64,
}
pub(crate) struct Inner {
    pub config: RwLock<Config>,
    pub epochs: [AtomicU64; 2],
    pub lanes: [Mutex<Lane>; 6],
    routes: [Mutex<Route>; 2],
    route_refresh: [Mutex<()>; 2],
    pub shutdown: CancellationToken,
    keepalive_started: AtomicBool,
    pub catalog: CatalogCache,
    pub shares: Mutex<HashMap<Symbol, (ShareCounts, Instant)>>,
    pub breadth_cache: Mutex<Option<(Breadth, Instant)>>,
    pub breadth_refresh: Mutex<()>,
    pub universe: Mutex<Option<(u32, Instant)>>,
}

/// Cloneable asynchronous TDX client. Clones share the six lanes and caches.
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
        Ok(Self {
            inner: Arc::new(Inner {
                config: RwLock::new(config),
                epochs: [AtomicU64::new(1), AtomicU64::new(1)],
                lanes: std::array::from_fn(|_| Mutex::new(Lane::new())),
                routes: std::array::from_fn(|_| Mutex::new(Route::default())),
                route_refresh: std::array::from_fn(|_| Mutex::new(())),
                shutdown: CancellationToken::new(),
                keepalive_started: AtomicBool::new(false),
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
            .unwrap_or_else(|p| p.into_inner())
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
    pub(crate) fn config_epoch(&self, family: MarketFamily) -> (Config, u64) {
        let config = self.inner.config.read().unwrap_or_else(|p| p.into_inner());
        let epoch = self.inner.epochs[family.index()].load(Ordering::Acquire);
        (config.clone(), epoch)
    }
    pub(crate) fn epoch(&self, family: MarketFamily) -> u64 {
        self.inner.epochs[family.index()].load(Ordering::Acquire)
    }
    fn lane(&self, family: MarketFamily, kind: LaneKind) -> &Mutex<Lane> {
        &self.inner.lanes[family.index() * 3 + kind.index()]
    }
    fn pool(config: &Config, family: MarketFamily) -> &ServerPool {
        if family == MarketFamily::Main {
            &config.main
        } else {
            &config.extended
        }
    }

    /// Commit settings quickly. Busy lanes finish their exchange and then retire.
    pub async fn reconfigure(&self, config: Config) -> Result<()> {
        config.validate()?;
        let (main_changed, ex_changed, cache_changed) = {
            let mut current = self.inner.config.write().unwrap_or_else(|p| p.into_inner());
            let network_changed = current.network != config.network;
            let common_changed = network_changed
                || current.timeouts != config.timeouts
                || current.max_response_bytes != config.max_response_bytes;
            let main_changed = common_changed || current.main != config.main;
            let ex_changed = common_changed || current.extended != config.extended;
            let cache_changed = network_changed;
            // Publish the new epoch while holding the same lock as the snapshot.
            if main_changed {
                self.inner.epochs[0].fetch_add(1, Ordering::AcqRel);
            }
            if ex_changed {
                self.inner.epochs[1].fetch_add(1, Ordering::AcqRel);
            }
            *current = config;
            (main_changed, ex_changed, cache_changed)
        };
        for (family, changed) in [
            (MarketFamily::Main, main_changed),
            (MarketFamily::Extended, ex_changed),
        ] {
            if !changed {
                continue;
            }
            *self.inner.routes[family.index()].lock().await = Route::default();
            for kind in [LaneKind::Hot, LaneKind::Bulk, LaneKind::Scan] {
                if let Ok(mut lane) = self.lane(family, kind).try_lock() {
                    lane.connection = None;
                    lane.last_used = None;
                    lane.epoch = 0;
                }
            }
        }
        if cache_changed {
            self.inner.catalog.clear().await;
            *self.inner.universe.lock().await = None;
            *self.inner.breadth_cache.lock().await = None;
            self.inner.shares.lock().await.clear();
        }
        Ok(())
    }
    pub async fn shutdown(&self) {
        self.inner.shutdown.cancel();
        for lane in &self.inner.lanes {
            if let Ok(mut lane) = lane.try_lock() {
                lane.connection = None;
                lane.last_used = None;
            }
        }
    }
    pub async fn lane_status(&self) -> Vec<LaneStatus> {
        let mut result = Vec::with_capacity(6);
        for family in [MarketFamily::Main, MarketFamily::Extended] {
            for kind in [LaneKind::Hot, LaneKind::Bulk, LaneKind::Scan] {
                let status = match self.lane(family, kind).try_lock() {
                    Ok(lane) => LaneStatus {
                        family,
                        lane: kind,
                        server: lane.connection.as_ref().map(|c| c.server.clone()),
                        epoch: lane.epoch,
                        busy: false,
                    },
                    Err(_) => LaneStatus {
                        family,
                        lane: kind,
                        server: None,
                        epoch: self.epoch(family),
                        busy: true,
                    },
                };
                result.push(status);
            }
        }
        result
    }

    /// TCP probes use the same network/proxy configuration; they never alter active lanes.
    pub async fn probe_servers(
        &self,
        family: MarketFamily,
        verify_protocol: bool,
    ) -> Result<Vec<ServerProbe>> {
        let context = self.context();
        let config = self.config();
        self.probe_pool(
            Self::pool(&config, family).servers.clone(),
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
                        error: Some(error.to_string()),
                    };
                }
                let _permit = permit.unwrap();
                let start = Instant::now();
                let result: Result<f64> = async {
                    let stream =
                        network::connect(&server, &config.network, config.timeouts.probe, &context)
                            .await?;
                    let latency = start.elapsed().as_secs_f64() * 1000.0;
                    if verify {
                        let mut connection =
                            Connection::new(stream, server.clone(), config.max_response_bytes);
                        Self::verify_connection(&mut connection, family, &config, &context).await?;
                    }
                    Ok(latency)
                }
                .await;
                match result {
                    Ok(latency) => ServerProbe {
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
                        error: Some(error.to_string()),
                    },
                }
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
    async fn verify_connection(
        connection: &mut Connection,
        family: MarketFamily,
        config: &Config,
        context: &Context,
    ) -> Result<()> {
        let symbol = if family == MarketFamily::Main {
            Symbol::main(1, "000001")?
        } else {
            Symbol::extended(27, "HSI")?
        };
        let request = protocol::quote_request(
            std::slice::from_ref(&symbol),
            FieldBitmap::new(&[Field::Close]),
        )?;
        let body = connection
            .exchange(&request, config.timeouts.exchange, context)
            .await?;
        let response = protocol::parse_quotes(family, protocol::QUOTES, &body)?;
        if response.items.iter().any(|item| {
            item.symbol == symbol && item.value(Field::Close).is_some_and(|price| price > 0.0)
        }) {
            Ok(())
        } else {
            Err(Error::NoData("protocol validation quote"))
        }
    }
    /// Rank the explicit pool, verify a real MAC quote and reuse its hot socket.
    pub async fn prepare_servers(&self, family: MarketFamily) -> Result<PreparedServer> {
        let context = self.context();
        let (config, epoch) = self.config_epoch(family);
        let pool = Self::pool(&config, family);
        let servers = match pool.selection {
            ServerSelection::Fixed(index) => vec![pool.servers[index].clone()],
            ServerSelection::Auto => pool.servers.clone(),
        };
        let probes = self
            .probe_pool(servers, family, false, &config, &context)
            .await?;
        let previous = self
            .lane(family, LaneKind::Hot)
            .try_lock()
            .ok()
            .and_then(|lane| lane.connection.as_ref().map(|c| c.server.clone()));
        let mut last = None;
        for mut probe in probes.iter().filter(|probe| probe.reachable).cloned() {
            let result: Result<Connection> = async {
                let stream = network::connect(
                    &probe.server,
                    &config.network,
                    config.timeouts.connect,
                    &context,
                )
                .await?;
                let mut connection =
                    Connection::new(stream, probe.server.clone(), config.max_response_bytes);
                Self::verify_connection(&mut connection, family, &config, &context).await?;
                Ok(connection)
            }
            .await;
            match result {
                Ok(connection) => {
                    if epoch != self.epoch(family) {
                        return Err(Error::Cancelled);
                    }
                    let mut lane = context
                        .run("install verified server", async {
                            Ok(self.lane(family, LaneKind::Hot).lock().await)
                        })
                        .await?;
                    if epoch != self.epoch(family) {
                        return Err(Error::Cancelled);
                    }
                    lane.connection = Some(connection);
                    lane.epoch = epoch;
                    lane.last_used = Some(Instant::now());
                    drop(lane);
                    let mut route = self.inner.routes[family.index()].lock().await;
                    route.ordered = vec![probe.server.clone()];
                    route.ordered.extend(
                        probes
                            .iter()
                            .filter(|p| p.reachable && p.server != probe.server)
                            .map(|p| p.server.clone()),
                    );
                    route.epoch = epoch;
                    route.expires = Some(Instant::now() + config.route_cache_ttl);
                    probe.protocol_verified = true;
                    self.start_keepalive();
                    return Ok(PreparedServer {
                        switched: previous.as_ref().is_some_and(|p| *p != probe.server),
                        previous,
                        probe,
                    });
                }
                Err(error) => {
                    if error.is_transport() {
                        self.mark_failure(family, &probe.server, &config).await;
                    }
                    last = Some(error);
                }
            }
        }
        Err(last.unwrap_or(Error::NoServers(family.label())))
    }
    pub(crate) async fn server_order(
        &self,
        family: MarketFamily,
        config: &Config,
        context: &Context,
    ) -> Result<Vec<Server>> {
        let pool = Self::pool(config, family);
        if let ServerSelection::Fixed(index) = pool.selection {
            return Ok(vec![pool.servers[index].clone()]);
        }
        let epoch = self.epoch(family);
        let now = Instant::now();
        {
            let route = self.inner.routes[family.index()].lock().await;
            if route.epoch == epoch
                && route.expires.is_some_and(|expires| expires > now)
                && !route.ordered.is_empty()
            {
                return Ok(route.ordered.clone());
            }
        }
        let _refresh = context
            .run("wait route refresh", async {
                Ok(self.inner.route_refresh[family.index()].lock().await)
            })
            .await?;
        let candidates = {
            let route = self.inner.routes[family.index()].lock().await;
            if route.epoch == epoch
                && route
                    .expires
                    .is_some_and(|expires| expires > Instant::now())
                && !route.ordered.is_empty()
            {
                return Ok(route.ordered.clone());
            }
            let candidates: Vec<_> = pool
                .servers
                .iter()
                .filter(|server| {
                    !route
                        .failed
                        .get(&server.address())
                        .is_some_and(|until| *until > now)
                })
                .cloned()
                .collect();
            if candidates.is_empty() {
                pool.servers.clone()
            } else {
                candidates
            }
        };
        let probes = self
            .probe_pool(candidates, family, false, config, context)
            .await?;
        let ordered: Vec<_> = probes
            .into_iter()
            .filter(|probe| probe.reachable)
            .map(|probe| probe.server)
            .collect();
        if epoch == self.epoch(family) {
            let mut route = self.inner.routes[family.index()].lock().await;
            route.ordered = ordered.clone();
            route.epoch = epoch;
            route.expires = Some(Instant::now() + config.route_cache_ttl);
        }
        if ordered.is_empty() {
            Err(Error::NoServers(family.label()))
        } else {
            Ok(ordered)
        }
    }
    pub(crate) async fn mark_failure(
        &self,
        family: MarketFamily,
        server: &Server,
        config: &Config,
    ) {
        let mut route = self.inner.routes[family.index()].lock().await;
        route.failed.insert(
            server.address(),
            Instant::now() + config.failed_node_cooldown,
        );
        route.ordered.retain(|value| value != server);
        route.expires = None;
    }
    async fn new_connection(
        &self,
        family: MarketFamily,
        config: &Config,
        context: &Context,
    ) -> Result<Connection> {
        let servers = self.server_order(family, config, context).await?;
        let mut last = None;
        for server in servers {
            match network::connect(&server, &config.network, config.timeouts.connect, context).await
            {
                Ok(stream) => {
                    return Ok(Connection::new(stream, server, config.max_response_bytes));
                }
                Err(error) => {
                    if !error.is_transport() {
                        return Err(error);
                    }
                    self.mark_failure(family, &server, config).await;
                    last = Some(error);
                }
            }
        }
        Err(last.unwrap_or(Error::NoServers(family.label())))
    }
    pub(crate) async fn exchange(
        &self,
        family: MarketFamily,
        kind: LaneKind,
        request: &Request,
        context: &Context,
    ) -> Result<Vec<u8>> {
        self.start_keepalive();
        let mut lane = context
            .run("wait TDX lane", async {
                Ok(self.lane(family, kind).lock().await)
            })
            .await?;
        let (config, epoch) = self.config_epoch(family);
        if lane.epoch != epoch {
            lane.connection = None;
            lane.last_used = None;
            lane.epoch = epoch;
        }
        // Take ownership while I/O is in progress: dropping this future drops the socket,
        // so a cancelled read can never leave a reused stream between frame boundaries.
        let mut connection = lane.connection.take();
        if lane
            .last_used
            .is_some_and(|last| last.elapsed() >= config.keepalive.idle_probe_after)
            && let Some(mut current) = connection.take()
        {
            let probe = current
                .exchange(
                    &protocol::heartbeat_request(),
                    config.timeouts.idle_probe,
                    context,
                )
                .await
                .and_then(|body| protocol::parse_heartbeat(&body));
            match probe {
                Ok(_) => connection = Some(current),
                Err(error) => {
                    if matches!(error, Error::Cancelled | Error::Shutdown) {
                        return Err(error);
                    }
                    if error.is_transport() {
                        self.mark_failure(family, &current.server, &config).await;
                    }
                }
            }
        }
        let attempts = if matches!(Self::pool(&config, family).selection, ServerSelection::Auto) {
            2
        } else {
            1
        };
        for attempt in 0..attempts {
            let mut current = match connection.take() {
                Some(current) => current,
                None => self.new_connection(family, &config, context).await?,
            };
            let result = async {
                if !current.directory_ready
                    && matches!(
                        request.method,
                        protocol::SECURITY_COUNT
                            | protocol::SECURITY_LIST
                            | protocol::EXTENDED_COUNT
                            | protocol::EXTENDED_CATEGORIES
                            | protocol::EXTENDED_LIST
                    )
                {
                    current
                        .exchange(
                            &protocol::directory_hello(family),
                            config.timeouts.exchange,
                            context,
                        )
                        .await?;
                    current.directory_ready = true;
                }
                current
                    .exchange(request, config.timeouts.exchange, context)
                    .await
            }
            .await;
            match result {
                Ok(body) => {
                    lane.last_used = Some(Instant::now());
                    if epoch == self.epoch(family) {
                        lane.connection = Some(current);
                    } else {
                        lane.epoch = 0;
                    }
                    return Ok(body);
                }
                Err(error) => {
                    if error.is_transport() {
                        self.mark_failure(family, &current.server, &config).await;
                        if attempt + 1 < attempts {
                            continue;
                        }
                    }
                    return Err(error);
                }
            }
        }
        Err(Error::NoServers(family.label()))
    }
    fn start_keepalive(&self) {
        if self.inner.keepalive_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let weak = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            loop {
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let config = inner
                    .config
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                let shutdown = inner.shutdown.clone();
                drop(inner);
                tokio::select! { _ = shutdown.cancelled() => return, _ = tokio::time::sleep(config.keepalive.interval) => {} }
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                if !config.keepalive.enabled {
                    continue;
                }
                // Every lane is serviced independently; a slow heartbeat cannot hold up
                // heartbeats or user requests on any other lane.
                for index in 0..6 {
                    let inner = inner.clone();
                    let config = config.clone();
                    tokio::spawn(async move {
                        let Ok(mut lane) = inner.lanes[index].try_lock() else {
                            return;
                        };
                        if !lane
                            .last_used
                            .is_some_and(|last| last.elapsed() >= config.keepalive.interval)
                        {
                            return;
                        }
                        let Some(mut connection) = lane.connection.take() else {
                            return;
                        };
                        let family_index = index / 3;
                        let epoch = inner.epochs[family_index].load(Ordering::Acquire);
                        if lane.epoch != epoch {
                            lane.epoch = 0;
                            return;
                        }
                        let options = RequestOptions {
                            timeout: Some(config.timeouts.idle_probe),
                            ..Default::default()
                        };
                        let context = Context::new(
                            &options,
                            inner.shutdown.clone(),
                            config.timeouts.idle_probe,
                        );
                        if connection
                            .exchange(
                                &protocol::heartbeat_request(),
                                config.timeouts.idle_probe,
                                &context,
                            )
                            .await
                            .and_then(|body| protocol::parse_heartbeat(&body))
                            .is_ok()
                            && lane.epoch == inner.epochs[family_index].load(Ordering::Acquire)
                        {
                            lane.connection = Some(connection);
                            lane.last_used = Some(Instant::now());
                        }
                    });
                }
            }
        });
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
        kind: LaneKind,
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
            for chunk in group.chunks(80) {
                let request = protocol::quote_request(chunk, bitmap)?;
                let result = self
                    .exchange(family, kind, &request, context)
                    .await
                    .and_then(|body| protocol::parse_quotes(family, protocol::QUOTES, &body));
                match result {
                    Ok(reply) => {
                        let expected: HashSet<_> = chunk.iter().collect();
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
        lane: LaneKind,
        context: &Context,
    ) -> Result<RawTimeline> {
        let request = protocol::timeline_request(symbol, query)?;
        let body = self
            .exchange(symbol.family, lane, &request, context)
            .await?;
        let raw = protocol::parse_timeline(symbol.family, &body)?;
        if raw.symbol != *symbol {
            return Err(Error::Data(
                "timeline response belongs to another symbol".into(),
            ));
        }
        Ok(raw)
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
            let request = protocol::kline_request(
                symbol,
                KlineRequest {
                    start,
                    count,
                    ..query
                },
            )?;
            let body = self
                .exchange(symbol.family, LaneKind::Hot, &request, context)
                .await?;
            let reply = protocol::parse_klines(symbol.family, &body)?;
            if reply.symbol != *symbol || reply.period as u16 != query.period as u16 {
                return Err(Error::Data(
                    "K-line response identity does not match request".into(),
                ));
            }
            let received = reply.bars.len() as u32;
            if received > count {
                return Err(Error::Data(
                    "K-line server exceeded requested page size".into(),
                ));
            }
            let before = result.bars.len();
            for bar in reply.bars {
                if seen.insert((bar.date, bar.seconds)) {
                    result.bars.push(bar);
                }
            }
            if reply.snapshot.is_some() {
                result.snapshot = reply.snapshot;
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
            total: raw.value(Field::TotalShares).filter(|v| *v > 0.0),
            float: raw.value(Field::FloatShares).filter(|v| *v > 0.0),
            market_cap: raw.value(Field::TotalMarketCap).filter(|v| *v > 0.0),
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
    pub async fn heartbeat(
        &self,
        family: MarketFamily,
        lane: LaneKind,
    ) -> Result<Option<chrono::NaiveDate>> {
        let body = self
            .exchange(
                family,
                lane,
                &protocol::heartbeat_request(),
                &self.context(),
            )
            .await?;
        protocol::parse_heartbeat(&body)
    }
}
