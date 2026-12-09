use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use flate2::read::ZlibDecoder;
use gotdx_proto::protocols::*;
use gotdx_proto::wire::parse_frame;
use gotdx_proto::{RespHeader, MESSAGE_HEADER_BYTES};
use serde::Serialize;
use serde_json::Value;

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("proto")
}

fn decode_hex(text: &str) -> Vec<u8> {
    let cleaned: String = text.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    assert!(cleaned.len() % 2 == 0, "odd hex length");
    (0..cleaned.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&cleaned[index..index + 2], 16).unwrap())
        .collect()
}

fn decompress_if_needed(header: &RespHeader, payload: Vec<u8>) -> Vec<u8> {
    if header.zip_size == header.un_zip_size {
        return payload;
    }
    let mut decoder = ZlibDecoder::new(payload.as_slice());
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).expect("zlib fixture");
    out
}

fn assert_json_eq(actual: &Value, expected: &Value, path: &str) {
    match (actual, expected) {
        (Value::Object(actual), Value::Object(expected)) => {
            let actual_keys: BTreeSet<_> = actual.keys().collect();
            let expected_keys: BTreeSet<_> = expected.keys().collect();
            assert_eq!(actual_keys, expected_keys, "keys differ at {path}");
            for (key, value) in expected {
                assert_json_eq(actual.get(key).unwrap(), value, &format!("{path}.{key}"));
            }
        }
        (Value::Array(actual), Value::Array(expected)) => {
            assert_eq!(actual.len(), expected.len(), "array length at {path}");
            for (index, (a, b)) in actual.iter().zip(expected).enumerate() {
                assert_json_eq(a, b, &format!("{path}[{index}]"));
            }
        }
        (Value::Number(actual), Value::Number(expected)) => {
            if let (Some(a), Some(b)) = (actual.as_i64(), expected.as_i64()) {
                assert_eq!(a, b, "integer mismatch at {path}");
                return;
            }
            let a = actual.as_f64().expect("number");
            let b = expected.as_f64().expect("number");
            let tolerance = 1e-9 * a.abs().max(b.abs()).max(1.0) + 1e-12;
            assert!(
                (a - b).abs() <= tolerance,
                "float mismatch at {path}: {a} vs {b}"
            );
        }
        (actual, expected) => {
            assert_eq!(actual, expected, "value mismatch at {path}");
        }
    }
}

fn check_protocol<P>(protocol: &P, params: &Value, request: &[u8], frame: &[u8], expected: &Value)
where
    P: Protocol,
    P::Reply: Serialize,
{
    let built = protocol.build_request().expect("build request");
    assert_eq!(built, request, "request bytes differ");
    let (header, payload) = parse_frame(frame).expect("parse frame");
    assert!(frame.len() >= MESSAGE_HEADER_BYTES);
    let payload = decompress_if_needed(&header, payload.to_vec());
    let reply = protocol
        .parse_response(&header, &payload)
        .expect("parse response");
    let actual = serde_json::to_value(&reply).expect("serialize reply");
    assert_json_eq(&actual, expected, &P::method(protocol).to_string());
    let _ = params;
}

fn str_param(params: &Value, key: &str) -> String {
    params[key].as_str().expect("string param").to_string()
}

fn u8_param(params: &Value, key: &str) -> u8 {
    params[key].as_u64().expect("u8 param") as u8
}

fn u16_param(params: &Value, key: &str) -> u16 {
    params[key].as_u64().expect("u16 param") as u16
}

fn u32_param(params: &Value, key: &str) -> u32 {
    params[key].as_u64().expect("u32 param") as u32
}

fn codes_param(params: &Value) -> Vec<String> {
    params["codes"]
        .as_array()
        .expect("codes")
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect()
}

fn markets_param(params: &Value) -> Vec<u8> {
    params["markets"]
        .as_array()
        .expect("markets")
        .iter()
        .map(|value| value.as_u64().unwrap() as u8)
        .collect()
}

