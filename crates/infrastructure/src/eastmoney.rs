//! Qt 旧版东方财富行业/概念榜单。HTTP 配置由调用方创建的 `HttpClient` 提供。
//! 不缓存、不补造数据；结构或字段无效时返回错误，不发布部分榜单。

use crate::{Error, HttpClient, Result};
use reqwest::{RequestBuilder, Url};
use serde_json::Value;
use std::time::Duration;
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EastMoneySearchItem {
    pub code: String,
    pub name: String,
}

/// 股票搜索使用 Qt 旧版的东方财富 Info/Search 接口。
pub async fn search(
    http: &HttpClient,
    keyword: &str,
    cancel: &CancellationToken,
) -> Result<Vec<EastMoneySearchItem>> {
    let endpoint = Url::parse("https://searchapi.eastmoney.com/api/Info/Search")
        .expect("static EastMoney search URL is valid");
    search_with_endpoint(http, &endpoint, keyword, cancel).await
}

/// 可替换为本地 fixture 地址；请求仍使用生产端同一组参数和解析逻辑。
pub async fn search_with_endpoint(
    http: &HttpClient,
    endpoint: &Url,
    keyword: &str,
    cancel: &CancellationToken,
) -> Result<Vec<EastMoneySearchItem>> {
    let keyword = keyword.trim();
    if keyword.is_empty() {
        return Ok(Vec::new());
    }
    let matcher = format!("MultiMatch/Name,Code,PinYin/{keyword}/true");
    let request = http
        .get(endpoint.clone())
        .query(&[
            ("type", "14"),
            ("and14", matcher.as_str()),
            ("pageIndex14", "1"),
            ("pageSize14", "20"),
        ])
        .header("Referer", "https://quote.eastmoney.com/")
        .header("Accept", "application/json, text/plain, */*");
    let payload = http
        .json::<Value>(request, "EastMoney 股票搜索", cancel)
        .await?;
    parse_search_payload(&payload)
}

fn parse_search_payload(payload: &Value) -> Result<Vec<EastMoneySearchItem>> {
    let root = payload
        .as_object()
        .ok_or_else(|| Error::payload("EastMoney 股票搜索", "根节点必须为对象"))?;
    let Some(data) = root.get("Data") else {
        return Err(Error::payload("EastMoney 股票搜索", "Data 缺失"));
    };
    if data.is_null() {
        return Ok(Vec::new());
    }
    let rows = data
        .as_array()
        .ok_or_else(|| Error::payload("EastMoney 股票搜索", "Data 必须为数组或 null"))?;
    let mut items = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for row in rows {
        let Some(row) = row.as_object() else {
            continue;
        };
        let code = row
            .get("QuoteID")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                let symbol = row
                    .get("Code")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())?;
                let market = row
                    .get("MktNum")
                    .map(|value| match value {
                        Value::String(value) => value.trim().to_owned(),
                        Value::Number(value) => value
                            .as_i64()
                            .map(|value| value.to_string())
                            .or_else(|| {
                                value
                                    .as_f64()
                                    .filter(|value| value.is_finite())
                                    .map(|value| (value as i64).to_string())
                            })
                            .unwrap_or_default(),
                        _ => String::new(),
                    })
                    .filter(|market| !market.is_empty());
                Some(
                    market.map_or_else(|| symbol.to_owned(), |market| format!("{market}.{symbol}")),
                )
            });
        let Some(code) = code else {
            continue;
        };
        if !seen.insert(code.to_ascii_uppercase()) {
            continue;
        }
        let name = row
            .get("Name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(&code)
            .to_owned();
        items.push(EastMoneySearchItem { code, name });
    }
    Ok(items)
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

/// 单次请求的尝试次数：东方财富的节点会间歇性重置 TLS/连接，
/// 同一主机重试通常就能成功，不必等到下一个刷新周期。
const ATTEMPTS_PER_HOST: usize = 3;

