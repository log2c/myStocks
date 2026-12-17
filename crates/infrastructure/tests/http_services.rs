//! 全部网络测试只连接 127.0.0.1；不读取用户配置，不使用任何真实凭证。
use chrono::NaiveDate;
use mystocks_domain::{Config, LimitDirection, NetworkConfig};
use mystocks_infrastructure::{
    Error,
    eastmoney::{
        EastMoneyBoardKind, EastMoneyBoardSort, EastMoneyEndpoints, boards, search_with_endpoint,
    },
    gist::{GistClient, GistCredentials},
    http::HttpClient,
    ths::{HotPeriod, ThsClient, ThsEndpoints},
    updater::{DownloadProgress, ReleaseAsset, UpdateChannel, UpdateEndpoints, Updater},
};
use reqwest::Url;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug)]
struct Captured {
    target: String,
    method: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}
struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    chunks: Option<Vec<(Duration, Vec<u8>)>>,
    content_length: Option<usize>,
}
impl Reply {
    fn json(value: Value) -> Self {
        Self {
            status: 200,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: serde_json::to_vec(&value).unwrap(),
            chunks: None,
            content_length: None,
        }
    }
    fn bytes(bytes: &[u8]) -> Self {
        Self {
            status: 200,
            headers: vec![],
            body: bytes.to_vec(),
            chunks: None,
            content_length: None,
        }
    }
}
struct MockServer {
    base: Url,
    captured: Arc<Mutex<Vec<Captured>>>,
    task: JoinHandle<()>,
}
impl MockServer {
    async fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let calls = captured.clone();
        let task = tokio::spawn(async move {
            for reply in replies {
                let (mut stream, _) =
                    tokio::time::timeout(Duration::from_secs(5), listener.accept())
                        .await
                        .unwrap()
                        .unwrap();
                let request = read_request(&mut stream).await;
                calls.lock().unwrap().push(request);
                let length = reply.content_length.unwrap_or_else(|| {
                    reply
                        .chunks
                        .as_ref()
                        .map(|chunks| chunks.iter().map(|(_, c)| c.len()).sum())
                        .unwrap_or(reply.body.len())
                });
                let mut head = format!(
                    "HTTP/1.1 {} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n",
                    reply.status, length
                );
                for (key, value) in reply.headers {
                    head.push_str(&format!("{key}: {value}\r\n"));
                }
                head.push_str("\r\n");
                if stream.write_all(head.as_bytes()).await.is_err() {
                    continue;
                }
                if let Some(chunks) = reply.chunks {
                    for (delay, chunk) in chunks {
                        tokio::time::sleep(delay).await;
                        if stream.write_all(&chunk).await.is_err() {
                            break;
                        }
                    }
                } else {
                    let _ = stream.write_all(&reply.body).await;
                }
                let _ = stream.shutdown().await;
            }
        });
        Self {
            base: Url::parse(&format!("http://{address}/")).unwrap(),
            captured,
            task,
        }
    }
    fn url(&self, path: &str) -> Url {
        self.base.join(path).unwrap()
    }
    async fn finish(self) -> Vec<Captured> {
        self.task.await.unwrap();
        self.captured.lock().unwrap().clone()
    }
}
async fn read_request(stream: &mut TcpStream) -> Captured {
    let mut bytes = Vec::new();
    let split;
    loop {
        let mut chunk = [0u8; 2048];
        let count = stream.read(&mut chunk).await.unwrap();
        assert!(count > 0);
        bytes.extend_from_slice(&chunk[..count]);
        if let Some(index) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            split = index + 4;
            break;
        }
        assert!(bytes.len() < 1024 * 1024);
    }
    let head = String::from_utf8(bytes[..split].to_vec()).unwrap();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap().split_whitespace();
    let method = first.next().unwrap().into();
    let target = first.next().unwrap().into();
    let headers: BTreeMap<String, String> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.to_ascii_lowercase(), value.trim().into()))
        .collect();
    let length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    while bytes.len() - split < length {
        let mut chunk = [0u8; 2048];
        let count = stream.read(&mut chunk).await.unwrap();
        assert!(count > 0);
        bytes.extend_from_slice(&chunk[..count]);
    }
    Captured {
        target,
        method,
        headers,
        body: bytes[split..split + length].to_vec(),
    }
}
fn http() -> HttpClient {
    let config = NetworkConfig {
        user_agent_mode: "custom".into(),
        user_agent: "myStocks-offline-tests".into(),
        ..Default::default()
    };
    HttpClient::with_seed(&config, 1).unwrap()
}
fn ths_endpoints(base: &Url) -> ThsEndpoints {
    ThsEndpoints {
        overview: base.join("overview").unwrap(),
        distribution: base.join("distribution").unwrap(),
        turnover: base.join("turnover").unwrap(),
        hot_stocks: base.join("heat").unwrap(),
        limit_up: base.join("limit-up").unwrap(),
        limit_down: base.join("limit-down").unwrap(),
    }
}
fn pool_page(date: &str, page: usize, total: usize, limit: usize, info: Value) -> Value {
    json!({"status_code":0,"data":{"date":date,"page":{"page":page,"total":total,"limit":limit},"info":info}})
}

