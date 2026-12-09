//! Lightweight async client for the ICFQS TQLEX HTTP endpoints.

use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::error::{Error, Result};

/// Go-compatible ICFQS option type alias.
pub type ICFQSOption = fn(IcfqsClient) -> IcfqsClient;

pub const DEFAULT_ICFQS_ADDRESS: &str = "121.37.193.4:7615";
pub const DEFAULT_ICFQS_HOT_ADDRESS: &str = "hot.icfqs.com:7615";

/// ICFQS market/code pair.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IcfqsCode {
    pub setcode: String,
    pub code: String,
}

/// One formatted TQLEX result set.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IcfqsTable {
    pub rows: Vec<Map<String, Value>>,
}

/// Async ICFQS client.
#[derive(Debug, Clone)]
pub struct IcfqsClient {
    address: String,
    http: reqwest::Client,
}

impl IcfqsClient {
    pub fn new() -> Self {
        Self::with_address(DEFAULT_ICFQS_ADDRESS)
    }

    pub fn hot() -> Self {
        Self::with_address(DEFAULT_ICFQS_HOT_ADDRESS)
    }

    pub fn with_address(address: impl Into<String>) -> Self {
        let address = address.into();
        Self {
            address: if address.trim().is_empty() {
                DEFAULT_ICFQS_ADDRESS.to_string()
            } else {
                address.trim().to_string()
            },
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(8))
                .build()
                .unwrap_or_default(),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        if !timeout.is_zero() {
            self.http = reqwest::Client::builder()
                .timeout(timeout)
                .build()
                .unwrap_or_else(|_| reqwest::Client::new());
        }
        self
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    /// Posts a TQLEX `Params` request.
    pub async fn post_tql(&self, entry: &str, params: Vec<Value>) -> Result<Map<String, Value>> {
        let body = json!({"Params": params, "oauth_zzfw": "1"});
        let raw = self.post(entry, &body).await?;
        parse_tql_response(&raw)
    }

    /// Posts an arbitrary JSON body.
    pub async fn post_json(&self, entry: &str, body: &Value) -> Result<Map<String, Value>> {
        let raw = self.post(entry, body).await?;
        let value: Value = serde_json::from_slice(&raw)
            .map_err(|err| Error::InvalidInput(format!("icfqs json: {err}")))?;
        value
            .as_object()
            .cloned()
            .ok_or_else(|| Error::InvalidInput("icfqs response is not an object".to_string()))
    }

    /// Formats `ResultSets` into row maps.
    pub fn format_tables(&self, raw: &Map<String, Value>) -> Vec<IcfqsTable> {
        let Some(result_sets) = raw.get("ResultSets").and_then(Value::as_array) else {
            return Vec::new();
        };
        let mut tables = Vec::with_capacity(result_sets.len());
        for result_set in result_sets {
            let Some(rs) = result_set.as_object() else {
                continue;
            };
            let columns = icfqs_columns(rs);
            let content = rs
                .get("Content")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut rows = Vec::with_capacity(content.len());
            for raw_row in content {
                let values = raw_row.as_array().cloned().unwrap_or_default();
                let mut row = Map::new();
                for (index, column) in columns.iter().enumerate() {
                    row.insert(
                        column.clone(),
                        values.get(index).cloned().unwrap_or(Value::Null),
                    );
                }
                rows.push(row);
            }
            tables.push(IcfqsTable { rows });
        }
        tables
    }

    pub async fn topic_list_raw(
        &self,
        category: &str,
        setcode: &str,
        page: i64,
    ) -> Result<Map<String, Value>> {
        let page = if page <= 0 { 1 } else { page };
        self.post_tql(
            "CWServ.ph_tdxdatacenter_zttz_zy",
            vec![
                json!("00601"),
                json!(format!("{category}|{setcode}")),
                json!(page),
            ],
        )
        .await
    }

    pub async fn search_topics_raw(&self, keyword: &str) -> Result<Map<String, Value>> {
        self.post_tql(
            "CWServ.ph_tdxdatacenter_zttz_zy",
            vec![json!("00102"), json!(keyword), json!("0")],
        )
        .await
    }

    pub async fn new_topics_raw(&self) -> Result<Map<String, Value>> {
        self.post_tql(
            "DataAggregation.zttz_xzgn2",
            vec![json!("01001"), json!(""), json!(1)],
        )
        .await
    }

    pub async fn hot_topics_raw(&self) -> Result<Map<String, Value>> {
        self.post_tql(
            "CWServ.ph_tdxdatacenter_zttz_zy",
            vec![json!("00302"), json!(""), json!(1)],
        )
        .await
    }

    pub async fn events_raw(&self) -> Result<Map<String, Value>> {
        self.post_tql(
            "DataAggregation.zttz_jhqz",
            vec![json!("00401"), json!(""), json!(10)],
        )
        .await
    }

    pub async fn top_topics_raw(&self, top_n: i64) -> Result<Map<String, Value>> {
        let top_n = if top_n <= 0 { 10 } else { top_n };
        self.post_tql(
            "CWServ.ph_tdxdatacenter_zttz_zy",
            vec![json!("00101"), json!(""), json!(top_n)],
        )
        .await
    }

    pub async fn topic_detail_raw(&self, code: &str, setcode: &str) -> Result<Map<String, Value>> {
        self.post_tql(
            "CWServ.ph_tdxdatacenter_zttz_xqy",
            vec![json!("00301"), json!(code), json!(setcode)],
        )
        .await
    }

    pub async fn topic_kline_raw(&self, code: &str, setcode: &str) -> Result<Map<String, Value>> {
        self.post_tql(
            "CWServ.ph_tdxdatacenter_zttz_xqy_v2_qsid",
            vec![
                json!("00501"),
                json!(code),
                json!(3),
                json!(""),
                json!(setcode),
            ],
        )
        .await
    }

    pub async fn topic_stocks_raw(
        &self,
        code: &str,
        setcode: &str,
        page: i64,
        size: i64,
    ) -> Result<Map<String, Value>> {
        let page = if page <= 0 { 1 } else { page };
        let size = if size <= 0 { 20 } else { size };
        self.post_tql(
            "CWServ.ph_tdxdatacenter_zttz_xggp",
            vec![
                json!("00901"),
                json!(code),
                json!(setcode),
                json!(1),
                json!(size),
                json!(0),
                json!(page),
            ],
        )
        .await
    }

    pub async fn topic_quotes_raw(&self, codes: &[IcfqsCode]) -> Result<Map<String, Value>> {
        let (code_values, setcode_values) = split_codes(codes);
        let body = json!([{
            "ReqId": "200800",
            "modname": "module_misc.dll",
            "Code": code_values,
            "PageSize": format!("{}", codes.len()),
            "Page": "0",
            "Desc": "0",
            "Setcode": setcode_values,
            "Sort": "0",
        }]);
        self.post_json("HQServ.hq_nlp", &body).await
    }

    pub async fn topic_rotation_raw(
        &self,
        data_num: i64,
        data_type: i64,
        data_date: i64,
        theme_type: &str,
    ) -> Result<Map<String, Value>> {
        let data_num = if data_num == 0 { 1 } else { data_num };
        let data_type = if data_type == 0 { 1 } else { data_type };
        let data_date = if data_date == 0 { 2 } else { data_date };
        let theme_type = if theme_type.is_empty() {
            "0"
        } else {
            theme_type
        };
        let body = json!([{
            "ReqId": "200773",
            "modname": "mod_copilot.dll",
            "dataDate": format!("{data_date}"),
            "dataType": format!("{data_type}"),
            "dataNum": format!("{data_num}"),
            "themeType": theme_type,
        }]);
        self.post_json("HQServ.hq_nlp_copilot", &body).await
    }

    pub async fn quotes_batch_raw(
        &self,
        codes: &[IcfqsCode],
        want_columns: &[String],
    ) -> Result<Map<String, Value>> {
        let columns = if want_columns.is_empty() {
            vec!["CLOSE".to_string(), "NOW".to_string()]
        } else {
            want_columns.to_vec()
        };
        let (code_values, setcode_values) = split_codes(codes);
        let body = json!({
            "Setcode": setcode_values,
            "Head": {"Target": 0},
            "WantCol": columns,
            "Code": code_values,
        });
        self.post_json("HQServ.PBCombHQ", &body).await
    }

    pub async fn lhb_detail_raw(
        &self,
        symbol: &str,
        start_date: &str,
        end_date: &str,
    ) -> Result<Map<String, Value>> {
        self.post_tql(
            "CWServ.cfg_fx_yzlhb",
            vec![
                json!("yybxq"),
                json!(start_date),
                json!(end_date),
                json!(symbol),
                json!(""),
                json!(0),
                json!(2000),
            ],
        )
        .await
    }

    pub async fn yyb_detail_raw(
        &self,
        yyb_name: &str,
        start_date: &str,
        end_date: &str,
    ) -> Result<Map<String, Value>> {
        self.post_tql(
            "CWServ.cfg_fx_yzlhb",
            vec![
                json!("tjyyb"),
                json!(start_date),
                json!(end_date),
                json!(""),
                json!(yyb_name),
                json!(0),
                json!(2000),
            ],
        )
        .await
    }

    pub async fn yz_detail_raw(
        &self,
        code: &str,
        start_date: &str,
        end_date: &str,
    ) -> Result<Map<String, Value>> {
        self.post_tql(
            "CWServ.cfg_fx_yzlhb",
            vec![
                json!("yzxq"),
                json!(start_date),
                json!(end_date),
                json!(code),
                json!(""),
                json!(0),
                json!(2000),
            ],
        )
        .await
    }

    pub async fn mrfp_raw(
        &self,
        review_type: &str,
        date: &str,
        limit: i64,
    ) -> Result<Map<String, Value>> {
        let limit = if limit <= 0 { 30 } else { limit };
        self.post_tql(
            "CWServ.cfg_tk_mrfp",
            vec![
                json!(date),
                json!(review_type),
                json!(""),
                json!(0),
                json!(limit),
            ],
        )
        .await
    }

    pub async fn mrfp_latest_date_raw(&self) -> Result<Map<String, Value>> {
        self.post_tql(
            "CWServ.cfg_tk_mrfp",
            vec![json!("0"), json!("rq"), json!(""), json!(0), json!(30)],
        )
        .await
    }

    async fn post(&self, entry: &str, body: &Value) -> Result<Vec<u8>> {
        let url = self.tql_url(entry);
        let response = self
            .http
            .post(&url)
            .header("Content-Type", "text/plain;charset=UTF-8")
            .body(serde_json::to_vec(body).map_err(|err| Error::InvalidInput(err.to_string()))?)
            .send()
            .await
            .map_err(|err| Error::Io(std::io::Error::other(err.to_string())))?;
        let status = response.status();
        let raw = response
            .bytes()
            .await
            .map_err(|err| Error::Io(std::io::Error::other(err.to_string())))?
            .to_vec();
        if !status.is_success() {
            return Err(Error::InvalidInput(format!(
                "icfqs {entry} returned status {}: {}",
                status.as_u16(),
                preview(&raw, 200)
            )));
        }
        Ok(raw)
    }

    fn tql_url(&self, entry: &str) -> String {
        let address = self.address.trim_end_matches('/');
        let address = if !address.starts_with("http://") && !address.starts_with("https://") {
            format!("http://{address}")
        } else {
            address.to_string()
        };
        format!("{address}/TQLEX?Entry={entry}")
    }
}

impl Default for IcfqsClient {
    fn default() -> Self {
        Self::new()
    }
}

fn split_codes(codes: &[IcfqsCode]) -> (Vec<String>, Vec<String>) {
    let mut code_values = Vec::with_capacity(codes.len());
    let mut setcode_values = Vec::with_capacity(codes.len());
    for code in codes {
        code_values.push(code.code.clone());
        setcode_values.push(code.setcode.clone());
    }
    (code_values, setcode_values)
}

fn icfqs_columns(result_set: &Map<String, Value>) -> Vec<String> {
    if let Some(raw_columns) = result_set.get("ColName").and_then(Value::as_array) {
        if !raw_columns.is_empty() {
            return raw_columns
                .iter()
                .map(|value| value.to_string().trim_matches('"').to_string())
                .collect();
        }
    }
    let mut columns = Vec::new();
    if let Some(defs) = result_set.get("ColDes").and_then(Value::as_array) {
        for def in defs {
            if let Some(name) = def.get("Name") {
                columns.push(name.to_string().trim_matches('"').to_string());
            }
        }
    }
    columns
}

fn parse_tql_response(raw: &[u8]) -> Result<Map<String, Value>> {
    let Some(start) = raw.iter().position(|byte| *byte == b'{') else {
        return Err(Error::InvalidInput(format!(
            "cannot parse icfqs response: {}",
            preview(raw, 200)
        )));
    };
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escape = false;
    for (index, byte) in raw.iter().enumerate().skip(start) {
        if escape {
            escape = false;
            continue;
        }
        if *byte == b'\\' {
            escape = true;
            continue;
        }
        if *byte == b'"' {
            in_string = !in_string;
            continue;
        }
        if in_string {
            continue;
        }
        match *byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    let value: Value = serde_json::from_slice(&raw[start..=index])
                        .map_err(|err| Error::InvalidInput(format!("icfqs json: {err}")))?;
                    return value.as_object().cloned().ok_or_else(|| {
                        Error::InvalidInput("icfqs response not object".to_string())
                    });
                }
            }
            _ => {}
        }
    }
    Err(Error::InvalidInput(format!(
        "cannot parse icfqs response: {}",
        preview(raw, 200)
    )))
}

