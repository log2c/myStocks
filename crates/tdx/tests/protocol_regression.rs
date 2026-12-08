use std::{collections::BTreeMap, io::Write};

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use flate2::{Compression, write::ZlibEncoder};
use mystocks_tdx::{
    market::*,
    projection,
    protocol::{self, FrameDecoder},
    push, *,
};

fn number(out: &mut Vec<u8>, value: f32) {
    out.extend_from_slice(&value.to_le_bytes());
}
fn text(out: &mut Vec<u8>, value: &[u8], width: usize) {
    out.extend_from_slice(value);
    out.resize(out.len() + width - value.len(), 0);
}
fn symbol(code: &str) -> Symbol {
    Symbol::main(1, code).unwrap()
}
fn datetime(value: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S").unwrap()
}
fn frame(method: u16, body: &[u8], compress: bool) -> Vec<u8> {
    let wire = if compress {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(body).unwrap();
        encoder.finish().unwrap()
    } else {
        body.to_vec()
    };
    let mut bytes = vec![0; 16];
    bytes[5..9].copy_from_slice(&7u32.to_le_bytes());
    bytes[10..12].copy_from_slice(&method.to_le_bytes());
    bytes[12..14].copy_from_slice(&(wire.len() as u16).to_le_bytes());
    bytes[14..16].copy_from_slice(&(body.len() as u16).to_le_bytes());
    bytes.extend_from_slice(&wire);
    bytes
}
fn raw_quote(code: &str, values: &[(Field, RawValue)]) -> RawQuote {
    RawQuote {
        symbol: symbol(code),
        name: String::new(),
        fields: values
            .iter()
            .map(|(field, value)| (*field as u8, value.clone()))
            .collect(),
    }
}

#[test]
fn request_layouts_match_source_sdk() {
    let quote = protocol::quote_request(
        &[symbol("600519")],
        FieldBitmap::new(&[Field::PreClose, Field::Close]),
    )
    .unwrap()
    .encode(99)
    .unwrap();
    assert_eq!(&quote[..12], &[1, 0, 0, 0, 0, 1, 48, 0, 48, 0, 0x2b, 0x12]);
    assert_eq!(quote[12], 0x11);
    assert_eq!(&quote[32..36], &[1, 0, 1, 0]);
    assert_eq!(&quote[36..42], b"600519");
    let timeline = protocol::timeline_request(&symbol("600519"), TimelineRequest::default())
        .unwrap()
        .encode(1)
        .unwrap();
    assert_eq!(timeline.len(), 50);
    assert_eq!(&timeline[10..12], &[0x3e, 0x12]);
    assert_eq!(&timeline[40..44], &[2, 0, 1, 0]);
    let kline = protocol::kline_request(
        &symbol("600519"),
        KlineRequest {
            count: 240,
            ..Default::default()
        },
    )
    .unwrap()
    .encode(1)
    .unwrap();
    assert_eq!(kline.len(), 58);
    assert_eq!(&kline[44..46], &241u16.to_le_bytes());
    assert_eq!(&kline[48..52], &[1, 1, 0, 1]);
    for (code, mapped) in [
        ("880761", 20761),
        ("HK0281", 20281),
        ("US0401", 30401),
        ("399372", 30372),
        ("000686", 31686),
        ("899050", 32050),
    ] {
        assert_eq!(protocol::board_code(code).unwrap(), mapped);
    }
    let members = protocol::board_members_request(
        "880001",
        &BoardMembersRequest {
            count: 1,
            sort_field: 0,
            filter: 7,
            ..Default::default()
        },
        Some(FieldBitmap::new(&[Field::Close])),
    )
    .unwrap()
    .encode(1)
    .unwrap();
    assert_eq!(members.len(), 55);
    assert_eq!(&members[25..27], &[0, 0]);
    assert_eq!(members[52], 7);
    assert_eq!(members[54], 1);
    assert_eq!(
        protocol::directory_hello(MarketFamily::Extended)
            .payload
            .len(),
        80
    );
    assert!(protocol::quote_request(&vec![symbol("600519"); 81], FieldBitmap::quotes()).is_err());
}

