use super::*;
use std::{
    fs,
    sync::atomic::{AtomicU64, Ordering},
};

static TEST_SEQUENCE: AtomicU64 = AtomicU64::new(1);
struct IsolatedDirectory(PathBuf);
impl IsolatedDirectory {
    fn new() -> Self {
        let sequence = TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "mystocks-services-{}-{stamp}-{sequence}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn services(&self) -> Services {
        Services::new(Some(self.0.clone())).unwrap()
    }
}
impl Drop for IsolatedDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn composition_is_send_sync_and_constructs_before_tokio_runtime() {
    fn require_send_sync<T: Send + Sync>() {}
    require_send_sync::<Services>();
    let directory = IsolatedDirectory::new();
    let services = directory.services();
    let address = services.instance_path().as_os_str().to_owned();
    assert_eq!(
        services.instance_path(),
        directory.0.join("data/myStocks.lock")
    );
    assert!(services.instance_path().parent().unwrap().is_dir());
    assert!(!services.inner.paths.settings_file.exists());
    assert!(!services.inner.paths.data_file.exists());
    let cloned = services.clone();
    assert_eq!(cloned.instance_path().as_os_str(), address);
}

#[tokio::test]
async fn offline_load_and_diagnostics_never_build_network_services() {
    let directory = IsolatedDirectory::new();
    let services = directory.services();
    let loaded = services.load().await.unwrap();
    assert!(!loaded.watchlist.stocks.is_empty());
    assert!(read(&services.inner.network).is_none());
    assert!(lock(&services.inner.quotes).push.is_none());
    services.check(true).await.unwrap();
    assert!(read(&services.inner.network).is_none());
    assert!(services.inner.shutdown.is_cancelled());
    let logger = lock(&services.inner.logger).clone().unwrap();
    assert!(
        logger
            .log(
                mystocks_infrastructure::logging::LogLevel::Info,
                "after shutdown"
            )
            .is_err()
    );
    let log = fs::read_dir(&services.inner.paths.log_dir)
        .unwrap()
        .find_map(|entry| {
            let path = entry.ok()?.path();
            (path.extension()?.to_str()? == "log").then_some(path)
        })
        .unwrap();
    assert!(
        fs::read_to_string(log)
            .unwrap()
            .contains("myStocks shutdown")
    );
}

#[tokio::test]
async fn empty_node_pool_materializes_the_builtin_servers() {
    let directory = IsolatedDirectory::new();
    let services = directory.services();
    let loaded = services.load().await.unwrap();
    assert_eq!(
        loaded.config.tdx.main_server_pool,
        tdx::default_main_servers()
            .iter()
            .map(tdx::Server::address)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        loaded.config.tdx.ex_server_pool,
        tdx::default_extended_servers()
            .iter()
            .map(tdx::Server::address)
            .collect::<Vec<_>>()
    );
    services.shutdown().await;
}

#[tokio::test]
async fn malformed_local_documents_are_retained_byte_for_byte() {
    let directory = IsolatedDirectory::new();
    let services = directory.services();
    let path = services.inner.paths.data_file.clone();
    let malformed = b"stocks: [unterminated";
    fs::write(&path, malformed).unwrap();
    assert!(services.load().await.is_err());
    assert!(
        services
            .save_watchlist(&Watchlist::default())
            .await
            .is_err()
    );
    assert!(
        services
            .replace_watchlist_text("ver: 1\nstocks: []\n")
            .await
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), malformed);
    services.shutdown().await;
}

