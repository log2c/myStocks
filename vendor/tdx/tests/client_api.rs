#[cfg(feature = "zhb")]
use std::io::Write;

#[cfg(feature = "zhb")]
use tdx::Result;
use tdx::{
    client::{exhq::Client as ExHqClient, standard::Client as StandardClient},
    protocol::RESPONSE_MARKER,
    Exchange,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

async fn connected_pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (client, accepted) = tokio::join!(TcpStream::connect(address), listener.accept());
    (client.unwrap(), accepted.unwrap().0)
}

async fn read_frame(stream: &mut TcpStream) -> (u32, u16, Vec<u8>) {
    let mut header = [0; 12];
    stream.read_exact(&mut header).await.unwrap();
    let length = usize::from(u16::from_le_bytes([header[6], header[7]]));
    let mut data = vec![0; length - 2];
    stream.read_exact(&mut data).await.unwrap();
    (
        u32::from_le_bytes(header[1..5].try_into().unwrap()),
        u16::from_le_bytes([header[10], header[11]]),
        data,
    )
}

async fn write_response(stream: &mut TcpStream, id: u32, kind: u16, body: &[u8]) {
    let length = u16::try_from(body.len()).unwrap();
    let mut bytes = RESPONSE_MARKER.to_vec();
    bytes.push(0x1c);
    bytes.extend_from_slice(&id.to_le_bytes());
    bytes.push(0);
    bytes.extend_from_slice(&kind.to_le_bytes());
    bytes.extend_from_slice(&length.to_le_bytes());
    bytes.extend_from_slice(&length.to_le_bytes());
    bytes.extend_from_slice(body);
    stream.write_all(&bytes).await.unwrap();
}

#[tokio::test]
async fn high_level_standard_client_decodes_count() {
    let (client_stream, mut server) = connected_pair().await;
    let client = StandardClient::new(tdx::client::StandardClient::from_stream(client_stream));
    let server_task = tokio::spawn(async move {
        let (id, kind, data) = read_frame(&mut server).await;
        assert_eq!(kind, 0x044e);
        assert_eq!(data[0], 1); // Shanghai market ID.
        write_response(&mut server, id, kind, &25u16.to_le_bytes()).await;
    });
    let count = client.get_count(Exchange::SH).await.unwrap();
    assert_eq!(count.count, 25);
    server_task.await.unwrap();
    client.close().await.unwrap();
}

#[tokio::test]
async fn standard_paged_helpers_preserve_request_context_and_stop_on_short_page() {
    use chrono::NaiveDate;
    use tdx::{
        protocol::standard::{KlineContext, TradeContext},
        types::Period,
    };

    let (client_stream, mut server) = connected_pair().await;
    let client = StandardClient::new(tdx::client::StandardClient::from_stream(client_stream));
    let server_task = tokio::spawn(async move {
        let (kline_id, kline_kind, kline_data) = read_frame(&mut server).await;
        assert_eq!(kline_kind, 0x052d);
        assert_eq!(kline_data[8], Period::Day.wire_id());
        assert_eq!(u16::from_le_bytes([kline_data[14], kline_data[15]]), 800);
        write_response(&mut server, kline_id, kline_kind, &[0, 0]).await;

        let (trade_id, trade_kind, trade_data) = read_frame(&mut server).await;
        assert_eq!(trade_kind, 0x0fc5);
        assert_eq!(trade_data[0], Exchange::SH.market_code());
        assert_eq!(u16::from_le_bytes([trade_data[10], trade_data[11]]), 1800);
        write_response(&mut server, trade_id, trade_kind, &[0, 0]).await;
    });
    let klines = client
        .get_kline_all(KlineContext::new(Period::Day, "sh600000"))
        .await
        .unwrap();
    assert!(klines.list.is_empty());
    let trades = client
        .get_trade_all(TradeContext::new(
            NaiveDate::from_ymd_opt(2026, 12, 12).unwrap(),
            "sh600000",
        ))
        .await
        .unwrap();
    assert!(trades.list.is_empty());
    server_task.await.unwrap();
    client.close().await.unwrap();
}

#[tokio::test]
async fn extended_client_sends_setup_and_decodes_count() {
    let (client_stream, mut server) = connected_pair().await;
    let client = ExHqClient::new(tdx::client::ExtendedClient::from_stream(client_stream));
    let server_task = tokio::spawn(async move {
        let (_, setup_kind, _) = read_frame(&mut server).await;
        assert_eq!(setup_kind, 0x2454);
        let (id, kind, _) = read_frame(&mut server).await;
        assert_eq!(kind, 0x23f0);
        let mut body = vec![0; 19];
        body.extend_from_slice(&1234u32.to_le_bytes());
        write_response(&mut server, id, kind, &body).await;
    });
    client.setup().await.unwrap();
    let count = client.count().await.unwrap();
    assert_eq!(count.count, 1234);
    server_task.await.unwrap();
    client.close().await.unwrap();
}

#[cfg(feature = "zhb")]
#[tokio::test]
async fn beijing_code_fallback_fetches_and_parses_zhb_archive() -> Result<()> {
    use std::io::Cursor;
    use tdx::protocol::zhb::FILE_TDXBJMORE;
    use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    archive
        .start_file(
            FILE_TDXBJMORE,
            SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
        )
        .unwrap();
    archive
        .write_all("44|920000|2|示例证券|1|\n".as_bytes())
        .unwrap();
    let archive = archive.finish().unwrap().into_inner();

    let (client_stream, mut server) = connected_pair().await;
    let client = StandardClient::new(tdx::client::StandardClient::from_stream(client_stream));
    let server_task = tokio::spawn(async move {
        let (id, kind, request) = read_frame(&mut server).await;
        assert_eq!(kind, 0x06b9);
        assert_eq!(u32::from_le_bytes(request[..4].try_into().unwrap()), 0);
        assert_eq!(
            u32::from_le_bytes(request[4..8].try_into().unwrap()),
            0x7530
        );
        assert_eq!(&request[8..8 + 8], b"zhb.zip\0");
        let mut body = (archive.len() as u32).to_le_bytes().to_vec();
        body.extend_from_slice(&archive);
        write_response(&mut server, id, kind, &body).await;
    });
    let codes = client.get_codes_all(Exchange::BJ).await.unwrap();
    assert_eq!(codes.count, 1);
    assert_eq!(codes.list[0].code, "920000");
    assert_eq!(codes.list[0].name, "示例证券");
    server_task.await.unwrap();
    client.close().await.unwrap();
    Ok(())
}
