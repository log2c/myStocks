//! MAC and directory clients against a mock TDX server, exercising real frames.

use tdx::{
    client::{mac, StandardClient},
    protocol::{
        self, MacBarsRequest, MacBoardQuotesRequest, MacTickChartsRequest, RESPONSE_MARKER,
        STANDARD_PREFIX,
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

struct Request {
    prefix: u8,
    id: u32,
    kind: u16,
    data: Vec<u8>,
}

async fn read_request(stream: &mut TcpStream) -> Request {
    let mut header = [0; 12];
    stream.read_exact(&mut header).await.unwrap();
    let length = usize::from(u16::from_le_bytes([header[6], header[7]]));
    let mut data = vec![0; length - 2];
    stream.read_exact(&mut data).await.unwrap();
    Request {
        prefix: header[0],
        id: u32::from_le_bytes(header[1..5].try_into().unwrap()),
        kind: u16::from_le_bytes([header[10], header[11]]),
        data,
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

fn quote_reply(bitmap: [u8; 20], market: u16, code: &str, close: f32) -> Vec<u8> {
    let mut body = bitmap.to_vec();
    body.extend_from_slice(&1u32.to_le_bytes());
    body.extend_from_slice(&1u16.to_le_bytes());
    body.extend_from_slice(&market.to_le_bytes());
    let mut padded = [0u8; 22];
    padded[..code.len()].copy_from_slice(code.as_bytes());
    body.extend_from_slice(&padded);
    body.extend_from_slice(&[0u8; 44]);
    body.extend_from_slice(&close.to_le_bytes());
    body
}

#[tokio::test]
async fn mac_quotes_board_bars_and_ticks_round_trip_over_one_socket() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        for _ in 0..4 {
            let request = read_request(&mut socket).await;
            // The transport stamps its own dialect prefix (0x0c for the standard
            // port, as the Go clients do); MAC frames differ only in type.
            assert_eq!(request.prefix, STANDARD_PREFIX);
            let body = match request.kind {
                protocol::TYPE_SECURITY_COUNT => 1234u16.to_le_bytes().to_vec(),
                protocol::TYPE_QUOTES => {
                    // Echo the requested bitmap with only `close` (bit 4) set.
                    let mut bitmap = [0u8; 20];
                    bitmap[0] = 1 << 4;
                    quote_reply(bitmap, 1, "600519", 1700.5)
                }
                protocol::TYPE_BARS => {
                    let mut body = vec![0u8; 33];
                    body[0..2].copy_from_slice(&1u16.to_le_bytes());
                    body[2..8].copy_from_slice(b"600519");
                    body[24] = 4;
                    // The template flag asks for one marker row plus two bars.
                    body[27..29].copy_from_slice(&3u16.to_le_bytes());
                    for (index, close) in [10.0f32, 10.0, 11.0].into_iter().enumerate() {
                        let mut bar = vec![0u8; 36];
                        bar[0..4].copy_from_slice(&20_261_212u32.to_le_bytes());
                        // 15:00 on the marker row only, so the real bar is intraday.
                        let seconds: u32 = if index == 0 { 54_000 } else { 34_200 };
                        bar[4..8].copy_from_slice(&seconds.to_le_bytes());
                        for offset in [8, 12, 16, 20, 24, 28, 32] {
                            bar[offset..offset + 4].copy_from_slice(&close.to_le_bytes());
                        }
                        body.extend_from_slice(&bar);
                    }
                    body
                }
                protocol::TYPE_TICK_CHARTS => {
                    let mut body = vec![0u8; 71];
                    body[0..2].copy_from_slice(&1u16.to_le_bytes());
                    body[2..8].copy_from_slice(b"600519");
                    body[24..28].copy_from_slice(&20_261_212u32.to_le_bytes());
                    body[64..66].copy_from_slice(&2u16.to_le_bytes());
                    body[69..71].copy_from_slice(&1u16.to_le_bytes());
                    body.extend_from_slice(&570u16.to_le_bytes());
                    body.extend_from_slice(&11.0f32.to_le_bytes());
                    body.extend_from_slice(&11.0f32.to_le_bytes());
                    body.extend_from_slice(&300u16.to_le_bytes());
                    body.extend_from_slice(&0u16.to_le_bytes());
                    body
                }
                _ => unreachable!("unexpected request type {:#06x}", request.kind),
            };
            socket.write_all(&response(&request, &body)).await.unwrap();
        }
    });

    let client = mac::Client::connect(address).await.unwrap();

    // A standard request on the same MAC socket must also work.
    use tdx::protocol::standard::Request as StandardRequest;
    let response = client
        .inner()
        .request(
            &StandardRequest::Count {
                exchange: tdx::Exchange::SH,
            }
            .frame()
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        protocol::decode_security_count(&response.data).unwrap(),
        1234
    );

    let bitmap = protocol::FieldBitmap::from_bits([protocol::mac::BIT_CLOSE]);
    let quotes = client.quotes(bitmap, &[(1, "600519")]).await.unwrap();
    assert_eq!(quotes.quotes[0].code, "600519");
    assert_eq!(
        quotes.quotes[0].values["close"],
        protocol::DynamicValue::Float(1700.5)
    );

    let bars = client
        .bars(MacBarsRequest::new(1, 4, 0, 2, 0), "600519")
        .await
        .unwrap();
    // With the template flag the mock returns a marker row plus two bars; the
    // decoder keeps every row and chains the previous closes.
    assert_eq!(bars.bars.len(), 3);
    assert_eq!(bars.bars[1].close, 10.0);
    assert_eq!(bars.bars[2].close, 11.0);
    assert_eq!(bars.bars[2].previous_close, 10.0);
    assert_eq!(
        bars.bars[2].time.unwrap().to_string(),
        "2026-12-12 09:30:00"
    );

    let ticks = client
        .tick_charts(
            MacTickChartsRequest {
                market: 1,
                date: 0,
                days: 2,
            },
            "600519",
        )
        .await
        .unwrap();
    assert_eq!(ticks.ticks[0].price, 11.0);
    assert_eq!(ticks.server_sessions, 2);
    assert_eq!(ticks.dates[0], 20_261_212);
    assert_eq!(
        protocol::mac::tick_time(ticks.dates[0], ticks.ticks[0].minute)
            .unwrap()
            .to_string(),
        "2026-12-12 09:30:00"
    );
    assert_eq!(ticks.total, 1);

    client.close().await.unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn board_quotes_page_request_carries_filter_and_sort() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let request = read_request(&mut socket).await;
        assert_eq!(request.kind, protocol::TYPE_BOARD_QUOTES);
        assert_eq!(&request.data[..4], &20_001u32.to_le_bytes());
        let mut bitmap = [0u8; 20];
        bitmap[0] = 1 << 4;
        socket
            .write_all(&response(&request, &quote_reply(bitmap, 1, "600036", 33.0)))
            .await
            .unwrap();
    });
    let client = mac::Client::new(StandardClient::connect(address).await.unwrap());
    let reply = client
        .board_quotes(MacBoardQuotesRequest {
            board_code: 20_001,
            bitmap: protocol::FieldBitmap::from_bits([protocol::mac::BIT_CLOSE]),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(reply.quotes[0].code, "600036");
    server.await.unwrap();
}

#[tokio::test]
async fn a_mismatched_reply_type_is_reported_not_decoded() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = read_request(&mut socket).await;
        request.kind = protocol::TYPE_TICK_CHARTS;
        socket
            .write_all(&response(&request, &[0u8; 71]))
            .await
            .unwrap();
    });
    let client = mac::Client::connect(address).await.unwrap();
    let error = client
        .quotes(
            protocol::FieldBitmap::from_bits([protocol::mac::BIT_CLOSE]),
            &[(1, "600519")],
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("does not match request type"));
    assert_eq!(STANDARD_PREFIX, 0x0c);
    server.await.unwrap();
}

