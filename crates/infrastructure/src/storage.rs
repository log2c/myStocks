//! data.yaml 的严格读取、旧证券迁移和安全更新。序列顺序始终由 Vec 决定。

use crate::{
    Error, Result,
    atomic_file::{FileTransaction, WriteReport, read_optional},
};
use mystocks_domain::{SecurityId, StockGroup, WatchItem, Watchlist};
use serde::de::{DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_yaml_ng::{Mapping, Value};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

const MAX_YAML_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CodeMigration {
    pub from: String,
    pub to: String,
}

#[derive(Clone, Debug)]
pub struct DataLoad {
    pub watchlist: Watchlist,
    pub missing: bool,
    pub migrated_legacy_codes: bool,
    pub migrations: Vec<CodeMigration>,
    /// absent 与显式 0 必须区分：只有 absent 时应用层才回退到旧 INI 分组位置。
    pub group_all_position_present: bool,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct DataStore {
    path: PathBuf,
}

impl DataStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> Result<DataLoad> {
        match read_optional(&self.path)? {
            None => Ok(DataLoad {
                watchlist: Watchlist::default(),
                missing: true,
                migrated_legacy_codes: false,
                migrations: vec![],
                group_all_position_present: false,
                warnings: vec![],
            }),
            Some(bytes) => parse_data_yaml(&bytes)
                .map(|document| document.loaded)
                .map_err(|e| self.corrupt(e)),
        }
    }
    pub fn load_watchlist(&self) -> Result<Watchlist> {
        Ok(self.load()?.watchlist)
    }

    /// 仅在文件不存在时创建 beta7 的默认证券；空文件和损坏文件一律保留。
    pub fn bootstrap(&self) -> Result<DataLoad> {
        let transaction = FileTransaction::begin(&self.path)?;
        if let Some(bytes) = transaction.original() {
            return parse_data_yaml(bytes)
                .map(|document| document.loaded)
                .map_err(|e| self.corrupt(e));
        }
        transaction.commit(b"ver: 1\n\nstocks:\n  - code: tdx:main:1:688256\n")?;
        self.load()
    }

    pub fn save(&self, watchlist: &Watchlist) -> Result<WriteReport> {
        self.update(|previous| {
            let mut persisted = watchlist.clone();
            persisted.preserve_unsupported_from(&previous.loaded.watchlist);
            persisted
        })
    }

    pub fn save_stocks(&self, stocks: &[WatchItem]) -> Result<WriteReport> {
        self.update(|previous| {
            let mut persisted = previous.loaded.watchlist.clone();
            persisted.stocks = stocks.to_vec();
            persisted.preserve_unsupported_from(&previous.loaded.watchlist);
            persisted
        })
    }

    pub fn save_groups(
        &self,
        groups: &[StockGroup],
        group_all_position: usize,
    ) -> Result<WriteReport> {
        self.update(|previous| {
            let mut persisted = previous.loaded.watchlist.clone();
            persisted.groups = groups.to_vec();
            persisted.group_all_position = group_all_position;
            persisted.preserve_unsupported_from(&previous.loaded.watchlist);
            persisted
        })
    }

    /// 返回完整可同步文本，保留未知来源和扩展字段，读取本身不会触发磁盘迁移。
    pub fn load_text(&self) -> Result<String> {
        let bytes = read_optional(&self.path)?.ok_or_else(|| {
            Error::io(
                "读取 data.yaml",
                &self.path,
                std::io::Error::new(std::io::ErrorKind::NotFound, "文件不存在"),
            )
        })?;
        let parsed = parse_data_yaml(&bytes).map_err(|e| self.corrupt(e))?;
        emit_document(&parsed.loaded.watchlist, &parsed)
    }

    /// 手动或自动拉取都经过相同验证与备份；损坏的本地文件不能被远端结果静默覆盖。
    pub fn save_text(&self, text: &str) -> Result<WriteReport> {
        let remote = parse_data_yaml(text.as_bytes())?;
        let canonical = emit_document(&remote.loaded.watchlist, &remote)?;
        let transaction = FileTransaction::begin(&self.path)?;
        if let Some(bytes) = transaction.original() {
            parse_data_yaml(bytes).map_err(|e| self.corrupt(e))?;
        }
        transaction.commit(canonical.as_bytes())
    }

    /// 规范化文本供 Gist 上传前验证，不读取或创建文件。
    pub fn canonicalize_text(text: &str) -> Result<String> {
        let parsed = parse_data_yaml(text.as_bytes())?;
        emit_document(&parsed.loaded.watchlist, &parsed)
    }

    fn update(&self, edit: impl FnOnce(&ParsedData) -> Watchlist) -> Result<WriteReport> {
        let transaction = FileTransaction::begin(&self.path)?;
        let previous = parse_data_yaml(transaction.original().unwrap_or_default())
            .map_err(|e| self.corrupt(e))?;
        let mut persisted = edit(&previous);
        persisted.normalize();
        let text = emit_document(&persisted, &previous)?;
        transaction.commit(text.as_bytes())
    }
    fn corrupt(&self, error: Error) -> Error {
        Error::CorruptFile {
            path: self.path.clone(),
            reason: error.to_string(),
        }
    }
}

struct ParsedData {
    loaded: DataLoad,
    root: Mapping,
    stock_extras: BTreeMap<SecurityId, Mapping>,
    group_extras: BTreeMap<String, Mapping>,
    opaque_stocks: Vec<Value>,
    opaque_groups: Vec<Value>,
    opaque_members: BTreeMap<String, Vec<Value>>,
}

#[derive(Clone, Copy)]
enum PreserveContext {
    Root,
    Stocks,
    Stock,
    Groups,
    Group,
    Members,
    Text,
}
struct PreserveSeed(PreserveContext);
impl<'de> DeserializeSeed<'de> for PreserveSeed {
    type Value = Value;
    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<Value, D::Error> {
        struct PreserveVisitor(PreserveContext);
        impl<'de> Visitor<'de> for PreserveVisitor {
            type Value = Value;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("兼容的 YAML 映射、序列或标量")
            }
            fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Value, E> {
                Ok(Value::Null)
            }
            fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Value, E> {
                Ok(Value::Null)
            }
            fn visit_bool<E: serde::de::Error>(self, value: bool) -> std::result::Result<Value, E> {
                Ok(Value::Bool(value))
            }
            fn visit_i64<E: serde::de::Error>(self, value: i64) -> std::result::Result<Value, E> {
                Ok(Value::Number(value.into()))
            }
            fn visit_u64<E: serde::de::Error>(self, value: u64) -> std::result::Result<Value, E> {
                Ok(Value::Number(value.into()))
            }
            fn visit_f64<E: serde::de::Error>(self, value: f64) -> std::result::Result<Value, E> {
                Ok(Value::Number(value.into()))
            }
            fn visit_str<E: serde::de::Error>(self, value: &str) -> std::result::Result<Value, E> {
                Ok(Value::String(value.into()))
            }
            fn visit_string<E: serde::de::Error>(
                self,
                value: String,
            ) -> std::result::Result<Value, E> {
                Ok(Value::String(value))
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut access: A,
            ) -> std::result::Result<Value, A::Error> {
                let mut map = Mapping::new();
                while let Some(key) = access.next_key::<Value>()? {
                    let next = match (self.0, key.as_str()) {
                        (PreserveContext::Root, Some("stocks")) => Some(PreserveContext::Stocks),
                        (PreserveContext::Root, Some("groups")) => Some(PreserveContext::Groups),
                        (PreserveContext::Stock, Some("code" | "security" | "name"))
                        | (PreserveContext::Group, Some("name")) => Some(PreserveContext::Text),
                        (PreserveContext::Group, Some("stocks" | "stock_codes")) => {
                            Some(PreserveContext::Members)
                        }
                        _ => None,
                    };
                    let value = if let Some(next) = next {
                        access.next_value_seed(PreserveSeed(next))?
                    } else {
                        access.next_value::<Value>()?
                    };
                    if map.insert(key, value).is_some() {
                        return Err(serde::de::Error::custom("重复 YAML 键"));
                    }
                }
                Ok(Value::Mapping(map))
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut access: A,
            ) -> std::result::Result<Value, A::Error> {
                let next = match self.0 {
                    PreserveContext::Stocks => Some(PreserveContext::Stock),
                    PreserveContext::Groups => Some(PreserveContext::Group),
                    PreserveContext::Members => Some(PreserveContext::Text),
                    _ => None,
                };
                let mut sequence = Vec::new();
                if let Some(next) = next {
                    while let Some(value) = access.next_element_seed(PreserveSeed(next))? {
                        sequence.push(value);
                    }
                } else {
                    while let Some(value) = access.next_element::<Value>()? {
                        sequence.push(value);
                    }
                }
                Ok(Value::Sequence(sequence))
            }
        }
        if matches!(self.0, PreserveContext::Text) {
            deserializer.deserialize_string(PreserveVisitor(self.0))
        } else {
            deserializer.deserialize_any(PreserveVisitor(self.0))
        }
    }
}

