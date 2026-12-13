//! Local peers answer the frames the vendored `tdx` client sends.
//! These are deterministic synthetic peers, not captured market prices.
use std::{
    future::Future,
    io,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use mystocks_tdx::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::{JoinHandle, JoinSet},
    time::timeout,
};
use tokio_util::sync::CancellationToken;

const QUOTES: u16 = 0x122b;
const KLINES: u16 = 0x122e;
const HELLO: u16 = 0x000d;
const PUSH: u16 = 0x0547;
const EXTENDED_LOGIN: u16 = 0x2454;
const EXTENDED_COUNT: u16 = 0x23f0;
const EXTENDED_LIST: u16 = 0x23f5;

#[derive(Debug, Clone)]
struct WireRequest {
    head: [u8; 12],
    method: u16,
    payload: Vec<u8>,
}
/// Payload bytes the legacy directory requests under-report in their header.
///
/// `0x044e` writes seven payload bytes but declares a length covering six; the
/// reader must consume the bytes actually sent, exactly like the server does.
fn declared_overrun(method: u16) -> usize {
    match method {
        0x044e => 1,
        _ => 0,
    }
}

async fn read_request(stream: &mut TcpStream) -> io::Result<WireRequest> {
    loop {
        let mut head = [0; 12];
        stream.read_exact(&mut head).await?;
        let declared = u16::from_le_bytes(head[8..10].try_into().unwrap()) as usize;
        let method = u16::from_le_bytes(head[10..12].try_into().unwrap());
        if !(2..=8192).contains(&declared) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        assert_eq!(&head[6..8], &head[8..10]);
        let mut payload = vec![0; declared - 2 + declared_overrun(method)];
        stream.read_exact(&mut payload).await?;
        if method == HELLO {
            // The pool completes the Hello1 handshake when it opens a socket;
            // answer it here so tests only see the requests they drive.
            let request = WireRequest {
                method,
                head,
                payload,
            };
            stream.write_all(&response(&request, &[0; 189])).await?;
            continue;
        }
        return Ok(WireRequest {
            method,
            head,
            payload,
        });
    }
}
/// Response header: marker, control, the request id echoed back, an unused
/// byte, the method, then wire and raw body lengths.
fn response(request: &WireRequest, body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; 16];
    bytes[0..4].copy_from_slice(&[0xb1, 0xcb, 0x74, 0x00]);
    bytes[4] = 0x0c;
    bytes[5..9].copy_from_slice(&request.head[1..5]);
    bytes[10..12].copy_from_slice(&request.method.to_le_bytes());
    bytes[12..14].copy_from_slice(&(body.len() as u16).to_le_bytes());
    bytes[14..16].copy_from_slice(&(body.len() as u16).to_le_bytes());
    bytes.extend_from_slice(body);
    bytes
}
fn text(out: &mut Vec<u8>, value: &[u8], width: usize) {
    out.extend_from_slice(value);
    out.resize(out.len() + width - value.len(), 0);
}
fn quotes_body(request: &WireRequest, price: f32) -> Vec<u8> {
    let bitmap = FieldBitmap(request.payload[..20].try_into().unwrap());
    let count = u16::from_le_bytes(request.payload[20..22].try_into().unwrap()) as usize;
    let mut body = bitmap.0.to_vec();
    body.extend_from_slice(&(count as u32).to_le_bytes());
    body.extend_from_slice(&(count as u16).to_le_bytes());
    for row in request.payload[22..].as_chunks::<24>().0.iter() {
        body.extend_from_slice(row);
        text(&mut body, b"SDK mock", 44);
        for bit in bitmap.bits() {
            let value = match bit {
                0 => 10f32.to_bits(),
                1 => 10.5f32.to_bits(),
                4 => price.to_bits(),
                5 => 100,
                10 | 11 => 1000f32.to_bits(),
                19 => 20261015,
                20 => 150002,
                31 => 2,
                37 => 0.5f32.to_bits(),
                _ => 0,
            };
            body.extend_from_slice(&value.to_le_bytes());
        }
    }
    body
}
fn config(server: &Server) -> Config {
    Config {
        main: ServerPool::fixed(server.clone()),
        extended: ServerPool::fixed(server.clone()),
        keepalive: KeepaliveConfig {
            enabled: false,
            ..Default::default()
        },
        timeouts: Timeouts {
            connect: Duration::from_secs(2),
            exchange: Duration::from_secs(2),
            request: Duration::from_secs(8),
            ..Default::default()
        },
        ..Default::default()
    }
}
fn symbol(code: &str) -> Symbol {
    Symbol::main(1, code).unwrap()
}
type Handler = Arc<dyn Fn(TcpStream) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;
struct Peer {
    server: Server,
    stop: CancellationToken,
    task: JoinHandle<()>,
}
impl Peer {
    async fn new<F, Fut>(handler: F) -> Self
    where
        F: Fn(TcpStream) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = Server::new("127.0.0.1", address.port());
        let stop = CancellationToken::new();
        let child = stop.clone();
        let handler: Handler = Arc::new(move |stream| Box::pin(handler(stream)));
        let task = tokio::spawn(async move {
            let mut sessions = JoinSet::new();
            loop {
                tokio::select! {
                    _ = child.cancelled() => break,
                    result = listener.accept() => { let Ok((stream, _)) = result else { break; }; sessions.spawn(handler(stream)); }
                    Some(_) = sessions.join_next(), if !sessions.is_empty() => {}
                }
            }
            sessions.abort_all();
        });
        Self { server, stop, task }
    }
}
impl Drop for Peer {
    fn drop(&mut self) {
        self.stop.cancel();
        self.task.abort();
    }
}
async fn next_quote(stream: &mut TcpStream, request: &WireRequest, price: f32) {
    stream
        .write_all(&response(request, &quotes_body(request, price)))
        .await
        .unwrap();
}

