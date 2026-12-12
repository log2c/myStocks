use std::time::Duration;

use tdx::{
    client::{ExtendedClient, StandardClient},
    protocol::{Frame, RESPONSE_MARKER},
    Error,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::sleep,
};

async fn connected_pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (client, accepted) = tokio::join!(TcpStream::connect(address), listener.accept());
    (client.unwrap(), accepted.unwrap().0)
}

#[derive(Debug)]
struct Request {
    prefix: u8,
    id: u32,
    control: u8,
    kind: u16,
    data: Vec<u8>,
}

async fn read_request(stream: &mut TcpStream) -> Request {
    let mut header = [0; 12];
    stream.read_exact(&mut header).await.unwrap();
    let length = usize::from(u16::from_le_bytes([header[6], header[7]]));
    assert!(length >= 2);
    let mut payload = vec![0; length - 2];
    stream.read_exact(&mut payload).await.unwrap();
    Request {
        prefix: header[0],
        id: u32::from_le_bytes(header[1..5].try_into().unwrap()),
        control: header[5],
        kind: u16::from_le_bytes([header[10], header[11]]),
        data: payload,
    }
}

fn response(request: &Request, data: &[u8]) -> Vec<u8> {
    let length = u16::try_from(data.len()).unwrap();
    let mut bytes = RESPONSE_MARKER.to_vec();
    bytes.push(0x1c);
    bytes.extend_from_slice(&request.id.to_le_bytes());
    bytes.push(0);
    bytes.extend_from_slice(&request.kind.to_le_bytes());
    bytes.extend_from_slice(&length.to_le_bytes());
    bytes.extend_from_slice(&length.to_le_bytes());
    bytes.extend_from_slice(data);
    bytes
}

fn frame(kind: u16, data: &[u8]) -> Frame {
    Frame {
        msg_id: 0xfeed_beef,
        control: 0x1c,
        r#type: kind,
        data: data.to_vec(),
        declared_length: None,
        prefix: 0xee,
    }
}

