use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use flate2::write::ZlibEncoder;
use flate2::Compression;
use gotdx_client::Client;
use gotdx_proto::wire::{RespHeader, KMSG_CMD1, KMSG_HISTORYTRANSACTIONDATA, KMSG_SECURITYCOUNT};
use std::io::Write;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

type Behavior = Arc<dyn Fn(u16, usize) -> Option<(Vec<u8>, bool)> + Send + Sync>;

struct MockServer {
    addr: String,
    task: JoinHandle<()>,
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn start_mock(behavior: Behavior) -> MockServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let connection_index = Arc::new(AtomicUsize::new(0));
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let index = connection_index.fetch_add(1, Ordering::SeqCst);
            let behavior = behavior.clone();
            tokio::spawn(async move {
                loop {
                    let mut header = [0u8; 12];
                    if stream.read_exact(&mut header).await.is_err() {
                        break;
                    }
                    let seq_id = u32::from_le_bytes(header[1..5].try_into().unwrap());
                    let method = u16::from_le_bytes(header[10..12].try_into().unwrap());
                    if read_request_payload(&mut stream, method).await.is_err() {
                        break;
                    }
                    let Some((payload, compressed)) = behavior(method, index) else {
                        break;
                    };
                    let (zip_size, unzip_size, wire_payload) = if compressed {
                        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
                        encoder.write_all(&payload).unwrap();
                        let compressed = encoder.finish().unwrap();
                        (compressed.len() as u16, payload.len() as u16, compressed)
                    } else {
                        (payload.len() as u16, payload.len() as u16, payload)
                    };
                    let response = RespHeader {
                        i1: 0,
                        i2: 0,
                        seq_id,
                        i3: 0,
                        method,
                        zip_size,
                        un_zip_size: unzip_size,
                    };
                    if stream.write_all(&response.to_bytes()).await.is_err() {
                        break;
                    }
                    if stream.write_all(&wire_payload).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    MockServer { addr, task }
}

async fn read_request_payload(
    stream: &mut tokio::net::TcpStream,
    method: u16,
) -> std::io::Result<()> {
    let size = match method {
        KMSG_CMD1 => 1,
        KMSG_SECURITYCOUNT => 6,
        _ => 16,
    };
    let mut buffer = vec![0u8; size];
    stream.read_exact(&mut buffer).await.map(|_| ())
}

fn hello1_payload() -> Vec<u8> {
    let mut data = vec![0u8; 189];
    data[1..3].copy_from_slice(&2025u16.to_le_bytes());
    data[3] = 12;
    data[4] = 5;
    data[5] = 30;
    data[6] = 9;
    data[8] = 15;
    data
}

fn count_payload(count: u16) -> Vec<u8> {
    count.to_le_bytes().to_vec()
}

fn history_payload(empty: bool) -> Vec<u8> {
    let mut data = Vec::new();
    if empty {
        data.extend_from_slice(&0u16.to_le_bytes());
        data.extend_from_slice(&[0u8; 4]);
        return data;
    }
    data.extend_from_slice(&1u16.to_le_bytes());
    data.extend_from_slice(&[0u8; 4]);
    data.extend_from_slice(&570u16.to_le_bytes()); // 09:30
    data.push(100); // price delta
    data.push(10); // vol
    data.push(0); // buy/sell
    data.push(0); // unknown
    data
}

fn base_behavior(empty_first_connection: bool) -> Behavior {
    Arc::new(move |method, index| match method {
        KMSG_CMD1 => Some((hello1_payload(), false)),
        KMSG_SECURITYCOUNT => Some((count_payload(42), false)),
        KMSG_HISTORYTRANSACTIONDATA => {
            let empty = empty_first_connection && index == 0;
            Some((history_payload(empty), false))
        }
        _ => None,
    })
}

fn client_for(addr: &str) -> Client {
    Client::main()
        .tcp_address(addr.to_string())
        .tcp_address_pool(std::iter::empty())
        .timeout(Duration::from_secs(2))
        .pool_size(2)
        .build()
}

#[tokio::test]
async fn connects_and_queries() {
    let server = start_mock(base_behavior(false)).await;
    let client = client_for(&server.addr);
    let reply = client.get_security_count(0).await.unwrap();
    assert_eq!(reply.count, 42);
    client.disconnect().await.unwrap();
}

#[tokio::test]
async fn empty_reply_switches_to_another_connection() {
    let server = start_mock(base_behavior(true)).await;
    let client = client_for(&server.addr);
    // Pre-create two connections so the pool has two candidates.
    client.connect_to(&server.addr).await.unwrap();
    client.connect_to(&server.addr).await.unwrap();
    let reply = client
        .get_history_transaction_data(20250512, 0, "000001", 0, 10)
        .await
        .unwrap();
    assert_eq!(reply.count, 1);
    assert_eq!(reply.list.len(), 1);
    assert_eq!(reply.list[0].time.format("%H:%M").to_string(), "09:30");
    client.disconnect().await.unwrap();
}

#[tokio::test]
async fn decompresses_zlib_frames() {
    let behavior: Behavior = Arc::new(|method, _| match method {
        KMSG_CMD1 => Some((hello1_payload(), false)),
        KMSG_SECURITYCOUNT => Some((count_payload(7), true)),
        _ => None,
    });
    let server = start_mock(behavior).await;
    let client = client_for(&server.addr);
    assert_eq!(client.get_security_count(0).await.unwrap().count, 7);
    client.disconnect().await.unwrap();
}

#[tokio::test]
async fn circuit_opens_after_decode_failures() {
    let behavior: Behavior = Arc::new(|method, _| match method {
        KMSG_CMD1 => Some((hello1_payload(), false)),
        KMSG_SECURITYCOUNT => Some((vec![0u8], false)),
        _ => None,
    });
    let server = start_mock(behavior).await;
    let client = Client::main()
        .tcp_address(server.addr.clone())
        .tcp_address_pool(std::iter::empty())
        .timeout(Duration::from_secs(2))
        .pool_size(1)
        .guard_config(1, Duration::from_secs(60))
        .build();
    assert!(client.get_security_count(0).await.is_err());
    let second = client.get_security_count(0).await;
    assert!(matches!(second, Err(gotdx_client::Error::CircuitOpen)));
    client.disconnect().await.unwrap();
}

#[tokio::test]
async fn concurrent_queries_share_the_pool() {
    let server = start_mock(base_behavior(false)).await;
    let client = Client::main()
        .tcp_address(server.addr.clone())
        .tcp_address_pool(std::iter::empty())
        .timeout(Duration::from_secs(2))
        .pool_size(8)
        .build();
    // Pre-create one connection per task; the background refill loop is
    // intentionally lazy and would otherwise make this test timing-dependent.
    for _ in 0..8 {
        client.connect_to(&server.addr).await.unwrap();
    }
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let client = client.clone();
        tasks.push(tokio::spawn(async move {
            client.get_security_count(0).await.map(|reply| reply.count)
        }));
    }
    for task in tasks {
        assert_eq!(task.await.unwrap().unwrap(), 42);
    }
    client.disconnect().await.unwrap();
}

#[tokio::test]
async fn subscriber_delivers_changes_and_cancels() {
    let counter = Arc::new(AtomicUsize::new(0));
    let counter_for_behavior = counter.clone();
    let behavior: Behavior = Arc::new(move |method, _| match method {
        KMSG_CMD1 => Some((hello1_payload(), false)),
        KMSG_SECURITYCOUNT => {
            let count = counter_for_behavior.fetch_add(1, Ordering::SeqCst) as u16 + 1;
            Some((count_payload(count), false))
        }
        _ => None,
    });
    let server = start_mock(behavior).await;
    let client = client_for(&server.addr);
    let subscriber = client.subscriber();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let fetch_client = client.clone();
    let _subscription = subscriber.subscribe::<u16, _, _, _>(
        Duration::from_millis(20),
        move || {
            let client = fetch_client.clone();
            async move { client.get_security_count(0).await.map(|reply| reply.count) }
        },
        move |value| {
            let _ = tx.send(*value);
            true
        },
    );
    let first = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    let second = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(second > first);
    subscriber.close();
    client.disconnect().await.unwrap();
}

#[tokio::test]
async fn disconnect_is_idempotent() {
    let server = start_mock(base_behavior(false)).await;
    let client = client_for(&server.addr);
    client.connect().await.unwrap();
    client.disconnect().await.unwrap();
    client.disconnect().await.unwrap();
    assert!(client.get_security_count(0).await.is_err());
}