#[tokio::test]
async fn eastmoney_board_empty_or_malformed_response_retries_until_data_arrives() {
    let empty = Reply::json(json!({"rc": 0, "data": {"diff": []}}));
    let malformed = Reply::bytes(b"not json");
    let valid = Reply::json(json!({
        "rc": 0,
        "data": {
            "diff": [{"f12":"BK0001","f14":"板块","f3":1.2,"f25":4.5,"f62":10}]
        }
    }));
    let server = MockServer::start(vec![empty, malformed, valid]).await;
    let endpoints = EastMoneyEndpoints {
        clist: server.url("boards"),
    };
    let rows = boards(
        &http(),
        &endpoints,
        EastMoneyBoardKind::Industry,
        EastMoneyBoardSort::ChangePct,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].code, "BK0001");
    assert_eq!(rows[0].name, "板块");
    let captured = server.finish().await;
    assert_eq!(captured.len(), 3);
    for request in captured {
        assert!(request.target.starts_with("/boards?"));
        assert!(
            request
                .target
                .contains("ut=bd1d9ddb04089700cf9c27f6f7426281")
        );
        assert_eq!(
            request.headers.get("referer").map(String::as_str),
            Some("https://quote.eastmoney.com/")
        );
    }
}

#[tokio::test]
async fn ths_pins_date_paginates_caches_and_keeps_missing_percent() {
    let server=MockServer::start(vec![
        Reply::json(pool_page("20261207",1,3,2,json!([{"code":"000001","name":"一","change_rate":10.0158},{"code":"000002","name":"二","change_rate":0}]))),
        Reply::json(pool_page("20261207",2,3,2,json!([{"code":"000003","name":"三","change_rate":"N/A"}]))),
        Reply::json(pool_page("20261207",1,0,200,json!([]))),
    ]).await;
    let client = ThsClient::with_endpoints(http(), ths_endpoints(&server.base));
    let token = CancellationToken::new();
    let date = NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
    let snapshot = client
        .limit_pool_at(LimitDirection::Up, None, date, false, &token)
        .await
        .unwrap();
    assert_eq!(snapshot.stocks.len(), 3);
    assert_eq!(snapshot.stocks[0].change_rate, Some(10.0158));
    assert_eq!(snapshot.stocks[1].change_rate, Some(0.));
    assert_eq!(snapshot.stocks[2].change_rate, None);
    assert_eq!(
        client
            .limit_pool_at(LimitDirection::Up, None, date, false, &token)
            .await
            .unwrap(),
        snapshot
    );
    assert!(
        client
            .limit_pool_at(LimitDirection::Down, None, date, false, &token)
            .await
            .unwrap()
            .stocks
            .is_empty()
    );
    let calls = server.finish().await;
    assert_eq!(calls.len(), 3);
    assert!(!calls[0].target.contains("date="));
    assert!(calls[1].target.contains("date=20261207"));
    assert!(calls[1].target.contains("limit=2"));
    assert!(calls.iter().all(|c| c.target.contains("field=199112")));
    assert_eq!(
        calls[0].headers.get("user-agent").unwrap(),
        "myStocks-offline-tests"
    );
    assert_eq!(
        calls[0].headers.get("referer").unwrap(),
        "https://data.10jqka.com.cn/"
    );
}