#[tokio::test]
async fn config_and_indexes_commit_together_and_watchlist_retains_extensions() {
    let directory = IsolatedDirectory::new();
    let services = directory.services();
    let mut loaded = services.load().await.unwrap();
    loaded.config.refresh.poll_ms = 1700;
    loaded.indexes.truncate(1);
    services
        .save_config(&loaded.config, &loaded.indexes)
        .await
        .unwrap();
    assert_eq!(
        services
            .inner
            .config_store
            .load_config()
            .unwrap()
            .refresh
            .poll_ms,
        1700
    );
    assert_eq!(
        services
            .inner
            .config_store
            .load_watch_indexes()
            .unwrap()
            .items,
        loaded.indexes
    );
    services.replace_watchlist_text("ver: 1\nfuture_setting: keep\nstocks:\n  - {code: '90.BK0420', metadata: retained}\n  - {code: sh600519, name: 茅台, cost: '123.456789'}\ngroups:\n  - {name: Group, stocks: ['90.BK0420', sh600519]}\n").await.unwrap();
    let list = services.load().await.unwrap().watchlist;
    let mut edited = list.clone();
    edited.stocks.retain(|item| item.security.is_supported());
    edited.stocks[0].cost = Some(234.123456);
    services.save_watchlist(&edited).await.unwrap();
    let text = services.watchlist_text().await.unwrap();
    assert!(text.contains("future_setting: keep"));
    assert!(text.contains("metadata: retained"));
    assert!(text.contains("90.BK0420"));
    assert!(text.contains("234.123456"));
    let before = fs::read(&services.inner.paths.settings_file).unwrap();
    let mut invalid = loaded.config;
    invalid.tdx.main_auto_select = false;
    invalid.tdx.main_server.clear();
    assert!(services.save_config(&invalid, &[]).await.is_err());
    assert_eq!(
        fs::read(&services.inner.paths.settings_file).unwrap(),
        before
    );
    services.shutdown().await;
}

#[tokio::test]
async fn configuration_replaces_shared_http_services_and_cancels_prior_network_epoch() {
    let directory = IsolatedDirectory::new();
    let services = directory.services();
    let mut config = Config::default();
    config.network.user_agent_mode = "custom".into();
    config.network.user_agent = "fixture-agent-one".into();
    services.configure(&config).await.unwrap();
    let epoch = services.generation();
    let cancel = services.request_cancel();
    let first = services.network().unwrap();
    assert_eq!(first.http.user_agent(), "fixture-agent-one");
    config.network.user_agent = "fixture-agent-two".into();
    config.tdx.main_server_pool = vec!["127.0.0.1:17709".into()];
    services.configure(&config).await.unwrap();
    assert!(cancel.is_cancelled());
    assert!(services.generation() > epoch);
    assert_eq!(
        services.network().unwrap().http.user_agent(),
        "fixture-agent-two"
    );
    assert_eq!(services.inner.tdx.config().main.servers.len(), 1);
    let stable = services.generation();
    config.appearance.show_grid = true;
    services.configure(&config).await.unwrap();
    assert_eq!(services.generation(), stable);
    services.shutdown().await;
}

#[tokio::test]
async fn incomplete_proxy_is_rejected_without_changing_persisted_settings() {
    let directory = IsolatedDirectory::new();
    let services = directory.services();
    let loaded = services.load().await.unwrap();
    services
        .save_config(&loaded.config, &loaded.indexes)
        .await
        .unwrap();
    let before = fs::read(&services.inner.paths.settings_file).unwrap();
    for proxy_type in ["http", "socks5"] {
        let mut config = loaded.config.clone();
        config.network.proxy_type = proxy_type.into();
        config.network.proxy_password = "fixture-secret".into();
        let error = services
            .save_config(&config, &loaded.indexes)
            .await
            .unwrap_err();
        assert!(error.message.contains("代理主机"));
        assert!(!error.message.contains("fixture-secret"));
        config.network.proxy_host = "127.0.0.1".into();
        for port in [0, -1, 65536] {
            config.network.proxy_port = port;
            assert!(mapping::tdx_config(&config).is_err());
            assert!(
                services
                    .save_config(&config, &loaded.indexes)
                    .await
                    .is_err()
            );
            assert_eq!(
                fs::read(&services.inner.paths.settings_file).unwrap(),
                before
            );
        }
    }
    services.shutdown().await;
}

#[cfg(windows)]
#[test]
fn tdx_mapping_preserves_the_selected_adapter_guid() {
    let interface = mystocks_platform::network::interfaces()
        .unwrap()
        .into_iter()
        .find(|interface| interface.is_up)
        .expect("Windows has an enabled network interface");
    let mut config = Config::default();
    config.network.network_interface = interface.stable_id.clone();
    let mapped = mapping::tdx_config(&config).unwrap();
    assert_eq!(
        mapped.network.interface.as_deref(),
        Some(interface.stable_id.as_str())
    );
}

