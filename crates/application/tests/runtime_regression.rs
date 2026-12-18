//! 以可控制完成时序的服务验证真实应用循环，不访问磁盘或网络。
use async_trait::async_trait;
use mystocks_application::{Application, ApplicationOptions, ports::*, ui::*};
use mystocks_domain::{Config, QuotePatch, SecurityId, WatchItem, Watchlist};
use serde_json::json;
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

type Reply<T> = oneshot::Sender<ServiceResult<T>>;
#[derive(Clone)]
struct Mock(Arc<MockState>);
struct MockState {
    disk: Mutex<LoadedState>,
    configured: Mutex<Config>,
    calls: Mutex<Vec<Call>>,
    saves: Mutex<VecDeque<oneshot::Receiver<ServiceResult<()>>>>,
    watch_saves: Mutex<VecDeque<oneshot::Receiver<ServiceResult<()>>>>,
    prepares: Mutex<VecDeque<oneshot::Receiver<ServiceResult<String>>>>,
    charts: Mutex<VecDeque<oneshot::Receiver<ServiceResult<ChartData>>>>,
    configurations: Mutex<VecDeque<oneshot::Receiver<ServiceResult<()>>>>,
    quotes: Mutex<VecDeque<oneshot::Receiver<ServiceResult<QuoteBatch>>>>,
    quote_items: Mutex<Vec<Vec<WatchItem>>>,
    probes: Mutex<VecDeque<oneshot::Receiver<ServiceResult<Vec<RankedRow>>>>>,
    markets: Mutex<VecDeque<oneshot::Receiver<ServiceResult<MarketView>>>>,
    remotes: Mutex<VecDeque<oneshot::Receiver<ServiceResult<RemoteData>>>>,
    diagnostic_exports: Mutex<VecDeque<oneshot::Receiver<ServiceResult<PathBuf>>>>,
    path_opens: Mutex<VecDeque<oneshot::Receiver<ServiceResult<()>>>>,
    update_release: Mutex<Option<UpdateRelease>>,
    download_gate: Mutex<Option<oneshot::Receiver<()>>>,
    install_gate: Mutex<Option<oneshot::Receiver<()>>>,
    install_error: Mutex<Option<String>>,
    install_panic: Mutex<bool>,
    remote: Mutex<RemoteData>,
    remote_watch: Mutex<Option<Watchlist>>,
    modified: Mutex<u64>,
}
#[derive(Clone, Debug)]
enum Call {
    Load,
    Configure(String),
    SaveConfig(Box<Config>),
    SaveWatch(Watchlist),
    Prepare(bool),
    Chart(ChartPeriod),
    Quotes,
    Probe(bool, Box<Config>),
    Market,
    RemoteFetch(String),
    RemoteUpload(String),
    RemoteApply,
    CheckUpdate,
    DownloadUpdate(bool),
    InstallUpdate(PathBuf),
    ExportDiagnostics,
    OpenPath(String),
}
impl Mock {
    fn new() -> Self {
        let mut config = Config::default();
        config.appearance.language = "zh_CN".into();
        config.update.auto_check_updates = false;
        let watchlist = Watchlist::new(
            vec![WatchItem::new(
                SecurityId::parse("600519").unwrap(),
                "Moutai",
            )],
            vec![],
        );
        Self(Arc::new(MockState {
            disk: Mutex::new(LoadedState {
                config: config.clone(),
                watchlist,
                indexes: vec![],
                notices: vec![],
            }),
            configured: Mutex::new(config),
            calls: Mutex::new(vec![]),
            saves: Mutex::new(VecDeque::new()),
            watch_saves: Mutex::new(VecDeque::new()),
            prepares: Mutex::new(VecDeque::new()),
            charts: Mutex::new(VecDeque::new()),
            configurations: Mutex::new(VecDeque::new()),
            quotes: Mutex::new(VecDeque::new()),
            quote_items: Mutex::new(vec![]),
            probes: Mutex::new(VecDeque::new()),
            markets: Mutex::new(VecDeque::new()),
            remotes: Mutex::new(VecDeque::new()),
            diagnostic_exports: Mutex::new(VecDeque::new()),
            path_opens: Mutex::new(VecDeque::new()),
            update_release: Mutex::new(None),
            download_gate: Mutex::new(None),
            install_gate: Mutex::new(None),
            install_error: Mutex::new(None),
            install_panic: Mutex::new(false),
            remote: Mutex::new(RemoteData {
                content: "remote".into(),
                updated_at: "remote-v2".into(),
            }),
            remote_watch: Mutex::new(None),
            modified: Mutex::new(1),
        }))
    }
    fn calls(&self) -> Vec<Call> {
        self.0.calls.lock().unwrap().clone()
    }
    fn count(&self, predicate: impl Fn(&Call) -> bool) -> usize {
        self.calls().iter().filter(|call| predicate(call)).count()
    }
    fn configured_configs(&self) -> Vec<Config> {
        self.calls()
            .iter()
            .filter_map(|call| match call {
                Call::Configure(config) => Some(serde_json::from_str(config).unwrap()),
                _ => None,
            })
            .collect()
    }
    fn config(&self) -> Config {
        self.0.disk.lock().unwrap().config.clone()
    }
    fn set_update_release(&self) {
        *self.0.update_release.lock().unwrap() = Some(UpdateRelease {
            version: "v9.9.9".into(),
            notes: "test release".into(),
            download_url: "https://example.invalid/update.zip".into(),
            filename: "update.zip".into(),
        });
    }
    fn hold_download(&self) -> oneshot::Sender<()> {
        let (sender, receiver) = oneshot::channel();
        *self.0.download_gate.lock().unwrap() = Some(receiver);
        sender
    }
    fn hold_install(&self) -> oneshot::Sender<()> {
        let (sender, receiver) = oneshot::channel();
        *self.0.install_gate.lock().unwrap() = Some(receiver);
        sender
    }
    fn fail_install(&self, message: &str) {
        *self.0.install_error.lock().unwrap() = Some(message.into());
    }
    fn panic_install(&self) {
        *self.0.install_panic.lock().unwrap() = true;
    }
    fn hold_save(&self) -> Reply<()> {
        let (tx, rx) = oneshot::channel();
        self.0.saves.lock().unwrap().push_back(rx);
        tx
    }
    fn hold_watch_save(&self) -> Reply<()> {
        let (tx, rx) = oneshot::channel();
        self.0.watch_saves.lock().unwrap().push_back(rx);
        tx
    }
    fn hold_prepare(&self) -> Reply<String> {
        let (tx, rx) = oneshot::channel();
        self.0.prepares.lock().unwrap().push_back(rx);
        tx
    }
    fn hold_chart(&self) -> Reply<ChartData> {
        let (tx, rx) = oneshot::channel();
        self.0.charts.lock().unwrap().push_back(rx);
        tx
    }
    fn hold_configure(&self) -> Reply<()> {
        let (tx, rx) = oneshot::channel();
        self.0.configurations.lock().unwrap().push_back(rx);
        tx
    }
    fn hold_quotes(&self) -> Reply<QuoteBatch> {
        let (tx, rx) = oneshot::channel();
        self.0.quotes.lock().unwrap().push_back(rx);
        tx
    }
    fn hold_market(&self) -> Reply<MarketView> {
        let (tx, rx) = oneshot::channel();
        self.0.markets.lock().unwrap().push_back(rx);
        tx
    }
    fn hold_probe(&self) -> Reply<Vec<RankedRow>> {
        let (tx, rx) = oneshot::channel();
        self.0.probes.lock().unwrap().push_back(rx);
        tx
    }
    fn hold_remote(&self) -> Reply<RemoteData> {
        let (tx, rx) = oneshot::channel();
        self.0.remotes.lock().unwrap().push_back(rx);
        tx
    }
    fn hold_diagnostics_export(&self) -> Reply<PathBuf> {
        let (tx, rx) = oneshot::channel();
        self.0.diagnostic_exports.lock().unwrap().push_back(rx);
        tx
    }
    fn hold_open_path(&self) -> Reply<()> {
        let (tx, rx) = oneshot::channel();
        self.0.path_opens.lock().unwrap().push_back(rx);
        tx
    }
}
async fn gated<T>(
    queue: &Mutex<VecDeque<oneshot::Receiver<ServiceResult<T>>>>,
) -> Option<ServiceResult<T>> {
    let pending = queue.lock().unwrap().pop_front();
    match pending {
        Some(receiver) => Some(
            receiver
                .await
                .unwrap_or_else(|_| Err(ServiceError::new("cancelled mock"))),
        ),
        None => None,
    }
}
#[async_trait]
impl AppServices for Mock {
    async fn load(&self) -> ServiceResult<LoadedState> {
        self.0.calls.lock().unwrap().push(Call::Load);
        Ok(self.0.disk.lock().unwrap().clone())
    }
    async fn configure(&self, config: &Config) -> ServiceResult<()> {
        self.0
            .calls
            .lock()
            .unwrap()
            .push(Call::Configure(serde_json::to_string(config).unwrap()));
        if let Some(result) = gated(&self.0.configurations).await {
            result?;
        }
        *self.0.configured.lock().unwrap() = config.clone();
        Ok(())
    }
    async fn network_interfaces(&self) -> ServiceResult<Vec<NetworkInterfaceChoice>> {
        Ok(vec![NetworkInterfaceChoice {
            value: "synthetic-ready".into(),
            label: "Wi-Fi · 192.0.2.8".into(),
        }])
    }
    async fn prepare(&self, extended: bool) -> ServiceResult<String> {
        self.0.calls.lock().unwrap().push(Call::Prepare(extended));
        gated(&self.0.prepares)
            .await
            .unwrap_or(Ok("local-node".into()))
    }
    async fn save_config(&self, config: &Config, indexes: &[WatchItem]) -> ServiceResult<()> {
        self.0
            .calls
            .lock()
            .unwrap()
            .push(Call::SaveConfig(Box::new(config.clone())));
        if let Some(result) = gated(&self.0.saves).await {
            result?;
        }
        let mut disk = self.0.disk.lock().unwrap();
        disk.config = config.clone();
        disk.indexes = indexes.to_vec();
        Ok(())
    }
    async fn save_watchlist(&self, watchlist: &Watchlist) -> ServiceResult<()> {
        self.0
            .calls
            .lock()
            .unwrap()
            .push(Call::SaveWatch(watchlist.clone()));
        if let Some(result) = gated(&self.0.watch_saves).await {
            result?;
        }
        self.0.disk.lock().unwrap().watchlist = watchlist.clone();
        *self.0.modified.lock().unwrap() += 1;
        Ok(())
    }
    async fn quotes(&self, items: &[WatchItem], _force: bool) -> ServiceResult<QuoteBatch> {
        self.0.calls.lock().unwrap().push(Call::Quotes);
        self.0.quote_items.lock().unwrap().push(items.to_vec());
        if let Some(result) = gated(&self.0.quotes).await {
            return result;
        }
        Ok(QuoteBatch {
            patches: items
                .iter()
                .map(|item| {
                    let mut patch = QuotePatch::new(item.security.clone());
                    // API 元数据独立于自选别名；需要名称的场景显式注入响应。
                    patch.price = Some(10.0);
                    patch.pct = Some(1.0);
                    patch
                })
                .collect(),
            ..QuoteBatch::default()
        })
    }
    async fn chart(
        &self,
        _item: &WatchItem,
        period: ChartPeriod,
        _adjustment: KlineAdjustment,
        _cancel: CancellationToken,
    ) -> ServiceResult<ChartData> {
        self.0.calls.lock().unwrap().push(Call::Chart(period));
        gated(&self.0.charts).await.unwrap_or(Ok(ChartData {
            pre_close: Some(if period == ChartPeriod::Week {
                20.0
            } else {
                10.0
            }),
            ..ChartData::default()
        }))
    }
    async fn market(&self, _force: bool) -> ServiceResult<MarketView> {
        self.0.calls.lock().unwrap().push(Call::Market);
        gated(&self.0.markets)
            .await
            .unwrap_or(Ok(MarketView::default()))
    }
    async fn constituents(&self, code: &str, name: &str) -> ServiceResult<ConstituentView> {
        Ok(ConstituentView {
            code: code.into(),
            name: name.into(),
            ..ConstituentView::default()
        })
    }
    async fn search(&self, _query: &str) -> ServiceResult<Vec<WatchEntry>> {
        Ok(vec![])
    }
    async fn probe_servers(&self, extended: bool) -> ServiceResult<Vec<RankedRow>> {
        let config = self.0.configured.lock().unwrap().clone();
        self.0
            .calls
            .lock()
            .unwrap()
            .push(Call::Probe(extended, Box::new(config)));
        gated(&self.0.probes).await.unwrap_or(Ok(vec![]))
    }
    async fn trading_day(&self, _hong_kong: bool) -> ServiceResult<bool> {
        Ok(true)
    }
    async fn remote_fetch(&self) -> ServiceResult<RemoteData> {
        let id = self.0.configured.lock().unwrap().sync.gist_id.clone();
        self.0.calls.lock().unwrap().push(Call::RemoteFetch(id));
        gated(&self.0.remotes)
            .await
            .unwrap_or_else(|| Ok(self.0.remote.lock().unwrap().clone()))
    }
    async fn remote_upload(&self, content: &str) -> ServiceResult<RemoteData> {
        let id = self.0.configured.lock().unwrap().sync.gist_id.clone();
        self.0.calls.lock().unwrap().push(Call::RemoteUpload(id));
        Ok(RemoteData {
            content: content.into(),
            updated_at: "uploaded-v3".into(),
        })
    }
    async fn watchlist_text(&self) -> ServiceResult<String> {
        Ok("local".into())
    }
    async fn replace_watchlist_text(&self, _content: &str) -> ServiceResult<()> {
        self.0.calls.lock().unwrap().push(Call::RemoteApply);
        if let Some(watchlist) = self.0.remote_watch.lock().unwrap().clone() {
            self.0.disk.lock().unwrap().watchlist = watchlist;
        }
        *self.0.modified.lock().unwrap() += 1;
        Ok(())
    }
    async fn watchlist_modified(&self) -> ServiceResult<Option<SystemTime>> {
        Ok(Some(
            UNIX_EPOCH + Duration::from_secs(*self.0.modified.lock().unwrap()),
        ))
    }
    async fn check_update(&self, _beta: bool) -> ServiceResult<Option<UpdateRelease>> {
        self.0.calls.lock().unwrap().push(Call::CheckUpdate);
        Ok(self.0.update_release.lock().unwrap().clone())
    }
    async fn download_update(
        &self,
        _release: &UpdateRelease,
        accelerated: bool,
        progress: mpsc::Sender<DownloadProgress>,
        _cancel: CancellationToken,
    ) -> ServiceResult<PathBuf> {
        self.0
            .calls
            .lock()
            .unwrap()
            .push(Call::DownloadUpdate(accelerated));
        tokio::time::sleep(Duration::from_millis(20)).await;
        let _ = progress
            .send(DownloadProgress {
                downloaded: 1024 * 1024,
                total: Some(2 * 1024 * 1024),
            })
            .await;
        let gate = self.0.download_gate.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.await;
        }
        Ok(PathBuf::from("/tmp/mock-update"))
    }
    async fn install_update(
        &self,
        path: PathBuf,
        progress: mpsc::UnboundedSender<UpdateInstallProgress>,
    ) -> ServiceResult<()> {
        self.0.calls.lock().unwrap().push(Call::InstallUpdate(path));
        let _ = progress.send(UpdateInstallProgress {
            stage: UpdateInstallStage::Extracting,
            completed_bytes: 1,
            total_bytes: Some(2),
        });
        let gate = self.0.install_gate.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.await;
        }
        if std::mem::take(&mut *self.0.install_panic.lock().unwrap()) {
            panic!("mock install panic");
        }
        if let Some(error) = self.0.install_error.lock().unwrap().take() {
            return Err(ServiceError::new(error));
        }
        Ok(())
    }
    async fn export_diagnostics(&self) -> ServiceResult<PathBuf> {
        self.0.calls.lock().unwrap().push(Call::ExportDiagnostics);
        gated(&self.0.diagnostic_exports)
            .await
            .unwrap_or_else(|| Err(ServiceError::new("unexpected diagnostic export")))
    }
    async fn open_path(&self, path: &str) -> ServiceResult<()> {
        self.0
            .calls
            .lock()
            .unwrap()
            .push(Call::OpenPath(path.into()));
        gated(&self.0.path_opens).await.unwrap_or(Ok(()))
    }
    async fn open_directory(&self, _name: &str) -> ServiceResult<()> {
        Ok(())
    }
    async fn shutdown(&self) {}
}
async fn wait_for(bridge: &UiBridge, predicate: impl Fn(&AppSnapshot) -> bool) -> Arc<AppSnapshot> {
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let snapshot = bridge.snapshot();
            if predicate(&snapshot) {
                return snapshot;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("application snapshot timed out")
}
fn start(mock: &Mock, settings: bool) -> (UiBridge, tokio::task::JoinHandle<()>) {
    Application::new(
        Arc::new(mock.clone()),
        ApplicationOptions {
            disable_cloud_sync: true,
            show_settings: settings,
            ..ApplicationOptions::default()
        },
    )
    .start()
}
async fn ready(mock: &Mock, settings: bool) -> (UiBridge, tokio::task::JoinHandle<()>) {
    let (bridge, task) = start(mock, settings);
    wait_for(&bridge, |snapshot| {
        matches!(snapshot.startup, StartupState::Ready)
    })
    .await;
    (bridge, task)
}
async fn stop(bridge: UiBridge, task: tokio::task::JoinHandle<()>) {
    bridge.send_async(UiCommand::Quit).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
}
async fn alert_quote(mock: &Mock, bridge: &UiBridge, patch: QuotePatch) {
    let calls = mock.count(|call| matches!(call, Call::Quotes));
    let reply = mock.hold_quotes();
    bridge.send_async(UiCommand::Refresh).await.unwrap();
    wait_for(bridge, |_| {
        mock.count(|call| matches!(call, Call::Quotes)) > calls
    })
    .await;
    let revision = bridge.snapshot().revision;
    reply
        .send(Ok(QuoteBatch {
            patches: vec![patch],
            ..Default::default()
        }))
        .unwrap();
    wait_for(bridge, |snapshot| snapshot.revision > revision).await;
}
fn alert_patch(time: i64, price: f64) -> QuotePatch {
    let mut patch = QuotePatch::new(SecurityId::parse("600519").unwrap());
    patch.price = Some(price);
    patch.pct = Some((price / 10. - 1.) * 100.);
    patch.pre_close = Some(10.);
    patch.updated_at_ms = Some(time);
    patch
}
#[tokio::test]
async fn terminal_style_snapshot_tracks_persisted_options_and_network_choices_are_async() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let initial = wait_for(&bridge, |snapshot| {
        snapshot
            .settings
            .sections
            .iter()
            .flat_map(|section| &section.fields)
            .find(|field| field.key == "network.network_interface")
            .is_some_and(|field| matches!(&field.kind, FieldKind::Choice { options } if options.iter().any(|(value, _)| value == "synthetic-ready")))
    })
    .await;
    assert!(initial.terminal_style.show_header);
    assert!(initial.terminal_style.show_borders);
    assert!(initial.terminal_style.color_enabled);
    assert_eq!(
        initial.terminal_style.page_shortcut_modifier,
        PageShortcutModifier::Alt
    );
    assert_eq!(initial.terminal_style.theme, TerminalTheme::Auto);
    assert_eq!(
        initial.terminal_style.disguise_mode,
        TerminalDisguiseMode::Blank
    );

    for (key, value) in [
        ("appearance.terminal_show_header", json!(false)),
        ("appearance.terminal_show_borders", json!(false)),
        ("appearance.terminal_show_grid", json!(true)),
        ("appearance.terminal_bold", json!(true)),
        ("appearance.terminal_color_enabled", json!(false)),
        ("appearance.terminal_disguise_choice", json!("processes")),
        (
            "appearance.terminal_page_shortcut_modifier",
            json!("ctrl_alt"),
        ),
        ("appearance.terminal_theme", json!("dark")),
    ] {
        set(&bridge, key, value).await;
    }
    let saved = wait_for(&bridge, |snapshot| {
        !snapshot.settings.dirty
            && mock.config().appearance.terminal_disguise_choice.as_deref() == Some("processes")
    })
    .await;
    assert!(!saved.terminal_style.show_header);
    assert!(!saved.terminal_style.show_borders);
    assert!(saved.terminal_style.show_grid);
    assert!(saved.terminal_style.bold);
    assert!(!saved.terminal_style.color_enabled);
    assert_eq!(
        saved.terminal_style.disguise_mode,
        TerminalDisguiseMode::Processes
    );
    assert_eq!(
        saved.terminal_style.page_shortcut_modifier,
        PageShortcutModifier::CtrlAlt
    );
    assert_eq!(saved.terminal_style.theme, TerminalTheme::Dark);
    assert_eq!(
        mock.config().appearance.terminal_page_shortcut_modifier,
        "ctrl_alt"
    );
    assert_eq!(mock.config().appearance.terminal_theme, "dark");
    stop(bridge, task).await;

    let (bridge, task) = ready(&mock, true).await;
    assert_eq!(bridge.snapshot().terminal_style, saved.terminal_style);
    for (modifier, expected_modifier) in [
        ("function_keys", PageShortcutModifier::FunctionKeys),
        ("alt", PageShortcutModifier::Alt),
    ] {
        set(
            &bridge,
            "appearance.terminal_page_shortcut_modifier",
            json!(modifier),
        )
        .await;
        wait_for(&bridge, |snapshot| {
            !snapshot.settings.dirty
                && snapshot.terminal_style.page_shortcut_modifier == expected_modifier
                && mock.config().appearance.terminal_page_shortcut_modifier == modifier
        })
        .await;
    }
    for (theme, expected_theme) in [
        ("light", TerminalTheme::Light),
        ("custom", TerminalTheme::Custom),
        ("auto", TerminalTheme::Auto),
    ] {
        set(&bridge, "appearance.terminal_theme", json!(theme)).await;
        wait_for(&bridge, |snapshot| {
            !snapshot.settings.dirty
                && snapshot.terminal_style.theme == expected_theme
                && mock.config().appearance.terminal_theme == theme
        })
        .await;
    }
    set(&bridge, "appearance.terminal_disguise_choice", json!("off")).await;
    wait_for(&bridge, |snapshot| {
        !snapshot.settings.dirty
            && snapshot.terminal_style.disguise_mode == TerminalDisguiseMode::Off
    })
    .await;
    stop(bridge, task).await;
}