#[tokio::test]
async fn ths_rejects_partial_second_page_without_caching() {
    let server = MockServer::start(vec![
        Reply::json(pool_page(
            "20261208",
            1,
            2,
            1,
            json!([{"code":"000001","name":"一"}]),
        )),
        Reply::json(pool_page(
            "20261207",
            2,
            2,
            1,
            json!([{"code":"000002","name":"旧日期"}]),
        )),
        Reply::json(pool_page("20261208", 1, 0, 200, json!([]))),
    ])
    .await;
    let client = ThsClient::with_endpoints(http(), ths_endpoints(&server.base));
    let token = CancellationToken::new();
    let date = NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
    assert!(
        client
            .limit_pool_at(LimitDirection::Up, Some(date), date, false, &token)
            .await
            .is_err()
    );
    assert!(
        client
            .limit_pool_at(LimitDirection::Up, Some(date), date, false, &token)
            .await
            .unwrap()
            .stocks
            .is_empty()
    );
    assert_eq!(server.finish().await.len(), 3);
}

#[tokio::test]
async fn http_explicit_proxy_auth_and_shared_user_agent() {
    let server=MockServer::start(vec![Reply::json(json!({"status_code":0,"data":{"stock_list":[{"code":"600519","name":"贵州茅台","rise_and_fall":0,"rate":"15"}]}}))]).await;
    let config = NetworkConfig {
        proxy_type: "http".into(),
        proxy_host: "127.0.0.1".into(),
        proxy_port: server.base.port().unwrap().into(),
        proxy_user: "user".into(),
        proxy_password: "pass".into(),
        user_agent_mode: "custom".into(),
        user_agent: "proxy-fixture-agent".into(),
        ..Default::default()
    };
    let endpoints = ths_endpoints(&Url::parse("http://offline-fixture.invalid/").unwrap());
    let client = ThsClient::with_endpoints(HttpClient::with_seed(&config, 0).unwrap(), endpoints);
    let hot = client
        .hot_stocks(HotPeriod::Hour, 5, false, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(hot[0].pct, Some(0.));
    let calls = server.finish().await;
    assert!(
        calls[0]
            .target
            .starts_with("http://offline-fixture.invalid/heat?")
    );
    assert_eq!(
        calls[0].headers.get("proxy-authorization").unwrap(),
        "Basic dXNlcjpwYXNz"
    );
    assert_eq!(
        calls[0].headers.get("user-agent").unwrap(),
        "proxy-fixture-agent"
    );
}

#[tokio::test]
async fn https_proxy_rejection_preserves_the_tunnel_route_without_leaking_credentials() {
    let mut reply = Reply::bytes(b"proxy-private-response");
    reply.status = 407;
    let server = MockServer::start(vec![reply]).await;
    let config = NetworkConfig {
        proxy_type: "http".into(),
        proxy_host: "127.0.0.1".into(),
        proxy_port: server.base.port().unwrap().into(),
        proxy_user: "fixture-user".into(),
        proxy_password: "fixture-secret".into(),
        ..Default::default()
    };
    let http = HttpClient::with_seed(&config, 0).unwrap();
    let error = http
        .send(
            http.get("https://127.0.0.1:9/route-check"),
            "HTTPS proxy fixture",
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
    let calls = server.finish().await;
    assert_eq!(calls[0].method, "CONNECT");
    assert_eq!(calls[0].target, "127.0.0.1:9");
    assert!(calls[0].headers.contains_key("proxy-authorization"));
    assert!(!error.to_string().contains("fixture-secret"));
    assert!(!error.to_string().contains("proxy-private-response"));
}

#[tokio::test]
async fn socks5_http_uses_proxy_authentication_and_remote_dns() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let proxy = tokio::spawn(async move {
        let (mut stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stream.read_u8().await.unwrap(), 5);
        let count = stream.read_u8().await.unwrap();
        let mut methods = vec![0; count as usize];
        stream.read_exact(&mut methods).await.unwrap();
        assert!(methods.contains(&2));
        stream.write_all(&[5, 2]).await.unwrap();
        assert_eq!(stream.read_u8().await.unwrap(), 1);
        let length = stream.read_u8().await.unwrap();
        let mut user = vec![0; length as usize];
        stream.read_exact(&mut user).await.unwrap();
        let length = stream.read_u8().await.unwrap();
        let mut password = vec![0; length as usize];
        stream.read_exact(&mut password).await.unwrap();
        assert_eq!(user, b"fixture-user");
        assert_eq!(password, b"fixture-secret");
        stream.write_all(&[1, 0]).await.unwrap();
        let mut command = [0; 4];
        stream.read_exact(&mut command).await.unwrap();
        assert_eq!(command, [5, 1, 0, 3]);
        let length = stream.read_u8().await.unwrap();
        let mut host = vec![0; length as usize];
        stream.read_exact(&mut host).await.unwrap();
        assert_eq!(host, b"route-fixture.invalid");
        assert_eq!(stream.read_u16().await.unwrap(), 80);
        stream
            .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])
            .await
            .unwrap();
        let request = read_request(&mut stream).await;
        assert_eq!(request.target, "/route-check");
        assert!(!request.headers.contains_key("proxy-authorization"));
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .await
            .unwrap();
    });
    let config = NetworkConfig {
        proxy_type: "socks5".into(),
        proxy_host: "127.0.0.1".into(),
        proxy_port: port.into(),
        proxy_user: "fixture-user".into(),
        proxy_password: "fixture-secret".into(),
        ..Default::default()
    };
    let http = HttpClient::with_seed(&config, 0).unwrap();
    assert_eq!(
        http.bytes(
            http.get("http://route-fixture.invalid/route-check"),
            "SOCKS5 fixture",
            16,
            &CancellationToken::new(),
        )
        .await
        .unwrap(),
        b"ok"
    );
    proxy.await.unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn windows_http_uses_the_selected_interface_source_address() {
    let interface = mystocks_platform::network::interfaces()
        .unwrap()
        .into_iter()
        .find(|interface| {
            interface.is_up && interface.is_loopback && interface.ipv4_address().is_some()
        })
        .expect("Windows has an enabled IPv4 loopback interface");
    let expected = interface.ipv4_address().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, peer) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        read_request(&mut stream).await;
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .await
            .unwrap();
        peer.ip()
    });
    let config = NetworkConfig {
        network_interface: interface.stable_id,
        ..Default::default()
    };
    let http = HttpClient::with_seed(&config, 0).unwrap();
    http.send(
        http.get(format!("http://{address}/")),
        "interface fixture",
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(server.await.unwrap(), std::net::IpAddr::V4(expected));
}

