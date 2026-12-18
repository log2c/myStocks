//! 单一应用状态机。耗时服务只在工作任务中执行，结果携带代次重新进入消息循环。

use crate::{ports::*, presentation, settings, ui::*};
use chrono::{DateTime, Datelike, FixedOffset, Local, NaiveDate, NaiveTime, Timelike, Utc};
use mystocks_domain::{
    AlertEvaluator, AlertRule, Config, MarketFamily, QuoteSnapshot, Rect, SecurityId, StockGroup,
    WatchItem, Watchlist,
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::{
    sync::{Mutex, mpsc, watch},
    task::JoinHandle,
    time::Instant,
};
use tokio_util::sync::CancellationToken;

const MIN_STARTUP_DURATION: Duration = Duration::from_millis(2500);
const AUTO_UPDATE_INTERVAL: Duration = Duration::from_secs(24 * 3600);
const SETTINGS_SAVE_DELAY: Duration = Duration::from_millis(300);
const GEOMETRY_SAVE_DELAY: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, Default)]
pub struct ApplicationOptions {
    /// 隔离调试默认禁用对外同步和自动更新检查。
    pub offline: bool,
    pub disable_cloud_sync: bool,
    pub show_settings: bool,
    pub show_market: bool,
}

pub struct Application {
    services: Arc<dyn AppServices>,
    options: ApplicationOptions,
}
impl Application {
    pub fn new(services: Arc<dyn AppServices>, options: ApplicationOptions) -> Self {
        Self { services, options }
    }
    pub fn start(self) -> (UiBridge, JoinHandle<()>) {
        let (commands, receiver) = mpsc::channel(256);
        let initial = Arc::new(AppSnapshot {
            startup: StartupState::Preparing,
            language: "zh_CN".into(),
            visibility: Visibility {
                settings: self.options.show_settings,
                ..Visibility::default()
            },
            ..AppSnapshot::default()
        });
        let (snapshots, snapshot_receiver) = watch::channel(initial);
        let bridge = UiBridge {
            commands,
            snapshots: snapshot_receiver,
        };
        let task = tokio::spawn(async move {
            Runtime::new(self.services, self.options, snapshots)
                .run(receiver)
                .await;
        });
        (bridge, task)
    }
}

#[derive(Clone)]
enum ConfigIntent {
    DisableAlertOneShots(Vec<AlertRule>),
    GeometryBatch(Vec<(WindowKind, Rect, String)>),
    Settings {
        base: Box<Config>,
        config: Box<Config>,
        indexes: Vec<WatchItem>,
        revision: u64,
        session: u64,
    },
    SyncBaseline {
        gist_id: String,
        token: String,
        updated_at: String,
        synced_at: String,
    },
    Groups {
        position: usize,
        ungrouped_only: bool,
        session: u64,
        notify_if_unchanged: bool,
    },
}
struct PendingConfig {
    id: u64,
    intent: ConfigIntent,
    base_config: Config,
    config: Config,
    indexes: Vec<WatchItem>,
    geometry_revision: u64,
}
#[derive(Clone)]
enum WatchIntent {
    Immediate(WatchMutation),
    Draft {
        base: Watchlist,
        watchlist: Watchlist,
        revision: u64,
        session: u64,
        ungrouped_only: bool,
    },
}
struct PendingWatch {
    id: u64,
    intent: WatchIntent,
    base_watchlist: Watchlist,
    watchlist: Watchlist,
}
#[derive(Clone, Copy)]
enum ProbeMarket {
    Mainland,
    HongKong,
}
struct TradingProbe {
    pending: bool,
    date: Option<NaiveDate>,
    valid: bool,
    last: Instant,
}
impl TradingProbe {
    fn new(last: Instant) -> Self {
        Self {
            pending: false,
            date: None,
            valid: true,
            last,
        }
    }
}
#[derive(Clone)]
enum RemoteAction {
    Inspect { initial: bool },
    Upload,
    Download(Option<RemoteData>),
}
enum RemoteOutcome {
    Fetched(RemoteData),
    Uploaded(RemoteData),
    Applied {
        remote: RemoteData,
        loaded: Box<LoadedState>,
        modified: Option<SystemTime>,
    },
}

// 每种读取都有独立代次。写入串行完成，不能因为关闭窗口或 reload 就丢弃已落盘结果。
enum Event {
    Loaded {
        generation: u64,
        result: ServiceResult<Box<LoadedState>>,
        modified: ServiceResult<Option<SystemTime>>,
    },
    Prepared(CancellationToken, ServiceResult<()>),
    Configured(u64, ServiceResult<()>),
    Quotes(u64, ServiceResult<QuoteBatch>),
    Chart {
        generation: u64,
        hover: bool,
        result: ServiceResult<ChartData>,
    },
    Market(u64, ServiceResult<Box<MarketView>>),
    Constituents(u64, ServiceResult<ConstituentView>),
    Search(u64, ServiceResult<Vec<WatchEntry>>),
    NetworkInterfaces(u64, ServiceResult<Vec<NetworkInterfaceChoice>>),
    Probe(u64, ServiceResult<Vec<RankedRow>>, ServiceResult<()>),
    TradingDay {
        generation: u64,
        market: ProbeMarket,
        result: ServiceResult<bool>,
    },
    SavedConfig(u64, ServiceResult<()>),
    SavedWatch(u64, ServiceResult<Option<SystemTime>>),
    Remote {
        generation: u64,
        context: Box<Config>,
        action: RemoteAction,
        local_revision: u64,
        result: ServiceResult<RemoteOutcome>,
        restore: ServiceResult<()>,
    },
    WatchModified {
        generation: u64,
        epoch: u64,
        result: ServiceResult<Option<SystemTime>>,
    },
    Update(u64, ServiceResult<Option<UpdateRelease>>),
    DownloadProgress(u64, DownloadProgress),
    Downloaded(u64, ServiceResult<PathBuf>),
    UpdateInstallProgress(u64, UpdateInstallProgress),
    UpdateInstalled(u64, ServiceResult<()>),
    ExportedDiagnostics(ServiceResult<PathBuf>),
    ImportedLegacyWatchlist(ServiceResult<String>),
    Operation(&'static str, ServiceResult<()>),
}

impl Event {
    /// 在消费结果或丢弃过期事件前记录失败；不附带请求参数或结果内容。
    fn log_failures(&self) {
        match self {
            Self::Loaded {
                result, modified, ..
            } => {
                log_service_failure("load", result);
                log_service_failure("load_watchlist_modified", modified);
            }
            Self::Prepared(_, result) => log_service_failure("prepare", result),
            Self::Configured(_, result) => log_service_failure("configure", result),
            Self::Quotes(_, result) => log_service_failure("quotes", result),
            Self::Chart { hover, result, .. } => {
                log_service_failure(if *hover { "hover_chart" } else { "chart" }, result);
            }
            Self::Market(_, result) => log_service_failure("market", result),
            Self::Constituents(_, result) => log_service_failure("constituents", result),
            Self::Search(_, result) => log_service_failure("search", result),
            Self::NetworkInterfaces(_, result) => log_service_failure("network_interfaces", result),
            Self::Probe(_, result, restore) => {
                log_service_failure("probe_servers", result);
                log_service_failure("probe_restore_config", restore);
            }
            Self::TradingDay { result, .. } => log_service_failure("trading_day", result),
            Self::SavedConfig(_, result) => log_service_failure("save_config", result),
            Self::SavedWatch(_, result) => log_service_failure("save_watchlist", result),
            Self::Remote {
                action,
                result,
                restore,
                ..
            } => {
                let operation = match action {
                    RemoteAction::Inspect { .. } => "remote_inspect",
                    RemoteAction::Upload => "remote_upload",
                    RemoteAction::Download(_) => "remote_download",
                };
                log_service_failure(operation, result);
                log_service_failure("remote_restore_config", restore);
            }
            Self::WatchModified { result, .. } => {
                log_service_failure("watchlist_modified", result);
            }
            Self::Update(_, result) => log_service_failure("check_update", result),
            Self::Downloaded(_, result) => log_service_failure("download_update", result),
            Self::UpdateInstalled(_, result) => log_service_failure("install_update", result),
            Self::ExportedDiagnostics(result) => log_service_failure("export_diagnostics", result),
            Self::ImportedLegacyWatchlist(result) => {
                log_service_failure("import_legacy_watchlist", result)
            }
            Self::Operation(operation, result) => log_service_failure(operation, result),
            Self::DownloadProgress(..) | Self::UpdateInstallProgress(..) => {}
        }
    }
}

fn remote_timestamp_differs(known: &str, remote: &str) -> bool {
    if known == remote {
        return false;
    }
    match (
        DateTime::parse_from_rfc3339(known),
        DateTime::parse_from_rfc3339(remote),
    ) {
        (Ok(known), Ok(remote)) => known != remote,
        _ => true,
    }
}

fn log_service_failure<T>(operation: &'static str, result: &ServiceResult<T>) {
    if let Err(error) = result {
        tracing::warn!(
            operation,
            error = %error,
            retryable = error.retryable,
            "application operation failed",
        );
    }
}

struct Runtime {
    services: Arc<dyn AppServices>,
    options: ApplicationOptions,
    snapshots: watch::Sender<Arc<AppSnapshot>>,
    state: AppSnapshot,
    events: mpsc::Sender<Event>,
    event_receiver: mpsc::Receiver<Event>,
    config: Config,
    draft: Config,
    watchlist: Watchlist,
    draft_watchlist: Watchlist,
    indexes: Vec<WatchItem>,
    draft_indexes: Vec<WatchItem>,
    // name 仅存 API 元数据；自选别名在展示时应用，绝不写入此缓存。
    quotes: BTreeMap<SecurityId, QuoteSnapshot>,
    alerts: AlertEvaluator,
    next_alert_id: u64,
    generation: u64,
    search_generation: u64,
    constituent_generation: u64,
    probe_generation: u64,
    network_interfaces_generation: u64,
    network_interfaces: Vec<NetworkInterfaceChoice>,
    network_interface_error: Option<String>,
    /// 当前测速的方向；None 表示空闲。用于让按钮显示对应状态。
    probe_extended: Option<bool>,
    chart_generation: u64,
    hover_generation: u64,
    configure_generation: u64,
    remote_generation: u64,
    update_generation: u64,
    /// 本次更新检查是否由用户手动触发；自动检查失败时保持安静。
    update_check_manual: bool,
    download_generation: u64,
    download_last_at: Option<Instant>,
    download_last_bytes: u64,
    chart_cancel: CancellationToken,
    hover_cancel: CancellationToken,
    load_cancel: CancellationToken,
    prepare_cancel: CancellationToken,
    configure_cancel: CancellationToken,
    download_cancel: CancellationToken,
    service_gate: Arc<Mutex<()>>,
    loaded: bool,
    ever_loaded: bool,
    offline: bool,
    reload_pending: bool,
    reload_requested: bool,
    quote_pending: bool,
    market_pending: bool,
    market_refresh_needed: bool,
    configuring: bool,
    probe_pending: bool,
    mainland_probe: TradingProbe,
    hong_kong_probe: TradingProbe,
    last_poll: Instant,
    last_market: Instant,
    last_chart: Instant,
    last_hover: Instant,
    next_update_at: Instant,
    last_file_check: Instant,
    started_at: Instant,
    last_revision_push: Instant,
    // 启动终态由 prepare token 与显式清除管理，不随行情读取代次失效。
    startup_pending: Option<StartupState>,
    startup_retry_pending: bool,
    remote_pending: bool,
    remote_applying: bool,
    initial_sync_done: bool,
    sync_pending: bool,
    sync_slot: Option<(i32, u32, u32)>,
    remote: Option<(String, String, RemoteData)>,
    local_watch_revision: u64,
    file_epoch: u64,
    file_check_pending: bool,
    file_baseline_known: bool,
    file_modified: Option<SystemTime>,
    config_sequence: u64,
    config_queue: VecDeque<ConfigIntent>,
    config_save: Option<PendingConfig>,
    pending_geometry: Vec<(WindowKind, Rect, String)>,
    geometry_save_at: Option<Instant>,
    shutdown_requested: bool,
    watch_sequence: u64,
    watch_queue: VecDeque<WatchIntent>,
    watch_save: Option<PendingWatch>,
    draft_revision: u64,
    watch_draft_revision: u64,
    settings_session: u64,
    settings_save_at: Option<Instant>,
    closing_settings: bool,
    invalid_settings: BTreeMap<String, (serde_json::Value, String)>,
    notice_sequence: u64,
    diagnostics_export_pending: bool,
    legacy_import_pending: bool,
    geometry_revision: u64,
    update_release: Option<UpdateRelease>,
    dirty: bool,
}

impl Runtime {
    fn new(
        services: Arc<dyn AppServices>,
        options: ApplicationOptions,
        snapshots: watch::Sender<Arc<AppSnapshot>>,
    ) -> Self {
        let (events, event_receiver) = mpsc::channel(128);
        let now = Instant::now();
        let past = now - Duration::from_secs(3600);
        let config = Config::default();
        let offline = options.offline;
        Self {
            services,
            options,
            snapshots,
            state: AppSnapshot::default(),
            config: config.clone(),
            draft: config,
            watchlist: Watchlist::default(),
            draft_watchlist: Watchlist::default(),
            indexes: Vec::new(),
            draft_indexes: Vec::new(),
            quotes: BTreeMap::new(),
            alerts: AlertEvaluator::default(),
            next_alert_id: 1,
            events,
            event_receiver,
            generation: 0,
            search_generation: 0,
            constituent_generation: 0,
            probe_generation: 0,
            network_interfaces_generation: 0,
            network_interfaces: Vec::new(),
            network_interface_error: None,
            probe_extended: None,
            chart_generation: 0,
            hover_generation: 0,
            configure_generation: 0,
            remote_generation: 0,
            update_generation: 0,
            update_check_manual: false,
            download_generation: 0,
            download_last_at: None,
            download_last_bytes: 0,
            chart_cancel: CancellationToken::new(),
            hover_cancel: CancellationToken::new(),
            load_cancel: CancellationToken::new(),
            prepare_cancel: CancellationToken::new(),
            configure_cancel: CancellationToken::new(),
            download_cancel: CancellationToken::new(),
            service_gate: Arc::new(Mutex::new(())),
            loaded: false,
            ever_loaded: false,
            offline,
            reload_pending: false,
            reload_requested: false,
            quote_pending: false,
            market_pending: false,
            market_refresh_needed: false,
            configuring: false,
            probe_pending: false,
            mainland_probe: TradingProbe::new(past),
            hong_kong_probe: TradingProbe::new(past),
            last_poll: past,
            last_market: past,
            last_chart: past,
            last_hover: past,
            next_update_at: now + Duration::from_secs(10),
            last_file_check: past,
            started_at: now,
            last_revision_push: now,
            startup_pending: None,
            startup_retry_pending: false,
            remote_pending: false,
            remote_applying: false,
            initial_sync_done: false,
            sync_pending: false,
            sync_slot: None,
            remote: None,
            local_watch_revision: 0,
            file_epoch: 0,
            file_check_pending: false,
            file_baseline_known: false,
            file_modified: None,
            config_sequence: 0,
            config_queue: VecDeque::new(),
            config_save: None,
            pending_geometry: Vec::new(),
            geometry_save_at: None,
            shutdown_requested: false,
            watch_sequence: 0,
            watch_queue: VecDeque::new(),
            watch_save: None,
            draft_revision: 0,
            watch_draft_revision: 0,
            settings_session: 0,
            settings_save_at: None,
            closing_settings: false,
            invalid_settings: BTreeMap::new(),
            notice_sequence: 0,
            diagnostics_export_pending: false,
            legacy_import_pending: false,
            geometry_revision: 0,
            update_release: None,
            dirty: true,
        }
    }

