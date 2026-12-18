//! Application composition root. All persistent/network work runs on workers.

mod external;
mod mapping;
mod market;
mod persistence;
mod quotes;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result};
use async_trait::async_trait;
use mystocks_application::{ports::*, ui::*};
use mystocks_domain::{Config, QuoteSnapshot, SecurityId, WatchItem, Watchlist};
use mystocks_infrastructure::{
    AppPaths, ConfigStore, DataStore, HttpClient, ThsClient, Updater,
    diagnostics::DiagnosticSession,
    eastmoney::EastMoneyEndpoints,
    gist::{GistClient, GistSnapshot},
    logging::{FileLogger, LogLevel},
};
use mystocks_tdx::{self as tdx, TdxClient};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};
use tokio::{
    sync::{Mutex as AsyncMutex, Notify, mpsc},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

/// Clones share clients, push subscription and caches. The instance path is owned
/// separately and never rebuilt, so SingleInstance always borrows a stable Path.
#[derive(Clone)]
pub struct Services {
    inner: Arc<Inner>,
    instance_path: PathBuf,
}

struct Inner {
    paths: AppPaths,
    config_store: ConfigStore,
    data_store: DataStore,
    config: RwLock<Config>,
    tdx: TdxClient,
    network: RwLock<Option<NetworkServices>>,
    logger: Mutex<Option<FileLogger>>,
    session: DiagnosticSession,
    close_logger_on_shutdown: bool,
    configure_gate: AsyncMutex<()>,
    files_gate: AsyncMutex<()>,
    quote_gate: AsyncMutex<()>,
    quotes: Mutex<QuoteState>,
    chart_cache: Mutex<HashMap<(SecurityId, ChartPeriod, tdx::Adjustment), Timed<ChartData>>>,
    market: Mutex<market::MarketState>,
    market_changed: Notify,
    remote: Mutex<Option<GistSnapshot>>,
    releases: Mutex<HashMap<String, mystocks_infrastructure::updater::ReleaseAsset>>,
    generation: AtomicU64,
    network_cancel: RwLock<CancellationToken>,
    shutdown: CancellationToken,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

#[derive(Clone)]
struct NetworkServices {
    http: HttpClient,
    ths: ThsClient,
    eastmoney: EastMoneyEndpoints,
    gist: GistClient,
    updater: Updater,
}
impl NetworkServices {
    fn new(http: HttpClient) -> Self {
        Self {
            ths: ThsClient::new(http.clone()),
            eastmoney: EastMoneyEndpoints::default(),
            gist: GistClient::new(http.clone()),
            updater: Updater::new(http.clone()),
            http,
        }
    }
}

#[derive(Clone)]
struct Timed<T> {
    value: T,
    at: Instant,
}
impl<T> Timed<T> {
    fn new(value: T) -> Self {
        Self {
            value,
            at: Instant::now(),
        }
    }
    fn fresh(&self, ttl: Duration) -> bool {
        self.at.elapsed() < ttl
    }
}

#[derive(Default)]
struct QuoteState {
    values: BTreeMap<SecurityId, QuoteSnapshot>,
    precision: HashMap<tdx::Symbol, u8>,
    breadth: Option<Timed<tdx::Breadth>>,
    last_full: Option<Instant>,
    full_signature: Vec<tdx::Symbol>,
    push: Option<tdx::PushSubscription>,
    push_signature: Vec<tdx::Symbol>,
    push_retry_at: Option<Instant>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
fn read<T>(value: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    value
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
fn write<T>(value: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    value
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Services {
    /// Resolve the isolated profile before creating any process-wide resources.
    pub fn resolve_paths(data_dir: Option<PathBuf>) -> Result<AppPaths> {
        match data_dir {
            Some(directory) => {
                let directory = if directory.is_absolute() {
                    directory
                } else {
                    std::env::current_dir()?.join(directory)
                };
                Ok(AppPaths::isolated(directory))
            }
            None => AppPaths::discover().context("无法定位 myStocks 数据目录"),
        }
    }

    /// Test helper: no process hook, global subscriber, runtime or network.
    #[cfg(test)]
    pub fn new(data_dir: Option<PathBuf>) -> Result<Self> {
        let paths = Self::resolve_paths(data_dir)?;
        let logger = FileLogger::new(&paths.log_dir, &Config::default().log)?;
        let session = DiagnosticSession::new(env!("CARGO_PKG_VERSION"))?;
        Self::from_resources(paths, logger, session, true)
    }

    /// main keeps ownership of these resources until all exit results are recorded.
    pub fn with_resources(
        paths: AppPaths,
        logger: FileLogger,
        session: DiagnosticSession,
    ) -> Result<Self> {
        Self::from_resources(paths, logger, session, false)
    }

    fn from_resources(
        paths: AppPaths,
        logger: FileLogger,
        session: DiagnosticSession,
        close_logger_on_shutdown: bool,
    ) -> Result<Self> {
        let _ = logger.log(
            LogLevel::Info,
            &format!("services_initialized session={}", session.id()),
        );
        let parent = paths.data_file.parent().context("自选数据路径缺少父目录")?;
        std::fs::create_dir_all(parent)
            .with_context(|| format!("无法创建实例目录 {}", parent.display()))?;
        let instance_path = parent.join("myStocks.lock");
        let shutdown = CancellationToken::new();
        let inner = Arc::new(Inner {
            config_store: ConfigStore::new(paths.settings_file.clone()),
            data_store: DataStore::new(paths.data_file.clone()),
            paths,
            config: RwLock::new(Config::default()),
            tdx: TdxClient::new(tdx::Config::default())?,
            network: RwLock::new(None),
            logger: Mutex::new(Some(logger)),
            session,
            close_logger_on_shutdown,
            configure_gate: AsyncMutex::new(()),
            files_gate: AsyncMutex::new(()),
            quote_gate: AsyncMutex::new(()),
            quotes: Mutex::new(QuoteState::default()),
            chart_cache: Mutex::new(HashMap::new()),
            market: Mutex::new(market::MarketState::default()),
            market_changed: Notify::new(),
            remote: Mutex::new(None),
            releases: Mutex::new(HashMap::new()),
            generation: AtomicU64::new(1),
            network_cancel: RwLock::new(shutdown.child_token()),
            shutdown,
            tasks: Mutex::new(Vec::new()),
        });
        Ok(Self {
            inner,
            instance_path,
        })
    }

    pub fn instance_path(&self) -> &Path {
        &self.instance_path
    }

    /// CLI diagnostics exercise the real same adapters used by the application.
    /// Offline diagnostics deliberately stop after local configuration/YAML loading.
    pub async fn check(&self, offline: bool) -> Result<()> {
        let result = self.check_inner(offline).await;
        if let Err(error) = &result {
            self.log_error("cli_check_failed", &format!("{error:#}"));
        }
        self.shutdown().await;
        result
    }
    async fn check_inner(&self, offline: bool) -> Result<()> {
        let state = self.load().await.context("配置、自选或指数加载失败")?;
        println!("配置：{}", self.inner.paths.settings_file.display());
        println!(
            "自选：{}（{} 条，{} 个分组）",
            self.inner.paths.data_file.display(),
            state.watchlist.stocks.len(),
            state.watchlist.groups.len()
        );
        println!("指数：{} 条", state.indexes.len());
        for notice in &state.notices {
            println!("提示：{notice}");
        }
        if offline {
            println!("离线诊断通过：未连接行情或云端服务");
            return Ok(());
        }
        self.configure(&state.config)
            .await
            .context("网络配置无效")?;
        let mut failures = Vec::new();
        match self.prepare(false).await {
            Ok(server) => println!("主行情：{server}"),
            Err(error) => {
                eprintln!("主行情验证失败：{error}");
                failures.push(format!("主行情验证：{error}"));
            }
        }
        let needs_extended = state
            .watchlist
            .stocks
            .iter()
            .chain(&state.indexes)
            .any(|item| item.security.is_extended());
        if needs_extended {
            match self.prepare(true).await {
                Ok(server) => println!("扩展行情：{server}"),
                Err(error) => {
                    eprintln!("扩展行情验证失败：{error}");
                    failures.push(format!("扩展行情验证：{error}"));
                }
            }
        }
        let mut items = state.indexes.clone();
        items.extend(state.watchlist.active_items().into_iter().cloned());
        let benchmark = WatchItem::new(SecurityId::parse("tdx:main:1:000001")?, "上证指数");
        if items.is_empty() {
            items.push(benchmark.clone());
        }
        let chart_item = items
            .iter()
            .find(|item| item.security.is_supported() && !item.security.is_sector())
            .unwrap_or(&benchmark);
        // All three operations are real network calls. Collect every result so a
        // failed quote still leaves useful timeline/K-line diagnostics in --check.
        let (quotes, timeline, bars) = tokio::join!(
            self.quotes(&items, true),
            self.chart(
                chart_item,
                ChartPeriod::Timeline,
                KlineAdjustment::default(),
                CancellationToken::new()
            ),
            self.chart(
                chart_item,
                ChartPeriod::Day,
                KlineAdjustment::default(),
                CancellationToken::new()
            ),
        );
        let mut counts = None;
        match quotes {
            Ok(batch) => {
                let valid: std::collections::BTreeSet<_> = batch
                    .patches
                    .iter()
                    .filter(|patch| mystocks_domain::positive(patch.price).is_some())
                    .map(|patch| patch.security.clone())
                    .collect();
                let expected: std::collections::BTreeSet<_> = items
                    .iter()
                    .filter(|item| item.security.is_supported())
                    .map(|item| item.security.clone())
                    .collect();
                let missing: Vec<_> = expected
                    .difference(&valid)
                    .map(SecurityId::canonical)
                    .collect();
                println!("行情：{} / {} 条有效价格", valid.len(), expected.len());
                if !missing.is_empty() {
                    failures.push(format!("行情缺少有效价格：{}", missing.join("、")));
                }
                if !batch.errors.is_empty() {
                    failures.push(format!("行情批次：{}", batch.errors.join("；")));
                }
                counts = batch.breadth.filter(|value| value.is_valid());
            }
            Err(error) => {
                eprintln!("行情批次失败：{error}");
                failures.push(format!("行情批次：{error}"));
            }
        }
        match timeline {
            Ok(data)
                if !data.timeline.is_empty()
                    && data.timeline.iter().all(|point| {
                        point.price.is_finite() && point.price > 0.0 && point.timestamp > 0
                    }) =>
            {
                println!("分时 {}：{} 点", chart_item.security, data.timeline.len());
            }
            Ok(_) => failures.push("分时返回空数据或无效价格/时间".into()),
            Err(error) => {
                eprintln!("分时链路失败：{error}");
                failures.push(format!("分时链路：{error}"));
            }
        }
        match bars {
            Ok(data)
                if !data.candles.is_empty()
                    && data.candles.iter().all(|bar| {
                        bar.timestamp > 0
                            && [bar.open, bar.high, bar.low, bar.close]
                                .into_iter()
                                .all(|price| price.is_finite() && price > 0.0)
                    }) =>
            {
                println!(
                    "日 K {}：{} 根（请求上限 1049）",
                    chart_item.security,
                    data.candles.len()
                );
            }
            Ok(_) => failures.push("K 线返回空数据或无效 OHLC/时间".into()),
            Err(error) => {
                eprintln!("K 线链路失败：{error}");
                failures.push(format!("K 线链路：{error}"));
            }
        }
        if counts.is_none() {
            match self.client(Duration::from_secs(30)).breadth(true).await {
                Ok(breadth) => counts = Some(mapping::breadth(&breadth)),
                Err(error) => {
                    eprintln!("市场宽度链路失败：{error}");
                    failures.push(format!("市场宽度链路：{error}"));
                }
            }
        }
        match counts.filter(|value| value.is_valid()) {
            Some(value) => println!(
                "市场宽度：上涨 {} / 平盘 {} / 下跌 {}",
                value.up_count.unwrap_or_default(),
                value.flat_count.unwrap_or_default(),
                value.down_count.unwrap_or_default()
            ),
            None => failures.push("市场宽度未返回有效的上涨/平盘/下跌计数".into()),
        }
        if !failures.is_empty() {
            anyhow::bail!(
                "在线诊断失败（{} 项）：\n{}",
                failures.len(),
                failures.join("\n")
            );
        }
        println!("在线诊断通过");
        Ok(())
    }

    fn log_error(&self, operation: &str, message: &str) {
        if let Some(logger) = lock(&self.inner.logger).clone() {
            // Diagnostic failures must not replace the original service error.
            let _ = logger.log(
                LogLevel::Error,
                &format!("operation={operation} error={message}"),
            );
        }
    }

    fn config(&self) -> Config {
        read(&self.inner.config).clone()
    }
    fn generation(&self) -> u64 {
        self.inner.generation.load(Ordering::Acquire)
    }
    fn request_cancel(&self) -> CancellationToken {
        read(&self.inner.network_cancel).child_token()
    }
    fn client(&self, timeout: Duration) -> TdxClient {
        self.inner.tdx.with_request_options(tdx::RequestOptions {
            cancellation: self.request_cancel(),
            timeout: Some(timeout),
        })
    }
    fn ensure_running(&self) -> ServiceResult<()> {
        if self.inner.shutdown.is_cancelled() {
            Err(ServiceError::new("应用服务已关闭"))
        } else {
            Ok(())
        }
    }
    fn ensure_generation(&self, generation: u64) -> ServiceResult<()> {
        self.ensure_running()?;
        if self.generation() != generation {
            Err(ServiceError::retryable("网络设置已改变，请重新请求"))
        } else {
            Ok(())
        }
    }
    fn network(&self) -> ServiceResult<NetworkServices> {
        read(&self.inner.network)
            .clone()
            .ok_or_else(|| ServiceError::new("网络尚未配置"))
    }
    fn track(&self, task: JoinHandle<()>) {
        let mut tasks = lock(&self.inner.tasks);
        tasks.retain(|task| !task.is_finished());
        if self.inner.shutdown.is_cancelled() {
            task.abort();
        } else {
            tasks.push(task);
        }
    }
    async fn blocking<T: Send + 'static>(
        operation: impl FnOnce() -> ServiceResult<T> + Send + 'static,
    ) -> ServiceResult<T> {
        tokio::task::spawn_blocking(operation)
            .await
            .map_err(|error| ServiceError::new(format!("后台任务失败：{error}")))?
    }
}

#[async_trait]
impl AppServices for Services {
    async fn load(&self) -> ServiceResult<LoadedState> {
        self.load_state().await
    }
    async fn configure(&self, config: &Config) -> ServiceResult<()> {
        self.configure_state(config).await
    }
    async fn network_interfaces(&self) -> ServiceResult<Vec<NetworkInterfaceChoice>> {
        Self::blocking(|| {
            mystocks_platform::network::interfaces()
                .map(|interfaces| {
                    interfaces
                        .into_iter()
                        .map(|interface| {
                            let mut label = interface.label();
                            if interface.name != interface.stable_id {
                                label.push_str(&format!(" [{}]", interface.stable_id));
                            }
                            if !interface.is_up {
                                label.push_str("（已断开）");
                            }
                            NetworkInterfaceChoice {
                                value: interface.stable_id,
                                label,
                            }
                        })
                        .collect()
                })
                .map_err(|error| ServiceError::new(error.to_string()))
        })
        .await
    }
    async fn prepare(&self, extended: bool) -> ServiceResult<String> {
        self.ensure_running()?;
        let generation = self.generation();
        let result = self
            .client(Duration::from_secs(45))
            .prepare_servers(if extended {
                tdx::MarketFamily::Extended
            } else {
                tdx::MarketFamily::Main
            })
            .await
            .map_err(mapping::tdx_error)?;
        self.ensure_generation(generation)?;
        Ok(format!(
            "{} {}（{:.0} ms，协议已验证）",
            result.probe.server.name,
            result.probe.server.address(),
            result.probe.latency_ms.unwrap_or_default()
        ))
    }
    async fn save_config(&self, config: &Config, indexes: &[WatchItem]) -> ServiceResult<()> {
        self.persist_config(config, indexes).await
    }
    async fn save_watchlist(&self, watchlist: &Watchlist) -> ServiceResult<()> {
        self.persist_watchlist(watchlist).await
    }
    async fn import_legacy_watchlist(&self, path: &str) -> ServiceResult<String> {
        self.import_local_legacy_watchlist(path).await
    }
    async fn quotes(&self, items: &[WatchItem], force: bool) -> ServiceResult<QuoteBatch> {
        self.fetch_quotes(items, force).await
    }
    async fn chart(
        &self,
        item: &WatchItem,
        period: ChartPeriod,
        adjustment: KlineAdjustment,
        cancel: CancellationToken,
    ) -> ServiceResult<ChartData> {
        let adjustment = mapping::kline_adjustment(adjustment.id());
        self.fetch_chart(item, period, adjustment, cancel).await
    }
    async fn market(&self, force: bool) -> ServiceResult<MarketView> {
        self.fetch_market(force).await
    }
    async fn constituents(&self, code: &str, name: &str) -> ServiceResult<ConstituentView> {
        self.fetch_constituents(code, name).await
    }
    async fn search(&self, query: &str) -> ServiceResult<Vec<WatchEntry>> {
        self.search_entries(query).await
    }
    async fn probe_servers(&self, extended: bool) -> ServiceResult<Vec<RankedRow>> {
        self.probe(extended).await
    }
    async fn trading_day(&self, hong_kong: bool) -> ServiceResult<bool> {
        self.probe_trading_day(hong_kong).await
    }
    async fn remote_fetch(&self) -> ServiceResult<RemoteData> {
        self.fetch_remote().await
    }
    async fn remote_upload(&self, content: &str) -> ServiceResult<RemoteData> {
        self.upload_remote(content).await
    }
    async fn watchlist_text(&self) -> ServiceResult<String> {
        self.local_watchlist_text().await
    }
    async fn replace_watchlist_text(&self, content: &str) -> ServiceResult<()> {
        self.replace_local_watchlist(content).await
    }
    async fn watchlist_modified(&self) -> ServiceResult<Option<SystemTime>> {
        match tokio::fs::metadata(&self.inner.paths.data_file).await {
            Ok(metadata) => metadata
                .modified()
                .map(Some)
                .map_err(|error| ServiceError::new(format!("读取自选修改时间失败：{error}"))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(ServiceError::new(format!("读取自选文件状态失败：{error}"))),
        }
    }
    async fn check_update(&self, beta: bool) -> ServiceResult<Option<UpdateRelease>> {
        self.find_update(beta).await
    }
    async fn download_update(
        &self,
        release: &UpdateRelease,
        accelerated: bool,
        progress: mpsc::Sender<DownloadProgress>,
        cancel: CancellationToken,
    ) -> ServiceResult<PathBuf> {
        self.fetch_update(release, accelerated, progress, cancel)
            .await
    }
    async fn install_update(
        &self,
        path: PathBuf,
        progress: mpsc::UnboundedSender<UpdateInstallProgress>,
    ) -> ServiceResult<()> {
        self.install_downloaded_update(path, progress).await
    }
    async fn export_diagnostics(&self) -> ServiceResult<PathBuf> {
        self.export_local_diagnostics().await
    }
    async fn open_path(&self, path: &str) -> ServiceResult<()> {
        self.open_system_path(path).await
    }
    async fn open_directory(&self, name: &str) -> ServiceResult<()> {
        self.open_system_directory(name).await
    }
    async fn shutdown(&self) {
        if self.inner.shutdown.is_cancelled() {
            return;
        }
        self.inner.shutdown.cancel();
        {
            let mut state = lock(&self.inner.quotes);
            state.push = None;
            state.push_signature.clear();
        }
        self.inner.tdx.shutdown().await;
        let tasks = { std::mem::take(&mut *lock(&self.inner.tasks)) };
        for task in &tasks {
            task.abort();
        }
        for task in tasks {
            let _ = task.await;
        }
        self.inner.market_changed.notify_waiters();
        let logger = lock(&self.inner.logger).clone();
        if let Some(logger) = logger {
            let _ = logger.log(
                mystocks_infrastructure::logging::LogLevel::Info,
                "myStocks shutdown",
            );
            let result = tokio::time::timeout(Duration::from_millis(250), async {
                if self.inner.close_logger_on_shutdown {
                    logger.shutdown_async().await
                } else {
                    logger.flush_async().await
                }
            })
            .await;
            match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => eprintln!("日志关闭失败：{error}"),
                Err(_) => eprintln!("日志关闭等待超过 250 毫秒，继续退出"),
            }
        }
    }
}