#[tokio::test]
async fn updater_stable_beta_and_stream_download_progress() {
    let releases = json!([
        {"tag_name":"v0.0.7.beta8","prerelease":true},
        {"tag_name":"v0.0.7.beta10","prerelease":true},
        {"tag_name":"v0.0.8-beta.1","prerelease":true,"draft":true},
        {"tag_name":"v0.0.7","prerelease":false}
    ]);
    let server = MockServer::start(vec![
        Reply::json(json!({"tag_name":"v0.0.7","assets":[]})),
        Reply::json(releases),
        Reply::bytes(b"abcdef"),
    ])
    .await;
    let updater = Updater::with_endpoints(
        http(),
        UpdateEndpoints {
            latest: server.url("latest"),
            releases: server.url("releases"),
        },
    );
    let token = CancellationToken::new();
    assert_eq!(
        updater
            .check("0.0.7.beta7", UpdateChannel::Stable, &token)
            .await
            .unwrap()
            .unwrap()
            .tag_name,
        "v0.0.7"
    );
    assert_eq!(
        updater
            .check("0.0.7.beta7", UpdateChannel::Beta, &token)
            .await
            .unwrap()
            .unwrap()
            .tag_name,
        "v0.0.7"
    );
    let directory = tempfile::tempdir().unwrap();
    let asset = ReleaseAsset {
        name: "MyStocks-macos-release.zip".into(),
        browser_download_url: server.url("asset").to_string(),
        size: 6,
    };
    let (sender, receiver) = tokio::sync::watch::channel(DownloadProgress::default());
    let result = updater
        .download(&asset, directory.path(), false, Some(&sender), &token)
        .await
        .unwrap();
    assert_eq!(tokio::fs::read(result.path).await.unwrap(), b"abcdef");
    assert_eq!(receiver.borrow().bytes_received, 6);
    assert_eq!(receiver.borrow().bytes_total, Some(6));
    assert_eq!(server.finish().await.len(), 3);
}

