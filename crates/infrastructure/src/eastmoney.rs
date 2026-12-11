//! Qt 旧版东方财富行业/概念榜单。HTTP 配置由调用方创建的 `HttpClient` 提供。
//! 不缓存、不补造数据；结构或字段无效时返回错误，不发布部分榜单。

use crate::{Error, HttpClient, Result};
use reqwest::{RequestBuilder, Url};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

const OPERATION: &str = "EastMoney 板块榜单";

/// 百分比采用 Qt 旧版归一化规则；资金流入保留 f62 原始金额（元）。
/// 缺失、null、空串和 "-" 数值为 None；Some 中只包含有限值。
#[derive(Clone, Debug, PartialEq)]
pub struct EastMoneyBoardItem {
    pub code: String,
    pub name: String,
    pub pct: Option<f64>,
    pub year_pct: Option<f64>,
    pub main_net_inflow: Option<f64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EastMoneyBoardKind {
    Industry,
    Concepts,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EastMoneyBoardSort {
    ChangePct,
    MainNetInflow,
}

/// 可替换为本地 fixture 地址；构造端点不会发起请求。
#[derive(Clone, Debug)]
pub struct EastMoneyEndpoints {
    pub clist: Url,
}

impl Default for EastMoneyEndpoints {
    fn default() -> Self {
        Self {
            clist: Url::parse("https://push2delay.eastmoney.com/api/qt/clist/get")
                .expect("static EastMoney URL is valid"),
        }
    }
}

/// 板块成分：`board` 为榜单返回的 BK 代码（如 `BK0475`）。字段含价格、涨跌幅、
/// 总市值与年初至今涨幅，字段缺失时保持 None，不补造数据。
#[derive(Clone, Debug, PartialEq)]
pub struct EastMoneyMemberItem {
    pub code: String,
    pub name: String,
    /// 东方财富市场编号：0=深/北、1=沪、2=北；缺失时为 None。
    pub market: Option<u16>,
    pub price: Option<f64>,
    pub pct: Option<f64>,
    pub market_cap: Option<f64>,
    pub year_pct: Option<f64>,
}

/// 行业榜单，按涨跌幅降序，最多 2000 条。
pub async fn industry(
    http: &HttpClient,
    cancel: &CancellationToken,
) -> Result<Vec<EastMoneyBoardItem>> {
    boards(
        http,
        &EastMoneyEndpoints::default(),
        EastMoneyBoardKind::Industry,
        EastMoneyBoardSort::ChangePct,
        cancel,
    )
    .await
}

/// 概念榜单，按涨跌幅降序，最多 100 条。
pub async fn concepts(
    http: &HttpClient,
    cancel: &CancellationToken,
) -> Result<Vec<EastMoneyBoardItem>> {
    boards(
        http,
        &EastMoneyEndpoints::default(),
        EastMoneyBoardKind::Concepts,
        EastMoneyBoardSort::ChangePct,
        cancel,
    )
    .await
}

/// 可配置端点及排序的榜单请求。复用调用方的网络配置和取消令牌。
/// 东方财富的延迟行情与实时行情是两台主机，任一失败都会换另一台重试。
pub async fn boards(
    http: &HttpClient,
    endpoints: &EastMoneyEndpoints,
    kind: EastMoneyBoardKind,
    sort: EastMoneyBoardSort,
    cancel: &CancellationToken,
) -> Result<Vec<EastMoneyBoardItem>> {
    let mut last_error = None;
    for candidate in clist_candidates(&endpoints.clist) {
        if cancel.is_cancelled() {
            return Err(Error::Canceled);
        }
        let request = board_request(http, &candidate, kind, sort);
        match http.json::<Value>(request, OPERATION, cancel).await {
            Ok(payload) => match parse_boards_payload(&payload) {
                Ok(rows) => return Ok(rows),
                Err(error) => {
                    tracing::debug!(%error, host = %candidate, "board payload rejected");
                    last_error = Some(error);
                }
            },
            Err(Error::Canceled) => return Err(Error::Canceled),
            Err(error) => {
                tracing::debug!(%error, host = %candidate, "board request failed");
                last_error = Some(error);
            }
        }
    }
    Err(last_error.unwrap_or_else(|| Error::payload(OPERATION, "没有可用的榜单主机")))
}

/// 东方财富榜单主机候选：优先使用配置的端点，再回落到同一域名的另一台主机。
fn clist_candidates(clist: &Url) -> Vec<Url> {
    let mut candidates = vec![clist.clone()];
    let alternate = match clist
        .host_str()
        .map(|host| host.to_ascii_lowercase())
        .as_deref()
    {
        Some("push2delay.eastmoney.com") => Some("push2.eastmoney.com"),
        Some("push2.eastmoney.com") => Some("push2delay.eastmoney.com"),
        _ => None,
    };
    if let Some(alternate) = alternate {
        let mut url = clist.clone();
        if url.set_host(Some(alternate)).is_ok() {
            candidates.push(url);
        }
    }
    candidates
}

/// 板块成分行情。`board` 需为东方财富 BK 板块代码，返回最多 10000 条。
pub async fn members(
    http: &HttpClient,
    endpoints: &EastMoneyEndpoints,
    board: &str,
    cancel: &CancellationToken,
) -> Result<Vec<EastMoneyMemberItem>> {
    let board = board.trim();
    if board.is_empty() {
        return Err(Error::payload(OPERATION, "板块代码为空"));
    }
    let mut last_error = None;
    for candidate in clist_candidates(&endpoints.clist) {
        if cancel.is_cancelled() {
            return Err(Error::Canceled);
        }
        let request = members_request(http, &candidate, board);
        match http.json::<Value>(request, OPERATION, cancel).await {
            Ok(payload) => match parse_members_payload(&payload) {
                Ok(rows) => return Ok(rows),
                Err(error) => {
                    tracing::debug!(%error, host = %candidate, "member payload rejected");
                    last_error = Some(error);
                }
            },
            Err(Error::Canceled) => return Err(Error::Canceled),
            Err(error) => {
                tracing::debug!(%error, host = %candidate, "member request failed");
                last_error = Some(error);
            }
        }
    }
    Err(last_error.unwrap_or_else(|| Error::payload(OPERATION, "没有可用的成分行情主机")))
}

fn members_request(http: &HttpClient, clist: &Url, board: &str) -> RequestBuilder {
    let fs = format!("b:{board}");
    http.get(clist.clone())
        .query(&[
            ("pn", "1"),
            ("pz", "10000"),
            ("po", "1"),
            ("np", "3"),
            ("fltt", "2"),
            ("invt", "2"),
            ("fid", "f3"),
            ("fs", fs.as_str()),
            ("ut", "bd1d9ddb04089700cf9c27f6f7426281"),
            ("fields", "f12,f13,f14,f2,f3,f20,f25"),
        ])
        .header("Referer", "https://quote.eastmoney.com/")
        .header("Accept", "*/*")
}

fn board_request(
    http: &HttpClient,
    clist: &Url,
    kind: EastMoneyBoardKind,
    sort: EastMoneyBoardSort,
) -> RequestBuilder {
    let (fs, pz) = match kind {
        EastMoneyBoardKind::Industry => ("b:MK0878", "2000"),
        EastMoneyBoardKind::Concepts => ("m:90+t:3", "100"),
    };
    let fid = match sort {
        EastMoneyBoardSort::ChangePct => "f3",
        EastMoneyBoardSort::MainNetInflow => "f62",
    };
    http.get(clist.clone())
        .query(&[
            ("pn", "1"),
            ("pz", pz),
            ("po", "1"),
            ("np", "3"),
            ("fltt", "2"),
            ("invt", "2"),
            ("fid", fid),
            ("fs", fs),
            // 东方财富公开行情页固定使用的访问令牌；缺少时部分节点返回空数据。
            ("ut", "bd1d9ddb04089700cf9c27f6f7426281"),
            ("fields", "f12,f14,f3,f25,f62"),
        ])
        .header("Referer", "https://quote.eastmoney.com/")
        .header("Accept", "*/*")
}

/// 独立的 JSON 解析入口，便于离线 fixture 测试。
/// 要求 rc 为整数 0、data 为对象、diff 为数组；空数组是合法的空榜单。
pub fn parse_boards_payload(payload: &Value) -> Result<Vec<EastMoneyBoardItem>> {
    envelope_rows(payload)?
        .iter()
        .enumerate()
        .map(|(index, row)| {
            if !row.is_object() {
                return Err(field_error(index, "row", "必须为对象"));
            }
            Ok(EastMoneyBoardItem {
                code: text(row, index, "f12")?,
                name: text(row, index, "f14")?,
                pct: number(row, index, "f3")?.map(normalize_percent),
                year_pct: number(row, index, "f25")?.map(normalize_percent),
                main_net_inflow: number(row, index, "f62")?,
            })
        })
        .collect()
}

/// 板块成分解析入口；f3/f25 已是百分数（`fltt=2`），不再做旧版缩放。
pub fn parse_members_payload(payload: &Value) -> Result<Vec<EastMoneyMemberItem>> {
    envelope_rows(payload)?
        .iter()
        .enumerate()
        .map(|(index, row)| {
            if !row.is_object() {
                return Err(field_error(index, "row", "必须为对象"));
            }
            Ok(EastMoneyMemberItem {
                code: text(row, index, "f12")?,
                name: text(row, index, "f14")?,
                market: integer(row, index, "f13")?,
                price: number(row, index, "f2")?,
                pct: number(row, index, "f3")?,
                market_cap: number(row, index, "f20")?,
                year_pct: number(row, index, "f25")?,
            })
        })
        .collect()
}

fn envelope_rows(payload: &Value) -> Result<&[Value]> {
    let root = payload
        .as_object()
        .ok_or_else(|| Error::payload(OPERATION, "根节点必须为对象"))?;
    let rc = root
        .get("rc")
        .and_then(Value::as_i64)
        .ok_or_else(|| Error::payload(OPERATION, "rc 缺失或不是整数"))?;
    if rc != 0 {
        return Err(Error::payload(OPERATION, format!("rc={rc}")));
    }
    root.get("data")
        .and_then(Value::as_object)
        .and_then(|data| data.get("diff"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| Error::payload(OPERATION, "data.diff 缺失或不是数组"))
}

fn field_error(index: usize, field: &str, reason: &str) -> Error {
    Error::payload(OPERATION, format!("data.diff[{index}].{field} {reason}"))
}

fn text(row: &Value, index: usize, field: &str) -> Result<String> {
    row.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| field_error(index, field, "缺失或不是非空字符串"))
}

fn number(row: &Value, index: usize, field: &str) -> Result<Option<f64>> {
    let value = match row.get(field) {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Number(value)) => value.as_f64(),
        Some(Value::String(value)) => match value.trim() {
            "" | "-" => return Ok(None),
            value => value.parse::<f64>().ok(),
        },
        _ => None,
    };
    value
        .filter(|value| value.is_finite())
        .map(Some)
        .ok_or_else(|| field_error(index, field, "必须为有限数值或缺失标记"))
}

fn integer(row: &Value, index: usize, field: &str) -> Result<Option<u16>> {
    let value = match row.get(field) {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Number(value)) => value.as_i64(),
        Some(Value::String(value)) => match value.trim() {
            "" | "-" => return Ok(None),
            value => value.parse::<i64>().ok(),
        },
        _ => None,
    };
    value
        .and_then(|value| u16::try_from(value).ok())
        .map(Some)
        .ok_or_else(|| field_error(index, field, "必须是 0..=65535 的整数或缺失标记"))
}