fn preview(raw: &[u8], max: usize) -> String {
    String::from_utf8_lossy(&raw[..raw.len().min(max)]).to_string()
}

/// Go-compatible formatting helper.
#[allow(non_snake_case)]
pub fn ICFQSFormatTables(raw: &Map<String, Value>) -> Vec<IcfqsTable> {
    IcfqsClient::new().format_tables(raw)
}

#[allow(non_snake_case)]
pub fn WithICFQSAddress(address: impl Into<String>) -> IcfqsClient {
    IcfqsClient::with_address(address)
}

#[allow(non_snake_case)]
pub fn WithICFQSTimeout(timeout: std::time::Duration) -> IcfqsClient {
    IcfqsClient::new().with_timeout(timeout)
}

#[allow(non_snake_case)]
pub fn WithICFQSHTTPClient(client: IcfqsClient) -> IcfqsClient {
    client
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_prefixed_json_object() {
        let raw =
            b"prefix {\"ResultSets\":[{\"ColName\":[\"A\",\"B\"],\"Content\":[[1,2]]}]} suffix";
        let value = parse_tql_response(raw).unwrap();
        assert!(value.contains_key("ResultSets"));
    }

    #[test]
    fn formats_tables_with_fallback_columns() {
        let client = IcfqsClient::new();
        let raw = json!({
            "ResultSets": [{
                "ColDes": [{"Name": "A"}, {"Name": "B"}],
                "Content": [[1, 2]]
            }]
        });
        let tables = client.format_tables(raw.as_object().unwrap());
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].rows[0].get("A").unwrap(), &json!(1));
        assert_eq!(tables[0].rows[0].get("B").unwrap(), &json!(2));
    }

    #[test]
    fn builds_tql_url() {
        let client = IcfqsClient::with_address("127.0.0.1:7615/");
        assert_eq!(
            client.tql_url("Entry.X"),
            "http://127.0.0.1:7615/TQLEX?Entry=Entry.X"
        );
    }
}