#[test]
fn quote_fields_preserve_signed_unknown_nonfinite_and_gbk() {
    let bitmap = FieldBitmap::from_bits([0, 4, 5, 22, 136, 151]);
    let mut bytes = bitmap.0.to_vec();
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    text(&mut bytes, b"600519", 22);
    let (name, _, _) = encoding_rs::GBK.encode("贵州茅台");
    text(&mut bytes, &name, 44);
    number(&mut bytes, 1354.0);
    number(&mut bytes, f32::NAN);
    bytes.extend_from_slice(&70000u32.to_le_bytes());
    bytes.extend_from_slice(&(-15i32).to_le_bytes());
    bytes.extend_from_slice(&893u32.to_le_bytes());
    bytes.extend_from_slice(&[1, 2, 3, 4]);
    let page = protocol::parse_quotes(MarketFamily::Main, protocol::QUOTES, &bytes).unwrap();
    let row = &page.items[0];
    assert_eq!(row.name, "贵州茅台");
    assert_eq!(row.value(Field::Close), None);
    assert_eq!(row.unsigned(Field::Volume), Some(70000));
    assert_eq!(row.value(Field::BoardStrength), Some(-15.0));
    assert_eq!(row.fields.get(&151), Some(&RawValue::Unknown([1, 2, 3, 4])));
    assert!(serde_json::to_string(&page).unwrap().contains("null"));
    for end in 0..bytes.len() {
        assert!(
            protocol::parse_quotes(MarketFamily::Main, protocol::QUOTES, &bytes[..end]).is_err()
        );
    }
}

fn timeline_wire(code: &str, dates: &[u32], ticks: &[(u16, f32, f32, u32)]) -> Vec<u8> {
    let mut bytes = 1u16.to_le_bytes().to_vec();
    text(&mut bytes, code.as_bytes(), 22);
    for i in 0..5 {
        bytes.extend_from_slice(&dates.get(i).copied().unwrap_or_default().to_le_bytes());
    }
    for _ in 0..5 {
        number(&mut bytes, 10.0);
    }
    bytes.extend_from_slice(&(dates.len() as u16).to_le_bytes());
    bytes.push(0);
    bytes.extend_from_slice(&240u16.to_le_bytes());
    bytes.extend_from_slice(&(ticks.len() as u16).to_le_bytes());
    for (minute, price, avg, volume) in ticks {
        bytes.extend_from_slice(&minute.to_le_bytes());
        number(&mut bytes, *price);
        number(&mut bytes, *avg);
        bytes.extend_from_slice(&volume.to_le_bytes());
    }
    bytes
}
#[test]
fn timeline_recombines_full_minute_volume_and_latest_session() {
    let wire = timeline_wire(
        "600519",
        &[20261014, 20261015],
        &[
            (570, 10.0, 9.5, 65535),
            (571, 10.1, 9.6, 9),
            (570, 11.0, 10.0, 0x1234_5678),
            (571, 11.1, 10.1, u32::MAX),
        ],
    );
    let raw = protocol::parse_timeline(MarketFamily::Main, &wire).unwrap();
    assert_eq!(raw.days.len(), 2);
    assert_eq!(raw.days[1].ticks[0].volume, 0x1234_5678);
    assert_eq!(raw.days[1].ticks[1].volume, u32::MAX);
    let projected = projection::timeline(&raw).unwrap();
    assert_eq!(
        projected.date,
        NaiveDate::from_ymd_opt(2026, 10, 15).unwrap()
    );
    assert_eq!(projected.points[0].volume, 0x1234_5678);
    assert_eq!(projected.points[0].price, 11.0);
    for end in 0..wire.len() {
        assert!(protocol::parse_timeline(MarketFamily::Main, &wire[..end]).is_err());
    }
}

#[test]
fn klines_use_leading_close_without_fabricating_values() {
    let mut wire = 1u16.to_le_bytes().to_vec();
    text(&mut wire, b"600519", 22);
    wire.push(4);
    wire.extend_from_slice(&[0; 2]);
    wire.extend_from_slice(&3u16.to_le_bytes());
    wire.extend_from_slice(&0u32.to_le_bytes());
    for (ymd, close) in [(20261013u32, 9.0f32), (20261014, 10.0), (20261015, 11.0)] {
        wire.extend_from_slice(&ymd.to_le_bytes());
        wire.extend_from_slice(&0u32.to_le_bytes());
        for number_value in [
            close - 0.5,
            close + 0.5,
            close - 1.0,
            close,
            100000.0,
            20000.0,
            1000.0,
        ] {
            number(&mut wire, number_value);
        }
    }
    let raw = protocol::parse_klines(MarketFamily::Main, &wire).unwrap();
    assert_eq!(raw.bars.len(), 2);
    assert_eq!(raw.bars[0].previous_close, Some(9.0));
    assert_eq!(raw.bars[1].previous_close, Some(10.0));
    let projected = projection::klines(raw, KlinePeriod::Daily, ShareCounts::default()).unwrap();
    assert_eq!(projected.bars[0].turnover, Some(0.2));
    assert_eq!(
        projection::turnover(Some(20000.0), KlinePeriod::Weekly, false, Some(1000.0)),
        Some(20.0)
    );
    assert_eq!(
        projection::turnover(Some(20000.0), KlinePeriod::Daily, true, Some(1000.0)),
        Some(20.0)
    );
    assert_eq!(
        projection::turnover(Some(20000.0), KlinePeriod::Monthly, true, None),
        None
    );
    for end in 0..wire.len() {
        assert!(protocol::parse_klines(MarketFamily::Main, &wire[..end]).is_err());
    }
}