#[tokio::test]
async fn condition_alert_cost_full_quote_one_shot_persistence_and_history() {
    use mystocks_domain::{AlertCondition, AlertRule};
    let mock = Mock::new();
    {
        let mut disk = mock.0.disk.lock().unwrap();
        disk.watchlist.stocks[0].cost = Some(10.);
        let security = disk.watchlist.stocks[0].security.clone();
        disk.config.alert_rules.push(AlertRule {
            id: 1,
            security,
            condition: AlertCondition::CrossCostUp,
            threshold: 0.,
            enabled: true,
            one_shot: true,
            cooldown_secs: 0,
        });
    }
    let (bridge, task) = ready(&mock, true).await;
    let mut baseline = alert_patch(1, 9.);
    baseline.cost = Some(999.); // provider cost must never replace committed cost
    alert_quote(&mock, &bridge, baseline).await;
    assert!(bridge.snapshot().alert_events.is_empty());
    alert_quote(&mock, &bridge, alert_patch(2, 11.)).await;
    let snapshot = wait_for(&bridge, |s| {
        s.alert_sequence == 1
            && !s.settings.alert_rules[0].enabled
            && !mock.config().alert_rules[0].enabled
    })
    .await;
    assert_eq!(snapshot.alert_events[0].threshold, 10.);
    assert_eq!(snapshot.rows[0].cells[6].value, Some(10.));
    assert!(!mock.config().alert_rules[0].enabled);
    bridge
        .send_async(UiCommand::ClearAlertEvents)
        .await
        .unwrap();
    wait_for(&bridge, |s| s.alert_events.is_empty()).await;
    assert_eq!(bridge.snapshot().alert_sequence, 1);
    stop(bridge, task).await;
    let (bridge, task) = ready(&mock, true).await;
    alert_quote(&mock, &bridge, alert_patch(3, 9.)).await;
    alert_quote(&mock, &bridge, alert_patch(4, 11.)).await;
    assert!(bridge.snapshot().alert_events.is_empty());
    stop(bridge, task).await;
}
#[tokio::test]
async fn condition_alert_rule_commands_save_and_edits_rebaseline() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    bridge
        .send_async(UiCommand::MutateAlert(AlertMutation::Create {
            code: "600519".into(),
        }))
        .await
        .unwrap();
    let snapshot = wait_for(&bridge, |s| s.settings.alert_rules.len() == 1).await;
    let id = snapshot.settings.alert_rules[0].id;
    for mutation in [
        AlertMutation::SetThreshold { id, threshold: 10. },
        AlertMutation::SetCooldown { id, seconds: 0 },
    ] {
        bridge
            .send_async(UiCommand::MutateAlert(mutation))
            .await
            .unwrap();
    }
    bridge.send_async(UiCommand::SaveSettings).await.unwrap();
    wait_for(&bridge, |_| {
        mock.config()
            .alert_rules
            .first()
            .is_some_and(|r| r.cooldown_secs == 0)
    })
    .await;
    alert_quote(&mock, &bridge, alert_patch(1, 9.)).await;
    alert_quote(&mock, &bridge, alert_patch(2, 11.)).await;
    wait_for(&bridge, |s| s.alert_sequence == 1).await;
    bridge
        .send_async(UiCommand::MutateAlert(AlertMutation::SetThreshold {
            id,
            threshold: 12.,
        }))
        .await
        .unwrap();
    bridge.send_async(UiCommand::SaveSettings).await.unwrap();
    wait_for(&bridge, |_| mock.config().alert_rules[0].threshold == 12.).await;
    alert_quote(&mock, &bridge, alert_patch(3, 13.)).await;
    assert_eq!(
        bridge.snapshot().alert_sequence,
        1,
        "edit must establish a new baseline"
    );
    alert_quote(&mock, &bridge, alert_patch(4, 11.)).await;
    alert_quote(&mock, &bridge, alert_patch(5, 13.)).await;
    wait_for(&bridge, |s| s.alert_sequence == 2).await;
    bridge
        .send_async(UiCommand::MutateAlert(AlertMutation::Remove(id)))
        .await
        .unwrap();
    bridge.send_async(UiCommand::SaveSettings).await.unwrap();
    wait_for(&bridge, |_| mock.config().alert_rules.is_empty()).await;
    stop(bridge, task).await;
}
#[tokio::test]
async fn condition_alert_one_shot_save_failure_can_retry_without_resurrection() {
    use mystocks_domain::{AlertCondition, AlertRule};
    let mock = Mock::new();
    for id in [1, 2] {
        mock.0
            .disk
            .lock()
            .unwrap()
            .config
            .alert_rules
            .push(AlertRule {
                id,
                security: SecurityId::parse("600519").unwrap(),
                condition: AlertCondition::PriceAbove,
                threshold: if id == 1 { 10. } else { 100. },
                enabled: true,
                one_shot: true,
                cooldown_secs: 0,
            });
    }
    let (bridge, task) = ready(&mock, true).await;
    alert_quote(&mock, &bridge, alert_patch(1, 9.)).await;
    let failed = mock.hold_save();
    alert_quote(&mock, &bridge, alert_patch(2, 11.)).await;
    wait_for(&bridge, |s| {
        s.alert_sequence == 1 && !s.settings.alert_rules[0].enabled
    })
    .await;
    failed.send(Err(ServiceError::new("disk full"))).unwrap();
    wait_for(&bridge, |s| {
        s.settings.notice.as_ref().is_some_and(|n| n.is_error)
    })
    .await;
    assert!(mock.config().alert_rules[0].enabled);
    assert!(!bridge.snapshot().settings.alert_rules[0].enabled);
    bridge
        .send_async(UiCommand::MutateAlert(AlertMutation::SetThreshold {
            id: 2,
            threshold: 120.,
        }))
        .await
        .unwrap();
    bridge.send_async(UiCommand::SaveSettings).await.unwrap();
    wait_for(&bridge, |_| {
        !mock.config().alert_rules[0].enabled && mock.config().alert_rules[1].threshold == 120.
    })
    .await;
    assert!(!bridge.snapshot().settings.alert_rules[0].enabled);
    stop(bridge, task).await;
}

#[tokio::test]
async fn condition_alert_partial_pct_reset_duplicate_and_stale_quotes() {
    use mystocks_domain::{AlertCondition, AlertRule};
    let mock = Mock::new();
    for (id, condition, threshold) in [
        (1, AlertCondition::PriceAbove, 10.),
        (2, AlertCondition::DayPctAbove, 1.),
    ] {
        mock.0
            .disk
            .lock()
            .unwrap()
            .config
            .alert_rules
            .push(AlertRule {
                id,
                security: SecurityId::parse("600519").unwrap(),
                condition,
                threshold,
                enabled: true,
                one_shot: false,
                cooldown_secs: 0,
            });
    }
    let (bridge, task) = ready(&mock, true).await;
    alert_quote(&mock, &bridge, alert_patch(1, 9.)).await;
    let mut partial = QuotePatch::price_only(SecurityId::parse("600519").unwrap(), Some(11.));
    partial.updated_at_ms = Some(2);
    alert_quote(&mock, &bridge, partial).await;
    wait_for(&bridge, |s| s.alert_sequence == 2).await;
    let mut reset = alert_patch(3, 15.);
    reset.reset_data = Some(true);
    alert_quote(&mock, &bridge, reset).await;
    alert_quote(&mock, &bridge, alert_patch(4, 15.)).await;
    alert_quote(&mock, &bridge, alert_patch(4, 9.)).await;
    alert_quote(&mock, &bridge, alert_patch(2, 11.)).await;
    assert_eq!(bridge.snapshot().alert_sequence, 2);
    alert_quote(&mock, &bridge, alert_patch(5, 9.)).await;
    alert_quote(&mock, &bridge, alert_patch(6, 11.)).await;
    wait_for(&bridge, |s| s.alert_sequence == 4).await;
    stop(bridge, task).await;
}

fn encoded_test_width(value: f64) -> i64 {
    if value == 0.0 {
        14
    } else if (value - 0.45).abs() < f64::EPSILON {
        27
    } else if (value - 0.55).abs() < f64::EPSILON {
        32
    } else {
        4 + (value * 50.0).round() as i64
    }
}

fn decoded_test_width(value: i64) -> f64 {
    if value < 4 {
        0.0
    } else if value == 16 {
        0.9
    } else if value == 27 {
        0.45
    } else if value == 32 {
        0.55
    } else {
        (value - 4) as f64 / 50.0
    }
}

fn setting(snapshot: &AppSnapshot, key: &str) -> serde_json::Value {
    let actual_key = if key == "appearance.opacity" {
        "appearance.terminal_width_1"
    } else {
        key
    };
    let value = snapshot
        .settings
        .sections
        .iter()
        .flat_map(|section| &section.fields)
        .find(|field| field.key == actual_key)
        .unwrap()
        .value
        .clone();
    if key == "appearance.opacity"
        && let Some(width) = value.as_i64()
    {
        return json!(decoded_test_width(width));
    }
    value
}
async fn set(bridge: &UiBridge, key: &str, value: serde_json::Value) {
    let (key, value) = if key == "appearance.opacity" {
        let number = value.as_f64().unwrap_or_default();
        (
            "appearance.terminal_width_1",
            json!(encoded_test_width(number)),
        )
    } else {
        (key, value)
    };
    bridge
        .send_async(UiCommand::SetSetting {
            key: key.into(),
            value,
        })
        .await
        .unwrap();
}
fn test_opacity(mock: &Mock) -> f64 {
    let config = mock.config();
    decoded_test_width(config.appearance.terminal_column_widths[&1].into())
}
async fn mutate(bridge: &UiBridge, mutation: WatchMutation) {
    bridge
        .send_async(UiCommand::MutateWatchlist(mutation))
        .await
        .unwrap();
}
fn saves(mock: &Mock) -> usize {
    mock.count(|call| matches!(call, Call::SaveConfig(_)))
}
fn notice_sequence(bridge: &UiBridge) -> u64 {
    bridge
        .snapshot()
        .settings
        .notice
        .as_ref()
        .map_or(0, |notice| notice.sequence)
}
fn group(name: &str, codes: &[&str]) -> GroupView {
    GroupView {
        name: name.into(),
        codes: codes.iter().map(|code| entry(code).code).collect(),
        is_all: false,
    }
}
fn members(snapshot: &AppSnapshot, name: &str) -> Vec<String> {
    snapshot
        .settings
        .groups
        .iter()
        .find(|group| group.name == name)
        .map(|group| group.codes.clone())
        .unwrap_or_default()
}

fn assert_export_preserves_state(
    mock: &Mock,
    original: &LoadedState,
    before: &AppSnapshot,
    after: &AppSnapshot,
) {
    let disk = mock.0.disk.lock().unwrap();
    assert_eq!(disk.config, original.config);
    assert_eq!(disk.watchlist, original.watchlist);
    assert_eq!(disk.indexes, original.indexes);
    drop(disk);
    assert_eq!(saves(mock), 0);
    assert_eq!(mock.count(|call| matches!(call, Call::SaveWatch(_))), 0);
    assert_eq!(
        serde_json::to_value(&after.committed_settings).unwrap(),
        serde_json::to_value(&before.committed_settings).unwrap(),
    );
    let mut expected_settings = before.settings.clone();
    expected_settings.status = after.settings.status.clone();
    expected_settings.notice = after.settings.notice.clone();
    assert_eq!(
        serde_json::to_value(&after.settings).unwrap(),
        serde_json::to_value(expected_settings).unwrap(),
        "export must preserve all settings and watchlist drafts",
    );
    assert!(after.visibility.settings);
}

#[tokio::test]
async fn setting_receipts_confirm_noop_rejection_and_survive_publish() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let current = setting(&bridge.snapshot(), "appearance.opacity");
    for (receipt, value, expected) in [
        (1, json!(16), current),
        (2, json!(0), json!(0.0)),
        (3, json!("invalid"), json!("invalid")),
    ] {
        bridge
            .send_async(UiCommand::SetSettingWithReceipt {
                key: "appearance.terminal_width_1".into(),
                value,
                receipt,
            })
            .await
            .unwrap();
        let snapshot = wait_for(&bridge, |snapshot| {
            snapshot.settings.last_setting_receipt == receipt
        })
        .await;
        assert_eq!(setting(&snapshot, "appearance.opacity"), expected);
    }
    set(&bridge, "appearance.opacity", json!(0.6)).await;
    let snapshot = wait_for(&bridge, |snapshot| {
        setting(snapshot, "appearance.opacity") == json!(0.6)
    })
    .await;
    assert_eq!(snapshot.settings.last_setting_receipt, 3);
    stop(bridge, task).await;
}

#[test]
fn settings_receipt_defaults_for_older_snapshots() {
    let mut value =
        serde_json::to_value(mystocks_application::ui::SettingsView::default()).unwrap();
    value
        .as_object_mut()
        .unwrap()
        .remove("last_setting_receipt");
    let settings: mystocks_application::ui::SettingsView = serde_json::from_value(value).unwrap();
    assert_eq!(settings.last_setting_receipt, 0);
}

#[tokio::test]
async fn diagnostics_export_success_and_failure_preserve_drafts_and_advance_notice_sequence() {
    for succeeds in [true, false] {
        let mock = Mock::new();
        let original = mock.0.disk.lock().unwrap().clone();
        let (bridge, task) = ready(&mock, true).await;
        mutate(
            &bridge,
            WatchMutation::Replace(vec![entry("600519"), entry("300750")]),
        )
        .await;
        // An invalid ordinary draft has no scheduled autosave; export must not save or reset it.
        set(&bridge, "network.proxy_port", json!("")).await;
        let before = wait_for(&bridge, |snapshot| {
            snapshot.settings.watchlist.len() == 2
                && setting(snapshot, "network.proxy_port") == json!("")
                && snapshot.settings.notice.is_some()
        })
        .await;
        let baseline_sequence = before.settings.notice.as_ref().unwrap().sequence;
        let path = PathBuf::from("C:/diagnostics/本地 导出");
        let mut previous_message = None;
        for attempt in 1..=2 {
            let export = mock.hold_diagnostics_export();
            bridge
                .send_async(UiCommand::ExportDiagnostics)
                .await
                .unwrap();
            wait_for(&bridge, |_| {
                mock.count(|call| matches!(call, Call::ExportDiagnostics)) == attempt
            })
            .await;
            if attempt == 1 {
                bridge
                    .send_async(UiCommand::ExportDiagnostics)
                    .await
                    .unwrap();
                bridge
                    .send_async(UiCommand::SetWindowVisible {
                        window: WindowKind::Floating,
                        visible: false,
                    })
                    .await
                    .unwrap();
                wait_for(&bridge, |snapshot| !snapshot.visibility.floating).await;
                assert_eq!(
                    mock.count(|call| matches!(call, Call::ExportDiagnostics)),
                    1
                );
                assert_eq!(notice_sequence(&bridge), baseline_sequence);
            }
            export
                .send(if succeeds {
                    Ok(path.clone())
                } else {
                    Err(ServiceError::retryable("diagnostic disk denied"))
                })
                .unwrap();
            let snapshot = wait_for(&bridge, |snapshot| {
                snapshot.settings.notice.as_ref().is_some_and(|notice| {
                    notice.sequence == baseline_sequence + attempt as u64
                        && notice.is_error != succeeds
                }) && (!succeeds || mock.count(|call| matches!(call, Call::OpenPath(_))) == attempt)
            })
            .await;
            let notice = snapshot.settings.notice.as_ref().unwrap();
            if let Some(message) = &previous_message {
                assert_eq!(&notice.message, message);
            }
            previous_message = Some(notice.message.clone());
            if succeeds {
                assert!(notice.message.contains(path.to_string_lossy().as_ref()));
                assert!(
                    mock.calls()
                        .iter()
                        .filter_map(|call| match call {
                            Call::OpenPath(path) => Some(path),
                            _ => None,
                        })
                        .all(|opened| opened == path.to_string_lossy().as_ref())
                );
            } else {
                assert!(notice.message.contains("diagnostic disk denied"));
                assert_eq!(mock.count(|call| matches!(call, Call::OpenPath(_))), 0);
            }
            assert!(
                snapshot.error.is_none(),
                "export failures use settings notices"
            );
            assert_export_preserves_state(&mock, &original, &before, &snapshot);
        }
        stop(bridge, task).await;
    }
}

#[tokio::test]
async fn diagnostics_folder_open_failure_keeps_exported_path_and_allows_later_export() {
    let mock = Mock::new();
    let original = mock.0.disk.lock().unwrap().clone();
    let (bridge, task) = ready(&mock, true).await;
    let before = bridge.snapshot();
    let export = mock.hold_diagnostics_export();
    let open = mock.hold_open_path();
    let path = PathBuf::from("C:/diagnostics/exported folder");
    bridge
        .send_async(UiCommand::ExportDiagnostics)
        .await
        .unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::ExportDiagnostics)) == 1
    })
    .await;
    export.send(Ok(path.clone())).unwrap();
    let exported = wait_for(&bridge, |snapshot| {
        snapshot.settings.notice.as_ref().is_some_and(|notice| {
            !notice.is_error && notice.message.contains(path.to_string_lossy().as_ref())
        }) && mock.count(|call| matches!(call, Call::OpenPath(_))) == 1
    })
    .await;
    let notice = exported.settings.notice.as_ref().unwrap().clone();
    // Opening the folder also runs outside the command loop.
    bridge
        .send_async(UiCommand::SetWindowVisible {
            window: WindowKind::Floating,
            visible: false,
        })
        .await
        .unwrap();
    wait_for(&bridge, |snapshot| !snapshot.visibility.floating).await;
    open.send(Err(ServiceError::new("folder open denied")))
        .unwrap();
    let failed_open = wait_for(&bridge, |snapshot| {
        snapshot.error.as_deref() == Some("folder open denied")
    })
    .await;
    let retained = failed_open.settings.notice.as_ref().unwrap();
    assert_eq!(retained.sequence, notice.sequence);
    assert_eq!(retained.message, notice.message);
    assert!(!retained.is_error);
    assert_export_preserves_state(&mock, &original, &before, &failed_open);
    bridge.send_async(UiCommand::DismissError).await.unwrap();
    let retry = mock.hold_diagnostics_export();
    bridge
        .send_async(UiCommand::ExportDiagnostics)
        .await
        .unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::ExportDiagnostics)) == 2
    })
    .await;
    retry.send(Ok(path)).unwrap();
    let repeated = wait_for(&bridge, |snapshot| {
        snapshot
            .settings
            .notice
            .as_ref()
            .is_some_and(|next| next.sequence == notice.sequence + 1 && !next.is_error)
            && mock.count(|call| matches!(call, Call::OpenPath(_))) == 2
    })
    .await;
    assert!(repeated.error.is_none());
    assert_export_preserves_state(&mock, &original, &before, &repeated);
    stop(bridge, task).await;
}

#[tokio::test]
async fn ordinary_autosave_coalesces_indexes_and_never_saves_manual_watch_or_group_drafts() {
    for committed_ungrouped_only in [false, true] {
        let mock = Mock::new();
        mock.0
            .disk
            .lock()
            .unwrap()
            .config
            .watch
            .all_group_show_ungrouped_only = committed_ungrouped_only;
        let committed_watch = mock.config().watch;
        let draft_ungrouped_only = !committed_ungrouped_only;
        let (bridge, task) = ready(&mock, true).await;
        mutate(
            &bridge,
            WatchMutation::Replace(vec![entry("600519"), entry("300750")]),
        )
        .await;
        mutate(
            &bridge,
            WatchMutation::SaveGroups {
                groups: vec![group("draft", &["300750"])],
                all_position: 1,
                ungrouped_only: draft_ungrouped_only,
            },
        )
        .await;
        let index = bridge.snapshot().settings.available_indexes[0].code.clone();
        set(&bridge, "appearance.opacity", json!(0.4)).await;
        tokio::time::sleep(Duration::from_millis(120)).await;
        set(&bridge, "appearance.opacity", json!(0.6)).await;
        mutate(&bridge, WatchMutation::SetIndexes(vec![index.clone()])).await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(
            saves(&mock),
            0,
            "new changes restart the short merge window"
        );
        let snapshot = wait_for(&bridge, |snapshot| {
            snapshot
                .settings
                .notice
                .as_ref()
                .is_some_and(|notice| !notice.is_error)
                && test_opacity(&mock) == 0.6
        })
        .await;
        assert_eq!(saves(&mock), 1);
        assert!(snapshot.visibility.settings);
        assert!(snapshot.settings.dirty);
        assert_eq!(snapshot.settings.watchlist.len(), 2);
        assert_eq!(members(&snapshot, "draft"), vec![entry("300750").code]);
        assert_eq!(
            setting(&snapshot, "watch.all_group_show_ungrouped_only"),
            json!(draft_ungrouped_only)
        );
        assert_eq!(setting(&snapshot, "watch.group_all_position"), json!(1));
        assert_eq!(mock.count(|call| matches!(call, Call::SaveWatch(_))), 0);
        {
            let disk = mock.0.disk.lock().unwrap();
            assert_eq!(disk.watchlist.stocks.len(), 1);
            assert!(disk.watchlist.groups.is_empty());
            assert_eq!(disk.config.watch, committed_watch);
            assert_eq!(disk.watchlist.group_all_position, 0);
            assert_eq!(disk.indexes[0].security.canonical(), index);
        }
        set(&bridge, "appearance.opacity", json!(0.7)).await;
        bridge.send_async(UiCommand::SaveSettings).await.unwrap();
        wait_for(&bridge, |_| test_opacity(&mock) == 0.7).await;
        assert_eq!(mock.count(|call| matches!(call, Call::SaveWatch(_))), 0);
        assert!(bridge.snapshot().visibility.settings);
        assert!(mock.0.disk.lock().unwrap().watchlist.groups.is_empty());
        bridge.send_async(UiCommand::CloseSettings).await.unwrap();
        wait_for(&bridge, |snapshot| !snapshot.visibility.settings).await;
        assert_eq!(mock.count(|call| matches!(call, Call::SaveWatch(_))), 0);
        assert_eq!(mock.config().watch, committed_watch);
        assert!(
            mock.calls()
                .iter()
                .filter_map(|call| match call {
                    Call::SaveConfig(config) => Some(config),
                    _ => None,
                })
                .all(|config| config.watch == committed_watch),
            "ordinary save candidates must exclude both manual group flags"
        );
        stop(bridge, task).await;
    }
}

#[tokio::test]
async fn autosave_merges_in_flight_edits_including_reverting_fields_and_indexes() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let first = mock.hold_save();
    let second = mock.hold_save();
    let index = bridge.snapshot().settings.available_indexes[0].code.clone();
    set(&bridge, "appearance.opacity", json!(0.4)).await;
    mutate(&bridge, WatchMutation::SetIndexes(vec![index])).await;
    wait_for(&bridge, |_| saves(&mock) == 1).await;
    assert!(bridge.snapshot().settings.notice.is_none());
    set(&bridge, "appearance.opacity", json!(0.5)).await;
    // Let an intermediate candidate enter the queue while the first write is held.
    tokio::time::sleep(Duration::from_millis(450)).await;
    set(&bridge, "appearance.opacity", json!(0.9)).await;
    set(&bridge, "appearance.simple_mode_enabled", json!(true)).await;
    mutate(&bridge, WatchMutation::SetIndexes(vec![])).await;
    tokio::time::sleep(Duration::from_millis(450)).await;
    assert_eq!(saves(&mock), 1, "writes must remain serial");
    first.send(Ok(())).unwrap();
    wait_for(&bridge, |_| saves(&mock) == 2).await;
    let snapshot = bridge.snapshot();
    assert_eq!(setting(&snapshot, "appearance.opacity"), json!(0.9));
    assert!(snapshot.settings.indexes.is_empty());
    second.send(Ok(())).unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        !snapshot.settings.dirty && mock.config().appearance.simple_mode_enabled
    })
    .await;
    assert_eq!(
        saves(&mock),
        2,
        "intermediate queued candidate was replaced"
    );
    assert_eq!(test_opacity(&mock), 0.9);
    assert!(mock.0.disk.lock().unwrap().indexes.is_empty());
    assert!(snapshot.visibility.settings);
    stop(bridge, task).await;
}