fn normalize_percent(value: f64) -> f64 {
    // 与 Qt normalizeEastMoneyPercent 保持一致，f62 不使用此缩放。
    if value.abs() > 30.0 {
        value / 100.0
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(row: Value) -> Value {
        json!({"rc": 0, "data": {"diff": [row]}})
    }

    #[test]
    fn maps_fields_and_legacy_percent_units() {
        let payload: Value = serde_json::from_str(
            r#"{"rc":0,"data":{"diff":[
                {"f12":" BK0001 ","f14":" 行业 ","f3":"456","f25":-1234,"f62":"123456789.5","f4":999},
                {"f12":"BK0002","f14":"概念","f3":2.75,"f25":"-3.5","f62":-987654321}
            ]}}"#,
        )
        .unwrap();
        let items = parse_boards_payload(&payload).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[0],
            EastMoneyBoardItem {
                code: "BK0001".into(),
                name: "行业".into(),
                pct: Some(4.56),
                year_pct: Some(-12.34),
                main_net_inflow: Some(123456789.5),
            }
        );
        assert_eq!(items[1].pct, Some(2.75));
        assert_eq!(items[1].year_pct, Some(-3.5));
        assert_eq!(items[1].main_net_inflow, Some(-987654321.0));
        for (raw, expected) in [(30.0, 30.0), (-30.0, -30.0), (31.0, 0.31), (-31.0, -0.31)] {
            let items = parse_boards_payload(&fixture(json!({
                "f12": "BK1", "f14": "板块", "f3": raw, "f25": raw, "f62": raw
            })))
            .unwrap();
            assert_eq!(items[0].pct, Some(expected));
            assert_eq!(items[0].year_pct, Some(expected));
            assert_eq!(items[0].main_net_inflow, Some(raw));
        }
    }

    #[test]
    fn missing_numbers_stay_missing_and_zero_stays_zero() {
        let items = parse_boards_payload(&fixture(json!({"f12": "BK1", "f14": "板块"}))).unwrap();
        assert_eq!(items[0].pct, None);
        assert_eq!(items[0].year_pct, None);
        assert_eq!(items[0].main_net_inflow, None);
        for value in [Value::Null, json!("-"), json!("  ")] {
            let items = parse_boards_payload(&fixture(json!({
                "f12": "BK1", "f14": "板块", "f3": value, "f25": value, "f62": value
            })))
            .unwrap();
            assert_eq!(items[0].pct, None);
            assert_eq!(items[0].year_pct, None);
            assert_eq!(items[0].main_net_inflow, None);
        }
        let items = parse_boards_payload(&fixture(json!({
            "f12": "BK1", "f14": "板块", "f3": 0, "f25": "0", "f62": 0
        })))
        .unwrap();
        assert_eq!(items[0].pct, Some(0.0));
        assert_eq!(items[0].year_pct, Some(0.0));
        assert_eq!(items[0].main_net_inflow, Some(0.0));
    }

    #[test]
    fn rejects_nonfinite_and_malformed_numbers_with_field_location() {
        for field in ["f3", "f25", "f62"] {
            for value in [
                json!("NaN"),
                json!("inf"),
                json!("-inf"),
                json!("1e999"),
                json!("bad"),
                json!(true),
                json!([]),
                json!({}),
            ] {
                let mut row = json!({"f12": "BK1", "f14": "板块"});
                row[field] = value;
                let error = parse_boards_payload(&fixture(row)).unwrap_err();
                assert!(matches!(&error, Error::Payload { .. }));
                assert!(error.to_string().contains(&format!("data.diff[0].{field}")));
            }
        }
        // JSON 本身不允许非有限字面量或溢出的数字。
        for invalid in ["NaN", "Infinity", "1e999", "{invalid", ""] {
            assert!(serde_json::from_str::<Value>(invalid).is_err());
        }
    }

    #[test]
    fn validates_envelope_rows_and_required_identity() {
        for payload in [
            Value::Null,
            json!([]),
            json!({}),
            json!({"rc": null}),
            json!({"rc": "0"}),
            json!({"rc": false}),
            json!({"rc": 0.5}),
            json!({"rc": 0}),
            json!({"rc": 0, "data": null}),
            json!({"rc": 0, "data": []}),
            json!({"rc": 0, "data": {}}),
            json!({"rc": 0, "data": {"diff": null}}),
            json!({"rc": 0, "data": {"diff": {"0": {"f12": "BK1", "f14": "板块"}}}}),
            fixture(Value::Null),
            fixture(json!([])),
            fixture(json!({})),
            fixture(json!({"f12": " ", "f14": "板块"})),
            fixture(json!({"f12": "BK1", "f14": 123})),
            fixture(json!({"f12": 123, "f14": "板块"})),
        ] {
            assert!(parse_boards_payload(&payload).is_err(), "{payload}");
        }
        let error = parse_boards_payload(&json!({"rc": 17})).unwrap_err();
        assert!(error.to_string().contains("rc=17"));
        assert!(
            parse_boards_payload(&json!({"rc": 0, "data": {"diff": []}}))
                .unwrap()
                .is_empty()
        );
        // 一个坏行也不能产生半份成功结果。
        assert!(
            parse_boards_payload(&json!({"rc": 0, "data": {"diff": [
                {"f12": "BK1", "f14": "板块"}, {"f12": "BK2"}
            ]}}))
            .is_err()
        );
    }

    #[test]
    fn maps_board_members_and_keeps_missing_optional_fields() {
        let payload: Value = serde_json::from_str(
            r#"{"rc":0,"data":{"diff":[
                {"f12":"601398","f13":1,"f14":"工商银行","f2":8.92,"f3":1.25,"f20":3179143813234,"f25":17.21},
                {"f12":"920002","f13":0,"f14":"万达轴承"}
            ]}}"#,
        )
        .unwrap();
        let items = parse_members_payload(&payload).unwrap();
        assert_eq!(
            items[0],
            EastMoneyMemberItem {
                code: "601398".into(),
                name: "工商银行".into(),
                market: Some(1),
                price: Some(8.92),
                pct: Some(1.25),
                market_cap: Some(3_179_143_813_234.0),
                year_pct: Some(17.21),
            }
        );
        assert_eq!(items[1].market, Some(0));
        assert_eq!(items[1].price, None);
        assert_eq!(items[1].pct, None);
        assert_eq!(items[1].market_cap, None);
        assert_eq!(items[1].year_pct, None);
        for value in [json!("-"), Value::Null, json!("")] {
            let items = parse_members_payload(&fixture(json!({
                "f12": "601398", "f14": "工商银行", "f13": value,
                "f2": value, "f3": value, "f20": value, "f25": value
            })))
            .unwrap();
            assert_eq!(items[0].market, None);
        }
        // f3 已是百分数，不再套用榜单的旧版缩放。
        let items = parse_members_payload(&fixture(json!({
            "f12": "301001", "f14": "新股", "f3": 163.0, "f25": -42.5
        })))
        .unwrap();
        assert_eq!(items[0].pct, Some(163.0));
        assert_eq!(items[0].year_pct, Some(-42.5));
    }

    #[test]
    fn rejects_malformed_member_market_and_identity_fields() {
        for value in [
            json!("abc"),
            json!(-1),
            json!(70000),
            json!(1.5),
            json!(true),
        ] {
            let error = parse_members_payload(&fixture(json!({
                "f12": "601398", "f14": "工商银行", "f13": value
            })))
            .unwrap_err();
            assert!(
                error.to_string().contains("data.diff[0].f13"),
                "{value}: {error}"
            );
        }
        for row in [
            json!({"f13": 1, "f14": "工商银行"}),
            json!({"f12": "601398", "f13": 1}),
        ] {
            assert!(parse_members_payload(&fixture(row)).is_err());
        }
    }

    #[test]
    fn board_hosts_fall_back_between_delayed_and_realtime_nodes() {
        let delayed = Url::parse("https://push2delay.eastmoney.com/api/qt/clist/get").unwrap();
        let candidates = clist_candidates(&delayed);
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0], delayed);
        assert_eq!(candidates[1].host_str(), Some("push2.eastmoney.com"));
        let realtime = Url::parse("https://push2.eastmoney.com/api/qt/clist/get").unwrap();
        assert_eq!(
            clist_candidates(&realtime)[1].host_str(),
            Some("push2delay.eastmoney.com")
        );
        // 自定义/本机端点不参与主机改写。
        let local = Url::parse("http://127.0.0.1:8080/fixture").unwrap();
        assert_eq!(clist_candidates(&local), vec![local]);
    }

    #[test]
    fn builds_member_query_for_the_requested_board() {
        let http = HttpClient::with_seed(&mystocks_domain::NetworkConfig::default(), 1).unwrap();
        let endpoints = EastMoneyEndpoints {
            clist: Url::parse("http://127.0.0.1:12345/fixture?fixture=members").unwrap(),
        };
        let request = members_request(&http, &endpoints.clist, "BK0475")
            .build()
            .unwrap();
        assert_eq!(request.method(), reqwest::Method::GET);
        assert_eq!(request.url().host_str(), Some("127.0.0.1"));
        assert_eq!(request.url().path(), "/fixture");
        let pairs: Vec<_> = request.url().query_pairs().collect();
        for (key, value) in [
            ("fixture", "members"),
            ("pn", "1"),
            ("pz", "10000"),
            ("po", "1"),
            ("np", "3"),
            ("fltt", "2"),
            ("invt", "2"),
            ("fid", "f3"),
            ("fs", "b:BK0475"),
            ("fields", "f12,f13,f14,f2,f3,f20,f25"),
        ] {
            let values: Vec<_> = pairs
                .iter()
                .filter(|(k, _)| k == key)
                .map(|(_, v)| v.as_ref())
                .collect();
            assert_eq!(values, vec![value], "{key}");
        }
        assert_eq!(request.headers()["Referer"], "https://quote.eastmoney.com/");
    }

    #[test]
    fn builds_legacy_queries_with_configurable_fixture_endpoint() {
        let http = HttpClient::with_seed(&mystocks_domain::NetworkConfig::default(), 1).unwrap();
        let endpoints = EastMoneyEndpoints {
            clist: Url::parse("http://127.0.0.1:12345/fixture?fixture=boards").unwrap(),
        };
        for (kind, fs, pz) in [
            (EastMoneyBoardKind::Industry, "b:MK0878", "2000"),
            (EastMoneyBoardKind::Concepts, "m:90+t:3", "100"),
        ] {
            for (sort, fid) in [
                (EastMoneyBoardSort::ChangePct, "f3"),
                (EastMoneyBoardSort::MainNetInflow, "f62"),
            ] {
                let request = board_request(&http, &endpoints.clist, kind, sort)
                    .build()
                    .unwrap();
                assert_eq!(request.method(), reqwest::Method::GET);
                assert_eq!(request.url().host_str(), Some("127.0.0.1"));
                assert_eq!(request.url().path(), "/fixture");
                let pairs: Vec<_> = request.url().query_pairs().collect();
                for (key, value) in [
                    ("fixture", "boards"),
                    ("pn", "1"),
                    ("pz", pz),
                    ("po", "1"),
                    ("np", "3"),
                    ("fltt", "2"),
                    ("invt", "2"),
                    ("fid", fid),
                    ("fs", fs),
                    ("fields", "f12,f14,f3,f25,f62"),
                ] {
                    let values: Vec<_> = pairs
                        .iter()
                        .filter(|(k, _)| k == key)
                        .map(|(_, v)| v.as_ref())
                        .collect();
                    assert_eq!(values, vec![value]);
                }
                assert_eq!(request.headers()["Referer"], "https://quote.eastmoney.com/");
                assert_eq!(request.headers()["Accept"], "*/*");
            }
        }
    }
}