#[test]
fn frames_survive_every_split_and_multiple_coalesced_responses() {
    let body = vec![0x51; 2500];
    for compressed in [false, true] {
        let wire = frame(protocol::QUOTES, &body, compressed);
        for split in 0..wire.len() {
            let mut decoder = FrameDecoder::new(1024 * 1024);
            decoder.feed(&wire[..split]).unwrap();
            assert!(decoder.next_frame().unwrap().is_none());
            decoder.feed(&wire[split..]).unwrap();
            let row = decoder.next_frame().unwrap().unwrap();
            assert_eq!(row.body, body);
            assert_eq!(row.sequence, 7);
            assert!(decoder.next_frame().unwrap().is_none());
        }
        let mut decoder = FrameDecoder::new(1024 * 1024);
        let mut both = wire.clone();
        both.extend_from_slice(&wire);
        decoder.feed(&both).unwrap();
        assert!(decoder.next_frame().unwrap().is_some());
        assert!(decoder.next_frame().unwrap().is_some());
        assert!(decoder.next_frame().unwrap().is_none());
    }
    let mut wire = frame(protocol::QUOTES, &body, true);
    wire[14..16].copy_from_slice(&100u16.to_le_bytes());
    let mut decoder = FrameDecoder::new(1024 * 1024);
    decoder.feed(&wire).unwrap();
    assert!(decoder.next_frame().is_err());
    let mut decoder = FrameDecoder::new(100);
    decoder
        .feed(&frame(protocol::QUOTES, &body, false))
        .unwrap();
    assert!(decoder.next_frame().is_err());
}

#[test]
fn preopen_reset_and_auction_use_server_stamps_per_instrument() {
    let raw = raw_quote(
        "600519",
        &[
            (Field::Close, RawValue::Float(Some(1392.05))),
            (Field::PreClose, RawValue::Float(Some(1354.0))),
            (Field::Open, RawValue::Float(Some(0.0))),
            (Field::Volume, RawValue::Unsigned(0)),
            (Field::SpeedPercent, RawValue::Float(Some(2.0))),
            (Field::ServerDate, RawValue::Unsigned(20261015)),
            (Field::ServerTime, RawValue::Unsigned(92000)),
        ],
    );
    let auction = projection::quote(&raw, datetime("2026-10-15 09:20:00"));
    assert_eq!(auction.price, Some(1392.05));
    assert!(!auction.reset_data);
    assert!(auction.percent.is_some());
    assert_eq!(auction.rise_speed, None);
    let reset = projection::quote(&raw, datetime("2026-10-15 09:10:00"));
    assert_eq!(reset.price, Some(1354.0));
    assert!(reset.reset_data);
    assert_eq!(reset.percent, None);
    let mut stale = raw.clone();
    stale
        .fields
        .insert(Field::ServerDate as u8, RawValue::Unsigned(20261014));
    stale
        .fields
        .insert(Field::ServerTime as u8, RawValue::Unsigned(150000));
    assert!(projection::quote(&stale, datetime("2026-10-15 09:20:00")).reset_data);
    let mut index = raw.clone();
    index.symbol = symbol("000001");
    assert!(projection::quote(&index, datetime("2026-10-15 09:20:00")).reset_data);
    let mut hk = raw;
    hk.symbol = Symbol::extended(31, "00700").unwrap();
    assert!(!projection::quote(&hk, datetime("2026-10-15 09:10:00")).reset_data);
}