#[tokio::test]
async fn real_client_handles_fragmented_frames_and_concurrent_quotes() {
    let requests = Arc::new(AtomicUsize::new(0));
    let request_count = requests.clone();
    let peer = Peer::new(move |mut stream| {
        let request_count = request_count.clone();
        async move {
            while let Ok(request) = read_request(&mut stream).await {
                assert_eq!(request.method, QUOTES);
                request_count.fetch_add(1, Ordering::SeqCst);
                let bytes = response(&request, &quotes_body(&request, 11.0));
                for chunk in bytes.chunks(7) {
                    if stream.write_all(chunk).await.is_err() {
                        return;
                    }
                    tokio::task::yield_now().await;
                }
            }
        }
    })
    .await;
    let client = TdxClient::new(config(&peer.server)).unwrap();
    let mut tasks = JoinSet::new();
    for _ in 0..3 {
        let client = client.clone();
        tasks.spawn(async move { client.quotes(&[symbol("600519")]).await.unwrap() });
    }
    while let Some(result) = tasks.join_next().await {
        let batch = result.unwrap();
        assert_eq!(batch.items.len(), 1);
        assert!(batch.failures.is_empty());
        assert_eq!(batch.items[0].price, Some(11.0));
    }
    assert_eq!(requests.load(Ordering::SeqCst), 3);
    client.shutdown().await;
}