#[tokio::test]
async fn close_flushes_and_waits_for_new_edits_made_while_saving() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let first = mock.hold_save();
    let second = mock.hold_save();
    set(&bridge, "appearance.opacity", json!(0.4)).await;
    bridge.send_async(UiCommand::CloseSettings).await.unwrap();
    wait_for(&bridge, |_| saves(&mock) == 1).await;
    assert!(bridge.snapshot().visibility.settings);
    set(&bridge, "appearance.opacity", json!(0.6)).await;
    wait_for(&bridge, |snapshot| {
        setting(snapshot, "appearance.opacity") == json!(0.6)
    })
    .await;
    first.send(Ok(())).unwrap();
    wait_for(&bridge, |_| saves(&mock) == 2).await;
    assert!(bridge.snapshot().visibility.settings);
    second.send(Ok(())).unwrap();
    wait_for(&bridge, |snapshot| !snapshot.visibility.settings).await;
    assert_eq!(test_opacity(&mock), 0.6);
    stop(bridge, task).await;
}

#[tokio::test]
async fn failed_close_retains_draft_and_retry_succeeds_without_implicitly_closing() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let fail = mock.hold_save();
    set(&bridge, "appearance.opacity", json!(0.4)).await;
    bridge.send_async(UiCommand::CloseSettings).await.unwrap();
    wait_for(&bridge, |_| saves(&mock) == 1).await;
    fail.send(Err(ServiceError::new("disk full"))).unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot
            .settings
            .notice
            .as_ref()
            .is_some_and(|n| n.is_error)
    })
    .await;
    assert!(snapshot.visibility.settings);
    assert!(snapshot.settings.dirty);
    assert_eq!(setting(&snapshot, "appearance.opacity"), json!(0.4));
    assert_eq!(test_opacity(&mock), 0.9);
    assert!(
        snapshot.error.is_none(),
        "save failures use the settings notice"
    );
    let failed_sequence = snapshot.settings.notice.as_ref().unwrap().sequence;
    bridge.send_async(UiCommand::SaveSettings).await.unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot
            .settings
            .notice
            .as_ref()
            .is_some_and(|n| !n.is_error && n.sequence > failed_sequence)
    })
    .await;
    assert!(snapshot.visibility.settings);
    assert_eq!(test_opacity(&mock), 0.4);
    let count = saves(&mock);
    bridge.send_async(UiCommand::CloseSettings).await.unwrap();
    wait_for(&bridge, |snapshot| !snapshot.visibility.settings).await;
    assert_eq!(
        saves(&mock),
        count,
        "closing saved settings must be a no-op"
    );
    stop(bridge, task).await;
}

#[tokio::test]
async fn autosave_disk_failure_retains_draft_and_a_later_edit_retries_automatically() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let fail = mock.hold_save();
    set(&bridge, "appearance.opacity", json!(0.4)).await;
    wait_for(&bridge, |_| saves(&mock) == 1).await;
    fail.send(Err(ServiceError::new("write failed"))).unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot
            .settings
            .notice
            .as_ref()
            .is_some_and(|n| n.is_error)
    })
    .await;
    assert!(snapshot.settings.dirty);
    assert!(snapshot.visibility.settings);
    assert_eq!(setting(&snapshot, "appearance.opacity"), json!(0.4));
    assert_eq!(test_opacity(&mock), 0.9);
    let sequence = notice_sequence(&bridge);
    set(&bridge, "appearance.simple_mode_enabled", json!(true)).await;
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot
            .settings
            .notice
            .as_ref()
            .is_some_and(|n| !n.is_error && n.sequence > sequence)
    })
    .await;
    assert_eq!(saves(&mock), 2);
    assert_eq!(test_opacity(&mock), 0.4);
    assert!(mock.config().appearance.simple_mode_enabled);
    assert!(!snapshot.settings.dirty);
    stop(bridge, task).await;
}

#[tokio::test]
async fn incomplete_network_and_invalid_text_stay_editable_and_close_does_not_drop_them() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let original = mock.config();
    set(&bridge, "network.proxy_type", json!("socks5")).await;
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot
            .settings
            .notice
            .as_ref()
            .is_some_and(|n| n.is_error)
    })
    .await;
    assert_eq!(setting(&snapshot, "network.proxy_type"), json!("socks5"));
    assert_eq!(mock.config(), original);
    assert_eq!(saves(&mock), 0);
    let sequence = notice_sequence(&bridge);
    set(&bridge, "network.proxy_host", json!("127.0.0.1")).await;
    wait_for(&bridge, |snapshot| {
        snapshot
            .settings
            .notice
            .as_ref()
            .is_some_and(|n| n.is_error && n.sequence > sequence)
    })
    .await;
    set(&bridge, "network.proxy_port", json!("")).await;
    bridge.send_async(UiCommand::CloseSettings).await.unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        setting(snapshot, "network.proxy_port") == json!("")
    })
    .await;
    assert!(snapshot.visibility.settings);
    assert_eq!(mock.config(), original);
    set(&bridge, "network.proxy_port", json!("1080")).await;
    let snapshot = wait_for(&bridge, |snapshot| {
        !snapshot.settings.dirty && mock.config().network.proxy_port == 1080
    })
    .await;
    assert_eq!(mock.config().network.proxy_type, "socks5");
    assert_eq!(mock.config().network.proxy_host, "127.0.0.1");
    assert!(
        snapshot.visibility.settings,
        "failure cancels the prior close request"
    );
    assert!(!snapshot.settings.notice.as_ref().unwrap().is_error);
    stop(bridge, task).await;
}

#[tokio::test]
async fn notices_follow_real_success_repeat_identical_messages_and_ignore_geometry_and_noops() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let first = mock.hold_save();
    set(&bridge, "appearance.opacity", json!(0.4)).await;
    wait_for(&bridge, |_| saves(&mock) == 1).await;
    assert_eq!(test_opacity(&mock), 0.9);
    assert!(bridge.snapshot().settings.notice.is_none());
    first.send(Ok(())).unwrap();
    let snapshot = wait_for(&bridge, |snapshot| snapshot.settings.notice.is_some()).await;
    let notice = snapshot.settings.notice.as_ref().unwrap().clone();
    assert!(!notice.is_error);
    assert_eq!(test_opacity(&mock), 0.4);
    set(&bridge, "appearance.opacity", json!(0.5)).await;
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot
            .settings
            .notice
            .as_ref()
            .is_some_and(|n| n.sequence > notice.sequence)
    })
    .await;
    let repeated = snapshot.settings.notice.as_ref().unwrap();
    assert_eq!(repeated.message, notice.message);
    let sequence = repeated.sequence;
    bridge
        .send_async(UiCommand::SaveWindowRect {
            display: String::new(),
            window: WindowKind::Floating,
            rect: WindowRect {
                x: 500.,
                y: 100.,
                width: 600.,
                height: 250.,
            },
        })
        .await
        .unwrap();
    wait_for(&bridge, |_| mock.config().appearance.window_rect.x == 500).await;
    let count = saves(&mock);
    set(&bridge, "appearance.opacity", json!(0.5)).await;
    bridge.send_async(UiCommand::SaveSettings).await.unwrap();
    bridge.send_async(UiCommand::SaveWatchlist).await.unwrap();
    tokio::time::sleep(Duration::from_millis(450)).await;
    assert_eq!(notice_sequence(&bridge), sequence);
    assert_eq!(saves(&mock), count);
    assert_eq!(mock.count(|call| matches!(call, Call::SaveWatch(_))), 0);
    stop(bridge, task).await;
}

#[tokio::test]
async fn regional_watch_notice_waits_for_ini_success_and_ini_failure_can_be_retried() {
    let mock = Mock::new();
    let committed_watch = mock.config().watch;
    let draft_ungrouped_only = !committed_watch.all_group_show_ungrouped_only;
    let (bridge, task) = ready(&mock, true).await;
    let watch = mock.hold_watch_save();
    let ini = mock.hold_save();
    mutate(
        &bridge,
        WatchMutation::SaveGroups {
            groups: vec![group("group", &["600519"])],
            all_position: 1,
            ungrouped_only: draft_ungrouped_only,
        },
    )
    .await;
    bridge.send_async(UiCommand::SaveWatchlist).await.unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::SaveWatch(_))) == 1
    })
    .await;
    assert!(bridge.snapshot().settings.notice.is_none());
    watch.send(Ok(())).unwrap();
    wait_for(&bridge, |_| saves(&mock) == 1).await;
    assert!(
        bridge.snapshot().settings.notice.is_none(),
        "YAML success alone is not a completed regional save"
    );
    ini.send(Err(ServiceError::new("ini denied"))).unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot
            .settings
            .notice
            .as_ref()
            .is_some_and(|n| n.is_error)
    })
    .await;
    assert!(snapshot.settings.dirty);
    assert_eq!(
        setting(&snapshot, "watch.all_group_show_ungrouped_only"),
        json!(draft_ungrouped_only)
    );
    assert_eq!(mock.config().watch, committed_watch);
    let failed_sequence = notice_sequence(&bridge);
    let retry = mock.hold_save();
    bridge.send_async(UiCommand::SaveWatchlist).await.unwrap();
    wait_for(&bridge, |_| saves(&mock) == 2).await;
    assert_eq!(notice_sequence(&bridge), failed_sequence);
    retry.send(Ok(())).unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot
            .settings
            .notice
            .as_ref()
            .is_some_and(|n| !n.is_error && n.sequence > failed_sequence)
    })
    .await;
    assert!(snapshot.visibility.settings);
    assert!(!snapshot.settings.dirty);
    assert_eq!(mock.config().watch.group_all_position, 1);
    assert_eq!(
        mock.config().watch.all_group_show_ungrouped_only,
        draft_ungrouped_only
    );
    assert_eq!(mock.count(|call| matches!(call, Call::SaveWatch(_))), 1);
    stop(bridge, task).await;
}

#[tokio::test]
async fn regional_watch_failure_preserves_draft_and_reports_only_failure_until_retry() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let fail = mock.hold_watch_save();
    mutate(
        &bridge,
        WatchMutation::Replace(vec![entry("600519"), entry("300750")]),
    )
    .await;
    bridge.send_async(UiCommand::SaveWatchlist).await.unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::SaveWatch(_))) == 1
    })
    .await;
    fail.send(Err(ServiceError::new("watch denied"))).unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot
            .settings
            .notice
            .as_ref()
            .is_some_and(|n| n.is_error)
    })
    .await;
    assert_eq!(snapshot.settings.watchlist.len(), 2);
    assert_eq!(snapshot.rows.len(), 1);
    assert!(snapshot.visibility.settings);
    let sequence = notice_sequence(&bridge);
    bridge.send_async(UiCommand::SaveWatchlist).await.unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot
            .settings
            .notice
            .as_ref()
            .is_some_and(|n| !n.is_error && n.sequence > sequence)
    })
    .await;
    assert_eq!(snapshot.rows.len(), 2);
    assert!(!snapshot.settings.dirty);
    assert_eq!(saves(&mock), 0);
    stop(bridge, task).await;
}

#[tokio::test]
async fn group_flag_only_save_preserves_reversion_queued_while_first_write_is_in_flight() {
    let mock = Mock::new();
    let committed = mock.config().watch.all_group_show_ungrouped_only;
    let (bridge, task) = ready(&mock, true).await;
    let first = mock.hold_save();
    let second = mock.hold_save();
    mutate(
        &bridge,
        WatchMutation::SaveGroups {
            groups: vec![],
            all_position: 0,
            ungrouped_only: !committed,
        },
    )
    .await;
    bridge.send_async(UiCommand::SaveWatchlist).await.unwrap();
    wait_for(&bridge, |_| saves(&mock) == 1).await;
    mutate(
        &bridge,
        WatchMutation::SaveGroups {
            groups: vec![],
            all_position: 0,
            ungrouped_only: committed,
        },
    )
    .await;
    bridge.send_async(UiCommand::SaveWatchlist).await.unwrap();
    wait_for(&bridge, |snapshot| {
        setting(snapshot, "watch.all_group_show_ungrouped_only") == json!(committed)
    })
    .await;
    assert_eq!(saves(&mock), 1);
    first.send(Ok(())).unwrap();
    wait_for(&bridge, |snapshot| {
        saves(&mock) == 2
            && setting(snapshot, "watch.all_group_show_ungrouped_only") == json!(committed)
    })
    .await;
    assert_eq!(
        mock.config().watch.all_group_show_ungrouped_only,
        !committed
    );
    second.send(Ok(())).unwrap();
    wait_for(&bridge, |snapshot| {
        !snapshot.settings.dirty && mock.config().watch.all_group_show_ungrouped_only == committed
    })
    .await;
    assert_eq!(saves(&mock), 2);
    assert_eq!(mock.count(|call| matches!(call, Call::SaveWatch(_))), 0);
    stop(bridge, task).await;
}

#[tokio::test]
async fn close_waits_for_explicit_watch_and_group_saves_and_failure_leaves_settings_open() {
    for fail_watch in [true, false] {
        let mock = Mock::new();
        let committed = mock.config().watch.all_group_show_ungrouped_only;
        let (bridge, task) = ready(&mock, true).await;
        let watch = mock.hold_watch_save();
        let ini = (!fail_watch).then(|| mock.hold_save());
        mutate(
            &bridge,
            WatchMutation::Replace(vec![entry("600519"), entry("300750")]),
        )
        .await;
        mutate(
            &bridge,
            WatchMutation::SaveGroups {
                groups: vec![group("saved", &["600519"])],
                all_position: 1,
                ungrouped_only: !committed,
            },
        )
        .await;
        bridge.send_async(UiCommand::SaveWatchlist).await.unwrap();
        wait_for(&bridge, |_| {
            mock.count(|call| matches!(call, Call::SaveWatch(_))) == 1
        })
        .await;
        bridge.send_async(UiCommand::CloseSettings).await.unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(
            bridge.snapshot().visibility.settings,
            "close must wait for the explicit YAML save"
        );
        if fail_watch {
            watch
                .send(Err(ServiceError::new("watch close failed")))
                .unwrap();
        } else {
            watch.send(Ok(())).unwrap();
            wait_for(&bridge, |_| saves(&mock) == 1).await;
            assert!(
                bridge.snapshot().visibility.settings,
                "close must also wait for the regional INI write"
            );
            ini.unwrap()
                .send(Err(ServiceError::new("ini close failed")))
                .unwrap();
        }
        let snapshot = wait_for(&bridge, |snapshot| {
            snapshot
                .settings
                .notice
                .as_ref()
                .is_some_and(|n| n.is_error)
        })
        .await;
        assert!(snapshot.visibility.settings);
        assert!(snapshot.settings.dirty);
        assert_eq!(snapshot.settings.watchlist.len(), 2);
        let writes = saves(&mock);
        let retry = mock.hold_save();
        bridge.send_async(UiCommand::SaveWatchlist).await.unwrap();
        bridge.send_async(UiCommand::CloseSettings).await.unwrap();
        wait_for(&bridge, |_| saves(&mock) == writes + 1).await;
        assert!(bridge.snapshot().visibility.settings);
        retry.send(Ok(())).unwrap();
        wait_for(&bridge, |snapshot| !snapshot.visibility.settings).await;
        assert_eq!(mock.0.disk.lock().unwrap().watchlist.stocks.len(), 2);
        assert_eq!(
            mock.config().watch.all_group_show_ungrouped_only,
            !committed
        );
        stop(bridge, task).await;
    }
}

#[tokio::test]
async fn failed_config_write_rebases_existing_successor_without_losing_earlier_draft_edits() {
    let mock = Mock::new();
    let committed_watch = mock.config().watch;
    let (bridge, task) = ready(&mock, true).await;
    let first = mock.hold_save();
    let second = mock.hold_save();
    mutate(
        &bridge,
        WatchMutation::Replace(vec![entry("600519"), entry("300750")]),
    )
    .await;
    mutate(
        &bridge,
        WatchMutation::SaveGroups {
            groups: vec![group("manual", &["300750"])],
            all_position: 1,
            ungrouped_only: !committed_watch.all_group_show_ungrouped_only,
        },
    )
    .await;
    set(&bridge, "appearance.opacity", json!(0.4)).await;
    bridge.send_async(UiCommand::SaveSettings).await.unwrap();
    wait_for(&bridge, |_| saves(&mock) == 1).await;
    set(&bridge, "appearance.simple_mode_enabled", json!(true)).await;
    bridge.send_async(UiCommand::SaveSettings).await.unwrap();
    wait_for(&bridge, |snapshot| {
        setting(snapshot, "appearance.simple_mode_enabled") == json!(true)
    })
    .await;
    first
        .send(Err(ServiceError::new("first config failed")))
        .unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        saves(&mock) == 2
            && snapshot
                .settings
                .notice
                .as_ref()
                .is_some_and(|n| n.is_error)
    })
    .await;
    assert_eq!(setting(&snapshot, "appearance.opacity"), json!(0.4));
    assert_eq!(test_opacity(&mock), 0.9);
    let failed_sequence = snapshot.settings.notice.as_ref().unwrap().sequence;
    second.send(Ok(())).unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot
            .settings
            .notice
            .as_ref()
            .is_some_and(|n| !n.is_error && n.sequence > failed_sequence)
    })
    .await;
    assert_eq!(test_opacity(&mock), 0.4);
    assert!(mock.config().appearance.simple_mode_enabled);
    assert_eq!(mock.config().watch, committed_watch);
    assert_eq!(snapshot.settings.watchlist.len(), 2);
    assert_eq!(members(&snapshot, "manual"), vec![entry("300750").code]);
    assert_eq!(mock.count(|call| matches!(call, Call::SaveWatch(_))), 0);
    assert_eq!(saves(&mock), 2);
    stop(bridge, task).await;
}

#[tokio::test]
async fn failed_watch_write_rebases_existing_successor_without_dropping_earlier_added_members() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let first = mock.hold_watch_save();
    let second = mock.hold_watch_save();
    mutate(
        &bridge,
        WatchMutation::Replace(vec![entry("600519"), entry("000001")]),
    )
    .await;
    bridge.send_async(UiCommand::SaveWatchlist).await.unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::SaveWatch(_))) == 1
    })
    .await;
    mutate(
        &bridge,
        WatchMutation::Replace(vec![entry("600519"), entry("000001"), entry("300750")]),
    )
    .await;
    bridge.send_async(UiCommand::SaveWatchlist).await.unwrap();
    wait_for(&bridge, |snapshot| snapshot.settings.watchlist.len() == 3).await;
    first
        .send(Err(ServiceError::new("first watch failed")))
        .unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        mock.count(|call| matches!(call, Call::SaveWatch(_))) == 2
            && snapshot
                .settings
                .notice
                .as_ref()
                .is_some_and(|n| n.is_error)
    })
    .await;
    assert_eq!(snapshot.settings.watchlist.len(), 3);
    assert_eq!(mock.0.disk.lock().unwrap().watchlist.stocks.len(), 1);
    let failed_sequence = snapshot.settings.notice.as_ref().unwrap().sequence;
    second.send(Ok(())).unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        !snapshot.settings.dirty
            && snapshot
                .settings
                .notice
                .as_ref()
                .is_some_and(|n| !n.is_error && n.sequence > failed_sequence)
    })
    .await;
    let expected: Vec<_> = ["600519", "000001", "300750"]
        .iter()
        .map(|code| entry(code).code)
        .collect();
    assert_eq!(
        snapshot
            .settings
            .watchlist
            .iter()
            .map(|item| item.code.clone())
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(
        mock.0
            .disk
            .lock()
            .unwrap()
            .watchlist
            .stocks
            .iter()
            .map(|item| item.security.canonical())
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(mock.count(|call| matches!(call, Call::SaveWatch(_))), 2);
    stop(bridge, task).await;
}

#[tokio::test]
async fn bulk_group_members_are_atomic_ordered_and_remain_manual() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let stocks: Vec<_> = (0..300)
        .map(|index| entry(&format!("{:06}", 600000 + index)))
        .collect();
    let codes: Vec<_> = stocks.iter().map(|stock| stock.code.clone()).collect();
    mutate(&bridge, WatchMutation::Replace(stocks)).await;
    mutate(
        &bridge,
        WatchMutation::SaveGroups {
            groups: vec![
                GroupView {
                    name: "A".into(),
                    codes: codes[..1].to_vec(),
                    is_all: false,
                },
                GroupView {
                    name: "B".into(),
                    codes: codes[..1].to_vec(),
                    is_all: false,
                },
            ],
            all_position: 0,
            ungrouped_only: true,
        },
    )
    .await;
    let mut added = codes[1..].to_vec();
    added.extend_from_slice(&codes[..2]);
    mutate(
        &bridge,
        WatchMutation::SetGroupMembers {
            group: "A".into(),
            codes: added,
            checked: true,
        },
    )
    .await;
    let snapshot = wait_for(&bridge, |snapshot| members(snapshot, "A") == codes).await;
    assert_eq!(members(&snapshot, "B"), codes[..1]);
    assert_eq!(
        snapshot
            .settings
            .watchlist
            .iter()
            .map(|stock| stock.code.clone())
            .collect::<Vec<_>>(),
        codes
    );
    assert_eq!(mock.count(|call| matches!(call, Call::SaveWatch(_))), 0);

    let removed: Vec<_> = codes.iter().step_by(2).cloned().collect();
    let expected: Vec<_> = codes.iter().skip(1).step_by(2).cloned().collect();
    mutate(
        &bridge,
        WatchMutation::SetGroupMembers {
            group: "A".into(),
            codes: removed,
            checked: false,
        },
    )
    .await;
    wait_for(&bridge, |snapshot| members(snapshot, "A") == expected).await;
    mutate(
        &bridge,
        WatchMutation::SetGroupMembers {
            group: "A".into(),
            codes: vec![codes[0].clone(), "not-a-security".into()],
            checked: true,
        },
    )
    .await;
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot
            .settings
            .notice
            .as_ref()
            .is_some_and(|notice| notice.is_error)
    })
    .await;
    assert_eq!(members(&snapshot, "A"), expected);
    assert_eq!(members(&snapshot, "B"), codes[..1]);
    mutate(
        &bridge,
        WatchMutation::SetGroupMembers {
            group: "所有".into(),
            codes: codes[..1].to_vec(),
            checked: false,
        },
    )
    .await;
    let snapshot =
        wait_for(&bridge, |snapshot| {
            snapshot.settings.notice.as_ref().is_some_and(|notice| {
                notice.is_error && notice.message.contains("不能编辑所有分组")
            })
        })
        .await;
    assert_eq!(members(&snapshot, "A"), expected);
    bridge.send_async(UiCommand::SaveWatchlist).await.unwrap();
    wait_for(&bridge, |snapshot| !snapshot.settings.dirty).await;
    let saved = mock.0.disk.lock().unwrap().watchlist.clone();
    assert_eq!(
        saved.groups[0]
            .stock_codes
            .iter()
            .map(SecurityId::canonical)
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(saved.stocks.len(), 300);
    assert_eq!(mock.count(|call| matches!(call, Call::SaveWatch(_))), 1);
    stop(bridge, task).await;
}