#[tokio::test]
async fn changing_proxy_replaces_the_shared_http_route() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    async fn proxy(body: &'static str) -> (u16, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task =
            tokio::spawn(async move {
                let (mut stream, _) =
                    tokio::time::timeout(Duration::from_secs(5), listener.accept())
                        .await
                        .unwrap()
                        .unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    assert!(request.len() < 8192);
                    request.push(stream.read_u8().await.unwrap());
                }
                stream
                .write_all(format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                ).as_bytes())
                .await
                .unwrap();
                String::from_utf8(request).unwrap()
            });
        (port, task)
    }

    let directory = IsolatedDirectory::new();
    let services = directory.services();
    let (first_port, first_proxy) = proxy("first").await;
    let (second_port, second_proxy) = proxy("second").await;
    let mut config = Config::default();
    config.network.proxy_type = "http".into();
    config.network.proxy_host = "127.0.0.1".into();
    for (port, expected) in [
        (first_port, b"first".as_slice()),
        (second_port, b"second".as_slice()),
    ] {
        config.network.proxy_port = port.into();
        services.configure(&config).await.unwrap();
        let http = services.network().unwrap().http;
        let body = http
            .bytes(
                http.get("http://127.0.0.1:9/route-check"),
                "proxy route fixture",
                128,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(body, expected);
    }
    for task in [first_proxy, second_proxy] {
        assert!(
            task.await
                .unwrap()
                .starts_with("GET http://127.0.0.1:9/route-check HTTP/1.1")
        );
    }
    services.shutdown().await;
}

#[tokio::test]
async fn canceled_chart_and_update_do_not_connect() {
    let directory = IsolatedDirectory::new();
    let services = directory.services();
    let item = WatchItem::new(SecurityId::parse("sh600519").unwrap(), "茅台");
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(
        services
            .chart(&item, ChartPeriod::Day, cancel.clone())
            .await
            .is_err()
    );
    let (progress, _) = mpsc::channel(1);
    assert!(
        services
            .download_update(&UpdateRelease::default(), false, progress, cancel)
            .await
            .is_err()
    );
    assert!(read(&services.inner.network).is_none());
    services.shutdown().await;
}