fn parse_data_yaml(bytes: &[u8]) -> Result<ParsedData> {
    if bytes.len() > MAX_YAML_BYTES {
        return Err(Error::Yaml("文件超过 16 MiB 限制".into()));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Yaml("文件不是 UTF-8".into()))?;
    // code 是标识而不是浮点数。直接先解析为 Value 会把 1.000680 变成 1.00068、
    // 把未加引号的 000001 变成 1；用字段种子保留 YAML 标量的原始文本。
    let value: Value = if text.trim().is_empty() {
        Value::Mapping(Mapping::new())
    } else {
        serde_yaml_ng::from_str::<Value>(text)
            .map_err(|e| Error::Yaml(format!("解析失败（{}）", yaml_location(&e))))?;
        PreserveSeed(PreserveContext::Root)
            .deserialize(serde_yaml_ng::Deserializer::from_str(text))
            .map_err(|e| Error::Yaml(format!("解析失败（{}）", yaml_location(&e))))?
    };
    let root = match value {
        Value::Null => Mapping::new(),
        Value::Mapping(map) => map,
        _ => return Err(Error::Yaml("根节点必须是映射".into())),
    };
    let mut result = ParsedData {
        loaded: DataLoad {
            watchlist: Watchlist::default(),
            missing: false,
            migrated_legacy_codes: false,
            migrations: vec![],
            group_all_position_present: false,
            warnings: vec![],
        },
        root,
        stock_extras: BTreeMap::new(),
        group_extras: BTreeMap::new(),
        opaque_stocks: vec![],
        opaque_groups: vec![],
        opaque_members: BTreeMap::new(),
    };
    let version = get(&result.root, "ver").or_else(|| get(&result.root, "version"));
    if let Some(version) = version {
        let version = integer(version).ok_or_else(|| Error::Yaml("ver 必须是整数".into()))?;
        if !(0..=1).contains(&version) {
            return Err(Error::Yaml("不支持的文档版本，原文件保持不变".into()));
        }
    }
    if let Some(position) = get(&result.root, "group_all_position") {
        let position = integer(position)
            .filter(|v| *v >= 0)
            .ok_or_else(|| Error::Yaml("group_all_position 必须为非负整数".into()))?;
        result.loaded.watchlist.group_all_position =
            usize::try_from(position).map_err(|_| Error::Yaml("分组位置超出范围".into()))?;
        result.loaded.group_all_position_present = true;
    }
    if let Some(stocks) = get(&result.root, "stocks").cloned() {
        let stocks = stocks
            .as_sequence()
            .ok_or_else(|| Error::Yaml("stocks 必须是序列".into()))?;
        for (index, row) in stocks.iter().enumerate() {
            let Some(map) = row.as_mapping() else {
                result.opaque_stocks.push(row.clone());
                result
                    .loaded
                    .warnings
                    .push(format!("第 {} 条证券不是映射，已保留原始条目", index + 1));
                continue;
            };
            let Some(raw) = get(map, "code")
                .or_else(|| get(map, "security"))
                .and_then(scalar)
            else {
                result.opaque_stocks.push(row.clone());
                result
                    .loaded
                    .warnings
                    .push(format!("第 {} 条证券缺少代码，已保留原始条目", index + 1));
                continue;
            };
            let Some(security) = migrate(&raw, &mut result.loaded) else {
                result.opaque_stocks.push(row.clone());
                result.loaded.warnings.push(format!(
                    "第 {} 条证券代码无法解析，已保留原始条目",
                    index + 1
                ));
                continue;
            };
            let name = get(map, "name").and_then(scalar).unwrap_or_default();
            let cost = get(map, "cost")
                .and_then(number)
                .filter(|n| n.is_finite() && *n > 0.0);
            let mut extra = map.clone();
            for key in ["code", "security", "name", "cost"] {
                extra.remove(Value::String(key.into()));
            }
            result.stock_extras.entry(security.clone()).or_insert(extra);
            result.loaded.watchlist.stocks.push(WatchItem {
                security,
                name,
                cost,
            });
        }
    }
    if let Some(groups) = get(&result.root, "groups").cloned() {
        let groups = groups
            .as_sequence()
            .ok_or_else(|| Error::Yaml("groups 必须是序列".into()))?;
        for (index, row) in groups.iter().enumerate() {
            let Some(map) = row.as_mapping() else {
                result.opaque_groups.push(row.clone());
                continue;
            };
            let Some(name) = get(map, "name").and_then(scalar).filter(|n| !n.is_empty()) else {
                result.opaque_groups.push(row.clone());
                result
                    .loaded
                    .warnings
                    .push(format!("第 {} 个分组缺少名称，已保留原始条目", index + 1));
                continue;
            };
            let mut stock_codes = Vec::new();
            if let Some(members) = get(map, "stocks").or_else(|| get(map, "stock_codes")) {
                let members = members.as_sequence().ok_or_else(|| {
                    Error::Yaml(format!("第 {} 个分组的 stocks 必须是序列", index + 1))
                })?;
                for member in members {
                    if let Some(security) =
                        scalar(member).and_then(|s| migrate(&s, &mut result.loaded))
                    {
                        stock_codes.push(security);
                    } else {
                        result
                            .opaque_members
                            .entry(name.clone())
                            .or_default()
                            .push(member.clone());
                    }
                }
            }
            let mut extra = map.clone();
            for key in ["name", "stocks", "stock_codes"] {
                extra.remove(Value::String(key.into()));
            }
            result.group_extras.entry(name.clone()).or_insert(extra);
            result
                .loaded
                .watchlist
                .groups
                .push(StockGroup { name, stock_codes });
        }
    }
    result.loaded.watchlist.normalize();
    result.loaded.migrated_legacy_codes = !result.loaded.migrations.is_empty();
    Ok(result)
}