#[tokio::test]
async fn watchlist_cost_edits_notice_that_explicit_save_is_required() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    mutate(
        &bridge,
        WatchMutation::SetCost {
            code: "600519".into(),
            cost: Some(123.45),
        },
    )
    .await;
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot
            .settings
            .notice
            .as_ref()
            .is_some_and(|notice| notice.message.contains("保存自选"))
    })
    .await;
    let notice = snapshot.settings.notice.as_ref().unwrap();
    assert!(!notice.is_error);
    assert_eq!(notice.message, "价格修改尚未保存，请点击“保存自选”保存。");
    assert_eq!(mock.count(|call| matches!(call, Call::SaveWatch(_))), 0);
    stop(bridge, task).await;
}

#[tokio::test]
async fn incremental_members_apply_to_latest_draft_keep_candidate_order_and_allow_shared_members() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let codes = ["600519", "000001", "300750"];
    mutate(
        &bridge,
        WatchMutation::Replace(codes.iter().map(|code| entry(code)).collect()),
    )
    .await;
    mutate(
        &bridge,
        WatchMutation::SaveGroups {
            groups: vec![group("A", &["600519"]), group("B", &["600519"])],
            all_position: 0,
            ungrouped_only: false,
        },
    )
    .await;
    for (name, code, checked) in [
        ("A", "000001", true),
        ("A", "300750", true),
        ("A", "000001", true),
        ("B", "000001", true),
        ("A", "600519", false),
        ("A", "600519", true),
    ] {
        mutate(
            &bridge,
            WatchMutation::SetGroupMember {
                group: name.into(),
                code: code.into(),
                checked,
            },
        )
        .await;
    }
    mutate(
        &bridge,
        WatchMutation::MoveGroupMember {
            group: "A".into(),
            code: "600519".into(),
            delta: -2,
        },
    )
    .await;
    mutate(
        &bridge,
        WatchMutation::MoveGroupMember {
            group: "A".into(),
            code: "000001".into(),
            delta: i32::MAX,
        },
    )
    .await;
    mutate(
        &bridge,
        WatchMutation::MoveGroupMember {
            group: "A".into(),
            code: "600519".into(),
            delta: i32::MAX,
        },
    )
    .await;
    mutate(
        &bridge,
        WatchMutation::MoveGroupMember {
            group: "A".into(),
            code: "600519".into(),
            delta: i32::MIN,
        },
    )
    .await;
    let expected: Vec<_> = ["600519", "300750", "000001"]
        .iter()
        .map(|code| entry(code).code)
        .collect();
    let snapshot = wait_for(&bridge, |snapshot| members(snapshot, "A") == expected).await;
    assert_eq!(
        members(&snapshot, "B"),
        vec![entry("600519").code, entry("000001").code]
    );
    assert_eq!(
        snapshot
            .settings
            .watchlist
            .iter()
            .map(|item| item.code.clone())
            .collect::<Vec<_>>(),
        codes
            .iter()
            .map(|code| entry(code).code)
            .collect::<Vec<_>>()
    );
    assert_eq!(mock.count(|call| matches!(call, Call::SaveWatch(_))), 0);
    // Persist one candidate, then reverse a group edit while that write is held.
    bridge.send_async(UiCommand::SaveWatchlist).await.unwrap();
    wait_for(&bridge, |snapshot| !snapshot.settings.dirty).await;
    let held = mock.hold_watch_save();
    mutate(
        &bridge,
        WatchMutation::SetGroupMember {
            group: "A".into(),
            code: "300750".into(),
            checked: false,
        },
    )
    .await;
    bridge.send_async(UiCommand::SaveWatchlist).await.unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::SaveWatch(_))) == 2
    })
    .await;
    mutate(
        &bridge,
        WatchMutation::SetGroupMember {
            group: "A".into(),
            code: "300750".into(),
            checked: true,
        },
    )
    .await;
    mutate(
        &bridge,
        WatchMutation::MoveGroupMember {
            group: "A".into(),
            code: "300750".into(),
            delta: -1,
        },
    )
    .await;
    bridge.send_async(UiCommand::SaveWatchlist).await.unwrap();
    held.send(Ok(())).unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        !snapshot.settings.dirty && mock.count(|call| matches!(call, Call::SaveWatch(_))) == 3
    })
    .await;
    assert_eq!(members(&snapshot, "A"), expected);
    assert_eq!(
        members(&snapshot, "B"),
        vec![entry("600519").code, entry("000001").code]
    );
    for name in ["所有", "All"] {
        let sequence = notice_sequence(&bridge);
        mutate(
            &bridge,
            WatchMutation::SetGroupMember {
                group: name.into(),
                code: "600519".into(),
                checked: true,
            },
        )
        .await;
        wait_for(&bridge, |snapshot| {
            snapshot
                .settings
                .notice
                .as_ref()
                .is_some_and(|n| n.is_error && n.sequence > sequence)
        })
        .await;
        let sequence = notice_sequence(&bridge);
        mutate(
            &bridge,
            WatchMutation::MoveGroupMember {
                group: name.into(),
                code: "600519".into(),
                delta: -1,
            },
        )
        .await;
        wait_for(&bridge, |snapshot| {
            snapshot
                .settings
                .notice
                .as_ref()
                .is_some_and(|n| n.is_error && n.sequence > sequence)
        })
        .await;
    }
    assert_eq!(members(&bridge.snapshot(), "A"), expected);
    stop(bridge, task).await;
}

fn fixed_market_snapshot(price: f64) -> MarketView {
    // 与服务现有 TDX 固定请求一致；快照独立于用户的 indexes/watchlist。
    let codes = [
        "tdx:main:1:000001",
        "tdx:main:0:399001",
        "tdx:main:0:399006",
        "tdx:main:1:000680",
        "tdx:ex:27:HSI",
        "tdx:ex:27:HZ5017",
        "tdx:ex:10:USDCNH",
        "tdx:ex:12:A_IXIC",
        "tdx:ex:74:DJIA",
        "tdx:main:1:880003",
        "tdx:ex:30:AUL8",
        "tdx:ex:12:CNY0",
        "tdx:ex:17:BZ00W",
    ];
    MarketView {
        indexes: codes
            .into_iter()
            .map(|code| QuoteRow {
                code: code.into(),
                name: format!("market {code}"),
                is_index: true,
                cells: vec![Cell {
                    value: Some(price),
                    text: price.to_string(),
                    ..Cell::default()
                }],
                ..QuoteRow::default()
            })
            .collect(),
        ..MarketView::default()
    }
}

#[tokio::test]
async fn fixed_market_indexes_survive_publish_polling_and_reload_without_changing_user_lists() {
    for empty_user_lists in [true, false] {
        let mock = Mock::new();
        {
            let mut disk = mock.0.disk.lock().unwrap();
            disk.config.refresh.debug_ignore_trading_time = true;
            disk.config.refresh.poll_ms = 500;
            if empty_user_lists {
                disk.watchlist = Watchlist::new(vec![], vec![]);
            } else {
                disk.indexes = vec![WatchItem::new(
                    SecurityId::parse("tdx:main:1:000300").unwrap(),
                    "my index alias",
                )];
                disk.watchlist.stocks[0].cost = Some(8.0);
            }
        }
        let original = mock.0.disk.lock().unwrap().clone();
        let expected_items: Vec<_> = original
            .indexes
            .iter()
            .chain(&original.watchlist.stocks)
            .cloned()
            .collect();
        let first_quote = mock.hold_quotes();
        let next_quote = mock.hold_quotes();
        let _pending_quote = mock.hold_quotes();
        let first_market = mock.hold_market();
        let next_market = mock.hold_market();
        let last_market = mock.hold_market();
        let (bridge, task) = ready(&mock, true).await;
        wait_for(&bridge, |_| {
            mock.count(|call| matches!(call, Call::Quotes)) == 1
        })
        .await;
        bridge
            .send_async(UiCommand::SetWindowVisible {
                window: WindowKind::Market,
                visible: true,
            })
            .await
            .unwrap();
        wait_for(&bridge, |_| {
            mock.count(|call| matches!(call, Call::Market)) == 1
        })
        .await;
        // 市场快照可以先于报价完成；后续发布不能用用户指数覆盖它。
        let first = fixed_market_snapshot(100.0);
        first_market.send(Ok(first.clone())).unwrap();
        let published = wait_for(&bridge, |snapshot| snapshot.market.indexes.len() == 13).await;
        bridge
            .send_async(UiCommand::SelectGroup("所有".into()))
            .await
            .unwrap();
        let republished =
            wait_for(&bridge, |snapshot| snapshot.revision > published.revision).await;
        assert_eq!(
            serde_json::to_value(&republished.market.indexes).unwrap(),
            serde_json::to_value(&first.indexes).unwrap()
        );

        let quote_batch = |price| QuoteBatch {
            // 固定指数 patch 不要求进入 runtime 的普通自选 map。
            patches: expected_items
                .iter()
                .map(|item| item.security.clone())
                .chain(
                    first
                        .indexes
                        .iter()
                        .map(|row| SecurityId::parse(&row.code).unwrap()),
                )
                .map(|security| QuotePatch::price_only(security, Some(price)))
                .collect(),
            ..QuoteBatch::default()
        };
        first_quote.send(Ok(quote_batch(101.0))).unwrap();
        wait_for(&bridge, |_| {
            mock.count(|call| matches!(call, Call::Market)) == 2
        })
        .await;
        next_market.send(Ok(fixed_market_snapshot(101.0))).unwrap();
        wait_for(&bridge, |snapshot| {
            snapshot
                .market
                .indexes
                .first()
                .is_some_and(|row| row.cells[0].value == Some(101.0))
        })
        .await;
        // 不发送 Refresh，验证空用户列表也会继续轮询报价并重读市场快照。
        wait_for(&bridge, |_| {
            mock.count(|call| matches!(call, Call::Quotes)) == 2
        })
        .await;
        next_quote.send(Ok(quote_batch(102.0))).unwrap();
        wait_for(&bridge, |_| {
            mock.count(|call| matches!(call, Call::Market)) == 3
        })
        .await;
        let latest = fixed_market_snapshot(102.0);
        last_market.send(Ok(latest.clone())).unwrap();
        wait_for(&bridge, |snapshot| {
            snapshot
                .market
                .indexes
                .first()
                .is_some_and(|row| row.cells[0].value == Some(102.0))
        })
        .await;

        // 离线重新加载触发 refresh_quote_items，且不会再产生网络请求覆盖快照。
        bridge.send_async(UiCommand::WorkOffline).await.unwrap();
        wait_for(&bridge, |snapshot| {
            matches!(snapshot.startup, StartupState::Offline)
        })
        .await;
        bridge.send_async(UiCommand::Reload).await.unwrap();
        let reloaded = wait_for(&bridge, |snapshot| {
            mock.count(|call| matches!(call, Call::Load)) == 2
                && matches!(snapshot.startup, StartupState::Offline)
        })
        .await;
        assert_eq!(
            serde_json::to_value(&reloaded.market.indexes).unwrap(),
            serde_json::to_value(&latest.indexes).unwrap()
        );
        assert_eq!(reloaded.rows.len(), expected_items.len());
        for (row, item) in reloaded.rows.iter().zip(&expected_items) {
            assert_eq!(row.code, item.security.canonical());
            assert_eq!(row.name, item.name);
            assert_eq!(row.cells[2].value, Some(102.0));
        }
        assert_eq!(reloaded.settings.indexes.len(), original.indexes.len());
        assert_eq!(
            reloaded.settings.watchlist.len(),
            original.watchlist.stocks.len()
        );
        if !empty_user_lists {
            assert_eq!(reloaded.settings.indexes[0].name, "my index alias");
            assert_eq!(reloaded.settings.watchlist[0].cost, Some(8.0));
        }
        for items in mock.0.quote_items.lock().unwrap().iter() {
            assert_eq!(items, &expected_items);
        }
        assert_eq!(saves(&mock), 0);
        assert_eq!(mock.count(|call| matches!(call, Call::SaveWatch(_))), 0);
        {
            let disk = mock.0.disk.lock().unwrap();
            assert_eq!(disk.config, original.config);
            assert_eq!(disk.indexes, original.indexes);
            assert_eq!(disk.watchlist, original.watchlist);
        }
        stop(bridge, task).await;
    }
}

#[tokio::test]
async fn quote_completion_during_market_request_reads_a_followup_snapshot() {
    let mock = Mock::new();
    let quote = mock.hold_quotes();
    let first_market = mock.hold_market();
    let next_market = mock.hold_market();
    let (bridge, task) = ready(&mock, false).await;
    bridge
        .send_async(UiCommand::SetWindowVisible {
            window: WindowKind::Market,
            visible: true,
        })
        .await
        .unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::Market)) == 1
    })
    .await;
    // 用状态水印确认报价事件已消费，再让先前读取的旧市场快照返回。
    quote
        .send(Ok(QuoteBatch {
            errors: vec!["fixed quote cache updated".into()],
            ..QuoteBatch::default()
        }))
        .unwrap();
    wait_for(&bridge, |snapshot| {
        snapshot.status == "fixed quote cache updated"
    })
    .await;
    assert_eq!(mock.count(|call| matches!(call, Call::Market)), 1);
    first_market.send(Ok(fixed_market_snapshot(100.0))).unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::Market)) == 2
    })
    .await;
    let latest = fixed_market_snapshot(101.0);
    next_market.send(Ok(latest.clone())).unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        !snapshot.market.loading
            && snapshot
                .market
                .indexes
                .first()
                .is_some_and(|row| row.cells[0].value == Some(101.0))
    })
    .await;
    assert_eq!(
        serde_json::to_value(&snapshot.market.indexes).unwrap(),
        serde_json::to_value(&latest.indexes).unwrap()
    );
    stop(bridge, task).await;
}

#[tokio::test]
async fn market_loading_results_keep_polling_until_complete_without_manual_refresh() {
    let mock = Mock::new();
    let (first_sender, first_receiver) = oneshot::channel();
    let (last_sender, last_receiver) = oneshot::channel();
    mock.0
        .markets
        .lock()
        .unwrap()
        .extend([first_receiver, last_receiver]);
    let (bridge, task) = ready(&mock, false).await;
    bridge
        .send_async(UiCommand::SetWindowVisible {
            window: WindowKind::Market,
            visible: true,
        })
        .await
        .unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::Market)) == 1
    })
    .await;
    first_sender
        .send(Ok(MarketView {
            loading: true,
            ..MarketView::default()
        }))
        .unwrap();
    wait_for(&bridge, |snapshot| {
        snapshot.market.loading && mock.count(|call| matches!(call, Call::Market)) >= 2
    })
    .await;
    last_sender
        .send(Ok(MarketView {
            summary: MarketSummary {
                turnover: Some(1.2e12),
                ..MarketSummary::default()
            },
            loading: false,
            ..MarketView::default()
        }))
        .unwrap();
    wait_for(&bridge, |snapshot| {
        !snapshot.market.loading && snapshot.market.summary.turnover == Some(1.2e12)
    })
    .await;
    stop(bridge, task).await;
}

#[tokio::test]
async fn reset_position_publishes_explicit_relocation_and_resets_market_rectangle() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, false).await;
    let previous = bridge.snapshot().position_reset_revision;
    bridge.send_async(UiCommand::ResetPosition).await.unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot.position_reset_revision != previous
            && snapshot
                .floating_rect
                .is_some_and(|rect| rect.x == 120. && rect.y == 120.)
    })
    .await;
    assert!(snapshot.visibility.floating);
    wait_for(&bridge, |_| {
        mock.config().appearance.market_breadth_window_rect.width == 0
    })
    .await;
    stop(bridge, task).await;
}

fn entry(code: &str) -> WatchEntry {
    WatchEntry {
        code: SecurityId::parse(code).unwrap().canonical(),
        name: code.into(),
        cost: None,
    }
}

#[tokio::test]
async fn geometry_autosave_keeps_settings_draft_and_does_not_reconfigure() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let configured = mock.count(|call| matches!(call, Call::Configure(_)));
    bridge
        .send_async(UiCommand::SetSetting {
            key: "network.proxy_port".into(),
            value: json!(""),
        })
        .await
        .unwrap();
    bridge
        .send_async(UiCommand::SaveWindowRect {
            display: String::new(),
            window: WindowKind::Floating,
            rect: WindowRect {
                x: 333.0,
                y: 222.0,
                width: 650.0,
                height: 250.0,
            },
        })
        .await
        .unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot.floating_rect.is_some_and(|rect| rect.x == 333.0)
            && mock.count(|call| matches!(call, Call::SaveConfig(_))) == 1
    })
    .await;
    assert!(snapshot.visibility.settings);
    assert_eq!(setting(&snapshot, "network.proxy_port"), json!(""));
    assert_eq!(
        mock.config().network.proxy_port,
        Config::default().network.proxy_port
    );
    assert_eq!(
        mock.count(|call| matches!(call, Call::Configure(_))),
        configured
    );
    stop(bridge, task).await;
}

#[tokio::test]
async fn geometry_save_queue_serializes_and_keeps_latest_rectangle() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let first = mock.hold_save();
    bridge
        .send_async(UiCommand::SaveWindowRect {
            display: String::new(),
            window: WindowKind::Floating,
            rect: WindowRect {
                x: 200.0,
                y: 100.0,
                width: 600.0,
                height: 220.0,
            },
        })
        .await
        .unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::SaveConfig(_))) == 1
    })
    .await;
    for x in [300.0, 400.0] {
        bridge
            .send_async(UiCommand::SaveWindowRect {
                display: String::new(),
                window: WindowKind::Floating,
                rect: WindowRect {
                    x,
                    y: 100.0,
                    width: 600.0,
                    height: 220.0,
                },
            })
            .await
            .unwrap();
    }
    first.send(Ok(())).unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::SaveConfig(_))) == 2
            && mock.config().appearance.window_rect.x == 400
    })
    .await;
    let saved: Vec<_> = mock
        .calls()
        .into_iter()
        .filter_map(|call| {
            if let Call::SaveConfig(config) = call {
                Some(config.appearance.window_rect.x)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(saved, vec![200, 400]);
    assert!(bridge.snapshot().visibility.settings);
    stop(bridge, task).await;
}

#[tokio::test]
async fn geometry_burst_debounces_and_batches_latest_rectangles_per_window() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    for (window, x) in [
        (WindowKind::Floating, 100.0),
        (WindowKind::Market, 200.0),
        (WindowKind::Floating, 300.0),
        (WindowKind::Chart, 400.0),
        (WindowKind::Market, 500.0),
        (WindowKind::Floating, 600.0),
    ] {
        bridge
            .send_async(UiCommand::SaveWindowRect {
                display: String::new(),
                window,
                rect: WindowRect {
                    x,
                    y: 100.0,
                    width: 600.0,
                    height: 220.0,
                },
            })
            .await
            .unwrap();
    }
    wait_for(&bridge, |snapshot| {
        snapshot.floating_rect.is_some_and(|rect| rect.x == 600.0)
            && snapshot.market_rect.is_some_and(|rect| rect.x == 500.0)
            && snapshot.chart_rect.is_some_and(|rect| rect.x == 400.0)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(mock.count(|call| matches!(call, Call::SaveConfig(_))), 0);
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::SaveConfig(_))) == 1
    })
    .await;
    let saved = mock
        .calls()
        .into_iter()
        .find_map(|call| match call {
            Call::SaveConfig(config) => Some(config),
            _ => None,
        })
        .unwrap();
    assert_eq!(saved.appearance.window_rect.x, 600);
    assert_eq!(saved.appearance.market_breadth_window_rect.x, 500);
    assert_eq!(saved.appearance.chart_window_rect.x, 400);
    stop(bridge, task).await;
}

#[tokio::test]
async fn reset_position_batches_default_geometries_into_one_save() {
    let mock = Mock::new();
    {
        let mut disk = mock.0.disk.lock().unwrap();
        disk.config.appearance.window_rect = mystocks_domain::Rect::new(300, 250, 800, 300);
        disk.config.appearance.market_breadth_window_rect =
            mystocks_domain::Rect::new(400, 350, 900, 600);
    }
    let (bridge, task) = ready(&mock, true).await;
    bridge.send_async(UiCommand::ResetPosition).await.unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::SaveConfig(_))) == 1
    })
    .await;
    let saved = mock
        .calls()
        .into_iter()
        .find_map(|call| match call {
            Call::SaveConfig(config) => Some(config),
            _ => None,
        })
        .unwrap();
    assert_eq!(saved.appearance.window_rect.x, 120);
    assert_eq!(saved.appearance.window_rect.y, 120);
    assert_eq!(saved.appearance.window_rect.width, 760);
    assert_eq!(saved.appearance.window_rect.height, 280);
    assert_eq!(saved.appearance.market_breadth_window_rect.width, 0);
    assert_eq!(saved.appearance.market_breadth_window_rect.height, 0);
    stop(bridge, task).await;
}

#[tokio::test]
async fn quit_flushes_pending_window_geometry_before_shutdown() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let held = mock.hold_save();
    bridge
        .send_async(UiCommand::SaveWindowRect {
            display: String::new(),
            window: WindowKind::Floating,
            rect: WindowRect {
                x: 777.0,
                y: 222.0,
                width: 600.0,
                height: 220.0,
            },
        })
        .await
        .unwrap();
    bridge.send_async(UiCommand::Quit).await.unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::SaveConfig(_))) == 1
    })
    .await;
    assert!(
        !task.is_finished(),
        "quit must wait for an in-flight config save"
    );
    held.send(Ok(())).unwrap();
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(mock.config().appearance.window_rect.x, 777);
    assert_eq!(mock.count(|call| matches!(call, Call::SaveConfig(_))), 1);
}

