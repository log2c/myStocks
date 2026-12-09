use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use flate2::read::ZlibDecoder;
use gotdx_client::Client;
use gotdx_proto::wire::{
    RespHeader, KMSG_CMD1, KMSG_FINANCEINFO, KMSG_SECURITYBARS, MESSAGE_HEADER_BYTES,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("proto")
}

fn decode_hex(text: &str) -> Vec<u8> {
    let cleaned: String = text.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    (0..cleaned.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&cleaned[index..index + 2], 16).unwrap())
        .collect()
}

fn load_payload(name: &str) -> Vec<u8> {
    let frame =
        decode_hex(&std::fs::read_to_string(fixture_dir().join(name).join("frame.hex")).unwrap());
    let header = RespHeader::parse(&frame[..MESSAGE_HEADER_BYTES]).unwrap();
    let raw = frame[MESSAGE_HEADER_BYTES..].to_vec();
    if header.zip_size == header.un_zip_size {
        return raw;
    }
    let mut decoder = ZlibDecoder::new(raw.as_slice());
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).unwrap();
    out
}

struct Mock {
    addr: String,
    task: JoinHandle<()>,
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn start_mock() -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let hello = Arc::new(load_payload("hello1"));
    let bars = Arc::new(load_payload("get_security_bars"));
    let finance = Arc::new(load_payload("get_finance_info"));
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let hello = hello.clone();
            let bars = bars.clone();
            let finance = finance.clone();
            tokio::spawn(async move {
                loop {
                    let mut header = [0u8; 12];
                    if stream.read_exact(&mut header).await.is_err() {
                        break;
                    }
                    let seq_id = u32::from_le_bytes(header[1..5].try_into().unwrap());
                    let method = u16::from_le_bytes(header[10..12].try_into().unwrap());
                    let size = match method {
                        KMSG_CMD1 => 1,
                        KMSG_SECURITYBARS => 26,
                        KMSG_FINANCEINFO => 9,
                        _ => 16,
                    };
                    let mut request = vec![0u8; size];
                    if stream.read_exact(&mut request).await.is_err() {
                        break;
                    }
                    let payload = match method {
                        KMSG_CMD1 => hello.as_ref().clone(),
                        KMSG_SECURITYBARS => bars.as_ref().clone(),
                        KMSG_FINANCEINFO => finance.as_ref().clone(),
                        _ => break,
                    };
                    let header = RespHeader {
                        i1: 0,
                        i2: 0,
                        seq_id,
                        i3: 0,
                        method,
                        zip_size: payload.len() as u16,
                        un_zip_size: payload.len() as u16,
                    };
                    if stream.write_all(&header.to_bytes()).await.is_err() {
                        break;
                    }
                    if stream.write_all(&payload).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    Mock { addr, task }
}

#[tokio::test]
async fn stock_kline_applies_float_share_turnover() {
    let mock = start_mock().await;
    let client = Client::main()
        .tcp_address(mock.addr.clone())
        .tcp_address_pool(std::iter::empty())
        .timeout(Duration::from_secs(2))
        .pool_size(1)
        .build();
    let bars = client
        .stock_kline(4, 0, "000001", 0, 10, 1, 0)
        .await
        .unwrap();
    assert!(!bars.is_empty());
    assert!(
        bars.iter().any(|bar| bar.turnover > 0.0),
        "turnover not applied"
    );
    client.disconnect().await.unwrap();
}