#[tokio::test]
async fn canceled_and_truncated_downloads_preserve_destination_and_clean_parts() {
    let mut delayed = Reply::bytes(b"");
    delayed.chunks = Some(vec![
        (Duration::ZERO, b"abcd".to_vec()),
        (Duration::from_millis(300), b"efgh".to_vec()),
    ]);
    let mut truncated = Reply::bytes(b"abcd");
    truncated.content_length = Some(8);
    let server = MockServer::start(vec![delayed, truncated]).await;
    let updater = Updater::new(http());
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("asset.zip");
    tokio::fs::write(&target, b"previous").await.unwrap();
    let asset = ReleaseAsset {
        name: "asset.zip".into(),
        browser_download_url: server.url("asset").into(),
        size: 8,
    };
    let cancel = CancellationToken::new();
    let cloned = cancel.clone();
    let (sender, mut receiver) = tokio::sync::watch::channel(DownloadProgress::default());
    let cancellation = async move {
        loop {
            receiver.changed().await.unwrap();
            if receiver.borrow().bytes_received >= 4 {
                cloned.cancel();
                break;
            }
        }
    };
    let (result, _) = tokio::join!(
        updater.download(&asset, directory.path(), false, Some(&sender), &cancel),
        cancellation
    );
    assert!(matches!(result, Err(Error::Canceled)));
    assert_eq!(tokio::fs::read(&target).await.unwrap(), b"previous");
    assert!(
        updater
            .download(
                &asset,
                directory.path(),
                false,
                None,
                &CancellationToken::new()
            )
            .await
            .is_err()
    );
    assert_eq!(tokio::fs::read(&target).await.unwrap(), b"previous");
    assert!(
        std::fs::read_dir(directory.path())
            .unwrap()
            .all(|entry| entry.unwrap().file_name() == "asset.zip")
    );
    server.finish().await;
}

#[tokio::test]
async fn eastmoney_stock_search_uses_legacy_query_and_parses_suggestions() {
    let server = MockServer::start(vec![Reply::json(json!({"Data": [
        {"QuoteID": "1.600000", "Code": "600000", "Name": "浦发银行"},
        {"Code": "000001", "MktNum": 0, "Name": "平安银行"}
    ]}))])
    .await;
    let endpoint = server.url("api/Info/Search");
    let result = search_with_endpoint(&http(), &endpoint, "浦发 银行", &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(result.len(), 2);
    assert_eq!(result[0].code, "1.600000");
    assert_eq!(result[0].name, "浦发银行");
    assert_eq!(result[1].code, "0.000001");
    let captured = server.finish().await;
    assert_eq!(captured.len(), 1);
    assert_eq!(captured[0].method, "GET");
    let request_url = Url::parse(&format!("http://localhost{}", captured[0].target)).unwrap();
    let query: BTreeMap<_, _> = request_url.query_pairs().into_owned().collect();
    assert_eq!(query.get("type").map(String::as_str), Some("14"));
    assert_eq!(
        query.get("and14").map(String::as_str),
        Some("MultiMatch/Name,Code,PinYin/浦发 银行/true")
    );
    assert_eq!(query.get("pageIndex14").map(String::as_str), Some("1"));
    assert_eq!(query.get("pageSize14").map(String::as_str), Some("20"));
}

#[tokio::test]
async fn gist_get_patch_revision_and_truncated_raw_never_sends_token_to_raw() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let base = Url::parse(&format!("http://{address}/")).unwrap();
    let raw = base.join("raw/watchlist.yaml").unwrap().to_string();
    let captures = Arc::new(Mutex::new(Vec::new()));
    let captured = captures.clone();
    let task = tokio::spawn(async move {
        for reply in [
            Reply::json(
                json!({"updated_at":"2026-12-08T01:02:03Z","files":{"WATCHLIST.YAML":{"truncated":true,"raw_url":raw}}}),
            ),
            Reply::bytes(b"version: 1\nstocks:\n  - security: 'tdx:main:1:600519'\n"),
            Reply::json(json!({"updated_at":"2026-12-08T02:03:04Z"})),
        ] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = read_request(&mut stream).await;
            captured.lock().unwrap().push(request);
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\nETag: \"fixture\"\r\n\r\n",
                reply.body.len()
            );
            stream.write_all(header.as_bytes()).await.unwrap();
            stream.write_all(&reply.body).await.unwrap();
        }
    });
    let client = GistClient::with_api_base(http(), base).unwrap();
    let credentials = GistCredentials::new("fixture-id", "fixture-token").unwrap();
    let token = CancellationToken::new();
    let snapshot = client.fetch(&credentials, &token).await.unwrap();
    assert!(snapshot.content.contains("tdx:main:1:600519"));
    assert_eq!(snapshot.updated_at, "2026-12-08T01:02:03Z");
    let uploaded = client
        .upload(&credentials, &snapshot.content, &token)
        .await
        .unwrap();
    assert_eq!(uploaded.updated_at, "2026-12-08T02:03:04Z");
    task.await.unwrap();
    let calls = captures.lock().unwrap();
    assert_eq!(
        calls[0].headers.get("authorization").unwrap(),
        "Bearer fixture-token"
    );
    assert!(!calls[1].headers.contains_key("authorization"));
    assert_eq!(calls[2].method, "PATCH");
    let body: Value = serde_json::from_slice(&calls[2].body).unwrap();
    assert_eq!(body.as_object().unwrap().len(), 1);
    assert!(
        body["files"]["watchlist.yaml"]["content"]
            .as_str()
            .unwrap()
            .contains("tdx:main:1:600519")
    );
}

