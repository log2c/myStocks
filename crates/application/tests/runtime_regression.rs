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
    probes: Mutex<VecDeque<oneshot::Receiver<ServiceResult<Vec<RankedRow>>>>>,
    markets: Mutex<VecDeque<oneshot::Receiver<ServiceResult<MarketView>>>>,
    remotes: Mutex<VecDeque<oneshot::Receiver<ServiceResult<RemoteData>>>>,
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
            probes: Mutex::new(VecDeque::new()),
            markets: Mutex::new(VecDeque::new()),
            remotes: Mutex::new(VecDeque::new()),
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
    fn config(&self) -> Config {
        self.0.disk.lock().unwrap().config.clone()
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
            .push(Call::Configure(config.sync.gist_id.clone()));
        if let Some(result) = gated(&self.0.configurations).await {
            result?;
        }
        *self.0.configured.lock().unwrap() = config.clone();
        Ok(())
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
        if let Some(result) = gated(&self.0.quotes).await {
            return result;
        }
        Ok(QuoteBatch {
            patches: items
                .iter()
                .map(|item| {
                    let mut patch = QuotePatch::new(item.security.clone());
                    patch.name = Some(item.name.clone());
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
        Ok(None)
    }
    async fn download_update(
        &self,
        _release: &UpdateRelease,
        _accelerated: bool,
        _progress: mpsc::Sender<DownloadProgress>,
        _cancel: CancellationToken,
    ) -> ServiceResult<PathBuf> {
        Ok(PathBuf::from("/tmp/mock-update"))
    }
    async fn open_path(&self, _path: &str) -> ServiceResult<()> {
        Ok(())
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
async fn ready(mock: &Mock, settings: bool) -> (UiBridge, tokio::task::JoinHandle<()>) {
    let (bridge, task) = Application::new(
        Arc::new(mock.clone()),
        ApplicationOptions {
            disable_cloud_sync: true,
            show_settings: settings,
            ..ApplicationOptions::default()
        },
    )
    .start();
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
fn setting(snapshot: &AppSnapshot, key: &str) -> serde_json::Value {
    snapshot
        .settings
        .sections
        .iter()
        .flat_map(|section| &section.fields)
        .find(|field| field.key == key)
        .unwrap()
        .value
        .clone()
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
            key: "appearance.opacity".into(),
            value: json!(0.45),
        })
        .await
        .unwrap();
    bridge
        .send_async(UiCommand::SaveWindowRect {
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
    assert_eq!(setting(&snapshot, "appearance.opacity"), json!(0.45));
    assert_eq!(mock.config().appearance.opacity, 0.9);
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
    for x in [200.0, 300.0, 400.0] {
        bridge
            .send_async(UiCommand::SaveWindowRect {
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
    wait_for(&bridge, |_| {
        mock.count(|call| matches!(call, Call::SaveConfig(_))) == 1
    })
    .await;
    first.send(Ok(())).unwrap();
    wait_for(&bridge, |_| mock.config().appearance.window_rect.x == 400).await;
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
        ..ChartData::default()
    }));
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(bridge.snapshot().chart.pre_close, Some(20.0));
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
        mock.count(|call| matches!(call, Call::Prepare(true))) == 1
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
    stop(bridge, task).await;
}

#[tokio::test]
async fn initial_remote_pull_records_baseline_and_does_not_mark_file_for_upload() {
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
            show_settings: true,
            ..ApplicationOptions::default()
        },
    )
    .start();
    let snapshot = wait_for(&bridge, |snapshot| {
        snapshot
            .rows
            .first()
            .is_some_and(|row| row.code == "tdx:main:0:000001")
            && mock.config().sync.gist_remote_updated_at == "remote-v2"
    })
    .await;
    assert!(snapshot.visibility.settings);
    assert_eq!(
        setting(&snapshot, "sync.gist_remote_updated_at"),
        json!("remote-v2")
    );
    assert!(
        mock.calls()
            .iter()
            .any(|call| matches!(call, Call::RemoteFetch(id) if id == "saved-gist"))
    );
    tokio::time::sleep(Duration::from_millis(2200)).await;
    assert_eq!(mock.count(|call| matches!(call, Call::RemoteUpload(_))), 0);
    assert_eq!(mock.count(|call| matches!(call, Call::Load)), 2);
    stop(bridge, task).await;
}

#[tokio::test]
async fn probes_use_unsaved_network_and_server_drafts_then_restore_committed_config() {
    for extended in [false, true] {
        let mock = Mock::new();
        let (bridge, task) = ready(&mock, true).await;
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
        assert_eq!(mock.count(|call| matches!(call, Call::SaveConfig(_))), 0);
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
            key: "appearance.opacity".into(),
            value: json!(0.55),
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
        !snapshot.visibility.settings && mock.config().sync.gist_id == "draft-gist"
    })
    .await;
    assert_eq!(mock.config().sync.gist_remote_updated_at, "uploaded-v3");
    assert_eq!(mock.config().appearance.opacity, 0.55);
    assert!(
        mock.calls()
            .iter()
            .any(|call| matches!(call, Call::Configure(id) if id == "draft-gist"))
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
            key: "appearance.opacity".into(),
            value: json!(0.4),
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