#[test]
fn protocol_fixtures_match_go() {
    let dir = fixtures_dir();
    let entries = fs::read_dir(&dir).expect("fixtures dir");
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.unwrap();
        if entry.path().is_dir() {
            names.push(entry.file_name().to_string_lossy().to_string());
        }
    }
    names.sort();
    assert!(
        names.len() >= 16,
        "expected at least 16 fixtures, found {}: {names:?}",
        names.len()
    );

    for name in names {
        let base = dir.join(&name);
        let params: Value =
            serde_json::from_str(&fs::read_to_string(base.join("params.json")).unwrap()).unwrap();
        let request = decode_hex(&fs::read_to_string(base.join("request.hex")).unwrap());
        let frame = decode_hex(&fs::read_to_string(base.join("frame.hex")).unwrap());
        let expected: Value =
            serde_json::from_str(&fs::read_to_string(base.join("expected.json")).unwrap()).unwrap();

        match name.as_str() {
            "hello1" => check_protocol(&Hello1::with_seq(0), &params, &request, &frame, &expected),
            "get_security_count" => {
                let protocol = GetSecurityCount::with_seq(
                    GetSecurityCountRequest {
                        market: u16::from(u8_param(&params, "market")),
                        date: u32_param(&params, "date"),
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_security_list" => {
                let protocol = GetSecurityList::with_seq(
                    GetSecurityListRequest {
                        market: u16::from(u8_param(&params, "market")),
                        start: u32_param(&params, "start"),
                        count: u32_param(&params, "count"),
                        zero: 0,
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_security_quotes" => {
                let markets = markets_param(&params);
                let codes = codes_param(&params);
                let stock_list = markets
                    .iter()
                    .copied()
                    .zip(codes)
                    .map(|(market, code)| Stock { market, code })
                    .collect();
                let protocol =
                    GetSecurityQuotes::with_seq(GetSecurityQuotesRequest { stock_list }, 0);
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_quotes_list" => {
                let protocol = GetQuotesList::with_seq(
                    GetQuotesListRequest {
                        category: u16::from(u8_param(&params, "category")),
                        sort_type: u16_param(&params, "sort_type"),
                        start: u16_param(&params, "start"),
                        count: u16_param(&params, "count"),
                        sort_reverse: if params["reverse"].as_bool().unwrap() {
                            1
                        } else {
                            0
                        },
                        mode: 5,
                        filter: u16_param(&params, "filter"),
                        one: 1,
                        zero: 0,
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_quotes" => {
                let markets = markets_param(&params);
                let codes = codes_param(&params);
                let stocks = markets
                    .iter()
                    .copied()
                    .zip(codes)
                    .map(|(market, code)| Stock { market, code })
                    .collect();
                let protocol = GetQuotes::with_seq(GetQuotesRequest { stocks }, 0);
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_security_bars" => {
                let protocol = GetSecurityBars::with_seq(
                    GetSecurityBarsRequest {
                        market: u16::from(u8_param(&params, "market")),
                        code: code6(&str_param(&params, "code")),
                        category: u16_param(&params, "category"),
                        times: u16_param(&params, "times"),
                        start: u16_param(&params, "start"),
                        count: u16_param(&params, "count"),
                        adjust: u16_param(&params, "adjust"),
                        reserved: [0; 8],
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_index_bars" => {
                let protocol = GetIndexBars::with_seq(
                    GetIndexBarsRequest {
                        market: u16::from(u8_param(&params, "market")),
                        code: code6(&str_param(&params, "code")),
                        category: u16_param(&params, "category"),
                        times: u16_param(&params, "times"),
                        start: u16_param(&params, "start"),
                        count: u16_param(&params, "count"),
                        adjust: u16_param(&params, "adjust"),
                        reserved: [0; 8],
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_minute_time_data" => {
                let protocol = GetMinuteTimeData::with_seq(
                    GetMinuteTimeDataRequest {
                        market: u16::from(u8_param(&params, "market")),
                        code: code6(&str_param(&params, "code")),
                        start: u16_param(&params, "start"),
                        count: u16_param(&params, "count"),
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_history_minute_time_data" => {
                let protocol = GetHistoryMinuteTimeData::with_seq(
                    GetHistoryMinuteTimeDataRequest {
                        date: u32_param(&params, "date") as i32,
                        market: u8_param(&params, "market"),
                        code: code6(&str_param(&params, "code")),
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_transaction_data" => {
                let protocol = GetTransactionData::with_seq(
                    GetTransactionDataRequest {
                        market: u16::from(u8_param(&params, "market")),
                        code: code6(&str_param(&params, "code")),
                        start: u16_param(&params, "start"),
                        count: u16_param(&params, "count"),
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_history_transaction_data" => {
                let protocol = GetHistoryTransactionData::with_seq(
                    GetHistoryTransactionDataRequest {
                        date: u32_param(&params, "date"),
                        market: u16::from(u8_param(&params, "market")),
                        code: code6(&str_param(&params, "code")),
                        start: u16_param(&params, "start"),
                        count: u16_param(&params, "count"),
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_index_info" => {
                let protocol = GetIndexInfo::with_seq(
                    GetIndexInfoRequest {
                        market: u16::from(u8_param(&params, "market")),
                        code: code6(&str_param(&params, "code")),
                        zero: 0,
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_index_momentum" => {
                let protocol = GetIndexMomentum::with_seq(
                    GetIndexMomentumRequest {
                        market: u16::from(u8_param(&params, "market")),
                        code: code6(&str_param(&params, "code")),
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_volume_profile" => {
                let protocol = GetVolumeProfile::with_seq(
                    GetVolumeProfileRequest {
                        market: u16::from(u8_param(&params, "market")),
                        code: code6(&str_param(&params, "code")),
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_finance_info" => {
                let protocol = GetFinanceInfo::with_seq(
                    GetFinanceInfoRequest {
                        one: 1,
                        market: u8_param(&params, "market"),
                        code: code6(&str_param(&params, "code")),
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_quotes_encrypt" => {
                let markets = markets_param(&params);
                let codes = codes_param(&params);
                let stocks = markets
                    .iter()
                    .copied()
                    .zip(codes)
                    .map(|(market, code)| Stock { market, code })
                    .collect();
                let protocol = GetQuotesEncrypt::with_seq(GetQuotesEncryptRequest { stocks }, 0);
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_security_list_old" => {
                let protocol = GetSecurityListOld::with_seq(
                    GetSecurityListOldRequest {
                        market: u16::from(u8_param(&params, "market")),
                        start: u16_param(&params, "start"),
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_auction" => {
                let protocol = GetAuction::with_seq(
                    GetAuctionRequest {
                        market: u16::from(u8_param(&params, "market")),
                        code: code6(&str_param(&params, "code")),
                        start: u32_param(&params, "start"),
                        count: u32_param(&params, "count"),
                        ..Default::default()
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_top_board" => {
                let protocol = GetTopBoard::with_seq(
                    GetTopBoardRequest {
                        category: u8_param(&params, "category"),
                        size: u8_param(&params, "size"),
                        ..Default::default()
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_unusual" => {
                let protocol = GetUnusual::with_seq(
                    GetUnusualRequest {
                        market: u16::from(u8_param(&params, "market")),
                        start: u32_param(&params, "start"),
                        count: u32_param(&params, "count"),
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_chart_sampling" => {
                let protocol = GetChartSampling::with_seq(
                    GetChartSamplingRequest {
                        market: u16::from(u8_param(&params, "market")),
                        code: code6(&str_param(&params, "code")),
                        reserved: [0; 28],
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_history_orders" => {
                let protocol = GetHistoryOrders::with_seq(
                    GetHistoryOrdersRequest {
                        date: u32_param(&params, "date"),
                        market: u8_param(&params, "market"),
                        code: code6(&str_param(&params, "code")),
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_company_category" => {
                let protocol = GetCompanyCategory::with_seq(
                    GetCompanyCategoryRequest {
                        market: u16::from(u8_param(&params, "market")),
                        code: code6(&str_param(&params, "code")),
                        zero: 0,
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_company_content" => {
                let mut filename = [0u8; 80];
                let name = str_param(&params, "filename");
                let bytes = name.as_bytes();
                filename[..bytes.len().min(80)].copy_from_slice(&bytes[..bytes.len().min(80)]);
                let protocol = GetCompanyContent::with_seq(
                    GetCompanyContentRequest {
                        market: u16::from(u8_param(&params, "market")),
                        code: code6(&str_param(&params, "code")),
                        zero: 0,
                        filename,
                        start: u32_param(&params, "start"),
                        length: u32_param(&params, "length"),
                        zero2: 0,
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_xdxr_info" => {
                let protocol = GetXDXRInfo::with_seq(
                    GetXDXRInfoRequest {
                        one: 1,
                        market: u8_param(&params, "market"),
                        code: code6(&str_param(&params, "code")),
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_file_meta" => {
                let mut filename = [0u8; 40];
                let name = str_param(&params, "filename");
                let bytes = name.as_bytes();
                filename[..bytes.len().min(40)].copy_from_slice(&bytes[..bytes.len().min(40)]);
                let protocol = GetFileMeta::with_seq(GetFileMetaRequest { filename }, 0);
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "download_file" => {
                let mut filename = [0u8; 300];
                let name = str_param(&params, "filename");
                let bytes = name.as_bytes();
                filename[..bytes.len().min(300)].copy_from_slice(&bytes[..bytes.len().min(300)]);
                let protocol = DownloadFile::with_seq(
                    DownloadFileRequest {
                        start: u32_param(&params, "start"),
                        size: u32_param(&params, "size"),
                        filename,
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_server_heartbeat" => {
                check_protocol(
                    &HeartBeat::with_seq(0),
                    &params,
                    &request,
                    &frame,
                    &expected,
                );
            }
            "get_exchange_announcement" => {
                check_protocol(
                    &ExchangeAnnouncement::with_seq(0),
                    &params,
                    &request,
                    &frame,
                    &expected,
                );
            }
            "get_announcement" => {
                check_protocol(
                    &Announcement::with_seq(0),
                    &params,
                    &request,
                    &frame,
                    &expected,
                );
            }
            "get_server_info" => {
                check_protocol(&Info::with_seq(0), &params, &request, &frame, &expected);
            }
            "get_security_feature452" => {
                let protocol = GetSecurityFeature452::with_seq(
                    GetSecurityFeature452Request {
                        start: u32_param(&params, "start"),
                        count: u32_param(&params, "count"),
                        one: 1,
                        zero: 0,
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_security_bars_offset" => {
                let protocol = GetSecurityBarsOffset::with_seq(
                    GetSecurityBarsRequest {
                        market: u16::from(u8_param(&params, "market")),
                        code: code6(&str_param(&params, "code")),
                        category: u16_param(&params, "category"),
                        times: u16_param(&params, "times"),
                        start: u16_param(&params, "start"),
                        count: u16_param(&params, "count"),
                        adjust: u16_param(&params, "adjust"),
                        reserved: [0; 8],
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "get_history_transaction_data_with_trans" => {
                let protocol = GetHistoryTransactionDataWithTrans::with_seq(
                    GetHistoryTransactionDataRequest {
                        date: u32_param(&params, "date"),
                        market: u16::from(u8_param(&params, "market")),
                        code: code6(&str_param(&params, "code")),
                        start: u16_param(&params, "start"),
                        count: u16_param(&params, "count"),
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "ex_login" => {
                check_protocol(&ExLogin::with_seq(0), &params, &request, &frame, &expected);
            }
            "ex_count" => {
                check_protocol(
                    &ExGetCount::with_seq(0),
                    &params,
                    &request,
                    &frame,
                    &expected,
                );
            }
            "ex_category_list" => {
                check_protocol(
                    &ExGetCategoryList::with_seq(0),
                    &params,
                    &request,
                    &frame,
                    &expected,
                );
            }
            "ex_list" => {
                let protocol = ExGetList::with_seq(
                    ExGetListRequest {
                        start: u32_param(&params, "start"),
                        count: u16_param(&params, "count"),
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "ex_quotes" => {
                let categories: Vec<u8> = params["categories"]
                    .as_array()
                    .expect("categories")
                    .iter()
                    .map(|value| value.as_u64().unwrap() as u8)
                    .collect();
                let codes = codes_param(&params);
                let stocks = categories
                    .iter()
                    .copied()
                    .zip(codes)
                    .map(|(category, code)| ExStock { category, code })
                    .collect();
                let protocol = ExGetQuotes::with_seq(ExGetQuotesRequest { stocks }, 0);
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "ex_kline" => {
                let mut code = [0u8; 9];
                let name = str_param(&params, "code");
                let bytes = name.as_bytes();
                code[..bytes.len().min(9)].copy_from_slice(&bytes[..bytes.len().min(9)]);
                let protocol = ExGetKLine::with_seq(
                    ExGetKLineRequest {
                        category: u8_param(&params, "category"),
                        code,
                        period: u16_param(&params, "period"),
                        times: u16_param(&params, "times"),
                        start: u32_param(&params, "start"),
                        count: u16_param(&params, "count"),
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "mac_board_count" => {
                let protocol = MacBoardCount::with_seq(
                    MacBoardListRequest {
                        board_type: u16_param(&params, "board_type"),
                        ..Default::default()
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "mac_quotes" => {
                let mut code = [0u8; 22];
                let name = str_param(&params, "code");
                let bytes = name.as_bytes();
                code[..bytes.len().min(22)].copy_from_slice(&bytes[..bytes.len().min(22)]);
                let protocol = MacQuotes::with_seq(
                    MacQuotesRequest {
                        market: u16::from(u8_param(&params, "market")),
                        code,
                        ..Default::default()
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            "mac_transactions" => {
                let mut code = [0u8; 22];
                let name = str_param(&params, "code");
                let bytes = name.as_bytes();
                code[..bytes.len().min(22)].copy_from_slice(&bytes[..bytes.len().min(22)]);
                let protocol = MacTransactions::with_seq(
                    MacTransactionsRequest {
                        market: u16::from(u8_param(&params, "market")),
                        code,
                        start: u32_param(&params, "start"),
                        count: u16_param(&params, "count"),
                        ..Default::default()
                    },
                    0,
                );
                check_protocol(&protocol, &params, &request, &frame, &expected);
            }
            other => panic!("unknown fixture: {other}"),
        }
    }
}