#[tokio::test]
async fn standard_client_scans_fragmented_response_after_noise() {
    let (client_stream, mut server) = connected_pair().await;
    let client =
        StandardClient::from_stream(client_stream).with_request_timeout(Duration::from_secs(1));
    let server_task = tokio::spawn(async move {
        let request = read_request(&mut server).await;
        assert_eq!(request.prefix, 0x0c);
        assert_eq!(request.control, 0x1c);
        assert_ne!(request.id, 0xfeed_beef);
        let mut bytes = vec![0xb1, 0xb1, 0xcb, 0x74];
        bytes.extend_from_slice(&response(&request, b"fragmented"));
        for chunk in bytes.chunks(2) {
            server.write_all(chunk).await.unwrap();
            tokio::task::yield_now().await;
        }
    });
    let result = client.request(&frame(0x1234, b"query")).await.unwrap();
    assert_eq!(result.r#type, 0x1234);
    assert_eq!(result.data, b"fragmented");
    server_task.await.unwrap();
    client.close().await.unwrap();
}

#[tokio::test]
async fn concurrent_requests_are_dispatched_by_message_id() {
    let (client_stream, mut server) = connected_pair().await;
    let client =
        StandardClient::from_stream(client_stream).with_request_timeout(Duration::from_secs(1));
    let server_task = tokio::spawn(async move {
        let first = read_request(&mut server).await;
        let second = read_request(&mut server).await;
        assert_ne!(first.id, second.id);
        server
            .write_all(&response(&second, &second.data))
            .await
            .unwrap();
        server
            .write_all(&response(&first, &first.data))
            .await
            .unwrap();
    });
    let first = frame(0x1001, b"one");
    let second = frame(0x1002, b"two");
    let (first_result, second_result) =
        tokio::join!(client.request(&first), client.request(&second));
    assert_eq!(first_result.unwrap().data, b"one");
    assert_eq!(second_result.unwrap().data, b"two");
    server_task.await.unwrap();
    client.close().await.unwrap();
}

#[tokio::test]
async fn timed_out_request_is_removed_and_late_reply_is_ignored() {
    let (client_stream, mut server) = connected_pair().await;
    let client =
        StandardClient::from_stream(client_stream).with_request_timeout(Duration::from_millis(30));
    let server_task = tokio::spawn(async move {
        let expired = read_request(&mut server).await;
        let current = read_request(&mut server).await;
        server
            .write_all(&response(&expired, b"stale"))
            .await
            .unwrap();
        server
            .write_all(&response(&current, b"current"))
            .await
            .unwrap();
    });
    assert!(matches!(
        client.request(&frame(1, b"first")).await,
        Err(Error::Timeout)
    ));
    client.set_request_timeout(Duration::from_secs(1));
    let current = client.request(&frame(2, b"second")).await.unwrap();
    assert_eq!(current.data, b"current");
    server_task.await.unwrap();
    client.close().await.unwrap();
}

#[tokio::test]
async fn extended_client_uses_extended_prefix_for_setup_and_requests() {
    let (client_stream, mut server) = connected_pair().await;
    let client =
        ExtendedClient::from_stream(client_stream).with_request_timeout(Duration::from_secs(1));
    let server_task = tokio::spawn(async move {
        let setup = read_request(&mut server).await;
        assert_eq!(setup.prefix, 0x01);
        assert_eq!(setup.kind, 0x7777);
        let request = read_request(&mut server).await;
        assert_eq!(request.prefix, 0x01);
        server
            .write_all(&response(&setup, b"ignored"))
            .await
            .unwrap();
        server.write_all(&response(&request, b"ok")).await.unwrap();
    });
    client
        .write_untracked(&frame(0x7777, b"setup"))
        .await
        .unwrap();
    let result = client.request(&frame(0x2222, b"query")).await.unwrap();
    assert_eq!(result.data, b"ok");
    server_task.await.unwrap();
    client.close().await.unwrap();
}

#[tokio::test]
async fn disconnect_fails_pending_request() {
    let (client_stream, mut server) = connected_pair().await;
    let client =
        StandardClient::from_stream(client_stream).with_request_timeout(Duration::from_secs(1));
    let server_task = tokio::spawn(async move {
        let _ = read_request(&mut server).await;
        drop(server);
    });
    assert!(matches!(
        client.request(&frame(3, b"query")).await,
        Err(Error::Disconnected)
    ));
    server_task.await.unwrap();
}

#[tokio::test]
async fn close_fails_pending_request_and_is_idempotent() {
    let (client_stream, mut server) = connected_pair().await;
    let client =
        StandardClient::from_stream(client_stream).with_request_timeout(Duration::from_secs(1));
    let server_task = tokio::spawn(async move {
        let _ = read_request(&mut server).await;
        sleep(Duration::from_secs(1)).await;
    });
    let request_frame = frame(4, b"query");
    let request = client.request(&request_frame);
    tokio::pin!(request);
    tokio::select! {
        result = &mut request => panic!("request ended before explicit close: {result:?}"),
        _ = sleep(Duration::from_millis(50)) => {}
    }
    client.close().await.unwrap();
    assert!(matches!(request.await, Err(Error::Disconnected)));
    client.close().await.unwrap();
    server_task.abort();
}

/// Only the security list keeps the legacy "two bytes longer" declaration; the
/// count request must match its payload or live servers stay silent.
#[tokio::test]
async fn directory_requests_use_the_layout_live_servers_accept() {
    let count = tdx::protocol::frame_security_count(1, 20_261_212).unwrap();
    let bytes = count.encode().unwrap();
    // market, zero, the date word, then the flag byte.
    assert_eq!(
        &bytes[12..],
        &[
            1,
            0,
            20_261_212u32.to_le_bytes()[0],
            20_261_212u32.to_le_bytes()[1],
            20_261_212u32.to_le_bytes()[2],
            20_261_212u32.to_le_bytes()[3],
            1
        ]
    );
    assert_eq!(usize::from(u16::from_le_bytes([bytes[6], bytes[7]])), 8);

    let list = tdx::protocol::frame_security_list(0, 0, 1000).unwrap();
    let bytes = list.encode().unwrap();
    assert_eq!(usize::from(u16::from_le_bytes([bytes[6], bytes[7]])), 16);
    assert_eq!(bytes.len(), 12 + list.data.len());
}