#[tokio::test]
async fn chart_geometry_queue_is_silent_isolates_draft_and_survives_reopen_and_restart() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let configured = mock.count(|call| matches!(call, Call::Configure(_)));
    // Invalid ordinary input prevents its autosave while geometry is persisted.
    set(&bridge, "network.proxy_port", json!("")).await;
    wait_for(&bridge, |snapshot| {
        setting(snapshot, "network.proxy_port") == json!("")
    })
    .await;
    let notice = notice_sequence(&bridge);
    let first = mock.hold_save();
    let original = mock.config().appearance;
    let rect = WindowRect {
        x: -320.,
        y: 240.,
        width: 945.,
        height: 684.,
    };
    bridge
        .send_async(UiCommand::SaveWindowRect {
            display: String::new(),
            window: WindowKind::Chart,
            rect: WindowRect { x: 200., ..rect },
        })
        .await
        .unwrap();
    wait_for(&bridge, |_| saves(&mock) == 1).await;
    for x in [300., rect.x] {
        bridge
            .send_async(UiCommand::SaveWindowRect {
                display: String::new(),
                window: WindowKind::Chart,
                rect: WindowRect { x, ..rect },
            })
            .await
            .unwrap();
    }
    wait_for(&bridge, |snapshot| snapshot.chart_rect == Some(rect)).await;
    first.send(Ok(())).unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        mock.config().appearance.chart_window_rect.x == -320 && snapshot.chart_rect == Some(rect)
    })
    .await;
    let saved: Vec<_> = mock
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            Call::SaveConfig(config) => Some(config.appearance.chart_window_rect.x),
            _ => None,
        })
        .collect();
    assert_eq!(saved, [200, -320]);
    assert_eq!(setting(&snapshot, "network.proxy_port"), json!(""));
    assert_eq!(
        mock.config().network.proxy_port,
        Config::default().network.proxy_port
    );
    assert_eq!(mock.config().appearance.window_rect, original.window_rect);
    assert_eq!(
        mock.config().appearance.market_breadth_window_rect,
        original.market_breadth_window_rect
    );
    assert_eq!(notice_sequence(&bridge), notice);
    assert_eq!(
        mock.count(|call| matches!(call, Call::Configure(_))),
        configured
    );
    for period in [
        ChartPeriod::Timeline,
        ChartPeriod::Day,
        ChartPeriod::Week,
        ChartPeriod::Month,
    ] {
        bridge
            .send_async(UiCommand::OpenChart {
                code: entry("600519").code,
                name: "Moutai".into(),
                period,
                hover: false,
            })
            .await
            .unwrap();
        let snapshot = wait_for(&bridge, |snapshot| {
            snapshot.visibility.chart && snapshot.chart.period == period
        })
        .await;
        assert_eq!(snapshot.chart_rect, Some(rect));
        bridge
            .send_async(UiCommand::CloseChart { hover: false })
            .await
            .unwrap();
        wait_for(&bridge, |snapshot| !snapshot.visibility.chart).await;
    }
    stop(bridge, task).await;
    let (bridge, task) = ready(&mock, false).await;
    assert_eq!(bridge.snapshot().chart_rect, Some(rect));
    stop(bridge, task).await;
}

#[tokio::test]
async fn inflight_and_queued_settings_preserve_new_chart_geometry_and_draft() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let configured = mock.count(|call| matches!(call, Call::Configure(_)));
    let settings_save = mock.hold_save();
    let geometry_save = mock.hold_save();
    set(&bridge, "appearance.opacity", json!(0.45)).await;
    bridge.send_async(UiCommand::SaveSettings).await.unwrap();
    wait_for(&bridge, |_| saves(&mock) == 1).await;
    let rect = WindowRect {
        x: 380.,
        y: 260.,
        width: 972.,
        height: 704.,
    };
    bridge
        .send_async(UiCommand::SaveWindowRect {
            display: String::new(),
            window: WindowKind::Chart,
            rect,
        })
        .await
        .unwrap();
    set(&bridge, "appearance.opacity", json!(0.55)).await;
    bridge.send_async(UiCommand::SaveSettings).await.unwrap();
    wait_for(&bridge, |snapshot| {
        snapshot.chart_rect == Some(rect) && setting(snapshot, "appearance.opacity") == json!(0.55)
    })
    .await;
    let initial_notice = notice_sequence(&bridge);
    settings_save.send(Ok(())).unwrap();
    // The old settings write has committed, but the geometry write is still held.
    let snapshot = wait_for(&bridge, |_| {
        saves(&mock) == 2 && notice_sequence(&bridge) > initial_notice
    })
    .await;
    assert_eq!(snapshot.chart_rect, Some(rect));
    assert_eq!(snapshot.chart_rect, Some(rect));
    assert_eq!(setting(&snapshot, "appearance.opacity"), json!(0.55));
    let notice = notice_sequence(&bridge);
    geometry_save.send(Ok(())).unwrap();
    wait_for(&bridge, |snapshot| {
        saves(&mock) == 3
            && test_opacity(&mock) == 0.55
            && notice_sequence(&bridge) > notice
            && snapshot.chart_rect == Some(rect)
    })
    .await;
    let config = mock.config();
    assert_eq!(
        config.appearance.chart_window_rect,
        mystocks_domain::Rect::new(380, 260, 972, 704)
    );
    assert_eq!(
        mock.count(|call| matches!(call, Call::Configure(_))),
        configured
    );
    // A no-op ordinary save must not re-submit a stale geometry from the draft.
    bridge.send_async(UiCommand::SaveSettings).await.unwrap();
    bridge
        .send_async(UiCommand::SetWindowVisible {
            window: WindowKind::Settings,
            visible: false,
        })
        .await
        .unwrap();
    wait_for(&bridge, |snapshot| !snapshot.visibility.settings).await;
    assert_eq!(saves(&mock), 3);
    stop(bridge, task).await;
}

#[tokio::test]
async fn invalid_chart_geometry_and_hover_geometry_are_ignored() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, false).await;
    let default = WindowRect {
        x: 120.,
        y: 120.,
        width: 810.,
        height: 587.,
    };
    assert_eq!(bridge.snapshot().chart_rect, Some(default));
    let configured = mock.count(|call| matches!(call, Call::Configure(_)));
    let notice = notice_sequence(&bridge);
    for rect in [
        WindowRect {
            width: 0.,
            ..default
        },
        WindowRect {
            height: -1.,
            ..default
        },
        WindowRect {
            width: 100.,
            ..default
        },
        WindowRect {
            height: 50.,
            ..default
        },
        WindowRect {
            width: f32::NAN,
            ..default
        },
        WindowRect {
            x: f32::INFINITY,
            ..default
        },
    ] {
        bridge
            .send_async(UiCommand::SaveWindowRect {
                display: String::new(),
                window: WindowKind::Chart,
                rect,
            })
            .await
            .unwrap();
    }
    bridge
        .send_async(UiCommand::SaveWindowRect {
            display: String::new(),
            window: WindowKind::HoverChart,
            rect: WindowRect {
                width: 540.,
                height: 340.,
                ..default
            },
        })
        .await
        .unwrap();
    // A subsequent command provides a barrier after all rejected geometry.
    bridge
        .send_async(UiCommand::SetWindowVisible {
            window: WindowKind::Market,
            visible: true,
        })
        .await
        .unwrap();
    wait_for(&bridge, |snapshot| snapshot.visibility.market).await;
    assert_eq!(bridge.snapshot().chart_rect, Some(default));
    assert_eq!(saves(&mock), 0);
    assert_eq!(notice_sequence(&bridge), notice);
    assert_eq!(
        mock.count(|call| matches!(call, Call::Configure(_))),
        configured
    );
    stop(bridge, task).await;
}

#[tokio::test]
async fn watch_failure_retains_committed_rows_and_immediate_add_does_not_save_draft() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    bridge
        .send_async(UiCommand::MutateWatchlist(WatchMutation::Replace(vec![
            entry("600519"),
            entry("300750"),
        ])))
        .await
        .unwrap();
    wait_for(&bridge, |snapshot| snapshot.settings.watchlist.len() == 2).await;
    let fail = mock.hold_watch_save();
    bridge
        .send_async(UiCommand::MutateWatchlist(WatchMutation::Add(entry(
            "000001",
        ))))
        .await
        .unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::SaveWatch(_))) == 1
    })
    .await;
    assert_eq!(bridge.snapshot().rows.len(), 1);
    fail.send(Err(ServiceError::new("disk full"))).unwrap();
    wait_for(&bridge, |snapshot| {
        snapshot.settings.status.contains("disk full")
    })
    .await;
    assert_eq!(bridge.snapshot().rows.len(), 1);
    bridge
        .send_async(UiCommand::MutateWatchlist(WatchMutation::Add(entry(
            "000001",
        ))))
        .await
        .unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot.rows.len() == 2 && snapshot.settings.watchlist.len() == 3
    })
    .await;
    assert!(snapshot.settings.dirty);
    assert_eq!(mock.0.disk.lock().unwrap().watchlist.stocks.len(), 2);
    assert!(
        mock.calls()
            .iter()
            .filter_map(|call| if let Call::SaveWatch(watchlist) = call {
                Some(watchlist)
            } else {
                None
            })
            .all(|watchlist| !watchlist
                .stocks
                .iter()
                .any(|item| item.security == SecurityId::parse("300750").unwrap()))
    );
    assert!(
        !mock
            .0
            .disk
            .lock()
            .unwrap()
            .watchlist
            .stocks
            .iter()
            .any(|item| item.security == SecurityId::parse("300750").unwrap())
    );
    bridge.send_async(UiCommand::CancelSettings).await.unwrap();
    wait_for(&bridge, |snapshot| !snapshot.visibility.settings).await;
    assert_eq!(bridge.snapshot().rows.len(), 2);
    stop(bridge, task).await;
}

fn name_mock() -> Mock {
    let mock = Mock::new();
    {
        let mut disk = mock.0.disk.lock().unwrap();
        let security = SecurityId::parse("688256").unwrap();
        disk.watchlist = Watchlist::new(
            vec![WatchItem::new(security.clone(), security.canonical())],
            vec![],
        );
        disk.config.refresh.poll_ms = i32::MAX;
        disk.config.refresh.timeline_chart_refresh_secs = 3600;
        disk.config.refresh.daily_kline_refresh_secs = 300;
    }
    mock
}

fn named_quotes(code: &str, name: &str, price: f64) -> QuoteBatch {
    let mut patch = QuotePatch::new(SecurityId::parse(code).unwrap());
    patch.name = Some(name.into());
    patch.price = Some(price);
    QuoteBatch {
        patches: vec![patch],
        ..QuoteBatch::default()
    }
}

async fn open_named_chart(bridge: &UiBridge, code: &str, name: &str, hover: bool) {
    // 两种窗口顺序打开，保留已关闭窗口的标题以验证共享名称缓存。
    bridge
        .send_async(UiCommand::CloseChart { hover: !hover })
        .await
        .unwrap();
    wait_for(bridge, |snapshot| {
        if hover {
            !snapshot.visibility.chart
        } else {
            !snapshot.visibility.hover_chart
        }
    })
    .await;
    let generation = if hover {
        bridge.snapshot().hover_chart.generation
    } else {
        bridge.snapshot().chart.generation
    };
    bridge
        .send_async(UiCommand::OpenChart {
            code: code.into(),
            name: name.into(),
            period: ChartPeriod::Timeline,
            hover,
        })
        .await
        .unwrap();
    let canonical = SecurityId::parse(code).unwrap().canonical();
    wait_for(bridge, |snapshot| {
        let chart = if hover {
            &snapshot.hover_chart
        } else {
            &snapshot.chart
        };
        chart.code == canonical && chart.generation != generation && !chart.loading
    })
    .await;
}

fn names_match(snapshot: &AppSnapshot, name: &str) -> bool {
    snapshot.rows.first().is_some_and(|row| {
        row.code == "tdx:main:1:688256" && row.name == name && row.cells[1].text == name
    }) && snapshot.chart.name == name
        && snapshot.hover_chart.name == name
}

#[tokio::test]
async fn source_aware_hover_tracks_owner_and_cancels_hidden_market_request() {
    let mock = name_mock();
    let (bridge, task) = ready(&mock, false).await;
    assert_eq!(bridge.snapshot().hover_chart_source, None);
    bridge
        .send_async(UiCommand::SetWindowVisible {
            window: WindowKind::Market,
            visible: true,
        })
        .await
        .unwrap();
    let snapshot = wait_for(&bridge, |snapshot| snapshot.visibility.market).await;
    assert!(snapshot.visibility.floating);

    let old_market = mock.hold_chart();
    bridge
        .send_async(UiCommand::OpenHoverChart {
            code: "600519".into(),
            name: "贵州茅台".into(),
            source: WindowKind::Market,
        })
        .await
        .unwrap();
    let before = wait_for(&bridge, |snapshot| {
        snapshot.visibility.hover_chart
            && snapshot.hover_chart.loading
            && mock.count(|call| matches!(call, Call::Chart(_))) == 1
    })
    .await;
    assert_eq!(before.hover_chart.code, "tdx:main:1:600519");
    assert_eq!(before.hover_chart.name, "贵州茅台");
    assert_eq!(before.hover_chart.period, ChartPeriod::Timeline);
    assert_eq!(before.hover_chart_source, Some(WindowKind::Market));
    assert!(
        before
            .rows
            .iter()
            .all(|row| row.code != before.hover_chart.code)
    );

    // 迟到的浮窗关闭事件及隐藏浮窗都不能取消市场窗口的预览。
    for command in [
        UiCommand::CloseHoverChart {
            source: WindowKind::Floating,
        },
        UiCommand::SetWindowVisible {
            window: WindowKind::Floating,
            visible: false,
        },
    ] {
        bridge.send_async(command).await.unwrap();
    }
    let snapshot = wait_for(&bridge, |snapshot| !snapshot.visibility.floating).await;
    assert!(snapshot.visibility.hover_chart && snapshot.hover_chart.loading);
    assert_eq!(snapshot.hover_chart_source, Some(WindowKind::Market));
    assert_eq!(
        snapshot.hover_chart.generation,
        before.hover_chart.generation
    );
    assert!(!old_market.is_closed());

    bridge
        .send_async(UiCommand::SetWindowVisible {
            window: WindowKind::Market,
            visible: false,
        })
        .await
        .unwrap();
    let closed = wait_for(&bridge, |snapshot| !snapshot.visibility.market).await;
    assert!(!closed.visibility.hover_chart && !closed.hover_chart.loading);
    assert_eq!(closed.hover_chart_source, None);
    assert_ne!(closed.hover_chart.generation, before.hover_chart.generation);
    wait_for(&bridge, |_| old_market.is_closed()).await;
    assert!(
        old_market
            .send(Ok(ChartData {
                instrument_name: Some("过期市场预览名称".into()),
                timeline_high: Some(999.),
                pre_close: Some(99.),
                ..ChartData::default()
            }))
            .is_err()
    );

    // 重开同一证券验证旧响应未污染名称或数据，再直接把来源切到浮窗。
    for window in [WindowKind::Market, WindowKind::Floating] {
        bridge
            .send_async(UiCommand::SetWindowVisible {
                window,
                visible: true,
            })
            .await
            .unwrap();
    }
    bridge
        .send_async(UiCommand::OpenHoverChart {
            code: "600519".into(),
            name: "贵州茅台".into(),
            source: WindowKind::Market,
        })
        .await
        .unwrap();
    let market = wait_for(&bridge, |snapshot| {
        snapshot.visibility.hover_chart
            && !snapshot.hover_chart.loading
            && snapshot.hover_chart.generation != closed.hover_chart.generation
    })
    .await;
    assert_eq!(market.hover_chart_source, Some(WindowKind::Market));
    bridge
        .send_async(UiCommand::OpenHoverChart {
            code: "600519".into(),
            name: "贵州茅台".into(),
            source: WindowKind::Floating,
        })
        .await
        .unwrap();
    let floating = wait_for(&bridge, |snapshot| {
        snapshot.hover_chart_source == Some(WindowKind::Floating) && !snapshot.hover_chart.loading
    })
    .await;
    assert_ne!(
        floating.hover_chart.generation,
        market.hover_chart.generation
    );
    for command in [
        UiCommand::CloseHoverChart {
            source: WindowKind::Market,
        },
        UiCommand::SetWindowVisible {
            window: WindowKind::Market,
            visible: false,
        },
    ] {
        bridge.send_async(command).await.unwrap();
    }
    let snapshot = wait_for(&bridge, |snapshot| !snapshot.visibility.market).await;
    assert!(snapshot.visibility.hover_chart && !snapshot.hover_chart.loading);
    assert_eq!(snapshot.hover_chart_source, Some(WindowKind::Floating));
    assert_eq!(
        snapshot.hover_chart.generation,
        floating.hover_chart.generation
    );
    assert_eq!(snapshot.hover_chart.name, "贵州茅台");
    assert_eq!(snapshot.hover_chart.timeline_high, None);
    assert_eq!(snapshot.hover_chart.pre_close, Some(10.));

    bridge
        .send_async(UiCommand::CloseHoverChart {
            source: WindowKind::Floating,
        })
        .await
        .unwrap();
    let snapshot = wait_for(&bridge, |snapshot| !snapshot.visibility.hover_chart).await;
    assert_eq!(snapshot.hover_chart_source, None);
    assert!(!snapshot.hover_chart.loading);
    stop(bridge, task).await;
}

#[tokio::test]
async fn source_aware_hover_respects_visible_chart_guard() {
    let mock = name_mock();
    let (bridge, task) = ready(&mock, false).await;
    bridge
        .send_async(UiCommand::SetWindowVisible {
            window: WindowKind::Market,
            visible: true,
        })
        .await
        .unwrap();
    wait_for(&bridge, |snapshot| snapshot.visibility.market).await;
    open_named_chart(&bridge, "688256", "688256", false).await;
    let before = bridge.snapshot();
    let requests = mock.count(|call| matches!(call, Call::Chart(_)));
    for source in [WindowKind::Market, WindowKind::Floating] {
        for code in ["invalid-hover-code", "tdx:main:0:688256"] {
            bridge
                .send_async(UiCommand::OpenHoverChart {
                    code: code.into(),
                    name: "被拒绝的预览名称".into(),
                    source,
                })
                .await
                .unwrap();
        }
    }
    // 用后续可见变化确认拒绝命令均已处理。
    bridge
        .send_async(UiCommand::SetWindowVisible {
            window: WindowKind::Settings,
            visible: true,
        })
        .await
        .unwrap();
    let snapshot = wait_for(&bridge, |snapshot| snapshot.visibility.settings).await;
    assert!(snapshot.visibility.chart && !snapshot.visibility.hover_chart);
    assert_eq!(snapshot.error, before.error);
    assert_eq!(snapshot.chart.code, before.chart.code);
    assert_eq!(snapshot.chart.name, before.chart.name);
    assert_eq!(snapshot.chart.generation, before.chart.generation);
    assert_eq!(snapshot.hover_chart.code, before.hover_chart.code);
    assert_eq!(snapshot.hover_chart.name, before.hover_chart.name);
    assert_eq!(snapshot.hover_chart.period, before.hover_chart.period);
    assert_eq!(
        snapshot.hover_chart.generation,
        before.hover_chart.generation
    );
    assert_eq!(snapshot.hover_chart_source, before.hover_chart_source);
    assert_eq!(mock.count(|call| matches!(call, Call::Chart(_))), requests);

    bridge
        .send_async(UiCommand::CloseChart { hover: false })
        .await
        .unwrap();
    let snapshot = wait_for(&bridge, |snapshot| !snapshot.visibility.chart).await;
    assert!(!snapshot.visibility.hover_chart);
    bridge
        .send_async(UiCommand::OpenHoverChart {
            code: "tdx:main:0:688256".into(),
            name: "688256".into(),
            source: WindowKind::Market,
        })
        .await
        .unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot.visibility.hover_chart && !snapshot.hover_chart.loading
    })
    .await;
    assert_eq!(snapshot.hover_chart.name, "688256");
    assert_eq!(snapshot.hover_chart.period, ChartPeriod::Timeline);
    assert_eq!(snapshot.hover_chart_source, Some(WindowKind::Market));
    stop(bridge, task).await;
}

#[tokio::test]
async fn constituents_window_can_own_and_cancel_hover_chart() {
    let mock = name_mock();
    let (bridge, task) = ready(&mock, false).await;
    bridge
        .send_async(UiCommand::SetWindowVisible {
            window: WindowKind::Constituents,
            visible: true,
        })
        .await
        .unwrap();
    wait_for(&bridge, |snapshot| snapshot.visibility.constituents).await;
    bridge
        .send_async(UiCommand::OpenHoverChart {
            code: "tdx:main:0:688256".into(),
            name: "半导体".into(),
            source: WindowKind::Constituents,
        })
        .await
        .unwrap();
    let opened = wait_for(&bridge, |snapshot| {
        snapshot.visibility.hover_chart
            && !snapshot.hover_chart.loading
            && snapshot.hover_chart_source == Some(WindowKind::Constituents)
    })
    .await;
    assert_eq!(opened.hover_chart.code, "tdx:main:0:688256");
    bridge
        .send_async(UiCommand::SetWindowVisible {
            window: WindowKind::Constituents,
            visible: false,
        })
        .await
        .unwrap();
    let closed = wait_for(&bridge, |snapshot| !snapshot.visibility.constituents).await;
    assert!(!closed.visibility.hover_chart);
    assert_eq!(closed.hover_chart_source, None);
    stop(bridge, task).await;
}

#[tokio::test]
async fn visible_chart_rejects_hover_before_parsing_requests_or_name_cache_updates() {
    let mock = name_mock();
    let (bridge, task) = ready(&mock, false).await;
    open_named_chart(&bridge, "688256", "688256", false).await;
    let before = bridge.snapshot();
    let requests = mock.count(|call| matches!(call, Call::Chart(_)));
    for code in ["invalid-hover-code", "tdx:main:0:688256"] {
        bridge
            .send_async(UiCommand::OpenChart {
                code: code.into(),
                name: "被拒绝的预览名称".into(),
                period: ChartPeriod::Day,
                hover: true,
            })
            .await
            .unwrap();
    }
    for command in [
        UiCommand::SetWindowVisible {
            window: WindowKind::HoverChart,
            visible: true,
        },
        UiCommand::ToggleWindow(WindowKind::HoverChart),
        // 后续命令的可见变化确认前面的拒绝命令均已处理。
        UiCommand::SetWindowVisible {
            window: WindowKind::Settings,
            visible: true,
        },
    ] {
        bridge.send_async(command).await.unwrap();
    }
    let snapshot = wait_for(&bridge, |snapshot| snapshot.visibility.settings).await;
    assert!(snapshot.visibility.chart && !snapshot.visibility.hover_chart);
    assert_eq!(snapshot.error, before.error);
    assert_eq!(snapshot.chart.code, before.chart.code);
    assert_eq!(snapshot.chart.name, before.chart.name);
    assert_eq!(snapshot.chart.generation, before.chart.generation);
    assert_eq!(snapshot.hover_chart.code, before.hover_chart.code);
    assert_eq!(snapshot.hover_chart.name, before.hover_chart.name);
    assert_eq!(snapshot.hover_chart.period, before.hover_chart.period);
    assert_eq!(
        snapshot.hover_chart.generation,
        before.hover_chart.generation
    );
    assert_eq!(mock.count(|call| matches!(call, Call::Chart(_))), requests);

    // 关闭详情不会主动打开预览；后续新 hover 可打开，且未缓存被拒绝的名称。
    bridge
        .send_async(UiCommand::CloseChart { hover: false })
        .await
        .unwrap();
    let snapshot = wait_for(&bridge, |snapshot| !snapshot.visibility.chart).await;
    assert!(!snapshot.visibility.hover_chart);
    assert_eq!(mock.count(|call| matches!(call, Call::Chart(_))), requests);
    open_named_chart(&bridge, "tdx:main:0:688256", "688256", true).await;
    assert_eq!(bridge.snapshot().hover_chart.name, "688256");
    assert!(bridge.snapshot().visibility.hover_chart);
    stop(bridge, task).await;
}

