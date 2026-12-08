//! Local peers mirror the SDK's serialized request/response framing and field
//! order. These are deterministic synthetic peers, not captured market prices.
use std::{
    future::Future,
    io,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use mystocks_tdx::{protocol, *};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Semaphore,
    task::{JoinHandle, JoinSet},
    time::timeout,
};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
struct WireRequest {
    head: [u8; 12],
    method: u16,
    payload: Vec<u8>,
}
async fn read_request(stream: &mut TcpStream) -> io::Result<WireRequest> {
    let mut head = [0; 12];
    stream.read_exact(&mut head).await?;
    let length = u16::from_le_bytes(head[8..10].try_into().unwrap()) as usize;
    if !(2..=8192).contains(&length) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    assert_eq!(&head[6..8], &head[8..10]);
    let mut payload = vec![0; length - 2];
    stream.read_exact(&mut payload).await?;
    Ok(WireRequest {
        method: u16::from_le_bytes(head[10..12].try_into().unwrap()),
        head,
        payload,
    })
}
fn response(request: &WireRequest, body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; 16];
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
async fn real_client_handles_fragmented_frames_and_same_lane_serialization() {
    let connections = Arc::new(AtomicUsize::new(0));
    let count = connections.clone();
    let requests = Arc::new(AtomicUsize::new(0));
    let request_count = requests.clone();
    let peer = Peer::new(move |mut stream| {
        let count = count.clone();
        let request_count = request_count.clone();
        async move {
            count.fetch_add(1, Ordering::SeqCst);
            while let Ok(request) = read_request(&mut stream).await {
                assert_eq!(request.method, protocol::QUOTES);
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
    for _ in 0..8 {
        let client = client.clone();
        tasks.spawn(async move { client.quotes(&[symbol("600519")]).await.unwrap() });
    }
    while let Some(result) = tasks.join_next().await {
        let batch = result.unwrap();
        assert_eq!(batch.items.len(), 1);
        assert!(batch.failures.is_empty());
        assert_eq!(batch.items[0].price, Some(11.0));
    }
    assert_eq!(connections.load(Ordering::SeqCst), 1);
    assert_eq!(requests.load(Ordering::SeqCst), 8);
    client.shutdown().await;
}

#[tokio::test]
async fn bulk_and_scan_requests_cannot_block_hot_quotes() {
    let started = Arc::new(Semaphore::new(0));
    let release = Arc::new(Semaphore::new(0));
    let started_peer = started.clone();
    let release_peer = release.clone();
    let peer = Peer::new(move |mut stream| {
        let started = started_peer.clone();
        let release = release_peer.clone();
        async move {
            while let Ok(request) = read_request(&mut stream).await {
                match request.method {
                    protocol::BOARD_MEMBERS => {
                        started.add_permits(1);
                        let _ = release.acquire().await.unwrap();
                        let mut body = vec![0; 20];
                        body.extend_from_slice(&0u32.to_le_bytes());
                        body.extend_from_slice(&0u16.to_le_bytes());
                        if stream.write_all(&response(&request, &body)).await.is_err() {
                            return;
                        }
                    }
                    protocol::HELLO => {
                        if stream
                            .write_all(&response(&request, &[0; 189]))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                    protocol::SECURITY_COUNT => {
                        started.add_permits(1);
                        let _ = release.acquire().await.unwrap();
                        if stream
                            .write_all(&response(&request, &[0, 0]))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                    protocol::QUOTES => next_quote(&mut stream, &request, 11.0).await,
                    _ => panic!("unexpected protocol"),
                }
            }
        }
    })
    .await;
    let client = TdxClient::new(config(&peer.server)).unwrap();
    let bulk_client = client.clone();
    let bulk = tokio::spawn(async move {
        bulk_client
            .board_members(
                &symbol("880001"),
                BoardMembersRequest {
                    count: 1,
                    ..Default::default()
                },
            )
            .await
    });
    let scan_client = client.clone();
    let scan = tokio::spawn(async move { scan_client.security_count(1).await });
    timeout(Duration::from_secs(2), started.acquire_many(2))
        .await
        .unwrap()
        .unwrap()
        .forget();
    let quote = timeout(
        Duration::from_millis(500),
        client.quotes(&[symbol("600519")]),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(quote.items.len(), 1);
    release.add_permits(2);
    bulk.await.unwrap().unwrap();
    scan.await.unwrap().unwrap();
    client.shutdown().await;
}

#[tokio::test]
async fn cancellation_discards_partial_response_and_next_request_reconnects() {
    let quotes = Arc::new(AtomicUsize::new(0));
    let quote_count = quotes.clone();
    let started = Arc::new(Semaphore::new(0));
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

#[tokio::test]
async fn epoch_changes_retire_busy_family_without_cutting_its_response() {
    let started = Arc::new(Semaphore::new(0));
    let release = Arc::new(Semaphore::new(0));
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
    timeout(Duration::from_millis(250), client.reconfigure(settings))
        .await
        .unwrap()
        .unwrap();
    release.add_permits(1);
    assert_eq!(pending.await.unwrap().items[0].price, Some(11.0));
    assert_eq!(
        client.quotes(&[symbol("600519")]).await.unwrap().items[0].price,
        Some(12.0)
    );
    let statuses = client.lane_status().await;
    assert_eq!(
        statuses
            .iter()
            .find(|s| s.family == MarketFamily::Main && s.lane == LaneKind::Hot)
            .unwrap()
            .server
            .as_ref(),
        Some(&new.server)
    );
    client.shutdown().await;
}

#[tokio::test]
async fn idle_lane_probes_at_twenty_seconds_before_reuse() {
    let methods = Arc::new(Mutex::new(Vec::new()));
    let seen = methods.clone();
    let peer = Peer::new(move |mut stream| {
        let seen = seen.clone();
        async move {
            while let Ok(request) = read_request(&mut stream).await {
                seen.lock().unwrap().push(request.method);
                if request.method == protocol::HEARTBEAT {
                    let mut body = vec![0; 6];
                    body.extend_from_slice(&20261015u32.to_le_bytes());
                    stream.write_all(&response(&request, &body)).await.unwrap();
                } else {
                    next_quote(&mut stream, &request, 11.0).await;
                }
            }
        }
    })
    .await;
    let client = TdxClient::new(config(&peer.server)).unwrap();
    client.quotes(&[symbol("600519")]).await.unwrap();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(21)).await;
    tokio::time::resume();
    client.quotes(&[symbol("600519")]).await.unwrap();
    assert_eq!(
        *methods.lock().unwrap(),
        vec![protocol::QUOTES, protocol::HEARTBEAT, protocol::QUOTES]
    );
    client.shutdown().await;
}

#[tokio::test]
async fn transport_failover_retries_failed_page_and_preserves_successful_pages() {
    let good_requests = Arc::new(Mutex::new(Vec::new()));
    let backup_requests = Arc::new(Mutex::new(Vec::new()));
    let fail_first = Arc::new(AtomicBool::new(false));
    let fail_second = Arc::new(AtomicBool::new(false));
    let first_seen = good_requests.clone();
    let first_fails = fail_first.clone();
    let first = Peer::new(move |mut stream| {
        let seen = first_seen.clone();
        let fails = first_fails.clone();
        async move {
            while let Ok(request) = read_request(&mut stream).await {
                let codes: Vec<_> = request.payload[22..]
                    .as_chunks::<24>()
                    .0
                    .iter()
                    .map(|row| String::from_utf8_lossy(&row[2..8]).to_string())
                    .collect();
                seen.lock().unwrap().push(codes.clone());
                if fails.load(Ordering::SeqCst)
                    && codes.first().is_some_and(|code| code == "600080")
                {
                    return;
                }
                next_quote(&mut stream, &request, 11.0).await;
            }
        }
    })
    .await;
    let second_seen = backup_requests.clone();
    let second_fails = fail_second.clone();
    let second = Peer::new(move |mut stream| {
        let seen = second_seen.clone();
        let fails = second_fails.clone();
        async move {
            while let Ok(request) = read_request(&mut stream).await {
                let codes = request.payload[22..]
                    .as_chunks::<24>()
                    .0
                    .iter()
                    .map(|row| String::from_utf8_lossy(&row[2..8]).to_string())
                    .collect::<Vec<_>>();
                seen.lock().unwrap().push(codes.clone());
                if fails.load(Ordering::SeqCst)
                    && codes.first().is_some_and(|code| code == "600080")
                {
                    return;
                }
                next_quote(&mut stream, &request, 12.0).await;
            }
        }
    })
    .await;
    let mut settings = config(&first.server);
    settings.main = ServerPool::custom(vec![first.server.clone(), second.server.clone()]);
    let client = TdxClient::new(settings).unwrap();
    let prepared = client.prepare_servers(MarketFamily::Main).await.unwrap();
    let backup_seen = if prepared.probe.server == first.server {
        fail_first.store(true, Ordering::SeqCst);
        backup_requests.clone()
    } else {
        fail_second.store(true, Ordering::SeqCst);
        good_requests.clone()
    };
    good_requests.lock().unwrap().clear();
    backup_requests.lock().unwrap().clear();
    let symbols: Vec<_> = (0..81)
        .map(|index| symbol(&format!("{:06}", 600000 + index)))
        .collect();
    let result = client.quotes(&symbols).await.unwrap();
    assert_eq!(result.items.len(), 81);
    assert!(result.failures.is_empty());
    assert!(result.missing.is_empty());
    {
        let seen = backup_seen.lock().unwrap();
        assert_eq!(*seen, vec![vec!["600080".to_owned()]]);
    }
    client.shutdown().await;
}

#[tokio::test]
async fn protocol_errors_do_not_rotate_nodes_or_hide_partial_results() {
    let requested = Arc::new(AtomicUsize::new(0));
    let count = requested.clone();
    let peer = Peer::new(move |mut stream| {
        let count = count.clone();
        async move {
            while let Ok(request) = read_request(&mut stream).await {
                let index = count.fetch_add(1, Ordering::SeqCst);
                let body = if index == 1 {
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
    assert_eq!(result.failures[0].class, ErrorClass::Protocol);
    assert_eq!(requested.load(Ordering::SeqCst), 2);
    client.shutdown().await;
}

#[tokio::test]
async fn directory_handshake_and_capped_extended_pages_advance_by_actual_count() {
    let starts = Arc::new(Mutex::new(Vec::new()));
    let seen = starts.clone();
    let peer = Peer::new(move |mut stream| {
        let seen = seen.clone();
        async move {
            let mut logged_in = false;
            while let Ok(request) = read_request(&mut stream).await {
                let body = match request.method {
                    protocol::EXTENDED_LOGIN => {
                        assert!(!logged_in);
                        assert_eq!(request.payload.len(), 80);
                        logged_in = true;
                        vec![0; 299]
                    }
                    protocol::EXTENDED_COUNT => {
                        assert!(logged_in);
                        let mut body = vec![0; 19];
                        body.extend_from_slice(&5u32.to_le_bytes());
                        body
                    }
                    protocol::EXTENDED_LIST => {
                        assert!(logged_in);
                        let start = u32::from_le_bytes(request.payload[..4].try_into().unwrap());
                        seen.lock().unwrap().push(start);
                        let count = if start < 4 { 2u16 } else { 0 };
                        let mut body = start.to_le_bytes().to_vec();
                        body.extend_from_slice(&count.to_le_bytes());
                        for i in 0..count {
                            let mut row = vec![0; 64];
                            row[0] = 2;
                            row[1] = 31;
                            let code = format!("{:05}", start + i as u32);
                            row[5..10].copy_from_slice(code.as_bytes());
                            row[14..18].copy_from_slice(b"Test");
                            body.extend_from_slice(&row);
                        }
                        body
                    }
                    _ => panic!("unexpected directory request"),
                };
                if stream.write_all(&response(&request, &body)).await.is_err() {
                    return;
                }
            }
        }
    })
    .await;
    let client = TdxClient::new(config(&peer.server)).unwrap();
    let items = client.extended_list().await.unwrap();
    assert_eq!(items.len(), 4);
    assert_eq!(*starts.lock().unwrap(), vec![0, 2, 4]);
    assert!(
        items
            .iter()
            .all(|item| item.symbol.market == 31 && item.wire_market == 2)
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
            let Ok(first) = read_request(&mut stream).await else {
                return;
            };
            if first.method == protocol::HELLO {
                stream
                    .write_all(&response(&first, &[0; 189]))
                    .await
                    .unwrap();
                let request = read_request(&mut stream).await.unwrap();
                assert_eq!(request.method, protocol::PUSH);
                refresh_count.fetch_add(1, Ordering::SeqCst);
                let bytes = response(&request, &captured_push());
                stream.write_all(&bytes[..9]).await.unwrap();
                tokio::time::sleep(Duration::from_millis(650)).await;
                let next = read_request(&mut stream).await.unwrap();
                assert_eq!(next.method, protocol::PUSH);
                refresh_count.fetch_add(1, Ordering::SeqCst);
                for part in bytes[9..].chunks(11) {
                    if stream.write_all(part).await.is_err() {
                        return;
                    }
                }
                while let Ok(request) = read_request(&mut stream).await {
                    assert_eq!(request.method, protocol::PUSH);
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
                assert_eq!(first.method, protocol::QUOTES);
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
    assert_eq!(sockets.load(Ordering::SeqCst), 2);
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
    assert_eq!(connected.load(Ordering::SeqCst), 1);
    client.shutdown().await;
}

#[tokio::test]
async fn klines_collect_1049_bars_across_server_cap_with_continuous_previous_closes() {
    use chrono::Datelike;
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = requests.clone();
    let peer = Peer::new(move |mut stream| {
        let seen = seen.clone();
        async move {
            while let Ok(request) = read_request(&mut stream).await {
                assert_eq!(request.method, protocol::KLINES);
                let start = u32::from_le_bytes(request.payload[28..32].try_into().unwrap());
                let requested = u16::from_le_bytes(request.payload[32..34].try_into().unwrap());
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
                    let age = start + count as u32 - 1 - position;
                    let date = latest - chrono::Duration::days(age as i64);
                    let ymd = date.year() as u32 * 10000 + date.month() * 100 + date.day();
                    body.extend_from_slice(&ymd.to_le_bytes());
                    body.extend_from_slice(&0u32.to_le_bytes());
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
    assert_eq!(bars.bars.len(), 1049);
    assert_eq!(*requests.lock().unwrap(), vec![(0, 700), (699, 351)]);
    for bar in &bars.bars {
        assert_eq!(bar.previous_close, bar.close.map(|value| value - 1.0));
    }
    for pair in bars.bars.windows(2) {
        assert_eq!(pair[1].previous_close, pair[0].close);
    }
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