/// Explicit acceptance check against the production TDX and THS endpoints. The
/// temporary profile has no credentials; this test never calls any Gist method.
#[tokio::test]
#[ignore = "explicit live market/THS acceptance; requires network"]
async fn live_market_reports_real_ths_fields_and_errors() {
    use mystocks_domain::LimitDirection;
    use mystocks_infrastructure::ths::HotPeriod;
    use tokio::time::{Instant as TokioInstant, timeout_at};

    let directory = IsolatedDirectory::new();
    let services = directory.services();
    let result: anyhow::Result<()> = async {
        let loaded = services.load().await?;
        anyhow::ensure!(loaded.config.sync.gist_id.is_empty() && loaded.config.sync.gist_token.is_empty(), "isolated live profile unexpectedly contains Gist credentials");
        services.configure(&loaded.config).await?;
        println!("live market main server: {}", services.prepare(false).await?);

        let started = TokioInstant::now();
        let deadline = started + Duration::from_secs(90);
        let mut view = timeout_at(deadline, services.market(true)).await??;
        let mut last_report = String::new();
        loop {
            let report = format!("elapsed={:.1}s loading={} counts={:?}/{:?}/{:?} timeline={} distribution={} turnover={:?} sectors={} concepts={} hour={} day={} limit_up={} limit_down={} errors={:?}",
                started.elapsed().as_secs_f32(), view.loading, view.summary.up, view.summary.flat, view.summary.down,
                view.timeline.len(), view.distribution.len(), view.summary.turnover, view.sectors.len(), view.concepts.len(),
                view.hot_hour.len(), view.hot_day.len(), view.limit_up.len(), view.limit_down.len(), view.error);
            // Print each poll: elapsed time and endpoint completion remain visible
            // even when a slow or failing source keeps the same partial snapshot.
            if report != last_report { println!("{report}"); last_report = report; }
            if !view.loading { break; }
            anyhow::ensure!(TokioInstant::now() < deadline, "live market still loading after 90 seconds; last snapshot: {last_report}");
            tokio::time::sleep_until((TokioInstant::now() + Duration::from_millis(500)).min(deadline)).await;
            view = timeout_at(deadline, services.market(false)).await.map_err(|_| anyhow::anyhow!("live market polling exceeded 90 seconds; last snapshot: {last_report}"))??;
        }
        println!("final live market summary: {}", serde_json::to_string(&view.summary)?);
        println!("final timeline: count={} first={:?} last={:?}", view.timeline.len(), view.timeline.first(), view.timeline.last());
        println!("final distribution: {:?}", view.distribution);
        for (name, rows) in [("sectors", &view.sectors),("concepts", &view.concepts),("hour", &view.hot_hour),("day", &view.hot_day)] {
            println!("final {name}: count={} first={:?}", rows.len(), rows.first());
        }
        println!("final limit_up: count={} first={:?}", view.limit_up.len(), view.limit_up.first());
        println!("final limit_down: count={} first={:?}", view.limit_down.len(), view.limit_down.first());
        println!("final market errors: {:?}", view.error);

        // Overview/distribution can fall back to TDX. Verify THS itself as well so
        // a working fallback never hides an unavailable endpoint or parser error.
        // Successful sources use their existing HTTP caches; none are mock URLs.
        let network = services.network()?;
        let cancel = services.request_cancel();
        let sources = timeout_at(deadline, async {
            tokio::join!(
                network.ths.overview(false, &cancel),
                network.ths.distribution(false, &cancel),
                network.ths.turnover(false, &cancel),
                network.ths.hot_stocks(HotPeriod::Hour, 30, false, &cancel),
                network.ths.hot_stocks(HotPeriod::Day, 30, false, &cancel),
                network.ths.limit_pool(LimitDirection::Up, None, false, &cancel),
                network.ths.limit_pool(LimitDirection::Down, None, false, &cancel),
            )
        }).await.map_err(|_| anyhow::anyhow!("live THS source diagnostics exceeded the 90-second budget"))?;
        let mut unavailable = Vec::new();
        match sources.0 {
            Ok(value) => println!("THS overview: timeline={} counts={:?}/{:?}/{:?} updated={:?}", value.overview_timeline.len(), value.up_count,value.flat_count,value.down_count,value.last_updated_at_ms),
            Err(error) => { println!("THS overview UNAVAILABLE: {error}"); unavailable.push(format!("THS overview: {error}")); }
        }
        match sources.1 {
            Ok(value) => println!("THS distribution: buckets={} counts={:?}/{:?}/{:?}", value.distribution.len(),value.up_count,value.flat_count,value.down_count),
            Err(error) => { println!("THS distribution UNAVAILABLE: {error}"); unavailable.push(format!("THS distribution: {error}")); }
        }
        match sources.2 {
            Ok(value) => println!("THS turnover: {value:?}"),
            Err(error) => { println!("THS turnover UNAVAILABLE: {error}"); unavailable.push(format!("THS turnover: {error}")); }
        }
        for (name, source) in [("hour", sources.3),("day", sources.4)] {
            match source {
                Ok(values) if !values.is_empty() => println!("THS {name}: count={} first={:?}",values.len(),values.first()),
                Ok(_) => { println!("THS {name} UNAVAILABLE: empty list"); unavailable.push(format!("THS {name}: empty list")); }
                Err(error) => { println!("THS {name} UNAVAILABLE: {error}"); unavailable.push(format!("THS {name}: {error}")); }
            }
        }
        for (name, source) in [("limit_up", sources.5),("limit_down", sources.6)] {
            match source {
                Ok(value) => println!("THS {name}: trade_date={:?} stocks={}",value.trade_date,value.stocks.len()),
                Err(error) => { println!("THS {name} UNAVAILABLE: {error}"); unavailable.push(format!("THS {name}: {error}")); }
            }
        }
        if view.summary.up.is_none() || view.summary.flat.is_none() || view.summary.down.is_none() { unavailable.push("market breadth contains missing counts".into()); }
        if view.timeline.is_empty() { unavailable.push("market timeline is empty".into()); }
        if view.distribution.is_empty() { unavailable.push("market distribution is empty".into()); }
        if !view.summary.turnover.is_some_and(|value|value.is_finite() && value>=0.0) { unavailable.push("market turnover is missing/invalid".into()); }
        for (name,rows) in [("sectors",&view.sectors),("concepts",&view.concepts),("hour",&view.hot_hour),("day",&view.hot_day)] {
            if rows.is_empty() { unavailable.push(format!("market {name} is empty")); }
        }
        if view.limit_up.is_empty() && view.summary.limit_up != Some(0) { unavailable.push("market limit_up pool is empty without a verified zero count".into()); }
        if view.limit_down.is_empty() && view.summary.limit_down != Some(0) { unavailable.push("market limit_down pool is empty without a verified zero count".into()); }
        if let Some(error) = view.error { unavailable.push(format!("market snapshot errors: {error}")); }
        anyhow::ensure!(unavailable.is_empty(), "live market endpoints unavailable:\n{}", unavailable.join("\n"));
        Ok(())
    }.await;
    services.shutdown().await;
    result.unwrap();
}