#[tokio::test]
async fn chart_open_and_both_visibility_entries_cancel_hover_and_allow_later_new_hover() {
    for entry in 0..3 {
        let mock = name_mock();
        let (bridge, task) = ready(&mock, false).await;
        let old_hover = mock.hold_chart();
        bridge
            .send_async(UiCommand::OpenChart {
                code: "688256".into(),
                name: "688256".into(),
                period: ChartPeriod::Timeline,
                hover: true,
            })
            .await
            .unwrap();
        let before = wait_for(&bridge, |snapshot| {
            snapshot.visibility.hover_chart
                && snapshot.hover_chart.loading
                && mock.count(|call| matches!(call, Call::Chart(_))) == 1
        })
        .await;
        bridge
            .send_async(match entry {
                0 => UiCommand::OpenChart {
                    code: "688256".into(),
                    name: "688256".into(),
                    period: ChartPeriod::Timeline,
                    hover: false,
                },
                1 => UiCommand::SetWindowVisible {
                    window: WindowKind::Chart,
                    visible: true,
                },
                _ => UiCommand::ToggleWindow(WindowKind::Chart),
            })
            .await
            .unwrap();
        let snapshot = wait_for(&bridge, |snapshot| {
            snapshot.visibility.chart && !snapshot.chart.loading
        })
        .await;
        assert!(!snapshot.visibility.hover_chart && !snapshot.hover_chart.loading);
        assert_ne!(
            snapshot.hover_chart.generation,
            before.hover_chart.generation
        );
        let _ = old_hover.send(Ok(ChartData {
            instrument_name: Some("过期 hover 名称".into()),
            timeline_high: Some(999.),
            pre_close: Some(99.),
            ..ChartData::default()
        }));
        let requests = mock.count(|call| matches!(call, Call::Chart(_)));
        bridge
            .send_async(match entry {
                0 => UiCommand::CloseChart { hover: false },
                1 => UiCommand::SetWindowVisible {
                    window: WindowKind::Chart,
                    visible: false,
                },
                _ => UiCommand::ToggleWindow(WindowKind::Chart),
            })
            .await
            .unwrap();
        let snapshot = wait_for(&bridge, |snapshot| !snapshot.visibility.chart).await;
        assert!(!snapshot.visibility.hover_chart);
        assert_eq!(mock.count(|call| matches!(call, Call::Chart(_))), requests);
        open_named_chart(&bridge, "688256", "旧命令名称", true).await;
        let snapshot = bridge.snapshot();
        assert!(snapshot.visibility.hover_chart && !snapshot.visibility.chart);
        assert_eq!(snapshot.hover_chart.name, "688256");
        assert_eq!(snapshot.rows[0].name, "688256");
        assert_eq!(snapshot.hover_chart.timeline_high, None);
        assert_eq!(snapshot.hover_chart.pre_close, Some(10.));
        stop(bridge, task).await;
    }
}

#[tokio::test]
async fn api_names_survive_refresh_and_alias_removal_and_update_both_chart_titles() {
    let mock = name_mock();
    let initial_quotes = mock.hold_quotes();
    let (bridge, task) = ready(&mock, true).await;
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::Quotes)) == 1
    })
    .await;
    open_named_chart(&bridge, "688256", "过时命令名称", false).await;
    open_named_chart(&bridge, "tdx:main:1:688256", "过时命令名称", true).await;
    assert!(names_match(&bridge.snapshot(), "688256"));
    assert_eq!(bridge.snapshot().rows[0].cells[0].text, "688256");
    assert_eq!(bridge.snapshot().chart.code, "tdx:main:1:688256");
    assert_eq!(bridge.snapshot().hover_chart.code, "tdx:main:1:688256");
    initial_quotes
        .send(Ok(named_quotes("688256", "寒武纪", 88.)))
        .unwrap();
    let snapshot = wait_for(&bridge, |snapshot| names_match(snapshot, "寒武纪")).await;
    assert!(!snapshot.visibility.chart && snapshot.visibility.hover_chart);
    assert_eq!(mock.count(|call| matches!(call, Call::SaveWatch(_))), 0);
    // 旧菜单命令中的占位名不能盖过按完整标识查到的最新 API 名。
    open_named_chart(&bridge, "688256", "tdx:main:1:688256", false).await;
    open_named_chart(&bridge, "688256", "688256", true).await;
    assert!(names_match(&bridge.snapshot(), "寒武纪"));

    let mut stock = entry("688256");
    stock.name = "我的芯片".into();
    mutate(&bridge, WatchMutation::Replace(vec![stock])).await;
    bridge.send_async(UiCommand::SaveWatchlist).await.unwrap();
    wait_for(&bridge, |snapshot| names_match(snapshot, "我的芯片")).await;
    // 自定义名称显示优先，但新的 API 元数据仍需独立保留。
    let quote = mock.hold_quotes();
    bridge.send_async(UiCommand::Refresh).await.unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::Quotes)) == 2
    })
    .await;
    quote
        .send(Ok(named_quotes("688256", "寒武纪-U", 89.)))
        .unwrap();
    wait_for(&bridge, |snapshot| {
        names_match(snapshot, "我的芯片") && snapshot.rows[0].cells[2].value == Some(89.)
    })
    .await;
    assert_eq!(
        mock.0.disk.lock().unwrap().watchlist.stocks[0].name,
        "我的芯片"
    );

    let mut stock = entry("688256");
    stock.name = stock.code.clone();
    mutate(&bridge, WatchMutation::Replace(vec![stock.clone()])).await;
    bridge.send_async(UiCommand::SaveWatchlist).await.unwrap();
    wait_for(&bridge, |snapshot| names_match(snapshot, "寒武纪-U")).await;
    assert!(
        mock.0.disk.lock().unwrap().watchlist.stocks[0]
            .name
            .is_empty()
    );
    // refresh_quote_items 与后续占位/空名称响应都不能使名称退回。
    for (index, placeholder) in ["tdx:main:1:688256", "688256", "  "]
        .into_iter()
        .enumerate()
    {
        let quote = mock.hold_quotes();
        bridge.send_async(UiCommand::Refresh).await.unwrap();
        wait_for(&bridge, |_| {
            mock.count(|call| matches!(call, Call::Quotes)) == index + 3
        })
        .await;
        let price = 90. + index as f64;
        quote
            .send(Ok(named_quotes("688256", placeholder, price)))
            .unwrap();
        wait_for(&bridge, |snapshot| {
            names_match(snapshot, "寒武纪-U")
                && snapshot.rows[0].cells[2].value == Some(price)
                && !snapshot.chart.loading
                && !snapshot.hover_chart.loading
        })
        .await;
    }
    stop(bridge, task).await;
}

#[tokio::test]
async fn chart_only_names_fill_rows_and_both_titles_without_crossing_market_ids() {
    let mock = name_mock();
    let (bridge, task) = ready(&mock, false).await;
    open_named_chart(&bridge, "688256", "688256", false).await;
    bridge
        .send_async(UiCommand::CloseChart { hover: false })
        .await
        .unwrap();
    wait_for(&bridge, |snapshot| !snapshot.visibility.chart).await;
    let response = mock.hold_chart();
    bridge
        .send_async(UiCommand::OpenChart {
            code: "688256".into(),
            name: "688256".into(),
            period: ChartPeriod::Timeline,
            hover: true,
        })
        .await
        .unwrap();
    wait_for(&bridge, |snapshot| snapshot.hover_chart.loading).await;
    response
        .send(Ok(ChartData {
            instrument_name: Some("寒武纪".into()),
            ..ChartData::default()
        }))
        .unwrap();
    wait_for(&bridge, |snapshot| {
        names_match(snapshot, "寒武纪") && !snapshot.hover_chart.loading
    })
    .await;
    // 普通窗口返回的名称也回填 hover 与浮窗；另一响应缺失名称不能清空缓存。
    let response = mock.hold_chart();
    bridge
        .send_async(UiCommand::OpenChart {
            code: "688256".into(),
            name: "688256".into(),
            period: ChartPeriod::Timeline,
            hover: false,
        })
        .await
        .unwrap();
    wait_for(&bridge, |snapshot| snapshot.chart.loading).await;
    response
        .send(Ok(ChartData {
            instrument_name: Some("寒武纪-U".into()),
            ..ChartData::default()
        }))
        .unwrap();
    wait_for(&bridge, |snapshot| {
        names_match(snapshot, "寒武纪-U")
            && !snapshot.chart.loading
            && !snapshot.hover_chart.loading
    })
    .await;
    for instrument_name in [None, Some(String::new()), Some("tdx:main:1:688256".into())] {
        let response = mock.hold_chart();
        bridge.send_async(UiCommand::Refresh).await.unwrap();
        wait_for(&bridge, |snapshot| snapshot.chart.loading).await;
        response
            .send(Ok(ChartData {
                instrument_name,
                ..ChartData::default()
            }))
            .unwrap();
        wait_for(&bridge, |snapshot| {
            names_match(snapshot, "寒武纪-U")
                && !snapshot.chart.loading
                && !snapshot.hover_chart.loading
        })
        .await;
    }
    // 相同 symbol、不同市场的非自选证券接受市场列表名称，不能借用自选名称。
    open_named_chart(&bridge, "688256", "旧名称", true).await;
    open_named_chart(&bridge, "tdx:main:0:688256", "另一市场证券", false).await;
    assert_eq!(bridge.snapshot().chart.code, "tdx:main:0:688256");
    assert_eq!(bridge.snapshot().chart.name, "另一市场证券");
    assert_eq!(bridge.snapshot().hover_chart.name, "寒武纪-U");
    let response = mock.hold_chart();
    bridge.send_async(UiCommand::Refresh).await.unwrap();
    wait_for(&bridge, |snapshot| snapshot.chart.loading).await;
    response
        .send(Ok(ChartData {
            instrument_name: Some("另一市场 API 名".into()),
            ..ChartData::default()
        }))
        .unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot.chart.name == "另一市场 API 名" && !snapshot.chart.loading
    })
    .await;
    assert_eq!(snapshot.rows[0].name, "寒武纪-U");
    assert_eq!(snapshot.hover_chart.name, "寒武纪-U");
    assert_eq!(mock.count(|call| matches!(call, Call::SaveWatch(_))), 0);
    assert!(
        mock.0.disk.lock().unwrap().watchlist.stocks[0]
            .name
            .is_empty()
    );
    stop(bridge, task).await;
}

#[tokio::test]
async fn late_chart_and_quote_names_cannot_pollute_new_security_or_generation() {
    let mock = name_mock();
    let (bridge, task) = ready(&mock, false).await;
    wait_for(&bridge, |snapshot| {
        snapshot.rows[0].cells[2].value == Some(10.)
    })
    .await;
    let old_chart = mock.hold_chart();
    bridge
        .send_async(UiCommand::OpenChart {
            code: "688256".into(),
            name: "688256".into(),
            period: ChartPeriod::Timeline,
            hover: false,
        })
        .await
        .unwrap();
    wait_for(&bridge, |snapshot| snapshot.chart.loading).await;
    // 切换到 symbol 相同、市场不同的证券后，旧请求不能写入任何名称缓存。
    open_named_chart(&bridge, "tdx:main:0:688256", "另一市场证券", false).await;
    open_named_chart(&bridge, "688256", "旧别名", true).await;
    let _ = old_chart.send(Ok(ChartData {
        instrument_name: Some("过期图表名称".into()),
        ..ChartData::default()
    }));
    let old_quotes = mock.hold_quotes();
    bridge.send_async(UiCommand::Refresh).await.unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::Quotes)) == 2
    })
    .await;
    bridge.send_async(UiCommand::Reload).await.unwrap();
    wait_for(&bridge, |snapshot| {
        matches!(snapshot.startup, StartupState::Ready)
            && mock.count(|call| matches!(call, Call::Load)) == 2
            && mock.count(|call| matches!(call, Call::Quotes)) == 3
            && snapshot.rows[0].cells[2].value == Some(10.)
    })
    .await;
    old_quotes
        .send(Ok(named_quotes("688256", "过期报价名称", 99.)))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    let snapshot = bridge.snapshot();
    assert_eq!(snapshot.chart.code, "tdx:main:0:688256");
    assert_eq!(snapshot.chart.name, "另一市场证券");
    assert_eq!(snapshot.hover_chart.code, "tdx:main:1:688256");
    assert_eq!(snapshot.hover_chart.name, "688256");
    assert_eq!(snapshot.rows[0].name, "688256");
    assert_eq!(snapshot.rows[0].cells[2].value, Some(10.));
    stop(bridge, task).await;
}

#[tokio::test]
async fn timeline_extrema_refresh_clear_and_cost_survives_all_kline_periods() {
    for hover in [false, true] {
        let mock = Mock::new();
        mock.0.disk.lock().unwrap().watchlist.stocks[0].cost = Some(15.);
        let (bridge, task) = ready(&mock, false).await;
        let selected = |snapshot: &AppSnapshot| {
            if hover {
                snapshot.hover_chart.clone()
            } else {
                snapshot.chart.clone()
            }
        };
        let data = |high, low, quote_updated_at_ms| ChartData {
            quote_updated_at_ms,
            timeline_high: high,
            timeline_low: low,
            timeline: vec![TimelinePoint {
                price: 10.,
                ..Default::default()
            }],
            pre_close: Some(10.),
            ..Default::default()
        };
        let initial = mock.hold_chart();
        bridge
            .send_async(UiCommand::OpenChart {
                code: "600519".into(),
                name: "Moutai".into(),
                period: ChartPeriod::Timeline,
                hover,
            })
            .await
            .unwrap();
        wait_for(&bridge, |snapshot| selected(snapshot).loading).await;
        initial
            .send(Ok(data(Some(25.), Some(5.), Some(1_796_693_400_000))))
            .unwrap();
        wait_for(&bridge, |snapshot| {
            let chart = selected(snapshot);
            !chart.loading
                && chart.timeline_high == Some(25.)
                && chart.timeline_low == Some(5.)
                && chart.cost == Some(15.)
        })
        .await;
        assert_eq!(
            selected(&bridge.snapshot()).quote_updated_at_ms,
            Some(1_796_693_400_000)
        );
        let failed = mock.hold_chart();
        bridge.send_async(UiCommand::Refresh).await.unwrap();
        wait_for(&bridge, |snapshot| selected(snapshot).loading).await;
        failed
            .send(Err(ServiceError::retryable("temporary chart failure")))
            .unwrap();
        wait_for(&bridge, |snapshot| {
            !selected(snapshot).loading && selected(snapshot).error.is_some()
        })
        .await;
        assert_eq!(
            selected(&bridge.snapshot()).quote_updated_at_ms,
            Some(1_796_693_400_000)
        );
        let missing = mock.hold_chart();
        bridge.send_async(UiCommand::Refresh).await.unwrap();
        wait_for(&bridge, |snapshot| selected(snapshot).loading).await;
        missing.send(Ok(data(None, None, None))).unwrap();
        wait_for(&bridge, |snapshot| {
            let chart = selected(snapshot);
            !chart.loading
                && chart.timeline_high.is_none()
                && chart.timeline_low.is_none()
                && chart.quote_updated_at_ms.is_none()
        })
        .await;
        let again = mock.hold_chart();
        bridge.send_async(UiCommand::Refresh).await.unwrap();
        wait_for(&bridge, |snapshot| selected(snapshot).loading).await;
        again
            .send(Ok(data(Some(25.), Some(5.), Some(1_796_693_400_000))))
            .unwrap();
        wait_for(&bridge, |snapshot| {
            selected(snapshot).timeline_high == Some(25.)
        })
        .await;
        for period in [ChartPeriod::Day, ChartPeriod::Week, ChartPeriod::Month] {
            let response = mock.hold_chart();
            bridge
                .send_async(UiCommand::SetChartPeriod { period, hover })
                .await
                .unwrap();
            wait_for(&bridge, |snapshot| {
                let chart = selected(snapshot);
                chart.loading
                    && chart.period == period
                    && chart.timeline_high.is_none()
                    && chart.timeline_low.is_none()
                    && chart.quote_updated_at_ms.is_none()
                    && chart.cost == Some(15.)
            })
            .await;
            response.send(Ok(ChartData::default())).unwrap();
            wait_for(&bridge, |snapshot| !selected(snapshot).loading).await;
        }
        for cost in [Some(30.), None] {
            mutate(
                &bridge,
                WatchMutation::SetCost {
                    code: "600519".into(),
                    cost,
                },
            )
            .await;
            wait_for(&bridge, |snapshot| selected(snapshot).cost == cost).await;
        }
        stop(bridge, task).await;
    }
}

#[tokio::test]
async fn five_day_sessions_reach_both_chart_windows_and_clear_on_period_change() {
    for hover in [false, true] {
        let mock = Mock::new();
        let (bridge, task) = ready(&mock, false).await;
        let selected = |snapshot: &AppSnapshot| {
            if hover {
                snapshot.hover_chart.clone()
            } else {
                snapshot.chart.clone()
            }
        };
        let response = mock.hold_chart();
        bridge
            .send_async(UiCommand::OpenChart {
                code: "600519".into(),
                name: "Moutai".into(),
                period: ChartPeriod::FiveDay,
                hover,
            })
            .await
            .unwrap();
        wait_for(&bridge, |snapshot| selected(snapshot).loading).await;
        response
            .send(Ok(ChartData {
                timeline_sessions: vec![
                    TimelineSession {
                        date: "2026-12-04".into(),
                        begin_ms: 1,
                        end_ms: 2,
                        previous_close: Some(10.),
                    },
                    TimelineSession {
                        date: "2026-12-07".into(),
                        begin_ms: 3,
                        end_ms: 4,
                        previous_close: Some(11.),
                    },
                ],
                pre_close: Some(10.),
                ..Default::default()
            }))
            .unwrap();
        let snapshot = wait_for(&bridge, |snapshot| {
            !selected(snapshot).loading && selected(snapshot).timeline_sessions.len() == 2
        })
        .await;
        assert_eq!(selected(&snapshot).timeline_sessions[1].date, "2026-12-07");
        let next = mock.hold_chart();
        bridge
            .send_async(UiCommand::SetChartPeriod {
                period: ChartPeriod::Day,
                hover,
            })
            .await
            .unwrap();
        wait_for(&bridge, |snapshot| {
            selected(snapshot).loading && selected(snapshot).timeline_sessions.is_empty()
        })
        .await;
        next.send(Ok(ChartData::default())).unwrap();
        wait_for(&bridge, |snapshot| !selected(snapshot).loading).await;
        stop(bridge, task).await;
    }
}

#[tokio::test]
async fn switching_chart_period_cancels_loading_request_and_rejects_late_completion() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, false).await;
    let old = mock.hold_chart();
    bridge
        .send_async(UiCommand::OpenChart {
            code: "600519".into(),
            name: "Moutai".into(),
            period: ChartPeriod::Day,
            hover: false,
        })
        .await
        .unwrap();
    wait_for(&bridge, |snapshot| snapshot.chart.loading).await;
    bridge
        .send_async(UiCommand::SetChartPeriod {
            period: ChartPeriod::Week,
            hover: false,
        })
        .await
        .unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot.chart.period == ChartPeriod::Week
            && !snapshot.chart.loading
            && snapshot.chart.pre_close == Some(20.0)
    })
    .await;
    assert!(
        mock.calls()
            .iter()
            .any(|call| matches!(call, Call::Chart(ChartPeriod::Week)))
    );
    assert!(snapshot.visibility.chart);
    let _ = old.send(Ok(ChartData {
        pre_close: Some(99.0),
        timeline_high: Some(999.0),
        timeline_low: Some(1.0),
        quote_updated_at_ms: Some(1_796_693_400_000),
        ..ChartData::default()
    }));
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(bridge.snapshot().chart.pre_close, Some(20.0));
    assert_eq!(bridge.snapshot().chart.timeline_high, None);
    assert_eq!(bridge.snapshot().chart.timeline_low, None);
    assert_eq!(bridge.snapshot().chart.quote_updated_at_ms, None);
    stop(bridge, task).await;
}

#[tokio::test]
async fn background_reconfigure_keeps_command_loop_responsive() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let configure = mock.hold_configure();
    bridge
        .send_async(UiCommand::SetSetting {
            key: "refresh.poll_ms".into(),
            value: json!(1500),
        })
        .await
        .unwrap();
    bridge.send_async(UiCommand::SaveSettings).await.unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::Configure(_))) == 2
    })
    .await;
    bridge
        .send_async(UiCommand::SetWindowVisible {
            window: WindowKind::Market,
            visible: true,
        })
        .await
        .unwrap();
    wait_for(&bridge, |snapshot| snapshot.visibility.market).await;
    configure.send(Ok(())).unwrap();
    stop(bridge, task).await;
}

#[tokio::test]
async fn reload_clears_old_pending_and_preserves_window_visibility() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    bridge
        .send_async(UiCommand::SetWindowVisible {
            window: WindowKind::Floating,
            visible: false,
        })
        .await
        .unwrap();
    wait_for(&bridge, |snapshot| !snapshot.visibility.floating).await;
    let old_quotes = mock.hold_quotes();
    bridge.send_async(UiCommand::Refresh).await.unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::Quotes)) >= 2
    })
    .await;
    bridge.send_async(UiCommand::Reload).await.unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::Load)) == 2
    })
    .await;
    let snapshot = wait_for(&bridge, |snapshot| {
        matches!(snapshot.startup, StartupState::Ready)
            && !snapshot.visibility.floating
            && mock.count(|call| matches!(call, Call::Quotes)) >= 3
    })
    .await;
    assert!(!snapshot.visibility.floating);
    assert!(bridge.snapshot().visibility.settings);
    let _ = old_quotes.send(Ok(QuoteBatch::default()));
    stop(bridge, task).await;
}

#[tokio::test]
async fn startup_waits_at_least_2500ms_and_still_handles_commands() {
    let mock = Mock::new();
    let started = tokio::time::Instant::now();
    let (bridge, task) = Application::new(
        Arc::new(mock.clone()),
        ApplicationOptions {
            disable_cloud_sync: true,
            ..ApplicationOptions::default()
        },
    )
    .start();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::Prepare(false))) == 1
    })
    .await;
    assert!(!matches!(bridge.snapshot().startup, StartupState::Ready));
    bridge
        .send_async(UiCommand::SetWindowVisible {
            window: WindowKind::Market,
            visible: true,
        })
        .await
        .unwrap();
    wait_for(&bridge, |snapshot| snapshot.visibility.market).await;
    assert!(!matches!(bridge.snapshot().startup, StartupState::Ready));
    wait_for(&bridge, |snapshot| {
        matches!(snapshot.startup, StartupState::Ready)
    })
    .await;
    assert!(started.elapsed() >= Duration::from_millis(2500));
    assert_eq!(
        mock.count(|call| matches!(call, Call::Prepare(true))),
        0,
        "A-share-only startup must not depend on Extended"
    );
    stop(bridge, task).await;
}