fn migrate(raw: &str, loaded: &mut DataLoad) -> Option<SecurityId> {
    let security = SecurityId::parse(raw).ok()?;
    let canonical = security.canonical();
    if raw != canonical
        && !loaded
            .migrations
            .iter()
            .any(|m| m.from == raw && m.to == canonical)
    {
        loaded.migrations.push(CodeMigration {
            from: raw.into(),
            to: canonical,
        });
    }
    Some(security)
}

fn emit_document(watchlist: &Watchlist, previous: &ParsedData) -> Result<String> {
    let mut root = Mapping::new();
    put(&mut root, "ver", Value::Number(1.into()));
    // 显式写 0 也可同步“所有”组回到首位，避免旧版省略值导致跨设备回退错误。
    put(
        &mut root,
        "group_all_position",
        Value::Number((watchlist.group_all_position as u64).into()),
    );
    let mut stocks = Vec::with_capacity(watchlist.stocks.len() + previous.opaque_stocks.len());
    for item in &watchlist.stocks {
        let mut row = Mapping::new();
        let code = item.security.canonical();
        put(&mut row, "code", Value::String(code.clone()));
        let name = item.name.trim();
        if !name.is_empty() && name != code {
            put(&mut row, "name", Value::String(name.into()));
        }
        if let Some(cost) = item.cost.filter(|v| v.is_finite() && *v > 0.) {
            // 旧 YAML 的成本固定六位小数；字符串既保留精度也可由 yaml-cpp as<double> 读取。
            put(&mut row, "cost", Value::String(format!("{cost:.6}")));
        }
        if let Some(extra) = previous.stock_extras.get(&item.security) {
            append_unknown(&mut row, extra);
        }
        stocks.push(Value::Mapping(row));
    }
    stocks.extend(previous.opaque_stocks.iter().cloned());
    put(&mut root, "stocks", Value::Sequence(stocks));
    let mut groups = Vec::new();
    for group in &watchlist.groups {
        if group.name.trim().is_empty() {
            continue;
        }
        let mut row = Mapping::new();
        put(&mut row, "name", Value::String(group.name.trim().into()));
        let mut members: Vec<Value> = group
            .stock_codes
            .iter()
            .map(|code| Value::String(code.canonical()))
            .collect();
        if let Some(opaque) = previous.opaque_members.get(&group.name) {
            members.extend(opaque.iter().cloned());
        }
        put(&mut row, "stocks", Value::Sequence(members));
        if let Some(extra) = previous.group_extras.get(&group.name) {
            append_unknown(&mut row, extra);
        }
        groups.push(Value::Mapping(row));
    }
    groups.extend(previous.opaque_groups.iter().cloned());
    if !groups.is_empty() {
        put(&mut root, "groups", Value::Sequence(groups));
    }
    for (key, value) in &previous.root {
        if !matches!(
            key.as_str(),
            Some("ver" | "version" | "stocks" | "groups" | "group_all_position")
        ) {
            root.insert(key.clone(), value.clone());
        }
    }
    let mut text = serde_yaml_ng::to_string(&Value::Mapping(root))
        .map_err(|_| Error::Yaml("无法生成文档".into()))?;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}