/// 可配置端点及排序的榜单请求。复用调用方的网络配置和取消令牌。
/// 东方财富的行情节点会间歇性断开连接，因此在延迟、实时、历史节点之间轮换，
/// 每个节点重试数次，任一成功即返回。
pub async fn boards(
    http: &HttpClient,
    endpoints: &EastMoneyEndpoints,
    kind: EastMoneyBoardKind,
    sort: EastMoneyBoardSort,
    cancel: &CancellationToken,
) -> Result<Vec<EastMoneyBoardItem>> {
    let hosts = clist_candidates(&endpoints.clist);
    let mut last_error = None;
    let mut saw_empty = false;
    for attempt in 0..ATTEMPTS_PER_HOST {
        for candidate in &hosts {
            if cancel.is_cancelled() {
                return Err(Error::Canceled);
            }
            let request = board_request(http, candidate, kind, sort);
            match http.json::<Value>(request, OPERATION, cancel).await {
                Ok(payload) => match parse_boards_payload(&payload) {
                    Ok(rows) if !rows.is_empty() => return Ok(rows),
                    Ok(_) => {
                        // Qt 行业/概念榜单正常应有数据；空响应可能是 EastMoney 某节点
                        // 假成功，继续尝试其它主机，避免把空表当作有效缓存。
                        tracing::debug!(attempt, host = %candidate, "board host returned an empty list; trying fallback");
                        saw_empty = true;
                    }
                    Err(error) => {
                        tracing::debug!(%error, host = %candidate, "board payload rejected");
                        last_error = Some(error);
                    }
                },
                Err(Error::Canceled) => return Err(Error::Canceled),
                Err(error) => {
                    tracing::debug!(%error, attempt, host = %candidate, "board request failed");
                    last_error = Some(error);
                }
            }
            if attempt + 1 < ATTEMPTS_PER_HOST {
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
        }
    }
    if saw_empty {
        return Err(Error::payload(
            OPERATION,
            "所有东方财富榜单节点均返回空列表，稍后将自动重试",
        ));
    }
    Err(last_error.unwrap_or_else(|| Error::payload(OPERATION, "没有可用的榜单主机")))
}

/// 东方财富榜单主机候选：按可用性排列的公开行情节点。
fn clist_candidates(clist: &Url) -> Vec<Url> {
    let configured = clist
        .host_str()
        .map(|host| host.to_ascii_lowercase())
        .unwrap_or_default();
    const HOSTS: [&str; 3] = [
        "push2delay.eastmoney.com",
        "push2.eastmoney.com",
        "push2his.eastmoney.com",
    ];
    let known = HOSTS.contains(&configured.as_str());
    let mut candidates = vec![clist.clone()];
    if !known {
        return candidates;
    }
    // 配置的主机排第一，其余已知节点依次兜底。
    for host in HOSTS.into_iter().filter(|host| *host != configured) {
        let mut url = clist.clone();
        if url.set_host(Some(host)).is_ok() {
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
    let hosts = clist_candidates(&endpoints.clist);
    for attempt in 0..ATTEMPTS_PER_HOST {
        for candidate in &hosts {
            if cancel.is_cancelled() {
                return Err(Error::Canceled);
            }
            let request = members_request(http, candidate, board);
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
                    tracing::debug!(%error, attempt, host = %candidate, "member request failed");
                    last_error = Some(error);
                }
            }
            if attempt + 1 < ATTEMPTS_PER_HOST {
                tokio::time::sleep(Duration::from_millis(150)).await;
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
/// 要求 rc 为整数 0、data 为对象、diff 为数组或 Qt 常见的数字键对象；空列表保留为空。
pub fn parse_boards_payload(payload: &Value) -> Result<Vec<EastMoneyBoardItem>> {
    envelope_rows(payload)?
        .into_iter()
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
        .into_iter()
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

fn envelope_rows(payload: &Value) -> Result<Vec<&Value>> {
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
    let diff = root
        .get("data")
        .and_then(Value::as_object)
        .and_then(|data| data.get("diff"))
        .ok_or_else(|| Error::payload(OPERATION, "data.diff 缺失"))?;
    match diff {
        Value::Array(rows) => Ok(rows.iter().collect()),
        Value::Object(rows) => {
            // Qt 对象型 diff 的键是数组下标；按数字顺序还原行序。
            let mut rows: Vec<_> = rows.iter().collect();
            rows.sort_by(|(left, _), (right, _)| {
                match (left.parse::<u64>(), right.parse::<u64>()) {
                    (Ok(left), Ok(right)) => left.cmp(&right),
                    _ => left.cmp(right),
                }
            });
            Ok(rows.into_iter().map(|(_, row)| row).collect())
        }
        _ => Err(Error::payload(OPERATION, "data.diff 既不是数组也不是对象")),
    }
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
    fn parses_search_codes_and_deduplicates_results() {
        let payload = json!({"Data": [
            {"QuoteID": "1.600000", "Code": "600000", "Name": " 浦发银行 "},
            {"Code": "000001", "MktNum": 0, "Name": "平安银行"},
            {"Code": "600000", "MktNum": "1", "Name": "重复结果"},
            {"Code": "000002", "MktNum": "0"},
            {"Code": "430047", "MktNum": 2.0, "Name": "北交所"},
            {"Name": "缺少代码"}
        ]});
        assert_eq!(
            parse_search_payload(&payload).unwrap(),
            vec![
                EastMoneySearchItem {
                    code: "1.600000".into(),
                    name: "浦发银行".into(),
                },
                EastMoneySearchItem {
                    code: "0.000001".into(),
                    name: "平安银行".into(),
                },
                EastMoneySearchItem {
                    code: "0.000002".into(),
                    name: "0.000002".into(),
                },
                EastMoneySearchItem {
                    code: "2.430047".into(),
                    name: "北交所".into(),
                },
            ]
        );
    }

    #[test]
    fn empty_search_data_is_valid_and_invalid_shape_is_rejected() {
        assert!(
            parse_search_payload(&json!({"Data": null}))
                .unwrap()
                .is_empty()
        );
        assert!(parse_search_payload(&json!({"Data": {}})).is_err());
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
    fn parses_qt_object_diff_in_numeric_index_order() {
        let payload = json!({
            "rc": 0,
            "data": {
                "diff": {
                    "10": {"f12": "BK10", "f14": "第十"},
                    "2": {"f12": "BK2", "f14": "第二"},
                    "0": {"f12": "BK0", "f14": "第一"}
                }
            }
        });
        let rows = parse_boards_payload(&payload).unwrap();
        assert_eq!(
            rows.iter().map(|row| row.code.as_str()).collect::<Vec<_>>(),
            ["BK0", "BK2", "BK10"]
        );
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
    fn board_hosts_fall_back_between_delayed_realtime_and_history_nodes() {
        let delayed = Url::parse("https://push2delay.eastmoney.com/api/qt/clist/get").unwrap();
        let candidates = clist_candidates(&delayed);
        assert_eq!(candidates.len(), 3);
        assert_eq!(candidates[0], delayed);
        assert_eq!(candidates[1].host_str(), Some("push2.eastmoney.com"));
        assert_eq!(candidates[2].host_str(), Some("push2his.eastmoney.com"));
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