#[tokio::test]
async fn initial_remote_change_opens_sync_settings_for_user_choice() {
    let mock = Mock::new();
    {
        let mut disk = mock.0.disk.lock().unwrap();
        disk.config.sync.gist_id = "saved-gist".into();
        disk.config.sync.gist_token = "saved-token".into();
        disk.config.sync.gist_remote_updated_at = "old-v1".into();
    }
    *mock.0.remote_watch.lock().unwrap() = Some(Watchlist::new(
        vec![WatchItem::new(
            SecurityId::parse("000001").unwrap(),
            "Remote Bank",
        )],
        vec![],
    ));
    let (bridge, task) = Application::new(
        Arc::new(mock.clone()),
        ApplicationOptions {
            show_settings: false,
            ..ApplicationOptions::default()
        },
    )
    .start();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot.visibility.settings && snapshot.settings.status.contains("远端自选已变化")
    })
    .await;
    assert!(!snapshot.rows.iter().any(|row| row.name == "Remote Bank"));
    assert_eq!(mock.config().sync.gist_remote_updated_at, "old-v1");
    assert_eq!(
        saves(&mock),
        0,
        "inspection must not adopt the remote baseline"
    );
    assert!(
        mock.calls()
            .iter()
            .any(|call| matches!(call, Call::RemoteFetch(id) if id == "saved-gist"))
    );
    assert_eq!(mock.count(|call| matches!(call, Call::RemoteUpload(_))), 0);
    stop(bridge, task).await;
}

#[tokio::test]
async fn probes_use_network_drafts_then_restore_committed_config_before_autosave_completes() {
    for extended in [false, true] {
        let mock = Mock::new();
        let (bridge, task) = ready(&mock, true).await;
        let autosave = mock.hold_save();
        let committed = mock.config();
        for (key, value) in [
            ("network.proxy_type", json!("socks5")),
            ("network.proxy_host", json!("127.0.0.1")),
            ("network.proxy_port", json!(1080)),
            ("tdx.main_server", json!("192.0.2.10:7709")),
            ("tdx.ex_server", json!("192.0.2.11:7727")),
        ] {
            bridge
                .send_async(UiCommand::SetSetting {
                    key: key.into(),
                    value,
                })
                .await
                .unwrap();
        }
        let probe = mock.hold_probe();
        bridge
            .send_async(UiCommand::ProbeServers { extended })
            .await
            .unwrap();
        wait_for(&bridge, |_| {
            mock.count(|call| matches!(call, Call::Probe(..))) == 1
        })
        .await;
        let calls = mock.calls();
        let (actual_extended, draft) = calls
            .iter()
            .rev()
            .find_map(|call| match call {
                Call::Probe(extended, config) => Some((*extended, config)),
                _ => None,
            })
            .unwrap();
        assert_eq!(actual_extended, extended);
        assert_eq!(draft.network.proxy_type, "socks5");
        assert_eq!(draft.network.proxy_host, "127.0.0.1");
        assert_eq!(draft.network.proxy_port, 1080);
        assert_eq!(draft.tdx.main_server, "192.0.2.10:7709");
        assert_eq!(draft.tdx.ex_server, "192.0.2.11:7727");
        assert_eq!(mock.config(), committed, "测速不能保存草稿");
        probe.send(Ok(vec![])).unwrap();
        wait_for(&bridge, |snapshot| {
            snapshot.settings.status == "测速完成，未返回节点"
                && *mock.0.configured.lock().unwrap() == committed
        })
        .await;
        assert!(bridge.snapshot().settings.dirty);
        assert_eq!(mock.config(), committed);
        autosave.send(Ok(())).unwrap();
        wait_for(&bridge, |snapshot| {
            !snapshot.settings.dirty && mock.config().network.proxy_port == 1080
        })
        .await;
        stop(bridge, task).await;
    }
}

#[tokio::test]
async fn probe_details_and_results_survive_restore_failure() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    mock.hold_configure().send(Ok(())).unwrap();
    mock.hold_configure()
        .send(Err(ServiceError::new("restore rejected")))
        .unwrap();
    let recovery = mock.hold_configure();
    let probe = mock.hold_probe();
    let configurations = mock.count(|call| matches!(call, Call::Configure(_)));
    bridge
        .send_async(UiCommand::ProbeServers { extended: false })
        .await
        .unwrap();
    probe
        .send(Ok(vec![
            RankedRow {
                name: "主行情一".into(),
                code: "192.0.2.10:7709".into(),
                price: Some(12.0),
                tags: vec!["协议已验证".into()],
                ..RankedRow::default()
            },
            RankedRow {
                name: "主行情二".into(),
                code: "192.0.2.11:7709".into(),
                tags: vec!["quote validation: response body truncated".into()],
                ..RankedRow::default()
            },
        ]))
        .unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot.settings.status.contains("恢复配置失败")
            && mock.count(|call| matches!(call, Call::Configure(_))) == configurations + 3
    })
    .await;
    assert!(
        snapshot
            .settings
            .status
            .contains("主行情一 (192.0.2.10:7709) 12 ms · 协议已验证")
    );
    assert!(
        snapshot.settings.status.contains(
            "主行情二 (192.0.2.11:7709) 不可用 · quote validation: response body truncated"
        )
    );
    assert!(
        snapshot
            .settings
            .status
            .ends_with("恢复配置失败：restore rejected")
    );
    assert_eq!(
        snapshot.error.as_deref(),
        Some("恢复配置失败：restore rejected")
    );
    // 结果落地后两个测速按钮都必须恢复可用。
    assert!(!snapshot.settings.probe_main_pending);
    assert!(!snapshot.settings.probe_extended_pending);
    recovery.send(Ok(())).unwrap();
    stop(bridge, task).await;
}

#[tokio::test]
async fn probe_marks_the_clicked_direction_pending_until_its_result_lands() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    mock.hold_configure().send(Ok(())).unwrap();
    mock.hold_configure().send(Ok(())).unwrap();
    let recovery = mock.hold_configure();
    let probe = mock.hold_probe();
    bridge
        .send_async(UiCommand::ProbeServers { extended: true })
        .await
        .unwrap();
    // 测速进行中：只有被点击的扩展行情按钮处于 pending，按钮可据此禁用。
    let pending = wait_for(&bridge, |snapshot| snapshot.settings.probe_extended_pending).await;
    assert!(!pending.settings.probe_main_pending);
    assert!(pending.settings.probe_main_pending || pending.settings.status.contains("扩展行情"));
    probe.send(Ok(vec![])).unwrap();
    let done = wait_for(&bridge, |snapshot| {
        !snapshot.settings.probe_extended_pending && snapshot.settings.status.contains("测速完成")
    })
    .await;
    assert!(!done.settings.probe_main_pending);
    recovery.send(Ok(())).unwrap();
    stop(bridge, task).await;
}

#[tokio::test]
async fn probe_and_restore_failures_remain_distinct_during_recovery() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    mock.hold_configure().send(Ok(())).unwrap();
    mock.hold_configure()
        .send(Err(ServiceError::new("restore rejected")))
        .unwrap();
    let recovery = mock.hold_configure();
    let probe = mock.hold_probe();
    bridge
        .send_async(UiCommand::ProbeServers { extended: true })
        .await
        .unwrap();
    probe
        .send(Err(ServiceError::new("protocol validation failed")))
        .unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot.settings.status.contains("恢复配置失败")
    })
    .await;
    assert_eq!(
        snapshot.settings.status,
        "测速失败：protocol validation failed\n恢复配置失败：restore rejected"
    );
    assert_eq!(
        snapshot.error.as_deref(),
        Some("恢复配置失败：restore rejected")
    );
    recovery
        .send(Err(ServiceError::new("reconfigure rejected")))
        .unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot.error.as_deref() == Some("reconfigure rejected")
    })
    .await;
    assert_eq!(
        snapshot.settings.status,
        "测速失败：protocol validation failed\n恢复配置失败：restore rejected"
    );
    stop(bridge, task).await;
}

#[tokio::test]
async fn failed_probe_draft_configuration_still_restores_without_calling_probe() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    mock.hold_configure()
        .send(Err(ServiceError::new("draft network rejected")))
        .unwrap();
    let restore = mock.hold_configure();
    let configurations = mock.count(|call| matches!(call, Call::Configure(_)));
    bridge
        .send_async(UiCommand::ProbeServers { extended: false })
        .await
        .unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::Configure(_))) == configurations + 2
    })
    .await;
    assert_eq!(mock.count(|call| matches!(call, Call::Probe(..))), 0);
    bridge
        .send_async(UiCommand::ProbeServers { extended: true })
        .await
        .unwrap();
    wait_for(&bridge, |snapshot| {
        snapshot.settings.status == "请等待当前保存或网络配置完成后再测速"
    })
    .await;
    assert_eq!(
        mock.count(|call| matches!(call, Call::Configure(_))),
        configurations + 2
    );
    restore.send(Ok(())).unwrap();
    wait_for(&bridge, |snapshot| {
        snapshot.settings.status == "测速失败：draft network rejected"
    })
    .await;
    assert_eq!(*mock.0.configured.lock().unwrap(), mock.config());
    stop(bridge, task).await;
}

#[tokio::test]
async fn manual_sync_uses_draft_credentials_and_save_keeps_remote_baseline() {
    let mock = Mock::new();
    let (bridge, task) = Application::new(
        Arc::new(mock.clone()),
        ApplicationOptions {
            show_settings: true,
            ..ApplicationOptions::default()
        },
    )
    .start();
    wait_for(&bridge, |snapshot| {
        matches!(snapshot.startup, StartupState::Ready)
    })
    .await;
    for (key, value) in [
        ("sync.gist_id", "draft-gist"),
        ("sync.gist_token", "draft-token"),
    ] {
        bridge
            .send_async(UiCommand::SetSetting {
                key: key.into(),
                value: json!(value),
            })
            .await
            .unwrap();
    }
    let fetch = mock.hold_remote();
    bridge
        .send_async(UiCommand::Sync(SyncChoice::Inspect))
        .await
        .unwrap();
    wait_for(&bridge, |_| {
        mock.calls()
            .iter()
            .any(|call| matches!(call, Call::RemoteFetch(id) if id == "draft-gist"))
    })
    .await;
    bridge
        .send_async(UiCommand::SetSetting {
            key: "appearance.terminal_width_1".into(),
            value: json!(32),
        })
        .await
        .unwrap();
    fetch
        .send(Ok(RemoteData {
            content: "remote".into(),
            updated_at: "remote-v2".into(),
        }))
        .unwrap();
    wait_for(&bridge, |snapshot| {
        snapshot.settings.status.contains("远端自选已变化")
    })
    .await;
    assert!(mock.config().sync.gist_id.is_empty());
    bridge
        .send_async(UiCommand::Sync(SyncChoice::Upload))
        .await
        .unwrap();
    wait_for(&bridge, |snapshot| {
        setting(snapshot, "sync.gist_remote_updated_at") == json!("uploaded-v3")
    })
    .await;
    assert!(
        mock.calls()
            .iter()
            .any(|call| matches!(call, Call::RemoteUpload(id) if id == "draft-gist"))
    );
    bridge.send_async(UiCommand::SaveSettings).await.unwrap();
    wait_for(&bridge, |snapshot| {
        snapshot.visibility.settings && mock.config().sync.gist_id == "draft-gist"
    })
    .await;
    assert_eq!(mock.config().sync.gist_remote_updated_at, "uploaded-v3");
    assert_eq!(test_opacity(&mock), 0.55);
    assert!(
        mock.configured_configs()
            .iter()
            .any(|config| config.sync.gist_id == "draft-gist")
    );
    stop(bridge, task).await;
}

#[tokio::test]
async fn external_atomic_replacement_reloads_once_without_reopening_hidden_windows() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    bridge
        .send_async(UiCommand::SetWindowVisible {
            window: WindowKind::Floating,
            visible: false,
        })
        .await
        .unwrap();
    bridge
        .send_async(UiCommand::SetSetting {
            key: "appearance.terminal_width_1".into(),
            value: json!(24),
        })
        .await
        .unwrap();
    {
        let mut disk = mock.0.disk.lock().unwrap();
        disk.watchlist.stocks.push(WatchItem::new(
            SecurityId::parse("300750").unwrap(),
            "External",
        ));
        *mock.0.modified.lock().unwrap() += 1;
    }
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot.rows.len() == 2 && mock.count(|call| matches!(call, Call::Load)) == 2
    })
    .await;
    assert!(!snapshot.visibility.floating);
    assert!(snapshot.visibility.settings);
    assert_eq!(setting(&snapshot, "appearance.opacity"), json!(0.4));
    assert_eq!(mock.count(|call| matches!(call, Call::SaveWatch(_))), 0);
    stop(bridge, task).await;
}

#[tokio::test]
async fn auto_update_uses_future_deadline_instead_of_future_elapsed() {
    let mock = Mock::new();
    mock.0.disk.lock().unwrap().config.update.auto_check_updates = true;
    let (bridge, task) =
        Application::new(Arc::new(mock.clone()), ApplicationOptions::default()).start();
    wait_for(&bridge, |snapshot| {
        matches!(snapshot.startup, StartupState::Ready)
    })
    .await;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if mock.count(|call| matches!(call, Call::CheckUpdate)) == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(mock.count(|call| matches!(call, Call::CheckUpdate)), 1);
    bridge.send_async(UiCommand::CheckUpdates).await.unwrap();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::CheckUpdate)) == 2
    })
    .await;
    stop(bridge, task).await;
}

#[tokio::test]
async fn pending_startup_ready_survives_watch_save_and_offline_still_wins() {
    for offline in [false, true] {
        let mock = Mock::new();
        let old = mock.hold_prepare();
        let started = tokio::time::Instant::now();
        let (bridge, task) = start(&mock, true);
        wait_for(&bridge, |_| {
            mock.count(|call| matches!(call, Call::Prepare(false))) == 1
        })
        .await;
        set(
            &bridge,
            "network.network_interface",
            json!("synthetic-wifi"),
        )
        .await;
        bridge.send_async(UiCommand::SaveSettings).await.unwrap();
        wait_for(&bridge, |_| {
            mock.count(|call| matches!(call, Call::Prepare(false))) == 2
        })
        .await;
        // 默认 mock prepare 已成功；让 Prepared 进入最短启动时长内的暂存终态。
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(matches!(
            bridge.snapshot().startup,
            StartupState::Connecting { .. }
        ));
        mutate(&bridge, WatchMutation::Add(entry("300750"))).await;
        wait_for(&bridge, |snapshot| snapshot.rows.len() == 2).await;
        assert!(
            started.elapsed() < Duration::from_millis(2500),
            "watch save must invalidate reads before the pending startup terminal is displayed"
        );
        if offline {
            bridge.send_async(UiCommand::WorkOffline).await.unwrap();
        }
        let _ = old.send(Ok("obsolete success".into()));
        wait_for(&bridge, |snapshot| {
            if offline {
                matches!(snapshot.startup, StartupState::Offline)
            } else {
                matches!(snapshot.startup, StartupState::Ready)
            }
        })
        .await;
        assert_eq!(mock.count(|call| matches!(call, Call::Prepare(false))), 2);
        if offline {
            assert_eq!(mock.count(|call| matches!(call, Call::Quotes)), 0);
        }
        stop(bridge, task).await;
    }
}

#[tokio::test]
async fn committed_extended_requirement_changes_restart_unfinished_startup() {
    for indexes in [false, true] {
        for adding in [false, true] {
            let mock = Mock::new();
            let extended = WatchItem::new(SecurityId::parse("HSI").unwrap(), "HSI");
            if !adding {
                let mut disk = mock.0.disk.lock().unwrap();
                if indexes {
                    disk.indexes.push(extended);
                } else {
                    disk.watchlist.stocks.push(extended);
                }
            }
            let old = mock.hold_prepare();
            let (bridge, task) = start(&mock, true);
            wait_for(&bridge, |_| {
                mock.count(|call| matches!(call, Call::Prepare(false))) == 1
            })
            .await;
            let before_change = mock.hold_prepare();
            // 解除 startup 写入屏障，并将旧需求下的主行情验证保持在途。
            set(
                &bridge,
                "network.network_interface",
                json!("synthetic-wifi"),
            )
            .await;
            bridge.send_async(UiCommand::SaveSettings).await.unwrap();
            wait_for(&bridge, |_| {
                mock.count(|call| matches!(call, Call::Prepare(false))) == 2
            })
            .await;
            let after_change = mock.hold_prepare();
            if indexes {
                mutate(
                    &bridge,
                    WatchMutation::SetIndexes(if adding { vec!["HSI".into()] } else { vec![] }),
                )
                .await;
                bridge.send_async(UiCommand::SaveSettings).await.unwrap();
            } else if adding {
                mutate(&bridge, WatchMutation::Add(entry("HSI"))).await;
            } else {
                mutate(&bridge, WatchMutation::Remove(entry("HSI").code)).await;
            }
            wait_for(&bridge, |_| {
                mock.count(|call| matches!(call, Call::Prepare(false))) == 3
            })
            .await;
            let _ = old.send(Ok("obsolete route".into()));
            let _ = before_change.send(Ok("obsolete requirement".into()));
            if adding {
                mock.hold_prepare()
                    .send(Err(ServiceError::new("new required Extended failed")))
                    .unwrap();
            }
            after_change.send(Ok("current main".into())).unwrap();
            let snapshot = wait_for(&bridge, |snapshot| if adding {
                matches!(&snapshot.startup, StartupState::Failed { message } if message == "new required Extended failed")
            } else {
                matches!(snapshot.startup, StartupState::Ready)
            }).await;
            assert_eq!(
                mock.count(|call| matches!(call, Call::Prepare(true))),
                usize::from(adding)
            );
            if adding {
                assert_eq!(
                    snapshot.error.as_deref(),
                    Some("new required Extended failed")
                );
            }
            assert_eq!(mock.count(|call| matches!(call, Call::Prepare(false))), 3);
            stop(bridge, task).await;
        }
    }
}

#[tokio::test]
async fn hk_startup_requires_extended_for_both_stocks_and_indexes() {
    for in_indexes in [false, true] {
        let mock = Mock::new();
        let hk = WatchItem::new(SecurityId::parse("HK00700").unwrap(), "Tencent");
        {
            let mut disk = mock.0.disk.lock().unwrap();
            if in_indexes {
                disk.indexes.push(hk);
            } else {
                disk.watchlist.stocks.push(hk);
            }
        }
        mock.hold_prepare().send(Ok("main".into())).unwrap();
        mock.hold_prepare()
            .send(Err(ServiceError::new("required Extended failed")))
            .unwrap();
        let (bridge, task) = start(&mock, true);
        let snapshot = wait_for(&bridge, |snapshot| {
            matches!(&snapshot.startup, StartupState::Failed { message } if message == "required Extended failed")
        }).await;
        assert_eq!(snapshot.error.as_deref(), Some("required Extended failed"));
        assert_eq!(mock.count(|call| matches!(call, Call::Prepare(false))), 1);
        assert_eq!(mock.count(|call| matches!(call, Call::Prepare(true))), 1);
        stop(bridge, task).await;
    }
}

#[tokio::test]
async fn failed_startup_retries_saved_interface_automatically_but_not_unrelated_settings() {
    let mock = Mock::new();
    mock.hold_prepare()
        .send(Err(ServiceError::new("old route failed")))
        .unwrap();
    let (bridge, task) = start(&mock, true);
    wait_for(&bridge, |snapshot| {
        matches!(snapshot.startup, StartupState::Failed { .. })
    })
    .await;
    set(&bridge, "refresh.poll_ms", json!(1500)).await;
    wait_for(&bridge, |snapshot| {
        !snapshot.settings.dirty && mock.config().refresh.poll_ms == 1500
    })
    .await;
    assert_eq!(mock.count(|call| matches!(call, Call::Prepare(_))), 1);
    assert!(matches!(
        bridge.snapshot().startup,
        StartupState::Failed { .. }
    ));
    let save = mock.hold_save();
    set(
        &bridge,
        "network.network_interface",
        json!("synthetic-wifi"),
    )
    .await;
    wait_for(&bridge, |_| saves(&mock) == 2).await;
    assert_eq!(mock.count(|call| matches!(call, Call::Prepare(_))), 1);
    save.send(Ok(())).unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        matches!(snapshot.startup, StartupState::Ready)
    })
    .await;
    assert!(snapshot.error.is_none());
    assert_eq!(mock.config().network.network_interface, "synthetic-wifi");
    assert_eq!(
        mock.configured_configs()
            .last()
            .unwrap()
            .network
            .network_interface,
        "synthetic-wifi"
    );
    assert_eq!(mock.count(|call| matches!(call, Call::Load)), 1);
    assert_eq!(mock.count(|call| matches!(call, Call::Prepare(false))), 2);
    // Ready 后的设置队列仍只 configure，不重跑 startup。
    set(
        &bridge,
        "network.network_interface",
        json!("synthetic-ready"),
    )
    .await;
    wait_for(&bridge, |_| {
        mock.0.configured.lock().unwrap().network.network_interface == "synthetic-ready"
    })
    .await;
    assert_eq!(mock.count(|call| matches!(call, Call::Prepare(_))), 2);
    stop(bridge, task).await;
}