#[test]
fn breadth_full_session_alignment_close_and_unknown_limits() {
    let ticks: Vec<_> = (0..240)
        .map(|i| (570 + i + if i >= 120 { 90 } else { 0 }, 430.0, 5108.0, 0))
        .collect();
    let rise = protocol::parse_timeline(
        MarketFamily::Main,
        &timeline_wire("880005", &[20261015], &ticks),
    )
    .unwrap();
    let limit_ticks: Vec<_> = ticks
        .iter()
        .map(|(time, _, _, _)| (*time, 36.0, 0.0, 0))
        .collect();
    let limits = protocol::parse_timeline(
        MarketFamily::Main,
        &timeline_wire("880006", &[20261015], &limit_ticks),
    )
    .unwrap();
    let mut points =
        project_market_timeline(&rise, Some(&limits), datetime("2026-10-15 18:00:00"), 5600)
            .unwrap();
    assert_eq!(points.len(), 240);
    assert_eq!(
        points[0].timestamp_ms,
        projection::china_timestamp(datetime("2026-10-15 09:30:00"))
    );
    assert_eq!(
        points[120].timestamp_ms,
        projection::china_timestamp(datetime("2026-10-15 13:00:00"))
    );
    assert_eq!(points[239].limit_down_count, Some(0));
    let breadth = Breadth {
        total: 5600,
        up: 431,
        down: 5107,
        flat: 62,
        limit_up: Some(37),
        limit_down: Some(26),
        updated_at_ms: None,
    };
    append_breadth_close(&mut points, datetime("2026-10-15 18:00:00"), &breadth);
    append_breadth_close(&mut points, datetime("2026-10-15 18:01:00"), &breadth);
    assert_eq!(points.len(), 241);
    assert_eq!(points[240].rise_count, 431);
    append_breadth_close(&mut points, datetime("2026-10-17 18:00:00"), &breadth);
    assert_eq!(points.len(), 241);
    let intraday =
        project_market_timeline(&rise, None, datetime("2026-10-15 09:32:00"), 5600).unwrap();
    assert_eq!(intraday.len(), 3);
    assert_eq!(intraday[0].limit_up_count, None);
    let summary = raw_quote(
        "880001",
        &[
            (Field::UpCount, RawValue::Unsigned(893)),
            (Field::DownCount, RawValue::Unsigned(4602)),
            (Field::LimitUpCount, RawValue::Unsigned(49)),
            (Field::LimitDownCount, RawValue::Unsigned(86)),
        ],
    );
    assert_eq!(project_breadth(&summary, 5580).unwrap().flat, 85);
    assert!(project_breadth(&summary, 10).is_err());
    assert_eq!(distribution_bin(-10.0), Some(0));
    assert_eq!(distribution_bin(-7.0), Some(1));
    assert_eq!(distribution_bin(0.0), Some(5));
    assert_eq!(distribution_bin(3.0), Some(7));
    assert_eq!(distribution_bin(10.0), Some(10));
    assert_eq!(distribution_bin(f64::NAN), None);
}

const PUSH_ONE: &str = concat!(
    "929392a5a3a3a6a2aaf682166c834ea84abe179150ae39c691931b8f043b9421b4408565dc19",
    "46911e40979317356b80d1939192d69290927a9290919255919799984891969292c594db21939386bb67d4566c",
    "83566c839393566c83566c839393566c83566c839393566c83566c839393566c83566c839393566c83566c8393",
    "93566c83566c839393"
);
const PUSH_TWO: &str = concat!(
    "919392a5a3a3a6a2aaf682166c834ea84abe179150ae39c691931b8f043b9421b4408565dc1946911e40979317356b80",
    "d1939192d69290927a9290919255919799984891969292c594db21939386bb67d4566c83566c839393566c83566c8393",
    "93566c83566c839393566c83566c839393566c83566c839393566c83566c83939393a3a3a3a3a3a2e0811f81d9d890cb",
    "49c591933b3c95265b70923f1a977ed993dc1614f12352129293090431929392108a08a6d29101f51ab2d19039c1331f",
    "91d09727ac057891d79616e723019245923a879193939393935f815f8193935f815f8193935f815f8193935f815f8193",
    "935f815f8193935f815f819393"
);
fn unhex(value: &str) -> Vec<u8> {
    value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}