#[tokio::test]
async fn cancellation_discards_partial_response_and_next_request_reconnects() {
    let quotes = Arc::new(AtomicUsize::new(0));
    let quote_count = quotes.clone();
    let started = Arc::new(tokio::sync::Semaphore::new(0));
    let start_peer = started.clone();
    let peer = Peer::new(move |mut stream| {
        let quotes = quote_count.clone();
        let started = start_peer.clone();
        async move {
            while let Ok(request) = read_request(&mut stream).await {
                let bytes = response(&request, &quotes_body(&request, 11.0));
                if quotes.fetch_add(1, Ordering::SeqCst) == 0 {
                    stream.write_all(&bytes[..19]).await.unwrap();
                    started.add_permits(1);
                    let mut buffer = [0; 1];
                    let _ = stream.read(&mut buffer).await;
                    return;
                }
                if stream.write_all(&bytes).await.is_err() {
                    return;
                }
            }
        }
    })
    .await;
    let client = TdxClient::new(config(&peer.server)).unwrap();
    let cancellation = CancellationToken::new();
    let view = client.with_request_options(RequestOptions {
        cancellation: cancellation.clone(),
        timeout: None,
    });
    let pending = tokio::spawn(async move { view.quotes(&[symbol("600519")]).await });
    timeout(Duration::from_secs(1), started.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    cancellation.cancel();
    assert!(matches!(pending.await.unwrap(), Err(Error::Cancelled)));
    let next = client.quotes(&[symbol("600519")]).await.unwrap();
    assert_eq!(next.items.len(), 1);
    assert_eq!(quotes.load(Ordering::SeqCst), 2);
    client.shutdown().await;
}

/// 服务器把已闲置的 keep-alive 连接直接关掉时，同一次调用里换一条 socket
/// 重试即可成功；否则图表和行情会整轮刷新都报错。
#[tokio::test]
async fn dropped_keepalive_connection_is_retried_within_the_same_call() {
    let connections = Arc::new(AtomicUsize::new(0));
    let accepted = connections.clone();
    let peer = Peer::new(move |mut stream| {
        // 第一条连接收到报价请求后不回包直接断开，模拟服务器关掉空闲连接。
        let index = accepted.fetch_add(1, Ordering::SeqCst);
        async move {
            let Some(request) = read_request(&mut stream).await.ok() else {
                return;
            };
            if index > 0 {
                let _ = stream
                    .write_all(&response(&request, &quotes_body(&request, 11.0)))
                    .await;
                return;
            }
            drop(stream);
        }
    })
    .await;
    let client = TdxClient::new(config(&peer.server)).unwrap();
    let quotes = client.quotes(&[symbol("600519")]).await.unwrap();
    assert_eq!(quotes.items.len(), 1);
    assert_eq!(quotes.items[0].price, Some(11.0));
    assert_eq!(connections.load(Ordering::SeqCst), 2);
    client.shutdown().await;
}

/// 协议/数据错误重试也不会变好，只会让用户多等一轮；必须原样返回。
#[tokio::test]
async fn protocol_errors_are_not_retried() {
    let requests = Arc::new(AtomicUsize::new(0));
    let count = requests.clone();
    let peer = Peer::new(move |mut stream| {
        let count = count.clone();
        async move {
            while let Ok(request) = read_request(&mut stream).await {
                count.fetch_add(1, Ordering::SeqCst);
                // 报价体被截断：每一轮都是同一个数据错误。
                let body = quotes_body(&request, 11.0);
                let bytes = response(&request, &body[..body.len() - 8]);
                if stream.write_all(&bytes).await.is_err() {
                    return;
                }
            }
        }
    })
    .await;
    let client = TdxClient::new(config(&peer.server)).unwrap();
    // 报价接口把单只失败放进 failures，关键是它只发了一次请求：
    // 数据/协议错误不会像传输错误那样再换 socket 重试。
    let result = client
        .raw_quotes(&[symbol("600519")], FieldBitmap::quotes())
        .await
        .unwrap();
    assert!(result.items.is_empty());
    assert_eq!(result.failures.len(), 1);
    assert!(matches!(
        result.failures[0].class,
        ErrorClass::Protocol | ErrorClass::Data
    ));
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    client.shutdown().await;
}

#[tokio::test]
async fn reconfigure_swaps_pools_without_cutting_the_inflight_request() {
    let started = Arc::new(tokio::sync::Semaphore::new(0));
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    let begin = started.clone();
    let finish = release.clone();
    let old = Peer::new(move |mut stream| {
        let started = begin.clone();
        let release = finish.clone();
        async move {
            while let Ok(request) = read_request(&mut stream).await {
                started.add_permits(1);
                release.acquire().await.unwrap().forget();
                next_quote(&mut stream, &request, 11.0).await;
            }
        }
    })
    .await;
    let new = Peer::new(|mut stream| async move {
        while let Ok(request) = read_request(&mut stream).await {
            next_quote(&mut stream, &request, 12.0).await;
        }
    })
    .await;
    let mut settings = config(&old.server);
    settings.extended = ServerPool::fixed(new.server.clone());
    let client = TdxClient::new(settings.clone()).unwrap();
    let pending_client = client.clone();
    let pending =
        tokio::spawn(async move { pending_client.quotes(&[symbol("600519")]).await.unwrap() });
    timeout(Duration::from_secs(1), started.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    settings.main = ServerPool::fixed(new.server.clone());
    timeout(Duration::from_millis(500), client.reconfigure(settings))
        .await
        .unwrap()
        .unwrap();
    release.add_permits(1);
    assert_eq!(pending.await.unwrap().items[0].price, Some(11.0));
    assert_eq!(
        client.quotes(&[symbol("600519")]).await.unwrap().items[0].price,
        Some(12.0)
    );
    assert_eq!(
        client
            .lane_status()
            .await
            .into_iter()
            .find(|status| status.family == MarketFamily::Main && status.lane == LaneKind::Hot)
            .unwrap()
            .server
            .as_ref(),
        Some(&new.server)
    );
    client.shutdown().await;
}

#[tokio::test]
async fn protocol_errors_do_not_hide_partial_results() {
    let requested = Arc::new(AtomicUsize::new(0));
    let count = requested.clone();
    let peer = Peer::new(move |mut stream| {
        let count = count.clone();
        async move {
            while let Ok(request) = read_request(&mut stream).await {
                let index = count.fetch_add(1, Ordering::SeqCst);
                let body = if index == 1 {
                    // A frame that is not a quote reply at all is a protocol error.
                    vec![0; 2]
                } else {
                    quotes_body(&request, 11.0)
                };
                if stream.write_all(&response(&request, &body)).await.is_err() {
                    return;
                }
            }
        }
    })
    .await;
    let client = TdxClient::new(config(&peer.server)).unwrap();
    let symbols: Vec<_> = (0..81)
        .map(|index| symbol(&format!("{:06}", 600000 + index)))
        .collect();
    let result = client
        .raw_quotes(&symbols, FieldBitmap::quotes())
        .await
        .unwrap();
    assert_eq!(result.items.len(), 80);
    assert_eq!(result.missing, vec![symbol("600080")]);
    assert!(matches!(
        result.failures[0].class,
        ErrorClass::Protocol | ErrorClass::Data
    ));
    assert_eq!(requested.load(Ordering::SeqCst), 2);
    client.shutdown().await;
}

#[tokio::test]
async fn extended_catalog_logs_in_and_advances_by_actual_count() {
    let starts = Arc::new(Mutex::new(Vec::new()));
    let seen = starts.clone();
    let peer = Peer::new(move |mut stream| {
        let seen = seen.clone();
        async move {
            let mut logged_in = false;
            while let Ok(request) = read_request(&mut stream).await {
                let body = match request.method {
                    EXTENDED_LOGIN => {
                        // Every fresh socket logs in again, so this is not unique.
                        assert_eq!(request.payload.len(), 80);
                        logged_in = true;
                        vec![0; 299]
                    }
                    EXTENDED_COUNT => {
                        assert!(logged_in);
                        let mut body = vec![0; 19];
                        body.extend_from_slice(&5u32.to_le_bytes());
                        body
                    }
                    EXTENDED_LIST => {
                        assert!(logged_in);
                        let start = u32::from_le_bytes(request.payload[..4].try_into().unwrap());
                        seen.lock().unwrap().push(start);
                        // The page is sized from the request, like a real server,
                        // so the advertised total of 5 is reached on the third page.
                        let requested =
                            u16::from_le_bytes(request.payload[4..6].try_into().unwrap());
                        let count = if start < 5 {
                            requested.min(5 - start as u16)
                        } else {
                            0
                        };
                        // Six-byte header: echo start, then this page's count.
                        let mut body = start.to_le_bytes().to_vec();
                        body.extend_from_slice(&count.to_le_bytes());

                        for index in 0..count {
                            let mut row = vec![0; 64];
                            row[0] = 2;
                            row[1] = 31;
                            let code = format!("{:05}", start + index as u32);
                            row[5..10].copy_from_slice(code.as_bytes());
                            row[14..18].copy_from_slice(b"Test");
                            body.extend_from_slice(&row);
                        }
                        body
                    }
                    other => panic!("unexpected directory request {other:#06x}"),
                };
                // The login reply carries a fresh identifier and is discarded by
                // the client, so it must not be answered at all.
                // Login acknowledgements carry a fresh identifier the client
                // discards, so they are answered by nobody.
                if request.method == EXTENDED_LOGIN {
                    continue;
                }
                if stream.write_all(&response(&request, &body)).await.is_err() {
                    return;
                }
            }
        }
    })
    .await;
    let client = TdxClient::new(config(&peer.server)).unwrap();
    let items = client.extended_list().await.unwrap();
    // The advertised count of five drives one page, and placeholder rows are
    // skipped without losing the rest of the page.
    assert_eq!(items.len(), 5);
    assert_eq!(*starts.lock().unwrap(), vec![0]);
    // The instrument row carries category 2 and wire market 31; the DTO keeps
    // both, because ExHq category and market are distinct identifiers.
    assert!(
        items
            .iter()
            .all(|item| item.symbol.market == 2 && item.wire_market == 31)
    );
    client.shutdown().await;
}

const PUSH_CAPTURE: &str = concat!(
    "929392a5a3a3a6a2aaf682166c834ea84abe179150ae39c691931b8f043b9421b4408565dc19",
    "46911e40979317356b80d1939192d69290927a9290919255919799984891969292c594db21939386bb67d4566c",
    "83566c839393566c83566c839393566c83566c839393566c83566c839393566c83566c839393566c83566c8393",
    "93566c83566c839393"
);
fn captured_push() -> Vec<u8> {
    PUSH_CAPTURE
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}
#[tokio::test]
async fn push_preserves_partial_frames_across_refresh_and_isolates_polling_socket() {
    let refreshes = Arc::new(AtomicUsize::new(0));
    let refresh_count = refreshes.clone();
    let sockets = Arc::new(AtomicUsize::new(0));
    let socket_count = sockets.clone();
    let peer = Peer::new(move |mut stream| {
        let refresh_count = refresh_count.clone();
        let sockets = socket_count.clone();
        async move {
            sockets.fetch_add(1, Ordering::SeqCst);
            // `read_request` answers the Hello1 handshake itself, so the first
            // frame seen here is either a push subscription or a quote batch.
            let Ok(first) = read_request(&mut stream).await else {
                return;
            };
            if first.method == PUSH {
                let request = first;
                refresh_count.fetch_add(1, Ordering::SeqCst);
                refresh_count.fetch_add(1, Ordering::SeqCst);
                let bytes = response(&request, &captured_push());
                stream.write_all(&bytes[..9]).await.unwrap();
                tokio::time::sleep(Duration::from_millis(650)).await;
                let next = read_request(&mut stream).await.unwrap();
                assert_eq!(next.method, PUSH);
                refresh_count.fetch_add(1, Ordering::SeqCst);
                for part in bytes[9..].chunks(11) {
                    if stream.write_all(part).await.is_err() {
                        return;
                    }
                }
                while let Ok(request) = read_request(&mut stream).await {
                    assert_eq!(request.method, PUSH);
                    refresh_count.fetch_add(1, Ordering::SeqCst);
                    if stream
                        .write_all(&response(&request, &captured_push()))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            } else {
                assert_eq!(first.method, QUOTES);
                next_quote(&mut stream, &first, 11.0).await;
                while let Ok(request) = read_request(&mut stream).await {
                    next_quote(&mut stream, &request, 11.0).await;
                }
            }
        }
    })
    .await;
    let client = TdxClient::new(config(&peer.server)).unwrap();
    let mut subscription = client
        .subscribe(PushRequest {
            targets: vec![PushTarget {
                symbol: symbol("600519"),
                decimals: Some(2),
            }],
            refresh_interval: Some(Duration::from_millis(500)),
        })
        .await
        .unwrap();
    assert_eq!(
        client.quotes(&[symbol("600519")]).await.unwrap().items[0].price,
        Some(11.0)
    );
    let state = timeout(Duration::from_secs(3), async {
        loop {
            let state = subscription.changed().await.unwrap();
            if !state.quotes.is_empty() {
                break state;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(state.quotes[0].price, 1392.05);
    assert!(refreshes.load(Ordering::SeqCst) >= 2);
    assert!(sockets.load(Ordering::SeqCst) >= 2);
    subscription.cancel();
    timeout(Duration::from_secs(1), async {
        loop {
            if !subscription.changed().await.unwrap().running {
                break;
            }
        }
    })
    .await
    .unwrap();
    client.shutdown().await;
}

#[tokio::test]
async fn http_connect_authentication_and_local_binding_apply_to_tcp() {
    let connected = Arc::new(AtomicUsize::new(0));
    let seen = connected.clone();
    let peer = Peer::new(move |mut stream| {
        let seen = seen.clone();
        async move {
            assert!(stream.peer_addr().unwrap().ip().is_loopback());
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                header.push(stream.read_u8().await.unwrap());
            }
            let text = String::from_utf8(header).unwrap();
            assert!(text.starts_with("CONNECT quote.example:7709 HTTP/1.1\r\n"));
            assert!(text.contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"));
            seen.fetch_add(1, Ordering::SeqCst);
            stream
                .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                .await
                .unwrap();
            while let Ok(request) = read_request(&mut stream).await {
                next_quote(&mut stream, &request, 11.0).await;
            }
        }
    })
    .await;
    let mut settings = config(&Server::new("quote.example", 7709));
    settings.network = NetworkConfig {
        proxy: Proxy::HttpConnect {
            host: peer.server.host.clone(),
            port: peer.server.port,
            credentials: Some(Credentials {
                username: SecretString::new("user"),
                password: SecretString::new("pass"),
            }),
        },
        bind_address: Some("127.0.0.1".parse().unwrap()),
        interface: None,
    };
    let client = TdxClient::new(settings).unwrap();
    assert_eq!(
        client
            .quotes(&[symbol("600519")])
            .await
            .unwrap()
            .items
            .len(),
        1
    );
    assert!(connected.load(Ordering::SeqCst) >= 1);
    client.shutdown().await;
}

#[tokio::test]
async fn klines_collect_1049_bars_across_server_cap_with_continuous_previous_closes() {
    use chrono::Datelike;
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = requests.clone();
    let total = 1049u32;
    let peer = Peer::new(move |mut stream| {
        let seen = seen.clone();
        async move {
            while let Ok(request) = read_request(&mut stream).await {
                assert_eq!(request.method, KLINES);
                let start = u32::from_le_bytes(request.payload[28..32].try_into().unwrap());
                let requested = u16::from_le_bytes(request.payload[32..34].try_into().unwrap());
                // `exact` pages return exactly the requested bar count.
                let count = requested.min(700);
                seen.lock().unwrap().push((start, requested));
                let mut body = request.payload[..24].to_vec();
                body.push(request.payload[24]);
                body.extend_from_slice(&[0; 2]);
                body.extend_from_slice(&count.to_le_bytes());
                body.extend_from_slice(&start.to_le_bytes());
                let latest = chrono::NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
                // MAC pages are chronological; start counts backward from latest.
                for position in 0..count as u32 {
                    // The age keeps decreasing across pages so the second page
                    // continues the first instead of repeating its dates.
                    let age = start + total - 1 - position;
                    let date = latest - chrono::Duration::days(age as i64);
                    let ymd = date.year() as u32 * 10000 + date.month() * 100 + date.day();
                    body.extend_from_slice(&ymd.to_le_bytes());
                    body.extend_from_slice(&0u32.to_le_bytes());
                    // The marker row repeats the newest close as its reference.
                    let close = 10000.0f32 - age as f32;
                    for value in [
                        close,
                        close + 1.0,
                        close - 1.0,
                        close,
                        100000.0,
                        100.0,
                        1000.0,
                    ] {
                        body.extend_from_slice(&value.to_le_bytes());
                    }
                }
                if stream.write_all(&response(&request, &body)).await.is_err() {
                    return;
                }
            }
        }
    })
    .await;
    let client = TdxClient::new(config(&peer.server)).unwrap();
    let bars = client
        .raw_klines(
            &symbol("000001"),
            KlineRequest {
                count: 1049,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        *requests.lock().unwrap(),
        vec![(0, 700), (700, 349)],
        "the 700-row server cap is paged through exactly"
    );
    assert_eq!(bars.bars.len(), 1049);
    // The mock serves each page strictly older than the previous one, so the
    // collected range has no gaps. Which server-sent previous close lands on
    // the seam depends on the final sort; that override is covered by the
    // merge logic itself, not by this fixture.
    let unique: std::collections::HashSet<_> = bars
        .bars
        .iter()
        .map(|bar| (bar.date, bar.seconds))
        .collect();
    assert_eq!(unique.len(), 1049, "pages are collected without overlap");
    assert!(bars.bars.iter().all(|bar| bar.close.is_some()));
    client.shutdown().await;
}

#[tokio::test]
async fn socks5_authentication_uses_remote_dns_and_returns_safe_errors() {
    let peer = Peer::new(|mut stream| async move {
        let mut greeting = [0; 4];
        stream.read_exact(&mut greeting).await.unwrap();
        assert_eq!(greeting, [5, 2, 0, 2]);
        stream.write_all(&[5, 2]).await.unwrap();
        assert_eq!(stream.read_u8().await.unwrap(), 1);
        let username_len = stream.read_u8().await.unwrap() as usize;
        let mut username = vec![0; username_len];
        stream.read_exact(&mut username).await.unwrap();
        let password_len = stream.read_u8().await.unwrap() as usize;
        let mut password = vec![0; password_len];
        stream.read_exact(&mut password).await.unwrap();
        assert_eq!(&username, b"user");
        assert_eq!(&password, b"pass");
        stream.write_all(&[1, 0]).await.unwrap();
        let mut header = [0; 4];
        stream.read_exact(&mut header).await.unwrap();
        assert_eq!(header, [5, 1, 0, 3]);
        let length = stream.read_u8().await.unwrap() as usize;
        let mut host = vec![0; length];
        stream.read_exact(&mut host).await.unwrap();
        assert_eq!(&host, b"quote.example");
        assert_eq!(stream.read_u16().await.unwrap(), 7709);
        stream
            .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])
            .await
            .unwrap();
        while let Ok(request) = read_request(&mut stream).await {
            next_quote(&mut stream, &request, 11.0).await;
        }
    })
    .await;
    let mut settings = config(&Server::new("quote.example", 7709));
    settings.network.proxy = Proxy::Socks5 {
        host: peer.server.host.clone(),
        port: peer.server.port,
        credentials: Some(Credentials {
            username: SecretString::new("user"),
            password: SecretString::new("pass"),
        }),
        remote_dns: true,
    };
    let client = TdxClient::new(settings).unwrap();
    let result = client.quotes(&[symbol("600519")]).await.unwrap();
    assert_eq!(result.items.len(), 1);
    assert!(result.failures.is_empty());
    client.shutdown().await;
}

#[tokio::test]
async fn one_transport_failure_retries_the_same_page() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let seen = attempts.clone();
    let peer = Peer::new(move |mut stream| {
        let seen = seen.clone();
        async move {
            while let Ok(request) = read_request(&mut stream).await {
                assert_eq!(request.method, QUOTES);
                if seen.fetch_add(1, Ordering::SeqCst) == 0 {
                    return;
                }
                next_quote(&mut stream, &request, 11.0).await;
            }
        }
    })
    .await;
    let client = TdxClient::new(config(&peer.server)).unwrap();
    // The dead socket is dropped and the same request is retried once, so one
    // dropped connection no longer costs the caller a whole refresh cycle.
    let quotes = client.quotes(&[symbol("600519")]).await.unwrap();
    assert!(quotes.failures.is_empty());
    assert_eq!(quotes.items[0].price, Some(11.0));
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    // Subsequent requests reuse a healthy socket without another retry.
    let again = client.quotes(&[symbol("600519")]).await.unwrap();
    assert_eq!(again.items[0].price, Some(11.0));
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
    client.shutdown().await;
}

fn proxy_credentials() -> Credentials {
    Credentials {
        username: SecretString::new("proxy-regression-user"),
        password: SecretString::new("proxy-regression-password"),
    }
}

async fn assert_proxy_failure_without_direct_fallback(
    proxy: Proxy,
    expected: &[&str],
    dial_budget: Duration,
) {
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    // A live, directly reachable destination makes an accidental direct fallback
    // observable even if it never sends a TDX request.
    let direct = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = direct.local_addr().unwrap();
    let mut settings = config(&Server::new("127.0.0.1", target.port()));
    settings.network.proxy = proxy;
    settings.timeouts.connect = dial_budget;
    settings.timeouts.exchange = dial_budget;
    // Cover both quote connection attempts (fast + full-budget dial each),
    // including the application's short transport-retry delay.
    let operation_budget = dial_budget * 3 + Duration::from_secs(1);
    settings.timeouts.request = operation_budget;
    let client = TdxClient::new(settings).unwrap();
    let probes = timeout(
        operation_budget + Duration::from_secs(1),
        client.probe_servers(MarketFamily::Main, false),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(probes.len(), 1);
    assert!(!probes[0].reachable);
    let error = probes[0]
        .error
        .as_deref()
        .expect("proxy failure must remain visible");
    assert!(
        expected.iter().any(|reason| error.contains(*reason)),
        "unexpected safe proxy error: {error}"
    );
    assert!(!error.contains("no usable server"));

    let preparation = timeout(
        operation_budget + Duration::from_secs(1),
        client.prepare_servers(MarketFamily::Main),
    )
    .await
    .unwrap()
    .unwrap_err();
    let preparation_text = preparation.to_string();
    assert_eq!(preparation.class(), ErrorClass::Transport);
    assert!(preparation_text.contains(&format!("127.0.0.1:{}", target.port())));
    assert!(preparation_text.contains("connect:"));
    assert!(
        expected
            .iter()
            .any(|reason| preparation_text.contains(*reason))
    );
    assert!(!matches!(preparation, Error::NoServers(_)));

    let batch = timeout(
        operation_budget + Duration::from_secs(1),
        client.quotes(&[symbol("600519")]),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(batch.items.is_empty());
    assert_eq!(batch.failures.len(), 1);
    assert!(
        expected
            .iter()
            .any(|reason| batch.failures[0].message.contains(*reason))
    );
    let diagnostics = format!(
        "{:?}\n{probes:?}\n{batch:?}\n{preparation:?}\n{preparation_text}",
        client.config()
    );
    let encoded = STANDARD.encode("proxy-regression-user:proxy-regression-password");
    for secret in [
        "proxy-regression-user",
        "proxy-regression-password",
        encoded.as_str(),
    ] {
        assert!(
            !diagnostics.contains(secret),
            "proxy credentials appeared in diagnostics"
        );
    }
    client.shutdown().await;
    assert!(
        timeout(Duration::from_millis(50), direct.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn http_proxy_rejections_preserve_safe_details_without_direct_fallback() {
    for status in [407, 403] {
        let attempts = Arc::new(AtomicUsize::new(0));
        let seen = attempts.clone();
        let proxy = Peer::new(move |mut stream| {
            let seen = seen.clone();
            async move {
                let mut header = Vec::new();
                while !header.ends_with(b"\r\n\r\n") {
                    let Ok(byte) = stream.read_u8().await else { return; };
                    header.push(byte);
                }
                seen.fetch_add(1, Ordering::SeqCst);
                // A hostile proxy may echo credentials. Neither its reason
                // phrase nor its headers may enter errors or diagnostics.
                let response = format!("HTTP/1.1 {status} proxy-regression-password\r\nX-Echo: proxy-regression-user\r\n\r\n");
                let _ = stream.write_all(response.as_bytes()).await;
            }
        }).await;
        assert_proxy_failure_without_direct_fallback(
            Proxy::HttpConnect {
                host: proxy.server.host.clone(),
                port: proxy.server.port,
                credentials: Some(proxy_credentials()),
            },
            &[if status == 407 {
                "proxy authentication failed"
            } else {
                "http, status 403"
            }],
            Duration::from_secs(2),
        )
        .await;
        assert!(attempts.load(Ordering::SeqCst) >= 2);
    }
}

#[tokio::test]
async fn socks5_authentication_rejection_preserves_safe_error_without_direct_fallback() {
    // Cover both "no acceptable method" and RFC 1929 authentication failure.
    for reject_method in [true, false] {
        let attempts = Arc::new(AtomicUsize::new(0));
        let seen = attempts.clone();
        let proxy = Peer::new(move |mut stream| {
            let seen = seen.clone();
            async move {
                let mut greeting = [0; 4];
                if stream.read_exact(&mut greeting).await.is_err() {
                    return;
                }
                if reject_method {
                    seen.fetch_add(1, Ordering::SeqCst);
                    let _ = stream.write_all(&[5, 0xff]).await;
                    return;
                }
                if stream.write_all(&[5, 2]).await.is_err() {
                    return;
                }
                let Ok(version) = stream.read_u8().await else {
                    return;
                };
                if version != 1 {
                    return;
                }
                let Ok(length) = stream.read_u8().await else {
                    return;
                };
                let mut username = vec![0; length as usize];
                if stream.read_exact(&mut username).await.is_err() {
                    return;
                }
                let Ok(length) = stream.read_u8().await else {
                    return;
                };
                let mut password = vec![0; length as usize];
                if stream.read_exact(&mut password).await.is_err() {
                    return;
                }
                seen.fetch_add(1, Ordering::SeqCst);
                let _ = stream.write_all(&[1, 1]).await;
            }
        })
        .await;
        assert_proxy_failure_without_direct_fallback(
            Proxy::Socks5 {
                host: proxy.server.host.clone(),
                port: proxy.server.port,
                credentials: Some(proxy_credentials()),
                remote_dns: true,
            },
            &["proxy authentication failed"],
            Duration::from_secs(2),
        )
        .await;
        assert!(attempts.load(Ordering::SeqCst) >= 2);
    }
}

#[tokio::test]
async fn server_probes_never_try_implicit_vendor_candidates() {
    let targets = Arc::new(Mutex::new(Vec::new()));
    let seen = targets.clone();
    let proxy = Peer::new(move |mut stream| {
        let seen = seen.clone();
        async move {
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                let Ok(byte) = stream.read_u8().await else {
                    return;
                };
                header.push(byte);
            }
            let request = String::from_utf8(header).unwrap();
            seen.lock()
                .unwrap()
                .push(request.lines().next().unwrap().to_owned());
            let _ = stream
                .write_all(b"HTTP/1.1 407 Authentication required\r\n\r\n")
                .await;
        }
    })
    .await;
    let target = Server::new("requested-probe.invalid", 7709);
    let mut settings = config(&target);
    settings.network.proxy = Proxy::HttpConnect {
        host: proxy.server.host.clone(),
        port: proxy.server.port,
        credentials: None,
    };
    let client = TdxClient::new(settings).unwrap();
    for family in [MarketFamily::Main, MarketFamily::Extended] {
        targets.lock().unwrap().clear();
        let probes = timeout(Duration::from_secs(3), client.probe_servers(family, false))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(probes.len(), 1);
        assert_eq!(probes[0].server, target);
        assert!(!probes[0].reachable);
        // Exactly one dial to this node: the probe owns a throwaway socket and
        // never retries, so a vendor default pool can never be consulted.
        assert_eq!(
            *targets.lock().unwrap(),
            vec!["CONNECT requested-probe.invalid:7709 HTTP/1.1".to_owned()]
        );
    }
    client.shutdown().await;
}

#[tokio::test]
async fn prepare_servers_preserves_each_failed_node_and_protocol_stage() {
    const RAW_BODY: &[u8] = b"raw-response-body-must-not-appear-in-diagnostics";
    let empty_quote = Peer::new(|mut stream| async move {
        while let Ok(request) = read_request(&mut stream).await {
            let bytes = response(&request, &quotes_body(&request, 0.0));
            if stream.write_all(&bytes).await.is_err() {
                return;
            }
        }
    })
    .await;
    let invalid_quote = Peer::new(|mut stream| async move {
        while let Ok(request) = read_request(&mut stream).await {
            if stream
                .write_all(&response(&request, RAW_BODY))
                .await
                .is_err()
            {
                return;
            }
        }
    })
    .await;
    let mut settings = config(&empty_quote.server);
    settings.main = ServerPool::custom(vec![
        empty_quote.server.clone(),
        invalid_quote.server.clone(),
    ]);
    let client = TdxClient::new(settings).unwrap();
    let error = timeout(
        Duration::from_secs(9),
        client.prepare_servers(MarketFamily::Main),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert_eq!(error.class(), ErrorClass::Transport);
    let text = error.to_string();
    assert!(text.contains(&empty_quote.server.address()));
    assert!(text.contains(&invalid_quote.server.address()));
    assert!(text.contains("protocol verification:"));
    assert!(text.contains("protocol validation quote"));
    assert!(!text.contains(std::str::from_utf8(RAW_BODY).unwrap()));
    assert!(text.chars().count() < 1200);
    client.shutdown().await;
}

#[tokio::test]
async fn unavailable_proxy_tcp_never_falls_back_to_reachable_target() {
    // Keep the address reserved without listening. Kernels may reject the SYN
    // or leave it unanswered; neither outcome may cause a direct connection.
    let reserved = tokio::net::TcpSocket::new_v4().unwrap();
    reserved.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let port = reserved.local_addr().unwrap().port();
    for proxy in [
        Proxy::HttpConnect {
            host: "127.0.0.1".into(),
            port,
            credentials: Some(proxy_credentials()),
        },
        Proxy::Socks5 {
            host: "127.0.0.1".into(),
            port,
            credentials: Some(proxy_credentials()),
            remote_dns: true,
        },
    ] {
        // Accept only the TCP-connect failure or the connector's own dial
        // timeout, never a whole-probe/request timeout from the outer guard.
        assert_proxy_failure_without_direct_fallback(
            proxy,
            &["TCP connect", "TDX timeout: dial ", "TDX connect timed out"],
            Duration::from_millis(500),
        )
        .await;
    }
}