    async fn run(mut self, mut commands: mpsc::Receiver<UiCommand>) {
        self.begin_load();
        let mut tick = tokio::time::interval(Duration::from_millis(100));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                command = commands.recv() => match command { Some(command) => self.command(command).await, None => break },
                event = self.event_receiver.recv() => if let Some(event) = event { self.event(event).await; },
                _ = tick.tick() => self.tick(),
            }
            if self.shutdown_requested && !self.writes_pending() {
                self.state.quit = true;
            }
            if self.dirty && self.last_revision_push.elapsed() >= Duration::from_millis(16) {
                self.publish();
            }
            if self.state.quit {
                self.publish();
                break;
            }
        }
        self.load_cancel.cancel();
        self.prepare_cancel.cancel();
        self.configure_cancel.cancel();
        self.chart_cancel.cancel();
        self.hover_cancel.cancel();
        self.download_cancel.cancel();
        self.services.shutdown().await;
        tracing::info!("application stopped");
    }

    fn publish(&mut self) {
        self.rebuild_presentation();
        self.state.revision = self.state.revision.wrapping_add(1);
        self.snapshots.send_replace(Arc::new(self.state.clone()));
        self.last_revision_push = Instant::now();
        self.dirty = false;
    }
    fn rebuild_presentation(&mut self) {
        self.state.language = presentation::resolved_language(&self.config.appearance.language);
        self.state.groups = presentation::groups(&self.watchlist);
        presentation::localize_groups(&mut self.state.groups, &self.state.language);
        self.state.rows = presentation::rows(
            &self.config,
            &self.watchlist,
            &self.indexes,
            &self.quotes,
            &self.state.active_group,
        );
        self.state.columns = presentation::columns(&self.config);
        self.state.terminal_columns = presentation::terminal_columns(&self.config);
        self.state.terminal_tone_columns = self.config.appearance.terminal_tone_columns.clone();
        self.state.terminal_style = TerminalStyle {
            show_header: self.config.appearance.terminal_show_header,
            show_borders: self.config.appearance.terminal_show_borders,
            show_grid: self.config.appearance.terminal_show_grid,
            bold: self.config.appearance.terminal_bold,
            color_enabled: self.config.appearance.terminal_color_enabled,
            disguise_mode: match self.config.appearance.effective_terminal_disguise_choice() {
                "off" => TerminalDisguiseMode::Off,
                "processes" => TerminalDisguiseMode::Processes,
                "simple" => TerminalDisguiseMode::Simple,
                _ => TerminalDisguiseMode::Blank,
            },
            page_shortcut_modifier: match self
                .config
                .appearance
                .terminal_page_shortcut_modifier
                .as_str()
            {
                "ctrl_alt" => PageShortcutModifier::CtrlAlt,
                "function_keys" => PageShortcutModifier::FunctionKeys,
                _ => PageShortcutModifier::Alt,
            },
            theme: match self.config.appearance.terminal_theme.as_str() {
                "light" => TerminalTheme::Light,
                "dark" => TerminalTheme::Dark,
                "custom" => TerminalTheme::Custom,
                _ => TerminalTheme::Auto,
            },
        };
        self.state.floating_style = presentation::floating_style(&self.config);
        self.state.committed_settings = settings::sections_with_network_interfaces(
            &self.config,
            &self.network_interfaces,
            self.network_interface_error.as_deref(),
        );
        self.state.floating_rect = presentation::rect(self.config.appearance.window_rect);
        self.state.floating_display = self.config.appearance.window_rect_display.clone();
        self.state.market_rect =
            presentation::rect(self.config.appearance.market_breadth_window_rect);
        self.state.market_display = self
            .config
            .appearance
            .market_breadth_window_rect_display
            .clone();
        self.state.chart_rect = presentation::rect(self.config.appearance.chart_window_rect);
        self.state.chart_display = self.config.appearance.chart_window_rect_display.clone();
        self.state.chart.style = presentation::chart_style(&self.config);
        self.state.hover_chart.style = self.state.chart.style.clone();
        self.refresh_chart_names();
        self.state.settings.sections = settings::sections_with_network_interfaces(
            &self.draft,
            &self.network_interfaces,
            self.network_interface_error.as_deref(),
        );
        self.state.settings.alert_rules = self.draft.alert_rules.clone();
        self.state.alert_events = self.alerts.events().cloned().collect();
        self.state.alert_sequence = self.alerts.sequence();
        for field in self
            .state
            .settings
            .sections
            .iter_mut()
            .flat_map(|section| &mut section.fields)
        {
            if let Some((value, _)) = self.invalid_settings.get(&field.key) {
                field.value = value.clone();
            }
        }
        self.state.settings.watchlist = self
            .draft_watchlist
            .active_items()
            .into_iter()
            .map(presentation::watch_entry)
            .collect();
        self.state.settings.groups = presentation::groups(&self.draft_watchlist);
        presentation::localize_groups(&mut self.state.settings.groups, &self.state.language);
        self.state.settings.indexes = self
            .draft_indexes
            .iter()
            .map(presentation::watch_entry)
            .collect();
        self.state.settings.available_indexes = presentation::available_indexes();
        self.state.settings.dirty = !self.invalid_settings.is_empty()
            || self.draft != self.config
            || self.draft_watchlist != self.watchlist
            || self.draft_indexes != self.indexes;
        // 大盘固定指数由市场服务快照提供，与用户自选指数和报价缓存独立。
        let watched: BTreeSet<_> = self
            .watchlist
            .stocks
            .iter()
            .map(|item| item.security.canonical())
            .collect();
        for row in self
            .state
            .market
            .sectors
            .iter_mut()
            .chain(&mut self.state.market.concepts)
            .chain(&mut self.state.market.hot_hour)
            .chain(&mut self.state.market.hot_day)
            .chain(&mut self.state.constituents.rows)
        {
            row.watched =
                SecurityId::parse(&row.code).is_ok_and(|id| watched.contains(&id.canonical()));
        }
    }

    fn cancel_chart(&mut self, hover: bool) {
        let (counter, cancel, chart) = if hover {
            (
                &mut self.hover_generation,
                &mut self.hover_cancel,
                &mut self.state.hover_chart,
            )
        } else {
            (
                &mut self.chart_generation,
                &mut self.chart_cancel,
                &mut self.state.chart,
            )
        };
        *counter = counter.wrapping_add(1);
        cancel.cancel();
        *cancel = CancellationToken::new();
        chart.generation = *counter;
        chart.loading = false;
    }
    fn invalidate_reads(&mut self) {
        self.alerts.sync_rules(&self.config.alert_rules);
        self.alerts.reset_baselines();
        self.generation = self.generation.wrapping_add(1);
        self.quote_pending = false;
        self.market_pending = false;
        self.market_refresh_needed = false;
        self.state.market.loading = false;
        self.mainland_probe.pending = false;
        self.hong_kong_probe.pending = false;
        self.file_check_pending = false;
        self.file_epoch = self.file_epoch.wrapping_add(1);
        self.search_generation = self.search_generation.wrapping_add(1);
        self.state.settings.search_loading = false;
        self.state.settings.search_error = None;
        self.state.settings.search_results.clear();
        self.constituent_generation = self.constituent_generation.wrapping_add(1);
        self.state.constituents.loading = false;
        self.cancel_chart(false);
        self.cancel_chart(true);
        self.last_poll = Instant::now() - Duration::from_secs(3600);
        self.last_market = self.last_poll;
    }
    fn writes_pending(&self) -> bool {
        self.config_save.is_some()
            || !self.config_queue.is_empty()
            || !self.pending_geometry.is_empty()
            || self.geometry_save_at.is_some()
            || self.watch_save.is_some()
            || !self.watch_queue.is_empty()
            || self.remote_applying
            || self.legacy_import_pending
    }
    fn begin_load(&mut self) {
        if self.writes_pending() {
            self.reload_requested = true;
            return;
        }
        self.startup_retry_pending = false;
        self.reload_requested = false;
        self.load_cancel.cancel();
        self.load_cancel = CancellationToken::new();
        self.prepare_cancel.cancel();
        self.configure_cancel.cancel();
        self.configure_generation = self.configure_generation.wrapping_add(1);
        self.configuring = false;
        self.probe_generation = self.probe_generation.wrapping_add(1);
        self.probe_pending = false;
        self.probe_extended = None;
        self.sync_probe_flags();
        self.remote_generation = self.remote_generation.wrapping_add(1);
        self.remote_pending = false;
        self.remote_applying = false;
        self.invalidate_reads();
        self.reload_pending = true;
        self.loaded = false;
        self.startup_pending = None;
        self.state.startup = StartupState::Preparing;
        self.state.error = None;
        let services = self.services.clone();
        let events = self.events.clone();
        let generation = self.generation;
        let cancel = self.load_cancel.clone();
        tokio::spawn(async move {
            let work = async {
                let result = services.load().await.map(Box::new);
                let modified = services.watchlist_modified().await;
                (result, modified)
            };
            tokio::select! { biased; _ = cancel.cancelled() => {}, (result, modified) = work => { let _ = events.send(Event::Loaded { generation, result, modified }).await; } }
        });
        self.dirty = true;
    }
    fn refresh_network_interfaces(&mut self) {
        self.network_interfaces_generation = self.network_interfaces_generation.wrapping_add(1);
        let generation = self.network_interfaces_generation;
        let services = self.services.clone();
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = services.network_interfaces().await;
            let _ = events
                .send(Event::NetworkInterfaces(generation, result))
                .await;
        });
    }

    fn startup_network_editable(&self) -> bool {
        self.ever_loaded
            && !self.loaded
            && !self.offline
            && matches!(
                self.state.startup,
                StartupState::Connecting { .. } | StartupState::Failed { .. }
            )
    }
    fn request_startup_prepare(&mut self) {
        self.prepare_cancel.cancel();
        self.configure_cancel.cancel();
        self.configure_generation = self.configure_generation.wrapping_add(1);
        self.configuring = false;
        self.invalidate_reads();
        self.startup_pending = None;
        // Loaded 已完成；解除 Connecting 的写入屏障，让当前草稿先落盘。
        self.reload_pending = false;
        self.startup_retry_pending = true;
        self.state.error = None;
        self.state.startup = StartupState::Connecting {
            extended: false,
            message: "等待保存并应用所选网络配置".into(),
        };
        self.dirty = true;
    }
    fn retry_startup(&mut self) {
        self.offline = self.options.offline;
        if self.startup_network_editable() {
            self.request_startup_prepare();
            // Retry 不等 debounce，也不重新加载尚未保存的旧配置。
            self.save_settings();
            self.start_queued_work();
        } else {
            self.begin_load();
        }
    }
    fn needs_extended(&self) -> bool {
        self.watchlist
            .stocks
            .iter()
            .chain(&self.indexes)
            .any(|item| item.security.is_extended())
    }
    fn begin_prepare(&mut self) {
        self.prepare_cancel.cancel();
        self.prepare_cancel = CancellationToken::new();
        self.startup_pending = None;
        self.state.error = None;
        let needs_extended = self.needs_extended();
        self.state.startup = StartupState::Connecting {
            extended: needs_extended,
            message: if needs_extended {
                "正在验证主行情与扩展行情线路"
            } else {
                "正在验证主行情线路"
            }
            .into(),
        };
        let config = self.config.clone();
        let services = self.services.clone();
        let events = self.events.clone();
        let cancel = self.prepare_cancel.clone();
        let gate = self.service_gate.clone();
        tokio::spawn(async move {
            let result = async {
                let guard = tokio::select! { biased; _ = cancel.cancelled() => return Err(ServiceError::new("已取消连接")), guard = gate.lock() => guard };
                if cancel.is_cancelled() { return Err(ServiceError::new("已取消连接")); }
                services.configure(&config).await?; drop(guard);
                if cancel.is_cancelled() { return Err(ServiceError::new("已取消连接")); }
                tokio::select! { biased; _ = cancel.cancelled() => return Err(ServiceError::new("已取消连接")), result = services.prepare(false) => { result?; } }
                if needs_extended {
                    tokio::select! { biased; _ = cancel.cancelled() => return Err(ServiceError::new("已取消连接")), result = services.prepare(true) => { result?; } }
                }
                Ok(())
            }.await;
            if !cancel.is_cancelled() {
                let _ = events.send(Event::Prepared(cancel, result)).await;
            }
        });
        self.dirty = true;
    }
    fn finish_startup(&mut self, state: StartupState) {
        self.startup_pending = Some(state);
        self.finish_startup_at(Instant::now());
    }
    fn finish_startup_at(&mut self, now: Instant) {
        if now.saturating_duration_since(self.started_at) < MIN_STARTUP_DURATION {
            return;
        }
        let Some(state) = self.startup_pending.take() else {
            return;
        };
        self.reload_pending = false;
        self.loaded = matches!(state, StartupState::Ready | StartupState::Offline);
        self.state.startup = state;
        self.dirty = true;
        if self.loaded && !self.offline {
            self.fetch_quotes(true);
            if self.state.visibility.market {
                self.fetch_market(true);
            }
            self.fetch_visible_charts();
        }
    }
    fn work_offline(&mut self) {
        self.startup_retry_pending = false;
        self.offline = true;
        if !self.ever_loaded {
            self.begin_load();
            return;
        }
        self.load_cancel.cancel();
        self.prepare_cancel.cancel();
        self.configure_cancel.cancel();
        self.configure_generation = self.configure_generation.wrapping_add(1);
        self.configuring = false;
        self.remote_generation = self.remote_generation.wrapping_add(1);
        self.remote_pending = false;
        self.invalidate_reads();
        self.state.error = None;
        self.state.visibility.floating = true;
        self.finish_startup(StartupState::Offline);
    }

    async fn command(&mut self, command: UiCommand) {
        // Keep writes from using the pre-import snapshot until the reload completes.
        if self.legacy_import_pending
            && !matches!(&command, UiCommand::Quit | UiCommand::DismissError)
        {
            self.settings_notice("正在导入旧自选，请稍后重试操作".into(), true);
            return;
        }
        let (command, setting_receipt) = match command {
            UiCommand::SetSettingWithReceipt {
                key,
                value,
                receipt,
            } => (UiCommand::SetSetting { key, value }, Some(receipt)),
            command => (command, None),
        };
        match command {
            UiCommand::SetSettingWithReceipt { .. } => {
                unreachable!("receipt command normalized above")
            }
            UiCommand::RetryStartup => self.retry_startup(),
            UiCommand::Reload => self.begin_load(),
            UiCommand::WorkOffline => self.work_offline(),
            UiCommand::Refresh => {
                if self.loaded {
                    self.fetch_quotes(true);
                    if self.state.visibility.market {
                        self.fetch_market(true);
                    }
                    self.fetch_visible_charts();
                }
            }
            UiCommand::ToggleWindow(window) => {
                self.set_visibility(window, !self.visibility(window))
            }
            UiCommand::SetWindowVisible { window, visible } => self.set_visibility(window, visible),
            UiCommand::SaveWindowRect {
                window,
                rect,
                display,
            } => {
                if [rect.x, rect.y, rect.width, rect.height]
                    .into_iter()
                    .all(f32::is_finite)
                    && rect.width > 0.0
                    && rect.height > 0.0
                    && (window != WindowKind::Chart
                        || (rect.width.round() > 100.0 && rect.height.round() > 50.0))
                {
                    self.save_geometry(
                        window,
                        Rect::new(
                            rect.x.round() as i32,
                            rect.y.round() as i32,
                            rect.width.round() as i32,
                            rect.height.round() as i32,
                        ),
                        display,
                    );
                }
            }
            UiCommand::ResetPosition => {
                self.save_geometry(
                    WindowKind::Floating,
                    Rect::new(120, 120, 760, 280),
                    String::new(),
                );
                self.save_geometry(WindowKind::Market, Rect::default(), String::new());
                self.state.position_reset_revision =
                    self.state.position_reset_revision.wrapping_add(1);
                self.state.visibility.floating = true;
            }
            UiCommand::SelectGroup(name) => {
                if name == "所有"
                    || name == "All"
                    || self.watchlist.groups.iter().any(|group| group.name == name)
                {
                    self.state.active_group = if name == "All" { "所有".into() } else { name };
                }
            }
            UiCommand::OpenChart {
                code,
                name,
                period,
                hover,
            } => self.open_chart(code, name, period, hover, WindowKind::Floating),
            UiCommand::OpenHoverChart { code, name, source } => {
                if matches!(
                    source,
                    WindowKind::Floating | WindowKind::Market | WindowKind::Constituents
                ) && self.visibility(source)
                {
                    self.open_chart(code, name, ChartPeriod::Timeline, true, source);
                }
            }
            UiCommand::CloseHoverChart { source } => {
                if self
                    .state
                    .hover_chart_source
                    .unwrap_or(WindowKind::Floating)
                    == source
                {
                    self.cancel_chart(true);
                    self.state.visibility.hover_chart = false;
                    self.state.hover_chart_source = None;
                }
            }
            UiCommand::SetChartPeriod { period, hover } => {
                self.cancel_chart(hover);
                let chart = if hover {
                    &mut self.state.hover_chart
                } else {
                    &mut self.state.chart
                };
                chart.period = period;
                chart.timeline.clear();
                chart.timeline_sessions.clear();
                chart.timeline_high = None;
                chart.timeline_low = None;
                chart.quote_updated_at_ms = None;
                chart.candles.clear();
                chart.error = None;
                self.fetch_chart(hover);
            }
            UiCommand::SetChartAdjustment { adjustment } => {
                if self.config.chart.timeline_chart_adjustment != adjustment.id() {
                    let value = serde_json::Value::String(adjustment.id().into());
                    if let Err(error) = settings::set_value(
                        &mut self.draft,
                        "chart.timeline_chart_adjustment",
                        value,
                    ) {
                        self.settings_failure(error);
                        return;
                    }
                    self.draft_revision = self.draft_revision.wrapping_add(1);
                    self.schedule_settings_save();
                }
                // 窗口里已有的图表立即换用新复权方式；两种窗口都重载，保持全局一致。
                for hover in [false, true] {
                    let chart = if hover {
                        &mut self.state.hover_chart
                    } else {
                        &mut self.state.chart
                    };
                    chart.style.adjustment = adjustment;
                }
                self.cancel_chart(false);
                self.cancel_chart(true);
                self.fetch_visible_charts();
            }
            UiCommand::CloseChart { hover } => {
                self.cancel_chart(hover);
                if hover {
                    self.state.visibility.hover_chart = false;
                    self.state.hover_chart_source = None;
                } else {
                    self.state.visibility.chart = false;
                }
            }
            UiCommand::OpenConstituents { code, name } => self.fetch_constituents(code, name),
            UiCommand::Search(query) => self.search(query),
            UiCommand::MutateWatchlist(mutation) => {
                if let Err(error) = self.mutate_watchlist(mutation) {
                    self.settings_failure(error);
                }
            }
            UiCommand::SaveWatchlist => self.save_watchlist(),
            UiCommand::SetSetting { key, value } => {
                let previous_network = self.draft.network.clone();
                let previous_tdx = self.draft.tdx.clone();
                let corrected_network = self.invalid_settings.contains_key(&key)
                    && (key.starts_with("network.") || key.starts_with("tdx."));
                match settings::set_value(&mut self.draft, &key, value.clone()) {
                    Ok(()) => {
                        self.invalid_settings.remove(&key);
                        self.draft_revision = self.draft_revision.wrapping_add(1);
                        self.state.settings.status.clear();
                        if self.startup_network_editable()
                            && (corrected_network
                                || previous_network != self.draft.network
                                || previous_tdx != self.draft.tdx)
                        {
                            self.request_startup_prepare();
                        }
                        self.schedule_settings_save();
                    }
                    Err(error) => {
                        if self.startup_network_editable()
                            && (key.starts_with("network.") || key.starts_with("tdx."))
                        {
                            self.request_startup_prepare();
                        }
                        self.invalid_settings.insert(key, (value, error.clone()));
                        self.settings_save_at = None;
                        self.remove_queued_settings();
                        self.settings_failure(error);
                    }
                }
            }
            UiCommand::MutateAlert(mutation) => {
                if let Err(error) = self.mutate_alert(mutation) {
                    self.settings_failure(error);
                }
            }
            UiCommand::ClearAlertEvents => self.alerts.clear_events(),
            UiCommand::SaveSettings => self.save_settings(),
            UiCommand::ExportDiagnostics => self.export_diagnostics(),
            UiCommand::ImportLegacyWatchlist { path } => self.import_legacy_watchlist(path),
            UiCommand::CloseSettings => {
                self.closing_settings = true;
                self.save_settings();
                self.finish_settings_close();
            }
            UiCommand::CancelSettings => {
                self.settings_session = self.settings_session.wrapping_add(1);
                self.reset_draft();
                self.state.visibility.settings = false;
                self.state.settings.status.clear();
            }
            UiCommand::ProbeServers { extended } => self.probe_servers(extended),
            UiCommand::Sync(choice) => self.sync(choice),
            UiCommand::CheckUpdates => self.check_update(true),
            UiCommand::DownloadUpdate { accelerated } => self.download_update(accelerated),
            UiCommand::CancelDownload => {
                if self.state.update.downloading {
                    self.download_cancel.cancel();
                    self.download_generation = self.download_generation.wrapping_add(1);
                    self.state.update.downloading = false;
                    self.download_last_at = None;
                }
            }
            UiCommand::OpenDownload => {
                if let Some(path) = self.state.update.path.clone() {
                    let services = self.services.clone();
                    let events = self.events.clone();
                    tokio::spawn(async move {
                        let _ = events
                            .send(Event::Operation(
                                "open_path",
                                services.open_path(&path).await,
                            ))
                            .await;
                    });
                }
            }
            UiCommand::OpenDirectory(name) => {
                let services = self.services.clone();
                let events = self.events.clone();
                tokio::spawn(async move {
                    let _ = events
                        .send(Event::Operation(
                            "open_directory",
                            services.open_directory(&name).await,
                        ))
                        .await;
                });
            }
            UiCommand::DismissError => self.state.error = None,
            UiCommand::Quit => {
                if self.settings_save_at.is_some() {
                    self.save_settings();
                }
                self.flush_pending_geometry();
                self.shutdown_requested = true;
                self.start_queued_work();
            }
        }
        if let Some(receipt) = setting_receipt {
            // Confirm processing even on rejection/no-op; publish retains this watermark.
            self.state.settings.last_setting_receipt = receipt;
        }
        self.dirty = true;
    }
    fn mutate_alert(&mut self, mutation: AlertMutation) -> Result<(), String> {
        let mut rules = self.draft.alert_rules.clone();
        match mutation {
            AlertMutation::Create { code } => {
                let security = SecurityId::parse(&code).map_err(|e| e.to_string())?;
                if !self
                    .draft_indexes
                    .iter()
                    .chain(&self.draft_watchlist.stocks)
                    .any(|item| item.security == security && item.security.is_supported())
                {
                    return Err("请选择已有自选或指数".into());
                }
                if rules.len() >= mystocks_domain::ALERT_RULE_LIMIT {
                    return Err("提醒规则数量已达上限".into());
                }
                self.next_alert_id = self.next_alert_id.max(
                    rules
                        .iter()
                        .map(|r| r.id)
                        .max()
                        .unwrap_or(0)
                        .saturating_add(1),
                );
                let threshold = self
                    .quotes
                    .get(&security)
                    .and_then(|q| mystocks_domain::positive(q.price))
                    .unwrap_or(1.);
                rules.push(AlertRule {
                    id: self.next_alert_id,
                    security,
                    condition: mystocks_domain::AlertCondition::PriceAbove,
                    threshold,
                    enabled: true,
                    one_shot: false,
                    cooldown_secs: 60,
                });
                self.next_alert_id = self.next_alert_id.saturating_add(1);
            }
            AlertMutation::Remove(id) => rules.retain(|rule| rule.id != id),
            mutation => {
                let id = match mutation {
                    AlertMutation::SetEnabled { id, .. }
                    | AlertMutation::SetCondition { id, .. }
                    | AlertMutation::SetThreshold { id, .. }
                    | AlertMutation::SetCooldown { id, .. }
                    | AlertMutation::SetOneShot { id, .. } => id,
                    _ => unreachable!(),
                };
                let rule = rules
                    .iter_mut()
                    .find(|r| r.id == id)
                    .ok_or("提醒规则已删除")?;
                match mutation {
                    AlertMutation::SetEnabled { enabled, .. } => rule.enabled = enabled,
                    AlertMutation::SetCondition { condition, .. } => {
                        rule.condition = condition;
                        if matches!(
                            condition,
                            mystocks_domain::AlertCondition::PriceAbove
                                | mystocks_domain::AlertCondition::PriceBelow
                        ) && rule.threshold <= 0.
                        {
                            rule.threshold = self
                                .quotes
                                .get(&rule.security)
                                .and_then(|q| mystocks_domain::positive(q.price))
                                .unwrap_or(1.);
                        }
                    }
                    AlertMutation::SetThreshold { threshold, .. } => rule.threshold = threshold,
                    AlertMutation::SetCooldown { seconds, .. } => rule.cooldown_secs = seconds,
                    AlertMutation::SetOneShot { one_shot, .. } => rule.one_shot = one_shot,
                    _ => unreachable!(),
                }
                rule.validate()?;
            }
        }
        if self.draft.alert_rules != rules {
            self.draft.alert_rules = rules;
            self.draft_revision = self.draft_revision.wrapping_add(1);
            self.schedule_settings_save();
        }
        Ok(())
    }
    fn import_legacy_watchlist(&mut self, path: String) {
        if self.writes_pending()
            || self.reload_pending
            || self.remote_pending
            || self.probe_pending
            || self.settings_save_at.is_some()
            || self.configuring
        {
            self.settings_notice("请等待当前保存、加载或同步完成后再导入旧自选".into(), true);
            return;
        }
        self.legacy_import_pending = true;
        self.invalidate_reads();
        self.settings_notice("正在导入旧自选…".into(), false);
        let services = self.services.clone();
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = services.import_legacy_watchlist(&path).await;
            let _ = events.send(Event::ImportedLegacyWatchlist(result)).await;
        });
    }
    fn export_diagnostics(&mut self) {
        if self.diagnostics_export_pending {
            return;
        }
        self.diagnostics_export_pending = true;
        let services = self.services.clone();
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = services.export_diagnostics().await;
            let _ = events.send(Event::ExportedDiagnostics(result)).await;
        });
    }
    fn settings_notice(&mut self, message: String, is_error: bool) {
        self.notice_sequence += 1;
        self.state.settings.status = message.clone();
        self.state.settings.notice = Some(SettingsNotice {
            sequence: self.notice_sequence,
            message,
            is_error,
        });
        self.dirty = true;
    }
    fn settings_failure(&mut self, message: String) {
        self.closing_settings = false;
        if self.startup_retry_pending {
            self.startup_retry_pending = false;
            self.state.error = Some(message.clone());
            self.finish_startup(StartupState::Failed {
                message: message.clone(),
            });
        }
        self.settings_notice(message, true);
    }
    fn remove_queued_settings(&mut self) {
        self.config_queue
            .retain(|intent| !matches!(intent, ConfigIntent::Settings { .. }));
    }
    fn schedule_settings_save(&mut self) {
        self.remove_queued_settings();
        self.settings_save_at = Some(Instant::now() + SETTINGS_SAVE_DELAY);
    }
    /// 分组的 INI 镜像属于区域保存事务，不能由普通设置提交。
    fn ordinary_settings(&self) -> Config {
        let mut candidate = self.draft.clone().normalized();
        candidate.watch.group_all_position = self.config.watch.group_all_position;
        candidate.watch.all_group_show_ungrouped_only =
            self.config.watch.all_group_show_ungrouped_only;
        candidate.appearance.chart_window_rect = self.config.appearance.chart_window_rect;
        candidate
    }
    fn save_settings(&mut self) {
        self.settings_save_at = None;
        self.remove_queued_settings();
        if let Some((_, error)) = self.invalid_settings.values().next() {
            self.settings_failure(error.clone());
            return;
        }
        let mut candidate = self.ordinary_settings();
        if let Err(error) = candidate.network.validate() {
            self.settings_failure(error.to_string());
            return;
        }
        // 使用在途候选作为基线，保留保存期间把字段改回旧值的操作。
        let base = self.config_save.as_ref().and_then(|pending| {
            matches!(pending.intent, ConfigIntent::Settings { session, .. } if session == self.settings_session)
                .then(|| pending.config.clone())
        }).unwrap_or_else(|| self.config.clone());
        candidate.watch.group_all_position = base.watch.group_all_position;
        candidate.watch.all_group_show_ungrouped_only = base.watch.all_group_show_ungrouped_only;
        candidate.appearance.chart_window_rect = base.appearance.chart_window_rect;
        self.enqueue_config(ConfigIntent::Settings {
            base: Box::new(base),
            config: Box::new(candidate),
            indexes: self.draft_indexes.clone(),
            revision: self.draft_revision,
            session: self.settings_session,
        });
    }
    fn finish_settings_close(&mut self) {
        if self.closing_settings
            && self.settings_save_at.is_none()
            && self.invalid_settings.is_empty()
            && !self.writes_pending()
            && self.ordinary_settings() == self.config
            && self.draft_indexes == self.indexes
        {
            self.closing_settings = false;
            self.state.visibility.settings = false;
            self.dirty = true;
        }
    }
    fn reset_draft(&mut self) {
        self.settings_save_at = None;
        self.closing_settings = false;
        self.invalid_settings.clear();
        self.remove_queued_settings();
        self.state.settings.notice = None;
        self.draft = self.config.clone();
        self.draft_watchlist = self.watchlist.clone();
        self.draft_indexes = self.indexes.clone();
        self.draft_revision = self.draft_revision.wrapping_add(1);
        self.watch_draft_revision = self.watch_draft_revision.wrapping_add(1);
    }
    fn visibility(&self, kind: WindowKind) -> bool {
        let v = &self.state.visibility;
        match kind {
            WindowKind::Floating => v.floating,
            WindowKind::Market => v.market,
            WindowKind::Settings => v.settings,
            WindowKind::Chart => v.chart,
            WindowKind::HoverChart => v.hover_chart,
            WindowKind::Constituents => v.constituents,
            WindowKind::Update => v.update,
        }
    }
    fn set_visibility(&mut self, kind: WindowKind, visible: bool) {
        match kind {
            WindowKind::Floating => {
                self.state.visibility.floating = visible;
                if !visible
                    && self
                        .state
                        .hover_chart_source
                        .unwrap_or(WindowKind::Floating)
                        == WindowKind::Floating
                {
                    self.cancel_chart(true);
                    self.state.visibility.hover_chart = false;
                    self.state.hover_chart_source = None;
                }
            }
            WindowKind::Market => {
                self.state.visibility.market = visible;
                if !visible && self.state.hover_chart_source == Some(WindowKind::Market) {
                    self.cancel_chart(true);
                    self.state.visibility.hover_chart = false;
                    self.state.hover_chart_source = None;
                }
                if visible && self.loaded {
                    self.fetch_quotes(false);
                    self.fetch_market(false);
                }
            }
            WindowKind::Settings => {
                if visible && !self.state.visibility.settings {
                    self.settings_session = self.settings_session.wrapping_add(1);
                    self.reset_draft();
                    self.refresh_network_interfaces();
                }
                if !visible && self.state.visibility.settings {
                    self.closing_settings = true;
                    self.save_settings();
                    self.finish_settings_close();
                } else {
                    self.state.visibility.settings = visible;
                }
            }
            WindowKind::Chart => {
                if visible {
                    self.cancel_chart(true);
                    self.state.visibility.hover_chart = false;
                    self.state.hover_chart_source = None;
                } else {
                    self.cancel_chart(false);
                }
                self.state.visibility.chart = visible;
                if visible {
                    self.fetch_chart(false);
                }
            }
            WindowKind::HoverChart => {
                if visible && self.state.visibility.chart {
                    return;
                }
                if !visible {
                    self.cancel_chart(true);
                }
                self.state.visibility.hover_chart = visible;
                if visible {
                    self.fetch_chart(true);
                }
            }
            WindowKind::Constituents => {
                self.state.visibility.constituents = visible;
                if !visible {
                    self.constituent_generation = self.constituent_generation.wrapping_add(1);
                    self.state.constituents.loading = false;
                    if self.state.hover_chart_source == Some(WindowKind::Constituents) {
                        self.cancel_chart(true);
                        self.state.visibility.hover_chart = false;
                        self.state.hover_chart_source = None;
                    }
                }
            }
            WindowKind::Update => self.state.visibility.update = visible,
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        self.finish_startup_at(now);
        if self
            .geometry_save_at
            .is_some_and(|deadline| now >= deadline)
        {
            self.flush_pending_geometry();
        }
        if self
            .settings_save_at
            .is_some_and(|deadline| now >= deadline)
        {
            self.save_settings();
        }
        self.start_queued_work();
        if self.reload_requested
            && !self.writes_pending()
            && !self.remote_pending
            && !self.probe_pending
        {
            self.begin_load();
            return;
        }
        if !self.loaded {
            return;
        }
        if !self.offline && !self.configuring && !self.remote_pending && !self.probe_pending {
            let market_now = Utc::now().fixed_offset();
            let poll_quotes = self.should_poll_at(market_now);
            if poll_quotes
                && now.saturating_duration_since(self.last_poll)
                    >= Duration::from_millis(self.config.refresh.poll_ms.max(500) as u64)
            {
                self.fetch_quotes(false);
            }
            if self.state.visibility.market
                && (self.market_refresh_needed
                    || (self.state.market.loading
                        && now.saturating_duration_since(self.last_market)
                            >= Duration::from_millis(500))
                    || (self.should_poll_market_at(market_now)
                        && now.saturating_duration_since(self.last_market)
                            >= Duration::from_secs(
                                self.config.refresh.market_breadth_refresh_secs.max(10) as u64,
                            )))
            {
                self.fetch_market(false);
            }
            if self.state.visibility.chart
                && self.chart_should_refresh(false, market_now)
                && now.saturating_duration_since(self.last_chart) >= self.chart_interval(false)
            {
                self.fetch_chart(false);
            }
            if self.state.visibility.hover_chart
                && self.chart_should_refresh(true, market_now)
                && now.saturating_duration_since(self.last_hover) >= self.chart_interval(true)
            {
                self.fetch_chart(true);
            }
        }
        if !self.offline
            && !self.options.disable_cloud_sync
            && !self.config.sync.gist_id.trim().is_empty()
            && !self.config.sync.gist_token.trim().is_empty()
        {
            if !self.initial_sync_done
                && now.saturating_duration_since(self.started_at) >= Duration::from_secs(5)
                && !self.remote_pending
                && !self.writes_pending()
            {
                self.initial_sync_done = true;
                self.begin_remote(RemoteAction::Inspect { initial: true }, self.config.clone());
            }
            let local = Local::now();
            let slot = if local.hour() == 11 && local.minute() == 30 {
                Some((local.year(), local.ordinal(), 0))
            } else if local.hour() == 15 && local.minute() == 0 {
                Some((local.year(), local.ordinal(), 1))
            } else {
                None
            };
            if let Some(slot) = slot
                && self.sync_slot != Some(slot)
                && self.sync_pending
                && !self.remote_pending
                && !self.writes_pending()
            {
                self.sync_slot = Some(slot);
                self.begin_remote(RemoteAction::Upload, self.config.clone());
            }
        }
        if now.saturating_duration_since(self.last_file_check) >= Duration::from_secs(2)
            && !self.remote_pending
            && !self.writes_pending()
            && !self.file_check_pending
        {
            self.last_file_check = now;
            self.file_check_pending = true;
            let services = self.services.clone();
            let events = self.events.clone();
            let generation = self.generation;
            let epoch = self.file_epoch;
            tokio::spawn(async move {
                let _ = events
                    .send(Event::WatchModified {
                        generation,
                        epoch,
                        result: services.watchlist_modified().await,
                    })
                    .await;
            });
        }
        if !self.offline
            && self.config.update.auto_check_updates
            && !self.options.disable_cloud_sync
            && now >= self.next_update_at
            && !self.state.update.checking
            && !self.configuring
            && !self.remote_pending
        {
            self.next_update_at = now + AUTO_UPDATE_INTERVAL;
            self.check_update(false);
        }
    }

    fn ensure_trading_probe(&mut self, market: ProbeMarket, now: DateTime<FixedOffset>) {
        let date = now
            .with_timezone(&mystocks_domain::china_offset())
            .date_naive();
        let probe = match market {
            ProbeMarket::Mainland => &mut self.mainland_probe,
            ProbeMarket::HongKong => &mut self.hong_kong_probe,
        };
        if probe.date != Some(date) {
            probe.date = Some(date);
            probe.valid = true;
            probe.last = Instant::now() - Duration::from_secs(60);
        }
        if probe.pending || probe.last.elapsed() < Duration::from_secs(30) {
            return;
        }
        probe.pending = true;
        probe.last = Instant::now();
        let services = self.services.clone();
        let events = self.events.clone();
        let generation = self.generation;
        tokio::spawn(async move {
            let result = services
                .trading_day(matches!(market, ProbeMarket::HongKong))
                .await;
            let _ = events
                .send(Event::TradingDay {
                    generation,
                    market,
                    result,
                })
                .await;
        });
    }
    fn should_poll_at(&mut self, now: DateTime<FixedOffset>) -> bool {
        if self.config.refresh.debug_ignore_trading_time {
            return true;
        }
        let securities: Vec<_> = self
            .merged_items()
            .into_iter()
            .map(|item| item.security)
            .chain(
                self.state
                    .market
                    .indexes
                    .iter()
                    .filter(|_| self.state.visibility.market)
                    .filter_map(|row| SecurityId::parse(&row.code).ok()),
            )
            .collect();
        // 冷启动市场快照尚无指数时，也要在 A 股时段驱动固定指数请求。
        let mainland = self.state.visibility.market
            || securities.iter().any(|security| {
                matches!(
                    mystocks_domain::timeline_market(security),
                    mystocks_domain::TimelineMarket::Ashare
                        | mystocks_domain::TimelineMarket::Sector
                )
            });
        let hong_kong = securities.iter().any(SecurityId::is_hong_kong);
        let future = securities.iter().any(|security| {
            !security.is_hong_kong()
                && security.family() == MarketFamily::Ex
                && security_trading_time(security, now)
        });
        let mainland_time = mainland && mystocks_domain::is_ashare_trading_time(now);
        let hk_time = hong_kong && mystocks_domain::is_hong_kong_trading_time(now, None);
        if mainland_time && !mystocks_domain::mainland_opening_auction(now) {
            self.ensure_trading_probe(ProbeMarket::Mainland, now);
        }
        if hk_time {
            self.ensure_trading_probe(ProbeMarket::HongKong, now);
        }
        future
            || (mainland_time
                && (mystocks_domain::mainland_opening_auction(now) || self.mainland_probe.valid))
            || (hk_time && self.hong_kong_probe.valid)
    }
    fn should_poll_market_at(&mut self, now: DateTime<FixedOffset>) -> bool {
        if self.config.refresh.debug_ignore_trading_time {
            return true;
        }
        if !mystocks_domain::is_ashare_trading_time(now) {
            return false;
        }
        if mystocks_domain::mainland_opening_auction(now) {
            return true;
        }
        self.ensure_trading_probe(ProbeMarket::Mainland, now);
        self.mainland_probe.valid
    }
    fn chart_interval(&self, hover: bool) -> Duration {
        let chart = if hover {
            &self.state.hover_chart
        } else {
            &self.state.chart
        };
        Duration::from_secs(if chart.period.is_timeline() {
            self.config.refresh.timeline_chart_refresh_secs.max(1)
        } else {
            self.config.refresh.daily_kline_refresh_secs.max(1)
        } as u64)
    }
    fn chart_should_refresh(&self, hover: bool, now: DateTime<FixedOffset>) -> bool {
        let chart = if hover {
            &self.state.hover_chart
        } else {
            &self.state.chart
        };
        self.config.refresh.debug_ignore_trading_time
            || SecurityId::parse(&chart.code)
                .is_ok_and(|security| security_trading_time(&security, now))
    }
    fn merged_items(&self) -> Vec<WatchItem> {
        let mut seen = BTreeSet::new();
        self.indexes
            .iter()
            .chain(&self.watchlist.stocks)
            .filter(|item| item.security.is_supported() && seen.insert(item.security.clone()))
            .cloned()
            .collect()
    }
    fn refresh_quote_items(&mut self) {
        let items = self.merged_items();
        self.alerts.sync_rules(&self.config.alert_rules);
        self.alerts
            .retain_securities(&items.iter().map(|item| item.security.clone()).collect());
        let mut active: BTreeSet<_> = items.iter().map(|item| item.security.clone()).collect();
        active.extend(
            [&self.state.chart, &self.state.hover_chart]
                .into_iter()
                .filter_map(|chart| SecurityId::parse(&chart.code).ok()),
        );
        // 只清理 runtime 的自选/图表缓存；固定指数保存在服务报价缓存中。
        self.quotes.retain(|security, _| active.contains(security));
        for item in items {
            let quote = self
                .quotes
                .entry(item.security.clone())
                .or_insert_with(|| QuoteSnapshot::new(item.security.clone()));
            quote.cost = item.cost;
        }
        for chart in [&mut self.state.chart, &mut self.state.hover_chart] {
            chart.cost = SecurityId::parse(&chart.code)
                .ok()
                .and_then(|security| self.watchlist.get(&security).and_then(|item| item.cost));
        }
        if self.state.active_group != "所有"
            && !self
                .watchlist
                .groups
                .iter()
                .any(|group| group.name == self.state.active_group)
        {
            self.state.active_group = "所有".into();
        }
    }
    fn fetch_quotes(&mut self, force: bool) {
        if !self.loaded
            || self.quote_pending
            || self.offline
            || self.configuring
            || self.remote_pending
            || self.probe_pending
        {
            return;
        }
        // 服务会追加大盘固定指数，用户列表为空时仍需请求行情。
        let items = self.merged_items();
        self.quote_pending = true;
        self.last_poll = Instant::now();
        let services = self.services.clone();
        let events = self.events.clone();
        let generation = self.generation;
        tokio::spawn(async move {
            let _ = events
                .send(Event::Quotes(
                    generation,
                    services.quotes(&items, force).await,
                ))
                .await;
        });
    }
    fn fetch_market(&mut self, force: bool) {
        if !self.loaded
            || self.market_pending
            || self.offline
            || self.configuring
            || self.remote_pending
            || self.probe_pending
        {
            return;
        }
        self.market_pending = true;
        self.market_refresh_needed = false;
        self.last_market = Instant::now();
        self.state.market.loading = true;
        let services = self.services.clone();
        let events = self.events.clone();
        let generation = self.generation;
        tokio::spawn(async move {
            let _ = events
                .send(Event::Market(
                    generation,
                    services.market(force).await.map(Box::new),
                ))
                .await;
        });
    }
    fn display_name(&self, security: &SecurityId) -> String {
        let market_name = self
            .quotes
            .get(security)
            .and_then(|quote| presentation::market_name(security, &quote.name));
        self.watchlist
            .get(security)
            .or_else(|| self.indexes.iter().find(|item| &item.security == security))
            .map(|item| item.display_name(market_name))
            .unwrap_or_else(|| market_name.unwrap_or_else(|| security.symbol()).to_string())
    }
    fn refresh_chart_names(&mut self) {
        for hover in [false, true] {
            let chart = if hover {
                &self.state.hover_chart
            } else {
                &self.state.chart
            };
            if let Ok(security) = SecurityId::parse(&chart.code) {
                let name = self.display_name(&security);
                let chart = if hover {
                    &mut self.state.hover_chart
                } else {
                    &mut self.state.chart
                };
                chart.name = name;
            }
        }
    }
    fn open_chart(
        &mut self,
        code: String,
        name: String,
        period: ChartPeriod,
        hover: bool,
        source: WindowKind,
    ) {
        // UI 快照可能滞后，必须在解析代码、更新名称缓存和发起请求前拦截预览。
        if hover && self.state.visibility.chart {
            return;
        }
        if !self.config.chart.timeline_chart_enabled {
            return;
        }
        let security = match SecurityId::parse(&code).and_then(|id| {
            id.require_supported()?;
            Ok(id)
        }) {
            Ok(security) => security,
            Err(error) => {
                self.state.error = Some(error.to_string());
                return;
            }
        };
        // 自选命令可能携带过时别名，只从当前自选和 API 缓存解析。
        // 非自选的市场列表名称可作为第一次打开时的元数据，无需请求全量目录。
        if self.watchlist.get(&security).is_none()
            && !self.indexes.iter().any(|item| item.security == security)
        {
            let quote = self
                .quotes
                .entry(security.clone())
                .or_insert_with(|| QuoteSnapshot::new(security.clone()));
            if presentation::market_name(&security, &quote.name).is_none()
                && let Some(name) = presentation::market_name(&security, &name)
            {
                quote.name = name.to_string();
            }
        }
        self.cancel_chart(hover);
        let cost = self.watchlist.get(&security).and_then(|item| item.cost);
        let chart = ChartView {
            code: security.canonical(),
            name: self.display_name(&security),
            period,
            cost,
            style: presentation::chart_style(&self.config),
            ..ChartView::default()
        };
        if hover {
            self.state.hover_chart = chart;
            self.state.hover_chart_source = Some(source);
            self.state.visibility.hover_chart = true;
        } else {
            self.state.chart = chart;
            self.state.visibility.chart = true;
            self.cancel_chart(true);
            self.state.visibility.hover_chart = false;
            self.state.hover_chart_source = None;
        }
        self.fetch_chart(hover);
    }
    fn fetch_visible_charts(&mut self) {
        if self.state.visibility.chart {
            self.fetch_chart(false);
        }
        if self.state.visibility.hover_chart {
            self.fetch_chart(true);
        }
    }
    fn fetch_chart(&mut self, hover: bool) {
        if !self.loaded
            || self.offline
            || self.configuring
            || self.remote_pending
            || self.probe_pending
            || !self.config.chart.timeline_chart_enabled
            || !self.visibility(if hover {
                WindowKind::HoverChart
            } else {
                WindowKind::Chart
            })
        {
            return;
        }
        let chart = if hover {
            &mut self.state.hover_chart
        } else {
            &mut self.state.chart
        };
        if chart.code.is_empty() || chart.loading {
            return;
        }
        let security = match SecurityId::parse(&chart.code).and_then(|id| {
            id.require_supported()?;
            Ok(id)
        }) {
            Ok(id) => id,
            Err(error) => {
                chart.error = Some(error.to_string());
                chart.loading = false;
                return;
            }
        };
        let item = WatchItem {
            security,
            name: chart.name.clone(),
            cost: chart.cost,
        };
        let (counter, cancellation, last) = if hover {
            (
                &mut self.hover_generation,
                &mut self.hover_cancel,
                &mut self.last_hover,
            )
        } else {
            (
                &mut self.chart_generation,
                &mut self.chart_cancel,
                &mut self.last_chart,
            )
        };
        *counter = counter.wrapping_add(1);
        cancellation.cancel();
        *cancellation = CancellationToken::new();
        *last = Instant::now();
        let cancel = cancellation.clone();
        let generation = *counter;
        chart.generation = generation;
        chart.loading = true;
        chart.error = None;
        let period = chart.period;
        let adjustment = chart.style.adjustment;
        let services = self.services.clone();
        let events = self.events.clone();
        tokio::spawn(async move {
            tokio::select! { biased; _ = cancel.cancelled() => {}, result = services.chart(&item, period, adjustment, cancel.clone()) => { if !cancel.is_cancelled() { let _ = events.send(Event::Chart { generation, hover, result }).await; } } }
        });
    }
    fn fetch_constituents(&mut self, code: String, name: String) {
        self.constituent_generation = self.constituent_generation.wrapping_add(1);
        let generation = self.constituent_generation;
        self.state.constituents = ConstituentView {
            code: code.clone(),
            name: name.clone(),
            loading: !self.offline,
            ..ConstituentView::default()
        };
        self.state.visibility.constituents = true;
        if self.offline {
            return;
        }
        let services = self.services.clone();
        let events = self.events.clone();
        tokio::spawn(async move {
            let _ = events
                .send(Event::Constituents(
                    generation,
                    services.constituents(&code, &name).await,
                ))
                .await;
        });
    }
    fn search(&mut self, query: String) {
        self.search_generation = self.search_generation.wrapping_add(1);
        let generation = self.search_generation;
        if query.trim().is_empty() || self.offline {
            self.state.settings.search_results.clear();
            self.state.settings.search_loading = false;
            self.state.settings.search_error = None;
            return;
        }
        self.state.settings.search_results.clear();
        self.state.settings.search_error = None;
        self.state.settings.search_loading = true;
        let services = self.services.clone();
        let events = self.events.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(180)).await;
            let _ = events
                .send(Event::Search(generation, services.search(&query).await))
                .await;
        });
    }

    fn save_geometry(&mut self, window: WindowKind, rect: Rect, display: String) {
        let (current, draft, current_display, draft_display) = match window {
            WindowKind::Floating => (
                &mut self.config.appearance.window_rect,
                &mut self.draft.appearance.window_rect,
                &mut self.config.appearance.window_rect_display,
                &mut self.draft.appearance.window_rect_display,
            ),
            WindowKind::Market => (
                &mut self.config.appearance.market_breadth_window_rect,
                &mut self.draft.appearance.market_breadth_window_rect,
                &mut self.config.appearance.market_breadth_window_rect_display,
                &mut self.draft.appearance.market_breadth_window_rect_display,
            ),
            WindowKind::Chart => (
                &mut self.config.appearance.chart_window_rect,
                &mut self.draft.appearance.chart_window_rect,
                &mut self.config.appearance.chart_window_rect_display,
                &mut self.draft.appearance.chart_window_rect_display,
            ),
            _ => return,
        };
        if *current == rect && *current_display == display {
            return;
        }
        let previous = *current;
        let previous_display = current_display.clone();
        *current = rect;
        *current_display = display.clone();
        if *draft == previous && *draft_display == previous_display {
            *draft = rect;
            *draft_display = display.clone();
        }
        self.geometry_revision = self.geometry_revision.wrapping_add(1);
        self.pending_geometry
            .retain(|(queued, _, _)| *queued != window);
        self.pending_geometry.push((window, rect, display));
        self.geometry_save_at = Some(Instant::now() + GEOMETRY_SAVE_DELAY);
    }
    fn flush_pending_geometry(&mut self) {
        self.geometry_save_at = None;
        if self.pending_geometry.is_empty() {
            return;
        }
        let geometries = std::mem::take(&mut self.pending_geometry);
        let changed_windows: Vec<_> = geometries.iter().map(|(window, _, _)| *window).collect();
        self.config_queue.retain_mut(|intent| match intent {
            ConfigIntent::GeometryBatch(queued) => {
                queued.retain(|(window, _, _)| !changed_windows.contains(window));
                !queued.is_empty()
            }
            _ => true,
        });
        self.config_queue
            .push_back(ConfigIntent::GeometryBatch(geometries));
        self.start_config_save();
    }
    fn enqueue_config(&mut self, intent: ConfigIntent) {
        self.config_queue.push_back(intent);
        self.start_config_save();
    }
    fn start_config_save(&mut self) {
        if self.config_save.is_some()
            || self.reload_pending
            || self.remote_pending
            || self.probe_pending
        {
            return;
        }
        let Some(intent) = self.config_queue.pop_front() else {
            return;
        };
        let mut config = self.config.clone();
        let mut indexes = self.indexes.clone();
        match &intent {
            ConfigIntent::DisableAlertOneShots(fired) => {
                for rule in &mut config.alert_rules {
                    if fired.contains(rule) {
                        rule.enabled = false;
                    }
                }
            }
            ConfigIntent::GeometryBatch(geometries) => {
                for (window, rect, display) in geometries {
                    match window {
                        WindowKind::Floating => {
                            config.appearance.window_rect = *rect;
                            config.appearance.window_rect_display = display.clone();
                        }
                        WindowKind::Market => {
                            config.appearance.market_breadth_window_rect = *rect;
                            config.appearance.market_breadth_window_rect_display = display.clone();
                        }
                        WindowKind::Chart => {
                            config.appearance.chart_window_rect = *rect;
                            config.appearance.chart_window_rect_display = display.clone();
                        }
                        _ => {}
                    }
                }
            }
            ConfigIntent::Settings {
                base,
                config: candidate,
                indexes: selected,
                ..
            } => {
                config = merge_config_edits(base, candidate, &self.config);
                if candidate.appearance.window_rect == base.appearance.window_rect {
                    config.appearance.window_rect = self.config.appearance.window_rect;
                    config.appearance.window_rect_display =
                        self.config.appearance.window_rect_display.clone();
                }
                if candidate.appearance.market_breadth_window_rect
                    == base.appearance.market_breadth_window_rect
                {
                    config.appearance.market_breadth_window_rect =
                        self.config.appearance.market_breadth_window_rect;
                    config.appearance.market_breadth_window_rect_display = self
                        .config
                        .appearance
                        .market_breadth_window_rect_display
                        .clone();
                }
                if candidate.appearance.chart_window_rect == base.appearance.chart_window_rect {
                    config.appearance.chart_window_rect = self.config.appearance.chart_window_rect;
                    config.appearance.chart_window_rect_display =
                        self.config.appearance.chart_window_rect_display.clone();
                }
                indexes = selected.clone();
            }
            ConfigIntent::SyncBaseline {
                gist_id,
                token,
                updated_at,
                synced_at,
            } => {
                if config.sync.gist_id != *gist_id || config.sync.gist_token != *token {
                    self.start_config_save();
                    return;
                }
                config.sync.gist_remote_updated_at = updated_at.clone();
                config.sync.gist_last_sync_time = synced_at.clone();
            }
            ConfigIntent::Groups {
                position,
                ungrouped_only,
                ..
            } => {
                config.watch.group_all_position = *position as i32;
                config.watch.all_group_show_ungrouped_only = *ungrouped_only;
            }
        }
        config.normalize();
        if matches!(intent, ConfigIntent::Settings { .. })
            && let Err(error) = config.network.validate()
        {
            self.settings_failure(error.to_string());
            self.start_config_save();
            return;
        }
        // Geometry 和同步基线会先更新内存；它们仍必须执行落盘。
        if matches!(
            intent,
            ConfigIntent::Settings { .. } | ConfigIntent::Groups { .. }
        ) && config == self.config
            && indexes == self.indexes
        {
            if matches!(
                intent,
                ConfigIntent::Groups {
                    notify_if_unchanged: true,
                    ..
                }
            ) {
                self.settings_notice(
                    presentation::message(
                        &self.config.appearance.language,
                        "自选与分组已保存",
                        "Watchlist and groups saved",
                    )
                    .into(),
                    false,
                );
            }
            self.start_config_save();
            return;
        }
        self.config_sequence = self.config_sequence.wrapping_add(1);
        let id = self.config_sequence;
        let services = self.services.clone();
        let events = self.events.clone();
        let saved = config.clone();
        let selected = indexes.clone();
        self.config_save = Some(PendingConfig {
            id,
            intent,
            base_config: self.config.clone(),
            config,
            indexes,
            geometry_revision: self.geometry_revision,
        });
        tokio::spawn(async move {
            let _ = events
                .send(Event::SavedConfig(
                    id,
                    services.save_config(&saved, &selected).await,
                ))
                .await;
        });
    }
    fn begin_reconfigure(&mut self) {
        self.configure_cancel.cancel();
        self.configure_cancel = CancellationToken::new();
        self.configure_generation = self.configure_generation.wrapping_add(1);
        self.invalidate_reads();
        self.configuring = true;
        let id = self.configure_generation;
        let config = self.config.clone();
        let services = self.services.clone();
        let events = self.events.clone();
        let gate = self.service_gate.clone();
        let cancel = self.configure_cancel.clone();
        tokio::spawn(async move {
            let result = async {
                let guard = tokio::select! { biased; _ = cancel.cancelled() => return Err(ServiceError::new("配置更新已取消")), guard = gate.lock() => guard };
                if cancel.is_cancelled() { return Err(ServiceError::new("配置更新已取消")); }
                let result = services.configure(&config).await; drop(guard); result
            }.await;
            if !cancel.is_cancelled() {
                let _ = events.send(Event::Configured(id, result)).await;
            }
        });
    }

    fn mutate_watchlist(&mut self, mutation: WatchMutation) -> Result<(), String> {
        // Add/Remove 是市场窗口的即时操作；设置页用 Replace 表达整份草稿的增删。
        if matches!(mutation, WatchMutation::Add(_) | WatchMutation::Remove(_)) {
            let mut validation = self.watchlist.clone();
            apply_watch_mutation(&mut validation, &mutation)?;
            self.watch_queue.push_back(WatchIntent::Immediate(mutation));
            self.start_watch_save();
            return Ok(());
        }
        match mutation {
            WatchMutation::SetIndexes(codes) => {
                let available = presentation::available_indexes();
                let mut selected = Vec::new();
                for code in codes {
                    let security = SecurityId::parse(&code).map_err(|error| error.to_string())?;
                    if !security.is_supported() || !security.is_predefined_index() {
                        return Err(format!("不是可用的预置指数：{security}"));
                    }
                    if !selected
                        .iter()
                        .any(|item: &WatchItem| item.security == security)
                    {
                        let name = available
                            .iter()
                            .find(|item| item.code == security.canonical())
                            .map(|item| item.name.clone())
                            .unwrap_or_else(|| security.symbol().into());
                        selected.push(WatchItem::new(security, name));
                    }
                }
                self.draft_indexes = selected;
                self.draft_revision = self.draft_revision.wrapping_add(1);
                self.schedule_settings_save();
            }
            WatchMutation::SaveGroups {
                groups,
                all_position,
                ungrouped_only,
            } => {
                let mut candidate = self.draft_watchlist.clone();
                candidate.groups = groups
                    .into_iter()
                    .filter(|group| !group.is_all)
                    .map(|group| {
                        Ok(StockGroup {
                            name: group.name,
                            stock_codes: group
                                .codes
                                .iter()
                                .map(|code| {
                                    SecurityId::parse(code).map_err(|error| error.to_string())
                                })
                                .collect::<Result<_, String>>()?,
                        })
                    })
                    .collect::<Result<_, String>>()?;
                candidate.group_all_position = all_position;
                candidate.normalize();
                self.draft_watchlist = candidate;
                self.draft.watch.group_all_position =
                    self.draft_watchlist.group_all_position as i32;
                self.draft.watch.all_group_show_ungrouped_only = ungrouped_only;
                self.draft_revision = self.draft_revision.wrapping_add(1);
                self.watch_draft_revision = self.watch_draft_revision.wrapping_add(1);
                if !self.state.visibility.settings {
                    self.save_watchlist();
                }
            }
            mutation => {
                let cost_changed = matches!(mutation, WatchMutation::SetCost { .. });
                let mut candidate = self.draft_watchlist.clone();
                apply_watch_mutation(&mut candidate, &mutation)?;
                self.draft_watchlist = candidate;
                self.watch_draft_revision = self.watch_draft_revision.wrapping_add(1);
                if !self.state.visibility.settings {
                    self.save_watchlist();
                } else if cost_changed {
                    self.settings_notice("价格修改尚未保存，请点击“保存自选”保存。".into(), false);
                }
            }
        }
        Ok(())
    }
    fn save_watchlist(&mut self) {
        let base = self.watch_save.as_ref().and_then(|pending| {
            matches!(pending.intent, WatchIntent::Draft { session, .. } if session == self.settings_session)
                .then(|| pending.watchlist.clone())
        }).unwrap_or_else(|| self.watchlist.clone());
        self.watch_queue.push_back(WatchIntent::Draft {
            base,
            watchlist: self.draft_watchlist.clone(),
            revision: self.watch_draft_revision,
            session: self.settings_session,
            ungrouped_only: self.draft.watch.all_group_show_ungrouped_only,
        });
        self.start_watch_save();
    }
    fn start_watch_save(&mut self) {
        if self.watch_save.is_some()
            || self.reload_pending
            || self.remote_pending
            || self.probe_pending
        {
            return;
        }
        let Some(intent) = self.watch_queue.pop_front() else {
            return;
        };
        let mut watchlist = match &intent {
            WatchIntent::Immediate(mutation) => {
                let mut candidate = self.watchlist.clone();
                if let Err(error) = apply_watch_mutation(&mut candidate, mutation) {
                    self.state.error = Some(error);
                    self.start_watch_save();
                    return;
                }
                candidate
            }
            WatchIntent::Draft {
                base, watchlist, ..
            } => merge_watchlist_edits(base, watchlist, &self.watchlist),
        };
        watchlist.normalize();
        if watchlist == self.watchlist {
            if let WatchIntent::Draft {
                ungrouped_only,
                session,
                ..
            } = intent
            {
                // 即使目标等于当前已存值，也可能是在途分组写入的回改。
                // 先排队，再由实际执行时的配置去重判断是否需要落盘。
                self.enqueue_config(ConfigIntent::Groups {
                    position: watchlist.group_all_position,
                    ungrouped_only,
                    session,
                    notify_if_unchanged: false,
                });
            }
            self.start_watch_save();
            return;
        }
        self.watch_sequence = self.watch_sequence.wrapping_add(1);
        let id = self.watch_sequence;
        self.file_epoch = self.file_epoch.wrapping_add(1);
        self.file_check_pending = false;
        let services = self.services.clone();
        let events = self.events.clone();
        let saved = watchlist.clone();
        self.watch_save = Some(PendingWatch {
            id,
            intent,
            base_watchlist: self.watchlist.clone(),
            watchlist,
        });
        tokio::spawn(async move {
            let result = match services.save_watchlist(&saved).await {
                Ok(()) => Ok(services.watchlist_modified().await.unwrap_or(None)),
                Err(error) => Err(error),
            };
            let _ = events.send(Event::SavedWatch(id, result)).await;
        });
    }
    fn start_queued_work(&mut self) {
        self.start_watch_save();
        self.start_config_save();
        self.finish_settings_close();
        if self.reload_requested
            && !self.writes_pending()
            && !self.remote_pending
            && !self.probe_pending
        {
            self.begin_load();
        }
        if self.startup_retry_pending
            && !self.offline
            && self.settings_save_at.is_none()
            && !self.writes_pending()
            && !self.configuring
            && !self.remote_pending
            && !self.probe_pending
            && self.invalid_settings.is_empty()
            && self.draft.network == self.config.network
            && self.draft.tdx == self.config.tdx
        {
            self.startup_retry_pending = false;
            self.begin_prepare();
        }
    }
    fn commit_config(&mut self, pending: PendingConfig) {
        let needed_extended = self.needs_extended();
        let old = self.config.clone();
        let old_indexes = self.indexes.clone();
        let previous_draft = self.draft.clone();
        let draft_base = match &pending.intent {
            ConfigIntent::Settings {
                session, revision, ..
            } if *session == self.settings_session && *revision != self.draft_revision => {
                &pending.config
            }
            ConfigIntent::Groups { session, .. } if *session == self.settings_session => {
                &pending.config
            }
            _ => &old,
        };
        let merged_draft = merge_config_edits(draft_base, &previous_draft, &pending.config);
        let mut next = pending.config;
        if pending.geometry_revision != self.geometry_revision {
            next.appearance.window_rect = self.config.appearance.window_rect;
            next.appearance.window_rect_display =
                self.config.appearance.window_rect_display.clone();
            next.appearance.market_breadth_window_rect =
                self.config.appearance.market_breadth_window_rect;
            next.appearance.market_breadth_window_rect_display = self
                .config
                .appearance
                .market_breadth_window_rect_display
                .clone();
            next.appearance.chart_window_rect = self.config.appearance.chart_window_rect;
            next.appearance.chart_window_rect_display =
                self.config.appearance.chart_window_rect_display.clone();
        }
        let sync_credentials_changed =
            old.sync.gist_id != next.sync.gist_id || old.sync.gist_token != next.sync.gist_token;
        self.draft = merged_draft;
        // Geometry is internal state; an older in-flight settings write must not
        // restore its rectangle into an otherwise unchanged ordinary draft.
        if previous_draft.appearance.chart_window_rect == old.appearance.chart_window_rect {
            self.draft.appearance.chart_window_rect = next.appearance.chart_window_rect;
            self.draft.appearance.chart_window_rect_display =
                next.appearance.chart_window_rect_display.clone();
        }
        if self.draft_indexes == old_indexes
            && !matches!(pending.intent, ConfigIntent::Settings { session, .. } if session == self.settings_session)
        {
            self.draft_indexes = pending.indexes.clone();
        }
        self.config = next;
        self.indexes = pending.indexes;
        if self.startup_network_editable() && needed_extended != self.needs_extended() {
            self.request_startup_prepare();
        }
        if sync_credentials_changed {
            self.remote = None;
            self.initial_sync_done = false;
        }
        let notice = match pending.intent {
            ConfigIntent::Settings { .. } => Some(presentation::message(
                &self.config.appearance.language,
                "设置已保存",
                "Settings saved",
            )),
            ConfigIntent::Groups { .. } => Some(presentation::message(
                &self.config.appearance.language,
                "自选与分组已保存",
                "Watchlist and groups saved",
            )),
            _ => None,
        };
        if let Some(message) = notice {
            self.settings_notice(message.into(), false);
        }
        self.refresh_quote_items();
        if !self.config.chart.timeline_chart_enabled {
            self.cancel_chart(false);
            self.cancel_chart(true);
            self.state.visibility.chart = false;
            self.state.visibility.hover_chart = false;
        }
        let reconfigure = old.network != self.config.network
            || old.tdx != self.config.tdx
            || old.refresh != self.config.refresh
            || old.watch != self.config.watch
            || old.sync != self.config.sync
            || old.log != self.config.log
            || old.chart != self.config.chart
            || old_indexes != self.indexes;
        // 启动网络编辑的完整 configure + prepare 在队列排空后统一执行。
        if reconfigure && !self.startup_retry_pending {
            self.begin_reconfigure();
        }
        self.last_poll = Instant::now() - Duration::from_secs(60);
    }

    /// 把测速方向同步到设置快照，界面据此禁用两个按钮并显示进行中文案。
    fn sync_probe_flags(&mut self) {
        let pending = self.probe_pending;
        self.state.settings.probe_main_pending = pending && self.probe_extended == Some(false);
        self.state.settings.probe_extended_pending = pending && self.probe_extended == Some(true);
    }
    fn probe_servers(&mut self, extended: bool) {
        if self.probe_pending
            || self.remote_pending
            || self.configuring
            || self.reload_pending
            || self.writes_pending()
        {
            self.state.settings.status = "请等待当前保存或网络配置完成后再测速".into();
            return;
        }
        self.probe_pending = true;
        self.probe_extended = Some(extended);
        self.probe_generation = self.probe_generation.wrapping_add(1);
        let generation = self.probe_generation;
        self.invalidate_reads();
        self.state.settings.status = if extended {
            "正在测速扩展行情：验证节点并连接 7727 端口…".into()
        } else {
            "正在测速主行情：验证节点并连接 7709 端口…".into()
        };
        // 立即给按钮一个可见的进行中状态，即使随后等待保存队列也不会像没反应。
        self.sync_probe_flags();
        let context = self.draft.clone().normalized();
        let restore = self.config.clone();
        let services = self.services.clone();
        let events = self.events.clone();
        let gate = self.service_gate.clone();
        tokio::spawn(async move {
            let _guard = gate.lock().await;
            let result = match services.configure(&context).await {
                Ok(()) => services.probe_servers(extended).await,
                Err(error) => Err(error),
            };
            let restored = services.configure(&restore).await;
            let _ = events
                .send(Event::Probe(generation, result, restored))
                .await;
        });
    }
    fn sync(&mut self, choice: SyncChoice) {
        if self.options.disable_cloud_sync {
            self.state.settings.status = "隔离调试模式未启用云同步".into();
            return;
        }
        if self.offline {
            self.state.settings.status = "离线模式无法同步".into();
            return;
        }
        if matches!(choice, SyncChoice::Ignore) {
            self.remote = None;
            self.state.settings.sync_conflict = false;
            self.state.settings.status = "已忽略本次同步".into();
            return;
        }
        let context = if self.state.visibility.settings {
            self.draft.clone().normalized()
        } else {
            self.config.clone()
        };
        let cached = self
            .remote
            .as_ref()
            .filter(|(id, token, _)| {
                *id == context.sync.gist_id && *token == context.sync.gist_token
            })
            .map(|(_, _, remote)| remote.clone());
        let action = match choice {
            SyncChoice::Inspect => RemoteAction::Inspect { initial: false },
            SyncChoice::Upload => RemoteAction::Upload,
            SyncChoice::Download => RemoteAction::Download(cached),
            SyncChoice::Ignore => return,
        };
        self.begin_remote(action, context);
    }
    fn begin_remote(&mut self, action: RemoteAction, context: Config) {
        if self.remote_pending
            || self.configuring
            || self.reload_pending
            || self.probe_pending
            || self.writes_pending()
        {
            self.state.settings.status = "请等待当前保存或同步完成".into();
            return;
        }
        if context.sync.gist_id.trim().is_empty() || context.sync.gist_token.trim().is_empty() {
            self.state.settings.status = "请先填写 Gist ID 和 Token".into();
            return;
        }
        if matches!(action, RemoteAction::Download(_))
            && self.state.visibility.settings
            && self.draft_watchlist != self.watchlist
        {
            self.state.settings.status = "请先保存或取消本地自选草稿，再使用远端".into();
            return;
        }
        self.remote_pending = true;
        self.remote_applying = matches!(action, RemoteAction::Download(_));
        self.remote_generation = self.remote_generation.wrapping_add(1);
        let generation = self.remote_generation;
        let local_revision = self.local_watch_revision;
        if self.remote_applying {
            self.file_epoch = self.file_epoch.wrapping_add(1);
            self.file_check_pending = false;
        }
        self.invalidate_reads();
        let restore = self.config.clone();
        let services = self.services.clone();
        let events = self.events.clone();
        let gate = self.service_gate.clone();
        tokio::spawn(async move {
            let _guard = gate.lock().await;
            let result = async {
                services.configure(&context).await?;
                match &action {
                    RemoteAction::Inspect { .. } => {
                        services.remote_fetch().await.map(RemoteOutcome::Fetched)
                    }
                    RemoteAction::Upload => {
                        let content = services.watchlist_text().await?;
                        services
                            .remote_upload(&content)
                            .await
                            .map(RemoteOutcome::Uploaded)
                    }
                    RemoteAction::Download(cached) => {
                        let remote = match cached {
                            Some(remote) => remote.clone(),
                            None => services.remote_fetch().await?,
                        };
                        services.replace_watchlist_text(&remote.content).await?;
                        let loaded = services.load().await?;
                        let modified = services.watchlist_modified().await.unwrap_or(None);
                        Ok(RemoteOutcome::Applied {
                            remote,
                            loaded: Box::new(loaded),
                            modified,
                        })
                    }
                }
            }
            .await;
            let restored = services.configure(&restore).await;
            let _ = events
                .send(Event::Remote {
                    generation,
                    context: Box::new(context),
                    action,
                    local_revision,
                    result,
                    restore: restored,
                })
                .await;
        });
    }
    fn record_remote_baseline(&mut self, context: &Config, remote: &RemoteData) {
        self.remote = Some((
            context.sync.gist_id.clone(),
            context.sync.gist_token.clone(),
            remote.clone(),
        ));
        let synced_at = Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
        if self.config.sync.gist_id == context.sync.gist_id
            && self.config.sync.gist_token == context.sync.gist_token
        {
            let old = self.config.clone();
            self.config.sync.gist_remote_updated_at = remote.updated_at.clone();
            self.config.sync.gist_last_sync_time = synced_at.clone();
            self.draft = merge_config_edits(&old, &self.draft, &self.config);
            self.enqueue_config(ConfigIntent::SyncBaseline {
                gist_id: context.sync.gist_id.clone(),
                token: context.sync.gist_token.clone(),
                updated_at: remote.updated_at.clone(),
                synced_at,
            });
        } else if self.draft.sync.gist_id == context.sync.gist_id
            && self.draft.sync.gist_token == context.sync.gist_token
        {
            self.draft.sync.gist_remote_updated_at = remote.updated_at.clone();
            self.draft.sync.gist_last_sync_time = synced_at;
        }
    }
    fn check_update(&mut self, manual: bool) {
        if self.offline || self.configuring || self.remote_pending || self.state.update.checking {
            if manual {
                let (reason, is_error) = if self.offline {
                    ("离线模式无法检查更新", true)
                } else if self.state.update.checking {
                    ("正在检查更新，请稍候", false)
                } else {
                    ("请等待当前保存或网络配置完成后再检查更新", false)
                };
                self.settings_notice(reason.into(), is_error);
            }
            return;
        }
        self.state.update.checking = true;
        self.state.update.error = None;
        self.update_check_manual = manual;
        self.update_generation = self.update_generation.wrapping_add(1);
        let generation = self.update_generation;
        self.next_update_at = Instant::now() + AUTO_UPDATE_INTERVAL;
        let beta = self.config.update.accept_beta_updates;
        let services = self.services.clone();
        let events = self.events.clone();
        tokio::spawn(async move {
            let _ = events
                .send(Event::Update(generation, services.check_update(beta).await))
                .await;
        });
    }
    fn download_update(&mut self, accelerated: bool) {
        let Some(release) = self.update_release.clone() else {
            return;
        };
        if self.offline || self.state.update.downloading || self.state.update.installing {
            return;
        }
        self.download_cancel.cancel();
        self.download_cancel = CancellationToken::new();
        self.download_generation = self.download_generation.wrapping_add(1);
        let generation = self.download_generation;
        let cancel = self.download_cancel.clone();
        self.state.update.downloading = true;
        self.state.update.installing = false;
        self.state.update.install_progress = None;
        self.state.update.downloaded = 0;
        self.state.update.total = None;
        self.state.update.speed_bytes_per_second = 0;
        self.state.update.path = None;
        self.state.update.error = None;
        self.download_last_at = Some(Instant::now());
        self.download_last_bytes = 0;
        let services = self.services.clone();
        let events = self.events.clone();
        let progress_events = events.clone();
        let progress_cancel = cancel.clone();
        let (progress, mut progress_receiver) = mpsc::channel(16);
        tokio::spawn(async move {
            loop {
                tokio::select! { biased; _ = progress_cancel.cancelled() => break, progress = progress_receiver.recv() => match progress { Some(progress) => if progress_events.send(Event::DownloadProgress(generation, progress)).await.is_err() { break; }, None => break } }
            }
        });
        tokio::spawn(async move {
            let result = services
                .download_update(&release, accelerated, progress, cancel.clone())
                .await;
            if !cancel.is_cancelled() {
                let _ = events.send(Event::Downloaded(generation, result)).await;
            }
        });
    }

    async fn event(&mut self, event: Event) {
        event.log_failures();
        match event {
            Event::Loaded {
                generation,
                result,
                modified,
            } if generation == self.generation => match result {
                Ok(loaded) => {
                    let first = !self.ever_loaded;
                    let old_config = self.config.clone();
                    let old_watchlist = self.watchlist.clone();
                    let old_indexes = self.indexes.clone();
                    let draft = self.draft.clone();
                    let draft_watch = self.draft_watchlist.clone();
                    let draft_indexes = self.draft_indexes.clone();
                    self.config = loaded.config.normalized();
                    self.watchlist = loaded.watchlist;
                    self.watchlist.normalize();
                    self.indexes = loaded.indexes;
                    if first {
                        self.reset_draft();
                        self.state.active_group = presentation::groups(&self.watchlist)
                            .first()
                            .map(|group| group.name.clone())
                            .unwrap_or_else(|| "所有".into());
                        self.state.visibility.floating = startup_floating_visibility(
                            self.options.show_settings,
                            self.config.appearance.startup_show_floating_window,
                        );
                        self.state.visibility.market = self.options.show_market;
                        self.state.visibility.settings = self.options.show_settings;
                    } else {
                        self.draft = merge_config_edits(&old_config, &draft, &self.config);
                        self.draft_watchlist =
                            merge_watchlist_edits(&old_watchlist, &draft_watch, &self.watchlist);
                        self.draft_indexes = if draft_indexes == old_indexes {
                            self.indexes.clone()
                        } else {
                            draft_indexes
                        };
                    }
                    self.ever_loaded = true;
                    if self.state.visibility.settings {
                        self.refresh_network_interfaces();
                    }
                    self.state.status = loaded.notices.join("；");
                    self.refresh_quote_items();
                    if let Ok(modified) = modified {
                        self.file_modified = modified;
                        self.file_baseline_known = true;
                    }
                    if old_config.sync.gist_id != self.config.sync.gist_id
                        || old_config.sync.gist_token != self.config.sync.gist_token
                    {
                        self.initial_sync_done = false;
                        self.remote = None;
                    }
                    if self.offline {
                        self.finish_startup(StartupState::Offline);
                    } else {
                        self.begin_prepare();
                    }
                }
                Err(error) => {
                    self.state.error = Some(error.message.clone());
                    self.finish_startup(StartupState::Failed {
                        message: error.message,
                    });
                }
            },
            // 读取代次也用于普通设置；prepare 的 token 独立拒绝取消后已入队的结果。
            Event::Prepared(cancel, result) if !cancel.is_cancelled() && !self.offline => {
                match result {
                    Ok(()) => self.finish_startup(StartupState::Ready),
                    Err(error) => {
                        self.state.error = Some(error.message.clone());
                        self.finish_startup(StartupState::Failed {
                            message: error.message,
                        });
                    }
                }
            }
            Event::Configured(generation, result) if generation == self.configure_generation => {
                self.configuring = false;
                if let Err(error) = result {
                    self.state.error = Some(error.message);
                }
                self.last_poll = Instant::now() - Duration::from_secs(60);
                self.fetch_visible_charts();
            }
            Event::Quotes(generation, result) if generation == self.generation && !self.offline => {
                self.quote_pending = false;
                match result {
                    Ok(batch) => {
                        let mut fired_one_shots = Vec::new();
                        let monitored: BTreeSet<_> = self
                            .merged_items()
                            .into_iter()
                            .map(|item| item.security)
                            .collect();
                        for mut patch in batch.patches {
                            patch.name = patch
                                .name
                                .as_deref()
                                .and_then(|name| presentation::market_name(&patch.security, name))
                                .map(str::to_string);
                            if let Some(quote) = self.quotes.get_mut(&patch.security) {
                                // Costs belong to committed watch items, never provider metadata.
                                patch.cost = None;
                                let outcome = quote.apply_patch(&patch);
                                if !outcome.ignored
                                    && outcome.changed
                                    && patch.updated_at_ms.is_some()
                                    && monitored.contains(&quote.security)
                                    && (patch.price.is_some()
                                        || patch.pct.is_some()
                                        || quote.reset_data)
                                {
                                    let mut reading = quote.clone();
                                    if patch.partial {
                                        // A partial price frame must not reuse an older daily percentage.
                                        reading.pct = mystocks_domain::price_change(
                                            reading.price,
                                            reading.pre_close,
                                        )
                                        .map(|(_, pct)| pct);
                                    }
                                    for event in self
                                        .alerts
                                        .evaluate(&reading, Utc::now().timestamp_millis())
                                    {
                                        if let Some(rule) = self
                                            .config
                                            .alert_rules
                                            .iter()
                                            .find(|r| r.id == event.rule_id && r.one_shot)
                                        {
                                            fired_one_shots.push(rule.clone());
                                        }
                                    }
                                }
                            }
                        }
                        if !fired_one_shots.is_empty() {
                            // Keep the disabled draft available for a manual retry if disk saving fails.
                            for rule in &mut self.draft.alert_rules {
                                if fired_one_shots.contains(rule) {
                                    rule.enabled = false;
                                }
                            }
                            self.draft_revision = self.draft_revision.wrapping_add(1);
                            self.enqueue_config(ConfigIntent::DisableAlertOneShots(
                                fired_one_shots,
                            ));
                        }
                        if let Some(counts) = batch.breadth {
                            self.state.market.summary.up = counts.up_count;
                            self.state.market.summary.flat = counts.flat_count;
                            self.state.market.summary.down = counts.down_count;
                            self.state.market.summary.limit_up = counts.limit_up_count;
                            self.state.market.summary.limit_down = counts.limit_down_count;
                        }
                        if !batch.errors.is_empty() {
                            self.state.status = batch.errors.join("；");
                        }
                        // 服务已合并固定指数报价；重新读取快照，不能从用户列表重建。
                        if self.state.visibility.market {
                            self.market_refresh_needed = true;
                            self.fetch_market(false);
                        }
                    }
                    Err(error) => self.state.error = Some(error.message),
                }
            }
            Event::Chart {
                generation,
                hover,
                result,
            } if generation
                == if hover {
                    self.hover_generation
                } else {
                    self.chart_generation
                } =>
            {
                // 必须先经过 generation 检查，再把该窗口请求的名称写入对应证券。
                let code = if hover {
                    &self.state.hover_chart.code
                } else {
                    &self.state.chart.code
                };
                if let Ok(data) = &result
                    && let Ok(security) = SecurityId::parse(code)
                    && let Some(name) = data
                        .instrument_name
                        .as_deref()
                        .and_then(|name| presentation::market_name(&security, name))
                {
                    self.quotes
                        .entry(security.clone())
                        .or_insert_with(|| QuoteSnapshot::new(security))
                        .name = name.to_string();
                }
                let chart = if hover {
                    &mut self.state.hover_chart
                } else {
                    &mut self.state.chart
                };
                chart.loading = false;
                match result {
                    Ok(data) => {
                        chart.timeline = data.timeline;
                        chart.timeline_sessions = data.timeline_sessions;
                        chart.timeline_high = data.timeline_high;
                        chart.timeline_low = data.timeline_low;
                        chart.quote_updated_at_ms = data.quote_updated_at_ms;
                        chart.trade_periods = data.trade_periods;
                        chart.candles = data.candles;
                        chart.pre_close = data.pre_close;
                        chart.total_shares = data.total_shares;
                        chart.float_shares = data.float_shares;
                        chart.error = None;
                    }
                    Err(error) => chart.error = Some(error.message),
                }
            }
            Event::Market(generation, result) if generation == self.generation && !self.offline => {
                self.market_pending = false;
                self.state.market.loading = false;
                match result {
                    Ok(market) => {
                        self.state.market = *market;
                    }
                    Err(error) => self.state.market.error = Some(error.message),
                }
                // 报价可能在旧市场请求执行期间完成，合并为一次后续快照读取。
                if self.market_refresh_needed && self.state.visibility.market {
                    self.fetch_market(false);
                }
            }
            Event::Constituents(generation, result)
                if generation == self.constituent_generation =>
            {
                self.state.constituents.loading = false;
                match result {
                    Ok(mut data) => {
                        data.loading = false;
                        self.state.constituents = data;
                    }
                    Err(error) => self.state.constituents.error = Some(error.message),
                }
            }
            Event::Search(generation, result) if generation == self.search_generation => {
                self.state.settings.search_loading = false;
                match result {
                    Ok(rows) => {
                        self.state.settings.search_results = rows;
                        self.state.settings.search_error = None;
                    }
                    Err(error) => {
                        self.state.settings.search_results.clear();
                        self.state.settings.search_error = Some(error.message);
                    }
                }
            }
            Event::NetworkInterfaces(generation, result)
                if generation == self.network_interfaces_generation =>
            {
                match result {
                    Ok(interfaces) => {
                        self.network_interfaces = interfaces;
                        self.network_interface_error = None;
                    }
                    Err(error) => {
                        self.network_interfaces.clear();
                        self.network_interface_error = Some(error.message);
                    }
                }
                self.dirty = true;
            }
            Event::Probe(generation, result, restore) if generation == self.probe_generation => {
                self.probe_pending = false;
                self.probe_extended = None;
                self.sync_probe_flags();
                self.state.settings.status = match result {
                    Ok(rows) if rows.is_empty() => "测速完成，未返回节点".into(),
                    Ok(rows) => rows
                        .iter()
                        .map(|row| {
                            let mut details = vec![row.name.clone()];
                            if !row.code.is_empty() && row.code != row.name {
                                details.push(format!("({})", row.code));
                            }
                            details.push(
                                row.price
                                    .map(|ms| format!("{ms:.0} ms"))
                                    .unwrap_or_else(|| "不可用".into()),
                            );
                            // code/tags 是服务提供的节点地址与诊断，不包含配置或凭据。
                            if !row.tags.is_empty() {
                                details.push(format!("· {}", row.tags.join("；")));
                            }
                            details.join(" ")
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                    Err(error) => format!("测速失败：{}", error.message),
                };
                if let Err(error) = restore {
                    let message = format!("恢复配置失败：{}", error.message);
                    self.state.settings.status.push('\n');
                    self.state.settings.status.push_str(&message);
                    self.state.error = Some(message);
                }
                self.begin_reconfigure();
            }
            Event::TradingDay {
                generation,
                market,
                result,
            } if generation == self.generation => {
                let probe = match market {
                    ProbeMarket::Mainland => &mut self.mainland_probe,
                    ProbeMarket::HongKong => &mut self.hong_kong_probe,
                };
                probe.pending = false;
                probe.valid = result.unwrap_or(true);
            }
            Event::SavedConfig(id, result)
                if self
                    .config_save
                    .as_ref()
                    .is_some_and(|pending| pending.id == id) =>
            {
                let pending = self.config_save.take().expect("已匹配配置保存请求");
                match result {
                    Ok(()) => {
                        tracing::info!(operation = "save_config", "application save completed");
                        self.commit_config(pending);
                    }
                    Err(error) => {
                        // 后继可能以在途候选为基线；失败后该候选从未成为已存配置。
                        // 只修复已有后继，不因失败凭空增加重试。
                        for intent in &mut self.config_queue {
                            if let ConfigIntent::Settings { base, .. } = intent
                                && **base == pending.config
                            {
                                **base = pending.base_config.clone();
                            }
                        }
                        if self.closing_settings
                            || matches!(
                                pending.intent,
                                ConfigIntent::Settings { .. }
                                    | ConfigIntent::Groups { .. }
                                    | ConfigIntent::DisableAlertOneShots(_)
                            )
                        {
                            self.settings_failure(error.message);
                        } else {
                            self.state.error = Some(error.message);
                        }
                    }
                }
            }
            Event::SavedWatch(id, result)
                if self
                    .watch_save
                    .as_ref()
                    .is_some_and(|pending| pending.id == id) =>
            {
                let pending = self.watch_save.take().expect("已匹配自选保存请求");
                match result {
                    Ok(modified) => {
                        tracing::info!(operation = "save_watchlist", "application save completed");
                        let old = self.watchlist.clone();
                        let needed_extended = self.needs_extended();
                        let previous_draft = self.draft_watchlist.clone();
                        self.watchlist = pending.watchlist;
                        if self.startup_network_editable()
                            && needed_extended != self.needs_extended()
                        {
                            self.request_startup_prepare();
                        }
                        self.local_watch_revision = self.local_watch_revision.wrapping_add(1);
                        self.sync_pending = true;
                        self.file_modified = modified;
                        self.file_baseline_known = true;
                        self.file_epoch = self.file_epoch.wrapping_add(1);
                        self.file_check_pending = false;
                        let mut notify = true;
                        match pending.intent {
                            WatchIntent::Immediate(mutation) => {
                                self.draft_watchlist =
                                    merge_watchlist_edits(&old, &previous_draft, &self.watchlist);
                                // 市场明确移除的证券也从草稿移除，其他草稿编辑继续保留。
                                if let WatchMutation::Remove(code) = mutation
                                    && let Ok(id) = SecurityId::parse(&code)
                                {
                                    self.draft_watchlist.remove(&id);
                                }
                            }
                            WatchIntent::Draft {
                                revision,
                                session,
                                ungrouped_only,
                                ..
                            } => {
                                self.draft_watchlist = if revision == self.watch_draft_revision
                                    && session == self.settings_session
                                {
                                    self.watchlist.clone()
                                } else {
                                    let base = if session == self.settings_session {
                                        &self.watchlist
                                    } else {
                                        &old
                                    };
                                    merge_watchlist_edits(base, &previous_draft, &self.watchlist)
                                };
                                notify = false;
                                self.enqueue_config(ConfigIntent::Groups {
                                    position: self.watchlist.group_all_position,
                                    ungrouped_only,
                                    session,
                                    notify_if_unchanged: true,
                                });
                            }
                        }
                        self.refresh_quote_items();
                        self.invalidate_reads();
                        if notify {
                            self.settings_notice(
                                presentation::message(
                                    &self.config.appearance.language,
                                    "自选与分组已保存",
                                    "Watchlist and groups saved",
                                )
                                .into(),
                                false,
                            );
                        }
                    }
                    Err(error) => {
                        for intent in &mut self.watch_queue {
                            if let WatchIntent::Draft { base, .. } = intent
                                && *base == pending.watchlist
                            {
                                *base = pending.base_watchlist.clone();
                            }
                        }
                        self.settings_failure(error.message);
                    }
                }
            }
            Event::Remote {
                generation,
                context,
                action,
                local_revision,
                result,
                restore,
            } if generation == self.remote_generation => {
                self.remote_pending = false;
                self.remote_applying = false;
                if let Err(error) = restore {
                    self.state.error = Some(error.message);
                    self.begin_reconfigure();
                }
                match result {
                    Ok(RemoteOutcome::Fetched(remote)) => {
                        let differs = remote_timestamp_differs(
                            &context.sync.gist_remote_updated_at,
                            &remote.updated_at,
                        );
                        self.remote = Some((
                            context.sync.gist_id.clone(),
                            context.sync.gist_token.clone(),
                            remote.clone(),
                        ));
                        let initial = matches!(action, RemoteAction::Inspect { initial: true });
                        let same_credentials = self.config.sync.gist_id == context.sync.gist_id
                            && self.config.sync.gist_token == context.sync.gist_token;
                        self.state.settings.sync_conflict = differs;
                        if initial && differs && same_credentials {
                            self.state.visibility.settings = true;
                            self.state.settings.status =
                                "远端自选已变化。请选择使用远端、上传本地或忽略。".into();
                        } else if differs {
                            self.state.settings.status =
                                "远端自选已变化。请选择使用远端、上传本地或忽略。".into();
                        } else {
                            self.state.settings.status =
                                "远端版本一致，可以上传本地或下载。".into();
                        }
                    }
                    Ok(RemoteOutcome::Uploaded(remote)) => {
                        self.state.settings.sync_conflict = false;
                        if local_revision == self.local_watch_revision {
                            self.sync_pending = false;
                        }
                        self.record_remote_baseline(&context, &remote);
                        self.state.settings.status = "同步成功".into();
                    }
                    Ok(RemoteOutcome::Applied {
                        remote,
                        loaded,
                        modified,
                    }) => {
                        let previous = self.watchlist.clone();
                        let draft = self.draft_watchlist.clone();
                        self.watchlist = loaded.watchlist;
                        self.watchlist.normalize();
                        self.draft_watchlist =
                            merge_watchlist_edits(&previous, &draft, &self.watchlist);
                        self.file_modified = modified;
                        self.file_baseline_known = true;
                        self.file_epoch = self.file_epoch.wrapping_add(1);
                        self.file_check_pending = false;
                        self.sync_pending = false;
                        self.refresh_quote_items();
                        self.invalidate_reads();
                        self.record_remote_baseline(&context, &remote);
                        self.state.settings.sync_conflict = false;
                        self.state.settings.status = "已使用远端自选".into();
                    }
                    Err(error) => {
                        if !matches!(action, RemoteAction::Inspect { initial: true }) {
                            self.state.settings.status = error.message;
                        }
                    }
                }
                self.last_poll = Instant::now() - Duration::from_secs(60);
            }
            Event::WatchModified {
                generation,
                epoch,
                result,
            } if generation == self.generation && epoch == self.file_epoch => {
                self.file_check_pending = false;
                if let Ok(modified) = result {
                    if !self.file_baseline_known {
                        self.file_modified = modified;
                        self.file_baseline_known = true;
                    } else if modified != self.file_modified && modified.is_some() {
                        self.file_modified = modified;
                        self.local_watch_revision = self.local_watch_revision.wrapping_add(1);
                        self.sync_pending = true;
                        self.reload_requested = true;
                    }
                    // 原子替换的短暂无文件状态不覆盖原基线，也不触发空文档 reload。
                }
            }
            Event::Update(generation, result) if generation == self.update_generation => {
                self.state.update.checking = false;
                let manual = self.update_check_manual;
                match result {
                    Ok(Some(release)) => {
                        self.state.update.available = true;
                        self.state.update.version = release.version.clone();
                        self.state.update.notes = release.notes.clone();
                        self.update_release = Some(release);
                        self.state.visibility.update = true;
                        if !manual {
                            self.download_update(false);
                        }
                    }
                    Ok(None) => {
                        self.state.update.available = false;
                        if manual {
                            self.settings_notice("当前已是最新版本".into(), false);
                        } else {
                            self.state.settings.status = "当前已是最新版本".into();
                        }
                    }
                    Err(error) => {
                        self.state.update.error = Some(error.message.clone());
                        // 手动检查才提示失败；自动检查保持安静，等下次重试。
                        if manual {
                            self.settings_notice(format!("检查更新失败：{}", error.message), true);
                        }
                    }
                }
            }
            Event::DownloadProgress(generation, progress)
                if generation == self.download_generation =>
            {
                self.state.update.downloaded = progress.downloaded;
                self.state.update.total = progress.total;
                let now = Instant::now();
                if let Some(previous_at) = self.download_last_at {
                    let previous_bytes = self.download_last_bytes;
                    let elapsed = now.saturating_duration_since(previous_at);
                    let delta = progress.downloaded.saturating_sub(previous_bytes);
                    if delta > 0 && elapsed > Duration::ZERO {
                        let sample = (delta as f64 / elapsed.as_secs_f64()).round() as u64;
                        self.state.update.speed_bytes_per_second =
                            if self.state.update.speed_bytes_per_second == 0 {
                                sample
                            } else {
                                self.state
                                    .update
                                    .speed_bytes_per_second
                                    .saturating_mul(3)
                                    .saturating_add(sample)
                                    / 4
                            };
                    }
                }
                self.download_last_at = Some(now);
                self.download_last_bytes = progress.downloaded;
            }
            Event::Downloaded(generation, result) if generation == self.download_generation => {
                self.state.update.downloading = false;
                self.download_last_at = None;
                match result {
                    Ok(path) => {
                        self.state.update.path = Some(path.to_string_lossy().into());
                        self.state.update.installing = true;
                        self.state.update.install_progress = Some(UpdateInstallProgress {
                            stage: UpdateInstallStage::Preparing,
                            ..Default::default()
                        });
                        let services = self.services.clone();
                        let events = self.events.clone();
                        let (progress, mut progress_receiver) = mpsc::unbounded_channel();
                        let install_future =
                            async move { services.install_update(path, progress).await };
                        let mut installation = tokio::spawn(install_future);
                        tokio::spawn(async move {
                            let mut progress_open = true;
                            loop {
                                tokio::select! {
                                    result = &mut installation => {
                                        let result = match result {
                                            Ok(result) => result,
                                            Err(error) => Err(ServiceError::new(format!("更新安装任务异常退出：{error}"))),
                                        };
                                        let _ = events.send(Event::UpdateInstalled(generation, result)).await;
                                        break;
                                    }
                                    progress = progress_receiver.recv(), if progress_open => {
                                        match progress {
                                            Some(progress) => {
                                                if events.send(Event::UpdateInstallProgress(generation, progress)).await.is_err() {
                                                    break;
                                                }
                                            }
                                            None => progress_open = false,
                                        }
                                    }
                                }
                            }
                        });
                    }
                    Err(error) => self.state.update.error = Some(error.message),
                }
            }
            Event::UpdateInstallProgress(generation, progress)
                if generation == self.download_generation && self.state.update.installing =>
            {
                self.state.update.install_progress = Some(progress);
            }
            Event::UpdateInstalled(generation, result)
                if generation == self.download_generation =>
            {
                self.state.update.installing = false;
                self.state.update.install_progress = None;
                match result {
                    Ok(()) => {
                        self.state.visibility.update = false;
                        self.state.quit = true;
                    }
                    Err(error) => self.state.update.error = Some(error.message),
                }
            }
            Event::ImportedLegacyWatchlist(result) => {
                self.legacy_import_pending = false;
                match result {
                    Ok(summary) => {
                        self.local_watch_revision = self.local_watch_revision.wrapping_add(1);
                        self.begin_load();
                        self.settings_notice(summary, false);
                    }
                    Err(error) => {
                        self.settings_notice(format!("旧自选导入失败：{}", error.message), true)
                    }
                }
            }
            Event::ExportedDiagnostics(result) => {
                self.diagnostics_export_pending = false;
                match result {
                    Ok(path) => {
                        self.settings_notice(
                            format!(
                                "{}：{}",
                                presentation::message(
                                    &self.config.appearance.language,
                                    "诊断信息已导出",
                                    "Diagnostics exported",
                                ),
                                path.display(),
                            ),
                            false,
                        );
                        let services = self.services.clone();
                        let events = self.events.clone();
                        tokio::spawn(async move {
                            let result = services.open_path(&path.to_string_lossy()).await;
                            let _ = events
                                .send(Event::Operation("open_diagnostics_directory", result))
                                .await;
                        });
                    }
                    Err(error) => self.settings_notice(
                        format!(
                            "{}：{}",
                            presentation::message(
                                &self.config.appearance.language,
                                "诊断信息导出失败",
                                "Diagnostics export failed",
                            ),
                            error.message,
                        ),
                        true,
                    ),
                }
            }
            // 打开失败只进入独立错误通道，保留设置通知中的已导出路径。
            Event::Operation(_, Err(error)) => self.state.error = Some(error.message),
            _ => {}
        }
        self.start_queued_work();
        self.dirty = true;
    }
}

/// 将草稿与基线不同的叶子覆盖到当前配置，保护期间发生的位置保存和同步基线更新。
fn merge_config_edits(base: &Config, edited: &Config, current: &Config) -> Config {
    fn overlay(
        base: &serde_json::Value,
        edited: &serde_json::Value,
        current: &mut serde_json::Value,
    ) {
        if base == edited {
            return;
        }
        if let (Some(base), Some(edited), Some(current)) = (
            base.as_object(),
            edited.as_object(),
            current.as_object_mut(),
        ) {
            for (key, value) in edited {
                if let Some(previous) = base.get(key)
                    && let Some(target) = current.get_mut(key)
                {
                    overlay(previous, value, target);
                }
            }
        } else {
            *current = edited.clone();
        }
    }
    // Rule arrays need an ID/field merge: disabling a fired one-shot must survive
    // concurrent edits to a different rule or to an unrelated field of this rule.
    let mut rules = current.alert_rules.clone();
    rules.retain(|rule| {
        !base.alert_rules.iter().any(|old| old.id == rule.id)
            || edited.alert_rules.iter().any(|edit| edit.id == rule.id)
    });
    for edit in &edited.alert_rules {
        let previous = base.alert_rules.iter().find(|old| old.id == edit.id);
        if previous == Some(edit) {
            continue;
        }
        if let Some(target) = rules.iter_mut().find(|rule| rule.id == edit.id) {
            if let Some(previous) = previous {
                let mut value = serde_json::to_value(&*target).unwrap_or_default();
                overlay(
                    &serde_json::to_value(previous).unwrap_or_default(),
                    &serde_json::to_value(edit).unwrap_or_default(),
                    &mut value,
                );
                *target = serde_json::from_value(value).unwrap_or_else(|_| edit.clone());
            } else {
                *target = edit.clone();
            }
        } else {
            rules.push(edit.clone());
        }
    }
    let fallback = edited.clone();
    let (Ok(base), Ok(edited), Ok(mut current)) = (
        serde_json::to_value(base),
        serde_json::to_value(edited),
        serde_json::to_value(current),
    ) else {
        return fallback;
    };
    overlay(&base, &edited, &mut current);
    let mut merged: Config = serde_json::from_value(current).unwrap_or(fallback);
    merged.alert_rules = rules;
    merged
}

fn startup_floating_visibility(show_settings: bool, startup_show_floating: bool) -> bool {
    !show_settings && startup_show_floating
}

#[cfg(test)]
#[test]
fn settings_only_startup_suppresses_configured_floating_visibility() {
    assert!(!startup_floating_visibility(true, true));
    assert!(!startup_floating_visibility(true, false));
    assert!(startup_floating_visibility(false, true));
    assert!(!startup_floating_visibility(false, false));
}

#[cfg(test)]
#[test]
fn alert_merge_preserves_fired_disable_during_other_rule_edits() {
    let mut base = Config::default();
    for id in [1, 2] {
        base.alert_rules.push(AlertRule {
            id,
            security: SecurityId::parse("600519").unwrap(),
            condition: mystocks_domain::AlertCondition::PriceAbove,
            threshold: 10.,
            enabled: true,
            one_shot: true,
            cooldown_secs: 60,
        });
    }
    let mut committed = base.clone();
    committed.alert_rules[0].enabled = false;
    let mut draft = base.clone();
    draft.alert_rules[1].threshold = 20.;
    draft.alert_rules[0].cooldown_secs = 120;
    let merged = merge_config_edits(&base, &draft, &committed);
    assert!(!merged.alert_rules[0].enabled);
    assert_eq!(merged.alert_rules[0].cooldown_secs, 120);
    assert_eq!(merged.alert_rules[1].threshold, 20.);
}

/// 三方合并只传播用户实际修改的证券和分组，市场即时加删不会提交未保存草稿。
fn merge_watchlist_edits(base: &Watchlist, edited: &Watchlist, current: &Watchlist) -> Watchlist {
    if base == edited {
        return current.clone();
    }
    let mut result = current.clone();
    for previous in &base.stocks {
        if edited.get(&previous.security).is_none() {
            result.remove(&previous.security);
        }
    }
    for item in &edited.stocks {
        if base.get(&item.security) != Some(item) {
            if let Some(existing) = result.get_mut(&item.security) {
                *existing = item.clone();
            } else {
                result.stocks.push(item.clone());
            }
        }
    }
    let base_order: Vec<_> = base.stocks.iter().map(|item| &item.security).collect();
    let edited_order: Vec<_> = edited.stocks.iter().map(|item| &item.security).collect();
    if base_order != edited_order {
        let mut ordered = Vec::new();
        for item in &edited.stocks {
            if let Some(current) = result.get(&item.security) {
                ordered.push(current.clone());
            }
        }
        for item in &result.stocks {
            if !ordered
                .iter()
                .any(|previous: &WatchItem| previous.security == item.security)
            {
                ordered.push(item.clone());
            }
        }
        result.stocks = ordered;
    }
    if base.groups != edited.groups {
        result.groups = edited.groups.clone();
    }
    if base.group_all_position != edited.group_all_position {
        result.group_all_position = edited.group_all_position;
    }
    result.normalize();
    result
}
fn apply_watch_mutation(watchlist: &mut Watchlist, mutation: &WatchMutation) -> Result<(), String> {
    match mutation {
        WatchMutation::Add(entry) => {
            let security = SecurityId::parse(&entry.code).map_err(|error| error.to_string())?;
            if watchlist.get(&security).is_none() {
                watchlist
                    .add(WatchItem {
                        security,
                        name: entry.name.clone(),
                        cost: entry.cost,
                    })
                    .map_err(|error| error.to_string())?;
            }
        }
        WatchMutation::Remove(code) => {
            let security = SecurityId::parse(code).map_err(|error| error.to_string())?;
            watchlist.remove(&security);
        }
        WatchMutation::SetCost { code, cost } => {
            let security = SecurityId::parse(code).map_err(|error| error.to_string())?;
            watchlist
                .set_cost(&security, *cost)
                .map_err(|error| error.to_string())?;
        }
        WatchMutation::Reorder(codes) => {
            let mut ordered = Vec::new();
            for code in codes {
                let security = SecurityId::parse(code).map_err(|error| error.to_string())?;
                if let Some(item) = watchlist.get(&security)
                    && !ordered
                        .iter()
                        .any(|previous: &WatchItem| previous.security == security)
                {
                    ordered.push(item.clone());
                }
            }
            for item in &watchlist.stocks {
                if !ordered
                    .iter()
                    .any(|previous| previous.security == item.security)
                {
                    ordered.push(item.clone());
                }
            }
            watchlist.stocks = ordered;
        }
        WatchMutation::SetGroupMember {
            group,
            code,
            checked,
        } => {
            if matches!(group.as_str(), "所有" | "All") {
                return Err("不能编辑所有分组".into());
            }
            let security = SecurityId::parse(code).map_err(|error| error.to_string())?;
            if *checked && watchlist.get(&security).is_none() {
                return Err(format!("证券不在自选中：{security}"));
            }
            let target = watchlist
                .groups
                .iter_mut()
                .find(|item| item.name == *group)
                .ok_or_else(|| format!("分组不存在：{group}"))?;
            if *checked {
                if !target.stock_codes.contains(&security) {
                    target.stock_codes.push(security);
                }
            } else {
                target.stock_codes.retain(|item| item != &security);
            }
        }
        WatchMutation::SetGroupMembers {
            group,
            codes,
            checked,
        } => {
            if matches!(group.as_str(), "所有" | "All") {
                return Err("不能编辑所有分组".into());
            }
            let securities = codes
                .iter()
                .map(|code| SecurityId::parse(code).map_err(|error| error.to_string()))
                .collect::<Result<Vec<_>, _>>()?;
            if *checked {
                for security in &securities {
                    if watchlist.get(security).is_none() {
                        return Err(format!("证券不在自选中：{security}"));
                    }
                }
            }
            let target = watchlist
                .groups
                .iter_mut()
                .find(|item| item.name == *group)
                .ok_or_else(|| format!("分组不存在：{group}"))?;
            if *checked {
                for security in securities {
                    if !target.stock_codes.contains(&security) {
                        target.stock_codes.push(security);
                    }
                }
            } else {
                target.stock_codes.retain(|item| !securities.contains(item));
            }
        }
        WatchMutation::MoveGroupMember { group, code, delta } => {
            if matches!(group.as_str(), "所有" | "All") {
                return Err("不能编辑所有分组".into());
            }
            let security = SecurityId::parse(code).map_err(|error| error.to_string())?;
            let target = watchlist
                .groups
                .iter_mut()
                .find(|item| item.name == *group)
                .ok_or_else(|| format!("分组不存在：{group}"))?;
            let from = target
                .stock_codes
                .iter()
                .position(|item| item == &security)
                .ok_or_else(|| format!("证券不在分组中：{security}"))?;
            let to = if *delta == i32::MIN {
                0
            } else if *delta == i32::MAX {
                target.stock_codes.len().saturating_sub(1)
            } else {
                (from as i64 + i64::from(*delta))
                    .clamp(0, target.stock_codes.len().saturating_sub(1) as i64)
                    as usize
            };
            if from != to {
                let member = target.stock_codes.remove(from);
                target.stock_codes.insert(to, member);
            }
        }
        WatchMutation::Replace(entries) => {
            let previous = watchlist.clone();
            let stocks = entries
                .iter()
                .map(|entry| {
                    Ok(WatchItem {
                        security: SecurityId::parse(&entry.code)
                            .map_err(|error| error.to_string())?,
                        name: entry.name.clone(),
                        cost: entry.cost,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            watchlist.stocks = stocks;
            watchlist.preserve_unsupported_from(&previous);
        }
        _ => return Err("该操作不是自选条目修改".into()),
    }
    watchlist.normalize();
    Ok(())
}

/// 各证券独立判断交易时段。期货按已知交易所的日盘/夜盘窗口，不沿用港股收盘时间。
fn security_trading_time(security: &SecurityId, now: DateTime<FixedOffset>) -> bool {
    use mystocks_domain::{SessionRange, TimelineMarket, TradingSchedule};
    let market = mystocks_domain::timeline_market(security);
    if matches!(market, TimelineMarket::Ashare | TimelineMarket::Sector) {
        return mystocks_domain::is_ashare_trading_time(now);
    }
    if market == TimelineMarket::HongKong {
        return mystocks_domain::is_hong_kong_trading_time(now, None);
    }
    if market != TimelineMarket::Future {
        return false;
    }
    let local = now.with_timezone(&mystocks_domain::china_offset());
    let range = |sh, sm, eh, em| SessionRange {
        start: NaiveTime::from_hms_opt(sh, sm, 0).expect("内置时刻合法"),
        end: NaiveTime::from_hms_opt(eh, em, 0).expect("内置时刻合法"),
    };
    let time = local.time();
    let weekday = local.weekday().number_from_monday();
    match security.market() {
        10 => {
            weekday <= 5
                || (weekday == 6 && time < NaiveTime::from_hms_opt(6, 0, 0).expect("内置时刻合法"))
        }
        28 | 29 | 30 | 47 => {
            let mut sessions = if security.market() == 47 {
                vec![range(9, 30, 11, 30), range(13, 0, 15, 15)]
            } else {
                vec![
                    range(9, 0, 10, 15),
                    range(10, 30, 11, 30),
                    range(13, 30, 15, 0),
                ]
            };
            let day = TradingSchedule {
                sessions: sessions.clone(),
                opening_auction: false,
            }
            .is_trading_time(now, false);
            if security.market() == 47 {
                return day;
            }
            sessions.clear();
            let night = range(21, 0, 23, 59);
            let after_midnight = range(0, 0, 2, 30);
            day || (weekday <= 5 && night.contains(time))
                || ((2..=6).contains(&weekday) && after_midnight.contains(time))
        }
        _ => TradingSchedule {
            sessions: vec![range(9, 0, 11, 30), range(13, 0, 16, 0)],
            opening_auction: false,
        }
        .is_trading_time(now, false),
    }
}