fn get<'a>(map: &'a Mapping, key: &str) -> Option<&'a Value> {
    map.get(Value::String(key.into()))
}
fn put(map: &mut Mapping, key: &str, value: Value) {
    map.insert(Value::String(key.into()), value);
}
fn append_unknown(map: &mut Mapping, extras: &Mapping) {
    for (key, value) in extras {
        map.entry(key.clone()).or_insert_with(|| value.clone());
    }
}
fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.trim().into()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(v) => Some(v.to_string()),
        _ => None,
    }
}
fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())
}
fn integer(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str()?.trim().parse().ok())
}
fn yaml_location(error: &serde_yaml_ng::Error) -> String {
    error
        .location()
        .map(|l| format!("第 {} 行，第 {} 列", l.line(), l.column()))
        .unwrap_or_else(|| "语法或重复键错误".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn security(code: &str) -> SecurityId {
        SecurityId::parse(code).unwrap()
    }
    #[test]
    fn all_legacy_identifiers_costs_and_order_migrate_offline() {
        let yaml = "ver: 1\ngroup_all_position: 1\nstocks:\n  - {code: sh600519, name: 贵州茅台, cost: '123.456789'}\n  - {code: sz000001, name: 平安银行, cost: .nan}\n  - {code: hk00700, name: 腾讯, cost: -1}\n  - {code: '113.IFn0', name: 期货}\n  - {code: 1.000688, name: 科创50}\n  - {code: 1.000680, name: 科创综指}\n  - {code: 90.BK0420, name: 旧板块}\ngroups:\n  - name: 第二组\n    stocks: [hk00700, sh600519, 90.BK0420]\n  - name: 第一组\n    stocks: [1.000688, 1.000680]\n";
        let parsed = parse_data_yaml(yaml.as_bytes()).unwrap();
        let list = &parsed.loaded.watchlist;
        assert_eq!(list.stocks.len(), 7);
        assert_eq!(list.stocks[0].security, security("tdx:main:1:600519"));
        assert_eq!(list.stocks[0].cost, Some(123.456789));
        assert_eq!(list.stocks[1].cost, None);
        assert_eq!(list.stocks[2].cost, None);
        assert_eq!(list.stocks[4].security.symbol(), "000688");
        assert_eq!(list.stocks[5].security.symbol(), "000680");
        assert!(!list.stocks[6].security.is_supported());
        assert_eq!(list.groups[0].stock_codes[0], security("tdx:ex:31:00700"));
        assert_eq!(list.groups[1].name, "第一组");
        assert!(parsed.loaded.migrated_legacy_codes);
        let canonical = emit_document(list, &parsed).unwrap();
        assert_eq!(
            parse_data_yaml(canonical.as_bytes())
                .unwrap()
                .loaded
                .watchlist,
            *list
        );
    }
    #[test]
    fn unquoted_numeric_identifiers_preserve_all_leading_and_trailing_zeroes() {
        let text = "ver: 1\nstocks:\n  - code: 1.000680\n  - code: 1.000688\n  - code: 000001\n  - code: 00700\ngroups:\n  - name: 保真\n    stocks: [1.000680, 1.000688, 000001, 00700]\n";
        let parsed = parse_data_yaml(text.as_bytes()).unwrap();
        assert_eq!(
            parsed
                .loaded
                .watchlist
                .stocks
                .iter()
                .map(|item| item.security.canonical())
                .collect::<Vec<_>>(),
            [
                "tdx:main:1:000680",
                "tdx:main:1:000688",
                "tdx:main:0:000001",
                "tdx:ex:31:00700"
            ]
        );
        assert_eq!(parsed.loaded.watchlist.groups[0].stock_codes.len(), 4);
        assert_eq!(
            parsed.loaded.watchlist.groups[0].stock_codes[0].symbol(),
            "000680"
        );
    }
    #[test]
    fn saving_filtered_edits_preserves_hidden_sources_and_group_order() {
        let dir = tempfile::tempdir().unwrap();
        let store = DataStore::new(dir.path().join("data.yaml"));
        store.save_text("ver: 1\nstocks:\n  - {code: 90.BK0420, name: Legacy, metadata: keep}\n  - {code: 'tdx:main:0:000001', name: Active}\ngroups:\n  - {name: Mixed, stocks: [90.BK0420, 'tdx:main:0:000001']}\nfuture_setting: keep\n").unwrap();
        let list = Watchlist {
            version: 1,
            stocks: vec![WatchItem::new(security("tdx:main:1:600519"), "New")],
            groups: vec![StockGroup {
                name: "Mixed".into(),
                stock_codes: vec![security("tdx:main:1:600519")],
            }],
            group_all_position: 1,
        };
        let report = store.save(&list).unwrap();
        assert!(report.backup.is_some());
        let loaded = store.load().unwrap().watchlist;
        assert_eq!(
            loaded
                .stocks
                .iter()
                .map(|v| v.security.canonical())
                .collect::<Vec<_>>(),
            ["tdx:main:1:600519", "90.BK0420"]
        );
        assert_eq!(
            loaded.groups[0].stock_codes,
            vec![security("tdx:main:1:600519"), security("90.BK0420")]
        );
        let text = store.load_text().unwrap();
        assert!(text.contains("metadata: keep"));
        assert!(text.contains("future_setting: keep"));
        store.save_groups(&[], 0).unwrap();
        assert!(store.load().unwrap().watchlist.groups.is_empty());
    }
    #[test]
    fn corrupt_files_and_failed_remote_validation_never_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.yaml");
        let store = DataStore::new(&path);
        for bytes in [
            b"stocks: [unterminated".as_slice(),
            b"stocks: wrong_type",
            b"- root_sequence",
            b"ver: 99\nstocks: []",
        ] {
            fs::write(&path, bytes).unwrap();
            assert!(store.load().is_err());
            assert!(store.save(&Watchlist::default()).is_err());
            assert!(store.save_text("ver: 1\nstocks: []").is_err());
            assert!(store.bootstrap().is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
        fs::remove_file(&path).unwrap();
        store.bootstrap().unwrap();
        let before = fs::read(&path).unwrap();
        assert!(store.save_text("bad: [").is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
    }
    #[test]
    fn missing_blank_and_legacy_canonical_yaml_names_stay_empty() {
        for yaml in [
            "ver: 1\nstocks:\n  - code: tdx:main:1:688256\n",
            "ver: 1\nstocks: [{code: 'tdx:main:1:688256', name: ''}]\n",
            "ver: 1\nstocks: [{code: 'tdx:main:1:688256', name: '   '}]\n",
            "ver: 1\nstocks: [{code: 'tdx:main:1:688256', name: ' tdx:main:1:688256 '}]\n",
        ] {
            let parsed = parse_data_yaml(yaml.as_bytes()).unwrap();
            let item = &parsed.loaded.watchlist.stocks[0];
            assert_eq!(item.security, security("tdx:main:1:688256"));
            assert!(item.name.is_empty(), "{yaml}");
            assert_eq!(item.custom_name(), None);
            assert_eq!(item.display_name(Some(" 合成市场名 ")), "合成市场名");
            assert_eq!(item.display_name(None), "688256");
            let emitted = emit_document(&parsed.loaded.watchlist, &parsed).unwrap();
            assert!(!emitted.contains("name:"), "{emitted}");
            assert_eq!(
                parse_data_yaml(emitted.as_bytes())
                    .unwrap()
                    .loaded
                    .watchlist,
                parsed.loaded.watchlist
            );
        }
    }
    #[test]
    fn duplicate_yaml_rows_fill_missing_names_without_overwriting_custom_names() {
        for (first_name, later_name, expected) in [
            ("", ", name: ' 合成自选名 '", "合成自选名"),
            (", name: '   '", ", name: '合成自选名'", "合成自选名"),
            (
                ", name: 'tdx:main:1:688256'",
                ", name: '合成自选名'",
                "合成自选名",
            ),
            ("", "", ""),
            (", name: '合成首选名'", ", name: '合成后续名'", "合成首选名"),
            (", name: '688256'", ", name: '合成后续名'", "688256"),
        ] {
            let yaml = format!(
                "ver: 1\nstocks:\n  - {{code: 'tdx:main:1:688256'{first_name}}}\n  - {{code: 'tdx:main:1:688256'{later_name}, cost: 12.5}}\n"
            );
            let parsed = parse_data_yaml(yaml.as_bytes()).unwrap();
            let list = &parsed.loaded.watchlist;
            assert_eq!(list.stocks.len(), 1, "{yaml}");
            assert_eq!(list.stocks[0].name, expected, "{yaml}");
            assert_eq!(list.stocks[0].cost, Some(12.5));
            let emitted = emit_document(list, &parsed).unwrap();
            assert_eq!(
                parse_data_yaml(emitted.as_bytes())
                    .unwrap()
                    .loaded
                    .watchlist,
                *list
            );
        }
    }
    #[test]
    fn data_store_round_trips_do_not_persist_display_fallback_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.yaml");
        let store = DataStore::new(&path);
        let yaml = "ver: 1\nstocks:\n  - code: tdx:main:1:688256\n";
        fs::write(&path, yaml).unwrap();
        let list = store.load_watchlist().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), yaml);
        assert!(list.stocks[0].name.is_empty());
        assert_eq!(list.stocks[0].display_name(None), "688256");
        assert_eq!(
            list.stocks[0].display_name(Some("合成市场名")),
            "合成市场名"
        );

        let canonical = DataStore::canonicalize_text(yaml).unwrap();
        assert!(!canonical.contains("name:"), "{canonical}");
        store.save_text(&canonical).unwrap();
        store.save(&list).unwrap();
        store.save_stocks(&list.stocks).unwrap();
        store.save_groups(&[], 0).unwrap();

        let saved = fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("name:"), "{saved}");
        let synced = store.load_text().unwrap();
        assert!(!synced.contains("name:"), "{synced}");
        store.save_text(&synced).unwrap();
        assert_eq!(store.load_watchlist().unwrap(), list);
    }
    #[test]
    fn custom_yaml_names_including_explicit_symbols_survive_market_display_and_saving() {
        let dir = tempfile::tempdir().unwrap();
        let store = DataStore::new(dir.path().join("data.yaml"));
        for (raw_name, expected) in [
            (" 合成自选名 ", "合成自选名"),
            (" 688256 ", "688256"),
            (" tdx:main:1:600519 ", "tdx:main:1:600519"),
        ] {
            store
                .save_text(&format!(
                    "ver: 1\nstocks: [{{code: 'tdx:main:1:688256', name: '{raw_name}'}}]\n"
                ))
                .unwrap();
            let list = store.load_watchlist().unwrap();
            let item = &list.stocks[0];
            assert_eq!(item.name, expected);
            assert_eq!(item.custom_name(), Some(expected));
            assert_eq!(item.display_name(Some("合成市场名")), expected);
            store.save(&list).unwrap();
            let saved = store.load_text().unwrap();
            assert!(saved.contains("name:"), "{saved}");
            assert_eq!(store.load_watchlist().unwrap(), list);
        }
    }
    #[test]
    fn empty_unknown_and_unparseable_entries_are_retained() {
        let dir = tempfile::tempdir().unwrap();
        let store = DataStore::new(dir.path().join("data.yaml"));
        store.save_text("stocks:\n  - {code: invalid-identifier, retained: true}\n  - {code: sh600519}\ngroups:\n  - name: A\n    stocks: [invalid-identifier]\n").unwrap();
        assert_eq!(store.load().unwrap().watchlist.stocks.len(), 1);
        store.save_stocks(&[]).unwrap();
        let text = store.load_text().unwrap();
        assert!(text.contains("invalid-identifier"));
        assert!(text.contains("retained: true"));
    }
}