#[tokio::test]
async fn connecting_interface_edit_and_immediate_retry_reject_old_prepare() {
    for retry in [false, true] {
        let mock = Mock::new();
        let old = mock.hold_prepare();
        let (bridge, task) = start(&mock, true);
        wait_for(&bridge, |_| {
            mock.count(|call| matches!(call, Call::Prepare(false))) == 1
        })
        .await;
        let save = mock.hold_save();
        let selected = mock.hold_prepare();
        set(
            &bridge,
            "network.network_interface",
            json!("synthetic-wifi"),
        )
        .await;
        if retry {
            // 同一命令队列中紧接选择，尚未到 300ms autosave。
            bridge.send_async(UiCommand::RetryStartup).await.unwrap();
        }
        wait_for(&bridge, |_| saves(&mock) == 1).await;
        let newer_save = if retry {
            let newer_save = mock.hold_save();
            set(
                &bridge,
                "network.network_interface",
                json!("synthetic-wifi-latest"),
            )
            .await;
            bridge.send_async(UiCommand::RetryStartup).await.unwrap();
            // mock 的保存调用可能早于首次 publish；等待 schema 与最新草稿值一起可见。
            wait_for(&bridge, |snapshot| {
                snapshot
                    .settings
                    .sections
                    .iter()
                    .flat_map(|section| &section.fields)
                    .any(|field| {
                        field.key == "network.network_interface"
                            && field.value == json!("synthetic-wifi-latest")
                    })
            })
            .await;
            Some(newer_save)
        } else {
            None
        };
        let expected_interface = if retry {
            "synthetic-wifi-latest"
        } else {
            "synthetic-wifi"
        };
        let _ = old.send(Ok("obsolete success".into()));
        // 跨过 splash 最短时长，旧成功也不能进入 Ready。
        tokio::time::sleep(Duration::from_millis(2600)).await;
        assert!(matches!(
            bridge.snapshot().startup,
            StartupState::Connecting { .. }
        ));
        assert_eq!(mock.count(|call| matches!(call, Call::Prepare(_))), 1);
        assert_eq!(mock.count(|call| matches!(call, Call::Load)), 1);
        save.send(Ok(())).unwrap();
        if let Some(newer_save) = newer_save {
            wait_for(&bridge, |_| saves(&mock) == 2).await;
            assert_eq!(
                mock.count(|call| matches!(call, Call::Prepare(_))),
                1,
                "an older saved selection cannot start validation while its successor is pending"
            );
            newer_save.send(Ok(())).unwrap();
        }
        wait_for(&bridge, |_| {
            mock.count(|call| matches!(call, Call::Prepare(false))) == 2
        })
        .await;
        assert_eq!(
            mock.configured_configs()
                .last()
                .unwrap()
                .network
                .network_interface,
            expected_interface
        );
        assert_eq!(
            mock.0.configured.lock().unwrap().network.network_interface,
            expected_interface
        );
        assert!(matches!(
            bridge.snapshot().startup,
            StartupState::Connecting { .. }
        ));
        selected.send(Ok("selected route".into())).unwrap();
        wait_for(&bridge, |snapshot| {
            matches!(snapshot.startup, StartupState::Ready)
        })
        .await;
        assert_eq!(mock.count(|call| matches!(call, Call::Prepare(true))), 0);
        stop(bridge, task).await;
    }
}

#[tokio::test]
async fn startup_retry_save_failure_and_invalid_drafts_do_not_validate_old_config() {
    for invalid in [
        None,
        Some(("network.proxy_port", json!(""))),
        Some(("network.proxy_type", json!("socks5"))),
    ] {
        let mock = Mock::new();
        mock.hold_prepare()
            .send(Err(ServiceError::new("old route failed")))
            .unwrap();
        let (bridge, task) = start(&mock, true);
        wait_for(&bridge, |snapshot| {
            matches!(snapshot.startup, StartupState::Failed { .. })
        })
        .await;
        let expected_error;
        if let Some((key, value)) = invalid {
            set(&bridge, key, value).await;
            bridge.send_async(UiCommand::RetryStartup).await.unwrap();
            let snapshot = wait_for(&bridge, |snapshot| {
                snapshot
                    .settings
                    .notice
                    .as_ref()
                    .is_some_and(|notice| notice.is_error)
            })
            .await;
            expected_error = snapshot.settings.status.clone();
            assert_eq!(saves(&mock), 0);
        } else {
            let save = mock.hold_save();
            set(
                &bridge,
                "network.network_interface",
                json!("synthetic-wifi"),
            )
            .await;
            bridge.send_async(UiCommand::RetryStartup).await.unwrap();
            wait_for(&bridge, |_| saves(&mock) == 1).await;
            save.send(Err(ServiceError::new("network settings write failed")))
                .unwrap();
            expected_error = "network settings write failed".to_string();
        }
        let snapshot = wait_for(&bridge, |snapshot| {
            matches!(&snapshot.startup, StartupState::Failed { message } if message == &expected_error)
        }).await;
        assert_eq!(snapshot.error.as_deref(), Some(expected_error.as_str()));
        assert!(snapshot.settings.dirty);
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(mock.count(|call| matches!(call, Call::Prepare(_))), 1);
        assert_eq!(mock.count(|call| matches!(call, Call::Configure(_))), 1);
        assert_eq!(mock.count(|call| matches!(call, Call::Load)), 1);
        assert!(mock.config().network.network_interface.is_empty());
        stop(bridge, task).await;
    }
}

#[tokio::test]
async fn offline_wins_over_pending_startup_network_save_and_old_configure() {
    let mock = Mock::new();
    let old_configure = mock.hold_configure();
    let (bridge, task) = start(&mock, true);
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::Configure(_))) == 1
    })
    .await;
    let save = mock.hold_save();
    set(
        &bridge,
        "network.network_interface",
        json!("synthetic-wifi"),
    )
    .await;
    bridge.send_async(UiCommand::RetryStartup).await.unwrap();
    wait_for(&bridge, |_| saves(&mock) == 1).await;
    bridge.send_async(UiCommand::WorkOffline).await.unwrap();
    wait_for(&bridge, |snapshot| {
        matches!(snapshot.startup, StartupState::Offline)
    })
    .await;
    save.send(Ok(())).unwrap();
    old_configure.send(Ok(())).unwrap();
    wait_for(&bridge, |_| {
        mock.0.configured.lock().unwrap().network.network_interface == "synthetic-wifi"
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(matches!(bridge.snapshot().startup, StartupState::Offline));
    assert!(bridge.snapshot().error.is_none());
    assert_eq!(mock.count(|call| matches!(call, Call::Prepare(_))), 0);
    assert_eq!(mock.count(|call| matches!(call, Call::Quotes)), 0);
    stop(bridge, task).await;
}

#[tokio::test]
async fn choosing_offline_rejects_late_prepared_result() {
    let mock = Mock::new();
    let prepare = mock.hold_prepare();
    let (bridge, task) = Application::new(
        Arc::new(mock.clone()),
        ApplicationOptions {
            disable_cloud_sync: true,
            ..ApplicationOptions::default()
        },
    )
    .start();
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::Prepare(false))) == 1
    })
    .await;
    bridge.send_async(UiCommand::WorkOffline).await.unwrap();
    let _ = prepare.send(Ok("late".into()));
    wait_for(&bridge, |snapshot| {
        matches!(snapshot.startup, StartupState::Offline)
    })
    .await;
    assert_eq!(mock.count(|call| matches!(call, Call::Quotes)), 0);
    stop(bridge, task).await;
}

fn new4_watchlist(names: &[&str], all_position: usize, empty_a: bool) -> Watchlist {
    let mut watchlist = Watchlist::new(
        vec![
            WatchItem::new(SecurityId::parse("600519").unwrap(), "Mock A"),
            WatchItem::new(SecurityId::parse("000001").unwrap(), "Mock B"),
        ],
        names
            .iter()
            .map(|name| mystocks_domain::StockGroup {
                name: (*name).into(),
                stock_codes: match *name {
                    "A" if !empty_a => vec![SecurityId::parse("600519").unwrap()],
                    "B" => vec![SecurityId::parse("000001").unwrap()],
                    _ => vec![],
                },
            })
            .collect(),
    );
    // 不预先 normalize 此字段：让真实 Event::Loaded / remote 安装路径归一化。
    watchlist.group_all_position = all_position;
    watchlist
}

fn new4_mock(names: &[&str], all_position: usize, empty_a: bool) -> Mock {
    let mock = Mock::new();
    {
        let mut disk = mock.0.disk.lock().unwrap();
        disk.watchlist = new4_watchlist(names, all_position, empty_a);
        disk.indexes.clear();
        // 故意与 YAML 的位置不同；首组选取依据实际安装的 watchlist。
        disk.config.watch.group_all_position = 0;
        disk.config.watch.all_group_show_ungrouped_only = false;
    }
    mock
}

fn new4_order(snapshot: &AppSnapshot, names: &[&str]) -> bool {
    snapshot
        .groups
        .iter()
        .map(|group| group.name.as_str())
        .eq(names.iter().copied())
}

async fn new4_select(bridge: &UiBridge, name: &str) {
    bridge
        .send_async(UiCommand::SelectGroup(name.into()))
        .await
        .unwrap();
    wait_for(bridge, |snapshot| snapshot.active_group == name).await;
}

#[tokio::test]
async fn new4_cold_start_selects_first_presented_group_online_and_offline() {
    let mut cases = tokio::task::JoinSet::new();
    for offline in [false, true] {
        // all_position 0 => 所有；1/2 => A；首空 A 仍应选中；无组 => 所有。
        for (names, position, empty_a, expected, expected_rows, order) in [
            (vec!["A", "B"], 0, false, "所有", 2, vec!["所有", "A", "B"]),
            (vec!["A", "B"], 1, false, "A", 1, vec!["A", "所有", "B"]),
            (vec!["A", "B"], 2, false, "A", 1, vec!["A", "B", "所有"]),
            (vec!["A", "B"], 1, true, "A", 0, vec!["A", "所有", "B"]),
            (vec![], 99, false, "所有", 2, vec!["所有"]),
        ] {
            cases.spawn(async move {
                let mock = new4_mock(&names, position, empty_a);
                let (bridge, task) = if offline {
                    Application::new(
                        Arc::new(mock.clone()),
                        ApplicationOptions {
                            offline: true,
                            disable_cloud_sync: true,
                            ..ApplicationOptions::default()
                        },
                    )
                    .start()
                } else {
                    start(&mock, false)
                };
                let snapshot = wait_for(&bridge, |snapshot| {
                    if offline {
                        matches!(snapshot.startup, StartupState::Offline)
                    } else {
                        matches!(snapshot.startup, StartupState::Ready)
                    }
                })
                .await;
                // 不把 active_group 放进 wait 条件：原实现应在这里直接失败。
                assert!(new4_order(&snapshot, &order));
                assert_eq!(
                    snapshot.active_group, expected,
                    "offline={offline}, position={position}, empty_a={empty_a}"
                );
                assert_eq!(snapshot.rows.len(), expected_rows);
                assert_eq!(mock.count(|call| matches!(call, Call::Load)), 1);
                assert_eq!(
                    mock.count(|call| matches!(call, Call::Prepare(false))),
                    usize::from(!offline)
                );
                assert_eq!(mock.count(|call| matches!(call, Call::SaveWatch(_))), 0);
                stop(bridge, task).await;
            });
        }
    }
    while let Some(case) = cases.join_next().await {
        case.unwrap();
    }
}

#[tokio::test]
async fn new4_save_refresh_reload_keep_current_group_and_deleted_current_falls_back_to_all() {
    let mut cases = tokio::task::JoinSet::new();
    for selected in ["A", "B", "所有"] {
        cases.spawn(async move {
            let mock = new4_mock(&["A", "B"], 1, false);
            let (bridge, task) = ready(&mock, true).await;
            new4_select(&bridge, selected).await;

            // Save 改顺序且把所有移到尾部；current 即使不是首组也必须保留。
            let notice = notice_sequence(&bridge);
            mutate(
                &bridge,
                WatchMutation::SaveGroups {
                    groups: vec![group("B", &["000001"]), group("A", &["600519"])],
                    all_position: 2,
                    ungrouped_only: false,
                },
            )
            .await;
            bridge.send_async(UiCommand::SaveWatchlist).await.unwrap();
            let snapshot = wait_for(&bridge, |snapshot| {
                new4_order(snapshot, &["B", "A", "所有"])
                    && !snapshot.settings.dirty
                    && notice_sequence(&bridge) > notice
            })
            .await;
            assert_eq!(
                snapshot.active_group, selected,
                "Save must preserve current"
            );

            // 用可控报价返回值确认 Refresh 已完成，不能只检查发送前的快照。
            let quote = mock.hold_quotes();
            let quotes = mock.count(|call| matches!(call, Call::Quotes));
            bridge.send_async(UiCommand::Refresh).await.unwrap();
            wait_for(&bridge, |_| {
                mock.count(|call| matches!(call, Call::Quotes)) > quotes
            })
            .await;
            let visible_code = if selected == "B" { "000001" } else { "600519" };
            let visible_id = SecurityId::parse(visible_code).unwrap();
            let visible_canonical = visible_id.canonical();
            let mut patch = QuotePatch::new(visible_id);
            patch.price = Some(42.0);
            quote
                .send(Ok(QuoteBatch {
                    patches: vec![patch],
                    ..Default::default()
                }))
                .unwrap();
            wait_for(&bridge, |snapshot| {
                snapshot
                    .rows
                    .iter()
                    .any(|row| row.code == visible_canonical && row.cells[2].value == Some(42.0))
            })
            .await;
            assert_eq!(
                bridge.snapshot().active_group,
                selected,
                "Refresh must preserve current"
            );

            // Reload 换成另一种顺序；等待新 groups + Ready，而非仅等 Call::Load。
            mock.0.disk.lock().unwrap().watchlist = new4_watchlist(&["A", "B"], 0, false);
            bridge.send_async(UiCommand::Reload).await.unwrap();
            let snapshot = wait_for(&bridge, |snapshot| {
                new4_order(snapshot, &["所有", "A", "B"])
                    && matches!(snapshot.startup, StartupState::Ready)
            })
            .await;
            assert_eq!(
                snapshot.active_group, selected,
                "Reload must preserve current"
            );

            // Save 删除当前自定义组，首组改为 C；仍回退所有，不能跳到 C。
            let notice = notice_sequence(&bridge);
            mutate(
                &bridge,
                WatchMutation::SaveGroups {
                    groups: vec![group("C", &[])],
                    all_position: 1,
                    ungrouped_only: false,
                },
            )
            .await;
            bridge.send_async(UiCommand::SaveWatchlist).await.unwrap();
            let snapshot = wait_for(&bridge, |snapshot| {
                new4_order(snapshot, &["C", "所有"])
                    && !snapshot.settings.dirty
                    && notice_sequence(&bridge) > notice
            })
            .await;
            assert_eq!(
                snapshot.active_group, "所有",
                "deleted current falls back to all"
            );

            // Reload 删除当前组也保持原回退规则；复用同一个已启动实例。
            mock.0.disk.lock().unwrap().watchlist = new4_watchlist(&["A", "B"], 1, false);
            bridge.send_async(UiCommand::Reload).await.unwrap();
            wait_for(&bridge, |snapshot| {
                new4_order(snapshot, &["A", "所有", "B"])
                    && matches!(snapshot.startup, StartupState::Ready)
            })
            .await;
            new4_select(&bridge, selected).await;
            mock.0.disk.lock().unwrap().watchlist = new4_watchlist(&["C"], 1, false);
            bridge.send_async(UiCommand::Reload).await.unwrap();
            let snapshot = wait_for(&bridge, |snapshot| {
                new4_order(snapshot, &["C", "所有"])
                    && matches!(snapshot.startup, StartupState::Ready)
            })
            .await;
            assert_eq!(
                snapshot.active_group, "所有",
                "Reload deletion falls back to all"
            );
            stop(bridge, task).await;
        });
    }
    while let Some(case) = cases.join_next().await {
        case.unwrap();
    }
}

#[tokio::test]
async fn new4_remote_reorder_keeps_current_and_remote_deletion_falls_back_to_all() {
    let mut cases = tokio::task::JoinSet::new();
    for selected in ["A", "B", "所有"] {
        for deleted in [false, true] {
            cases.spawn(async move {
                let mock = new4_mock(&["A", "B"], 1, false);
                {
                    let mut disk = mock.0.disk.lock().unwrap();
                    disk.config.sync.gist_id = "mock-new4-gist".into();
                    disk.config.sync.gist_token = "mock-new4-token".into();
                    // 与 Mock 默认远端版本一致，避免慢机器上的首次 Inspect 自动下载。
                    disk.config.sync.gist_remote_updated_at = "remote-v2".into();
                }
                let (bridge, task) = Application::new(
                    Arc::new(mock.clone()),
                    ApplicationOptions {
                        show_settings: true,
                        ..ApplicationOptions::default()
                    },
                )
                .start();
                wait_for(&bridge, |snapshot| {
                    matches!(snapshot.startup, StartupState::Ready)
                })
                .await;
                new4_select(&bridge, selected).await;
                let names: &[&str] = if deleted { &["C"] } else { &["B", "A"] };
                *mock.0.remote_watch.lock().unwrap() = Some(new4_watchlist(names, 1, false));
                bridge
                    .send_async(UiCommand::Sync(SyncChoice::Download))
                    .await
                    .unwrap();
                let expected_order: &[&str] = if deleted {
                    &["C", "所有"]
                } else {
                    &["B", "所有", "A"]
                };
                let snapshot = wait_for(&bridge, |snapshot| {
                    new4_order(snapshot, expected_order)
                        && snapshot.settings.status == "已使用远端自选"
                        && mock.count(|call| matches!(call, Call::RemoteApply)) == 1
                })
                .await;
                assert_eq!(
                    snapshot.active_group,
                    if deleted { "所有" } else { selected },
                    "remote: selected={selected}, deleted={deleted}"
                );
                stop(bridge, task).await;
            });
        }
    }
    while let Some(case) = cases.join_next().await {
        case.unwrap();
    }
}

#[tokio::test]
async fn manual_update_check_reports_latest_version_as_notice() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let baseline = bridge
        .snapshot()
        .settings
        .notice
        .as_ref()
        .map(|notice| notice.sequence)
        .unwrap_or(0);
    bridge.send_async(UiCommand::CheckUpdates).await.unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot
            .settings
            .notice
            .as_ref()
            .is_some_and(|notice| notice.sequence > baseline)
    })
    .await;
    let notice = snapshot.settings.notice.as_ref().unwrap();
    assert!(!notice.is_error);
    assert_eq!(notice.message, "当前已是最新版本");
    assert_eq!(mock.count(|call| matches!(call, Call::CheckUpdate)), 1);
    stop(bridge, task).await;
}

#[tokio::test]
async fn manual_update_check_in_offline_mode_explains_without_request() {
    let mock = Mock::new();
    let (bridge, task) = Application::new(
        Arc::new(mock.clone()),
        ApplicationOptions {
            offline: true,
            disable_cloud_sync: true,
            show_settings: true,
            ..ApplicationOptions::default()
        },
    )
    .start();
    wait_for(&bridge, |snapshot| {
        matches!(snapshot.startup, StartupState::Offline)
    })
    .await;
    bridge.send_async(UiCommand::CheckUpdates).await.unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot
            .settings
            .notice
            .as_ref()
            .is_some_and(|notice| notice.message.contains("离线"))
    })
    .await;
    assert!(snapshot.settings.notice.as_ref().unwrap().is_error);
    assert_eq!(mock.count(|call| matches!(call, Call::CheckUpdate)), 0);
    stop(bridge, task).await;
}

#[tokio::test]
async fn manual_update_download_reports_speed_then_installs_and_quits() {
    let mock = Mock::new();
    mock.set_update_release();
    let gate = mock.hold_download();
    let (bridge, task) = ready(&mock, true).await;
    bridge.send_async(UiCommand::CheckUpdates).await.unwrap();
    wait_for(&bridge, |snapshot| {
        snapshot.update.available && !snapshot.update.downloading
    })
    .await;

    bridge
        .send_async(UiCommand::DownloadUpdate { accelerated: true })
        .await
        .unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot.update.downloading && snapshot.update.downloaded == 1024 * 1024
    })
    .await;
    assert_eq!(snapshot.update.total, Some(2 * 1024 * 1024));
    assert!(snapshot.update.speed_bytes_per_second > 0);
    assert!(snapshot.visibility.update);
    assert_eq!(
        mock.count(|call| matches!(call, Call::DownloadUpdate(true))),
        1
    );

    gate.send(()).unwrap();
    let snapshot = wait_for(&bridge, |snapshot| snapshot.quit).await;
    assert!(!snapshot.visibility.update);
    assert_eq!(
        mock.count(
            |call| matches!(call, Call::InstallUpdate(path) if path.ends_with("mock-update"))
        ),
        1
    );
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn update_install_progress_is_visible_and_install_panic_clears_busy_state() {
    let mock = Mock::new();
    mock.set_update_release();
    let (bridge, task) = ready(&mock, true).await;
    bridge.send_async(UiCommand::CheckUpdates).await.unwrap();
    wait_for(&bridge, |snapshot| snapshot.update.available).await;
    let install_gate = mock.hold_install();
    mock.panic_install();
    bridge
        .send_async(UiCommand::DownloadUpdate { accelerated: false })
        .await
        .unwrap();
    let progress = wait_for(&bridge, |snapshot| {
        snapshot
            .update
            .install_progress
            .is_some_and(|progress| progress.stage == UpdateInstallStage::Extracting)
    })
    .await;
    assert!(progress.update.installing);
    assert_eq!(progress.update.install_progress.unwrap().completed_bytes, 1);
    install_gate.send(()).unwrap();
    let failed = wait_for(&bridge, |snapshot| !snapshot.update.installing).await;
    assert!(
        failed
            .update
            .error
            .as_deref()
            .is_some_and(|error| error.contains("异常退出"))
    );
    stop(bridge, task).await;
}

#[tokio::test]
async fn update_install_failure_keeps_download_and_allows_manual_open() {
    let mock = Mock::new();
    mock.set_update_release();
    mock.fail_install("安装失败");
    let (bridge, task) = ready(&mock, true).await;
    bridge.send_async(UiCommand::CheckUpdates).await.unwrap();
    wait_for(&bridge, |snapshot| snapshot.update.available).await;
    bridge
        .send_async(UiCommand::DownloadUpdate { accelerated: false })
        .await
        .unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot.update.error.as_deref() == Some("安装失败")
    })
    .await;
    assert!(!snapshot.update.downloading);
    assert!(!snapshot.update.installing);
    assert!(!snapshot.quit);
    assert!(
        snapshot
            .update
            .path
            .as_deref()
            .is_some_and(|path| path.ends_with("mock-update"))
    );
    stop(bridge, task).await;
}

#[tokio::test]
async fn automatic_update_check_downloads_and_installs_without_prompt() {
    let mock = Mock::new();
    mock.set_update_release();
    mock.0.disk.lock().unwrap().config.update.auto_check_updates = true;
    let (bridge, task) =
        Application::new(Arc::new(mock.clone()), ApplicationOptions::default()).start();
    wait_for(&bridge, |snapshot| {
        matches!(snapshot.startup, StartupState::Ready)
    })
    .await;
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if bridge.snapshot().quit {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("automatic update should complete and quit");
    assert_eq!(
        mock.count(|call| matches!(call, Call::DownloadUpdate(false))),
        1
    );
    assert_eq!(
        mock.count(
            |call| matches!(call, Call::InstallUpdate(path) if path.ends_with("mock-update"))
        ),
        1
    );
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn window_display_uuid_persists_with_relative_geometry() {
    let mock = Mock::new();
    let (bridge, task) = ready(&mock, true).await;
    let rect = WindowRect {
        x: 120.,
        y: 75.,
        width: 760.,
        height: 280.,
    };
    bridge
        .send_async(UiCommand::SaveWindowRect {
            window: WindowKind::Floating,
            rect,
            display: "display-a".into(),
        })
        .await
        .unwrap();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot.floating_rect == Some(rect)
            && snapshot.floating_display == "display-a"
            && mock.config().appearance.window_rect_display == "display-a"
    })
    .await;
    assert_eq!(snapshot.floating_display, "display-a");
    assert_eq!(
        mock.config().appearance.window_rect,
        mystocks_domain::Rect::new(120, 75, 760, 280)
    );
    stop(bridge, task).await;
}