#[tokio::test]
async fn gist_conflict_and_http_failure_do_not_expose_remote_body() {
    let server=MockServer::start(vec![Reply::json(json!({"updated_at":"2026-12-08T02:00:00Z","files":{"watchlist.yaml":{"content":"version: 1\nstocks: []\n"}}}))]).await;
    let client = GistClient::with_api_base(http(), server.base.clone()).unwrap();
    let credentials = GistCredentials::new("fixture-id", "fixture-token").unwrap();
    assert!(matches!(
        client
            .upload_if_unchanged(
                &credentials,
                "version: 1\nstocks: []",
                Some("2026-12-08T01:00:00Z"),
                None,
                &CancellationToken::new()
            )
            .await,
        Err(Error::SyncConflict)
    ));
    assert_eq!(server.finish().await.len(), 1);
    let mut reply = Reply::json(
        json!({"message":"Validation Failed","errors":[{"message":"fixture-token private remote content"}]}),
    );
    reply.status = 400;
    let server = MockServer::start(vec![reply]).await;
    let client = GistClient::with_api_base(http(), server.base.clone()).unwrap();
    let error = client
        .upload(
            &credentials,
            "version: 1\nstocks: []",
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("400"));
    assert!(error.to_string().contains("参数校验失败"));
    assert!(!error.to_string().contains("fixture-token"));
    assert!(!error.to_string().contains("private remote content"));
    server.finish().await;

    let mut reply = Reply::json(json!({"message":"fixture-token private remote content"}));
    reply.status = 400;
    let server = MockServer::start(vec![reply]).await;
    let client = GistClient::with_api_base(http(), server.base.clone()).unwrap();
    let error = client
        .upload(
            &credentials,
            "version: 1\nstocks: []",
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("400"));
    assert!(!error.to_string().contains("fixture-token"));
    assert!(!error.to_string().contains("private remote content"));
    server.finish().await;

    let mut reply = Reply::bytes(b"{}");
    reply.status = 400;
    reply.content_length = Some(16 * 1024);
    let server = MockServer::start(vec![reply]).await;
    let client = GistClient::with_api_base(http(), server.base.clone()).unwrap();
    let error = client
        .upload(
            &credentials,
            "version: 1\nstocks: []",
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("400"));
    assert!(!error.to_string().contains("{}"));
    server.finish().await;

    let mut reply = Reply::json(json!({"message":"fixture-token private remote content"}));
    reply.status = 400;
    let server = MockServer::start(vec![reply]).await;
    let client = GistClient::with_api_base(http(), server.base.clone()).unwrap();
    let error = client
        .upload(
            &credentials,
            "version: 1\nstocks: []",
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("400"));
    assert!(!error.to_string().contains("fixture-token"));
    assert!(!error.to_string().contains("private remote content"));
    server.finish().await;

    let mut reply = Reply::bytes(b"{}");
    reply.status = 400;
    reply.content_length = Some(16 * 1024);
    let server = MockServer::start(vec![reply]).await;
    let client = GistClient::with_api_base(http(), server.base.clone()).unwrap();
    let error = client
        .upload(
            &credentials,
            "version: 1\nstocks: []",
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("400"));
    assert!(!error.to_string().contains("{}"));
    server.finish().await;

    let mut reply = Reply::json(json!({"message":"fixture-token private remote content"}));
    reply.status = 403;
    let server = MockServer::start(vec![reply]).await;
    let client = GistClient::with_api_base(
        HttpClient::from_config(&Config::default()).unwrap(),
        server.base.clone(),
    )
    .unwrap();
    let error = client
        .fetch(&credentials, &CancellationToken::new())
        .await
        .unwrap_err();
    assert!(!error.to_string().contains("fixture-token"));
    assert!(!error.to_string().contains("private remote content"));
    server.finish().await;
}