#[test]
fn captured_push_quotes_match_verified_mac_snapshot() {
    let targets = [
        PushTarget {
            symbol: symbol("600519"),
            decimals: Some(2),
        },
        PushTarget {
            symbol: Symbol::main(0, "000001").unwrap(),
            decimals: Some(2),
        },
    ];
    let one = push::decode_push(&unhex(PUSH_ONE), &targets, 1).unwrap();
    assert_eq!(one.len(), 1);
    assert!((one[0].price - 1392.05).abs() < 1e-9);
    assert_eq!(one[0].previous_close, Some(1354.0));
    let two = push::decode_push(&unhex(PUSH_TWO), &targets, 1).unwrap();
    assert_eq!(two.len(), 2);
    assert!((two[1].price - 11.64).abs() < 1e-9);
    let unknown = [PushTarget {
        symbol: symbol("600519"),
        decimals: None,
    }];
    assert!(
        push::decode_push(&unhex(PUSH_ONE), &unknown, 1)
            .unwrap()
            .is_empty()
    );
    let unrequested = [PushTarget {
        symbol: symbol("600000"),
        decimals: Some(2),
    }];
    assert!(
        push::decode_push(&unhex(PUSH_ONE), &unrequested, 1)
            .unwrap()
            .is_empty()
    );
    for (encoded, expected) in [
        (vec![0], 0),
        (vec![63], 63),
        (vec![0x80, 1], 64),
        (vec![0x41], -1),
        (vec![0x7f], -63),
    ] {
        let mut offset = 0;
        assert_eq!(
            push::decode_varint(&encoded, &mut offset).unwrap(),
            expected
        );
        assert_eq!(offset, encoded.len());
    }
    assert!(push::decode_varint(&[0x80; 11], &mut 0).is_err());
    let mut many: Vec<_> = (0..38)
        .map(|i| PushTarget {
            symbol: symbol(&format!("{:06}", 600000 + i)),
            decimals: Some(2),
        })
        .collect();
    many.push(targets[1].clone());
    many.push(PushTarget {
        symbol: Symbol::extended(31, "00700").unwrap(),
        decimals: Some(3),
    });
    let (selected, unsupported, over) = push::select_targets(&many);
    assert_eq!((selected.len(), unsupported.len(), over.len()), (30, 1, 9));
    assert_eq!(
        push::push_request(&selected).unwrap().payload.len(),
        2 + 30 * 11
    );
}

#[test]
fn configuration_redacts_credentials_and_rejects_unsafe_addresses() {
    let mut config = Config::default();
    config.network.proxy = Proxy::HttpConnect {
        host: "127.0.0.1".into(),
        port: 8080,
        credentials: Some(Credentials {
            username: SecretString::new("private-user"),
            password: SecretString::new("private-password"),
        }),
    };
    config.validate().unwrap();
    let debug = format!("{config:?}");
    let json = serde_json::to_string(&config).unwrap();
    for secret in ["private-user", "private-password"] {
        assert!(!debug.contains(secret));
        assert!(!json.contains(secret));
    }
    for bad in [
        "localhost:0",
        "http://host:7709",
        "user:password@host:7709",
        "host\r\nX:1",
        "host:70000",
        ":7709",
    ] {
        assert!(Server::parse(bad).is_err(), "{bad}");
    }
    assert_eq!(Server::parse("[::1]:7709").unwrap().address(), "[::1]:7709");
    assert_eq!(
        "tdx:ex:31:00700".parse::<Symbol>().unwrap().canonical(),
        "tdx:ex:31:00700"
    );
    assert!("tdx:main:1:abc/def".parse::<Symbol>().is_err());
}

#[test]
fn invalid_statistics_remain_unknown_and_duplicate_minutes_use_latest() {
    let day_date = NaiveDate::from_ymd_opt(2026, 10, 15).unwrap();
    let tick = |hour: u16, minute: u16, up, down| RawTick {
        minute: hour * 60 + minute,
        time: NaiveTime::from_hms_opt(hour as u32, minute as u32, 0),
        price: Some(up),
        average: Some(down),
        volume: 0,
    };
    let rise = RawTimeline {
        symbol: symbol("880005"),
        page_size: 240,
        total: 6,
        days: vec![RawTimelineDay {
            date: Some(day_date),
            previous_close: None,
            ticks: vec![
                tick(9, 30, 10.5, 20.0),
                tick(9, 31, -1.0, 20.0),
                tick(9, 32, 90.0, 20.0),
                tick(9, 33, 0.0, 100.0),
                tick(9, 33, 1.0, 99.0),
                tick(12, 0, 10.0, 20.0),
            ],
        }],
        snapshot: None,
    };
    let limits = RawTimeline {
        symbol: symbol("880006"),
        days: vec![RawTimelineDay {
            date: Some(day_date),
            previous_close: None,
            ticks: vec![tick(9, 33, 5.0, 2.0)],
        }],
        ..rise.clone()
    };
    let points =
        project_market_timeline(&rise, Some(&limits), datetime("2026-10-15 18:00:00"), 100)
            .unwrap();
    assert_eq!(points.len(), 1);
    assert_eq!(points[0].rise_count, 1);
    assert_eq!(points[0].limit_up_count, None);
    assert_eq!(points[0].limit_down_count, Some(2));
    assert_eq!(RawValue::Unknown([0; 4]).number(), None);
    assert_eq!(BTreeMap::<u8, RawValue>::new().len(), 0);
}