/// A live extended server answers the setup frame with `msg_id` 0. Reserving a
/// fixed `seq_id` 1 used to leave that reply stranded, and the next request
/// waited forever, so this asserts the handshake and a following request share
/// one socket.
#[tokio::test]
async fn exhq_login_reply_with_zero_identifier_does_not_block_later_requests() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let login = read_request(&mut socket).await;
        assert_eq!(login.kind, tdx::protocol::exhq::TYPE_EX_SETUP);
        // Answer the setup frame with identifier 0, as the extended servers do.
        let mut bytes = response(&login, &[0u8; 299]);
        bytes[5..9].copy_from_slice(&0u32.to_le_bytes());
        socket.write_all(&bytes).await.unwrap();
        let count = read_request(&mut socket).await;
        assert_eq!(count.kind, tdx::protocol::exhq::TYPE_EX_COUNT);
        let mut body = vec![0u8; 19];
        body.extend_from_slice(&112_708u32.to_le_bytes());
        socket.write_all(&response(&count, &body)).await.unwrap();
    });

    let client = tdx::client::exhq::Client::connect(address).await.unwrap();
    client.login().await.unwrap();
    let count = tokio::time::timeout(std::time::Duration::from_secs(2), client.count())
        .await
        .expect("the count request must not wait for the login reply")
        .unwrap();
    assert_eq!(count.count, 112_708);
    server.await.unwrap();
}

/// A live extended server closes the socket the moment a request starts with
/// the standard `0x0c` prefix. Adopting a transport for the other dialect must
/// therefore keep the original prefix instead of restamping it.
#[tokio::test]
async fn adopting_a_transport_keeps_its_dialect_prefix() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let request = read_request(&mut socket).await;
        assert_eq!(request.kind, tdx::protocol::exhq::TYPE_EX_COUNT);
        let mut body = vec![0u8; 19];
        body.extend_from_slice(&7u32.to_le_bytes());
        socket.write_all(&response(&request, &body)).await.unwrap();
    });

    let stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let extended = tdx::client::ExtendedClient::from_stream(stream);
    let adopted = StandardClient::from_transport(extended.into_inner());
    let reply = adopted
        .request(&tdx::protocol::exhq::frame_count())
        .await
        .unwrap();
    assert_eq!(reply.data.len(), 23);
    assert_eq!(&reply.data[19..23], &7u32.to_le_bytes());
    server.await.unwrap();
}

/// A temporary client must not close a transport another handle still owns:
/// extended pools open a socket, log in through a throwaway `exhq::Client`, and
/// keep using the same connection for quotes and the directory.
#[tokio::test]
async fn dropping_a_temporary_client_keeps_the_shared_socket_open() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let login = read_request(&mut socket).await;
        assert_eq!(login.kind, tdx::protocol::exhq::TYPE_EX_SETUP);
        for _ in 0..2 {
            let count = read_request(&mut socket).await;
            assert_eq!(count.kind, tdx::protocol::exhq::TYPE_EX_COUNT);
            let mut body = vec![0u8; 19];
            body.extend_from_slice(&9u32.to_le_bytes());
            socket.write_all(&response(&count, &body)).await.unwrap();
        }
    });

    let stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let transport = tdx::client::ExtendedClient::from_stream(stream);
    tdx::client::exhq::Client::new(transport.clone())
        .login()
        .await
        .unwrap();
    for _ in 0..2 {
        let reply = transport
            .request(&tdx::protocol::exhq::frame_count())
            .await
            .unwrap();
        assert_eq!(&reply.data[19..23], &9u32.to_le_bytes());
    }
    server.await.unwrap();
}
