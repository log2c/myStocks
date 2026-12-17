//! Typed YAML watchlist persistence with validation and atomic replacement.

use crate::{
    Error, Result,
    atomic_file::{FileTransaction, WriteReport, read_optional},
};
use mystocks_domain::{StockGroup, WatchItem, Watchlist};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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
    pub group_all_position_present: bool,
    pub warnings: Vec<String>,
}
#[derive(Clone, Debug)]
pub struct DataStore {
    path: PathBuf,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct WatchlistFile {
    version: u32,
    stocks: Vec<TypedWatchItem>,
    groups: Vec<TypedStockGroup>,
    group_all_position: Option<usize>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TypedWatchItem {
    security: mystocks_domain::SecurityId,
    #[serde(default)]
    name: String,
    #[serde(default)]
    cost: Option<f64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TypedStockGroup {
    name: String,
    #[serde(default)]
    stock_codes: Vec<mystocks_domain::SecurityId>,
}
impl From<WatchlistFile> for Watchlist {
    fn from(doc: WatchlistFile) -> Self {
        let mut list = Watchlist {
            version: doc.version,
            stocks: doc
                .stocks
                .into_iter()
                .map(|item| WatchItem {
                    security: item.security,
                    name: item.name,
                    cost: item.cost,
                })
                .collect(),
            groups: doc
                .groups
                .into_iter()
                .map(|group| StockGroup {
                    name: group.name,
                    stock_codes: group.stock_codes,
                })
                .collect(),
            group_all_position: doc.group_all_position.unwrap_or_default(),
        };
        list.normalize();
        list
    }
}
impl From<&Watchlist> for WatchlistFile {
    fn from(list: &Watchlist) -> Self {
        Self {
            version: list.version,
            stocks: list
                .stocks
                .iter()
                .map(|item| TypedWatchItem {
                    security: item.security.clone(),
                    name: item.name.clone(),
                    cost: item.cost,
                })
                .collect(),
            groups: list
                .groups
                .iter()
                .map(|group| TypedStockGroup {
                    name: group.name.clone(),
                    stock_codes: group.stock_codes.clone(),
                })
                .collect(),
            group_all_position: Some(list.group_all_position),
        }
    }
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
            None => Ok(empty_load(true)),
            Some(bytes) => parse_watchlist(&bytes)
                .map(|(list, present)| DataLoad {
                    watchlist: list,
                    missing: false,
                    migrated_legacy_codes: false,
                    migrations: vec![],
                    group_all_position_present: present,
                    warnings: vec![],
                })
                .map_err(|e| self.corrupt(e)),
        }
    }
    pub fn load_watchlist(&self) -> Result<Watchlist> {
        Ok(self.load()?.watchlist)
    }
    pub fn bootstrap(&self) -> Result<DataLoad> {
        let tx = FileTransaction::begin(&self.path)?;
        if let Some(bytes) = tx.original() {
            return parse_watchlist(bytes)
                .map(|(watchlist, present)| DataLoad {
                    watchlist,
                    missing: false,
                    migrated_legacy_codes: false,
                    migrations: vec![],
                    group_all_position_present: present,
                    warnings: vec![],
                })
                .map_err(|e| self.corrupt(e));
        }
        let mut list = Watchlist::default();
        if let Ok(security) = mystocks_domain::SecurityId::parse("tdx:main:1:688256") {
            list.stocks.push(WatchItem::new(security, ""));
        }
        tx.commit(serialize_watchlist(&list)?.as_bytes())?;
        self.load()
    }
    pub fn save(&self, list: &Watchlist) -> Result<WriteReport> {
        self.update(|previous| {
            let mut next = list.clone();
            next.preserve_unsupported_from(previous);
            next
        })
    }
    pub fn save_stocks(&self, stocks: &[WatchItem]) -> Result<WriteReport> {
        self.update(|previous| {
            let mut next = previous.clone();
            next.stocks = stocks.to_vec();
            next.preserve_unsupported_from(previous);
            next
        })
    }
    pub fn save_groups(&self, groups: &[StockGroup], position: usize) -> Result<WriteReport> {
        self.update(|previous| {
            let mut next = previous.clone();
            next.groups = groups.to_vec();
            next.group_all_position = position;
            next.preserve_unsupported_from(previous);
            next
        })
    }
    pub fn load_text(&self) -> Result<String> {
        let bytes = read_optional(&self.path)?.ok_or_else(|| {
            Error::io(
                "读取 watchlist.yaml",
                &self.path,
                std::io::Error::new(std::io::ErrorKind::NotFound, "文件不存在"),
            )
        })?;
        let (list, _) = parse_watchlist(&bytes).map_err(|e| self.corrupt(e))?;
        serialize_watchlist(&list)
    }
    pub fn save_text(&self, text: &str) -> Result<WriteReport> {
        let (list, _) = parse_watchlist(text.as_bytes())?;
        let canonical = serialize_watchlist(&list)?;
        let tx = FileTransaction::begin(&self.path)?;
        if let Some(bytes) = tx.original() {
            parse_watchlist(bytes).map_err(|e| self.corrupt(e))?;
        }
        tx.commit(canonical.as_bytes())
    }
    pub fn canonicalize_text(text: &str) -> Result<String> {
        let (list, _) = parse_watchlist(text.as_bytes())?;
        serialize_watchlist(&list)
    }
    fn update(&self, edit: impl FnOnce(&Watchlist) -> Watchlist) -> Result<WriteReport> {
        let tx = FileTransaction::begin(&self.path)?;
        let previous = match tx.original() {
            Some(bytes) => parse_watchlist(bytes).map_err(|e| self.corrupt(e))?.0,
            None => Watchlist::default(),
        };
        let mut next = edit(&previous);
        next.normalize();
        let text = serialize_watchlist(&next)?;
        tx.commit(text.as_bytes())
    }
    fn corrupt(&self, error: Error) -> Error {
        Error::CorruptFile {
            path: self.path.clone(),
            reason: error.to_string(),
        }
    }
}
fn empty_load(missing: bool) -> DataLoad {
    DataLoad {
        watchlist: Watchlist::default(),
        missing,
        migrated_legacy_codes: false,
        migrations: vec![],
        group_all_position_present: false,
        warnings: vec![],
    }
}
fn parse_watchlist(bytes: &[u8]) -> Result<(Watchlist, bool)> {
    if bytes.len() > MAX_YAML_BYTES {
        return Err(Error::Yaml("文件超过 16 MiB 限制".into()));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Yaml("文件不是 UTF-8".into()))?;
    let doc: WatchlistFile = if text.trim().is_empty() {
        WatchlistFile::default()
    } else {
        serde_yaml_ng::from_str(text).map_err(|e| Error::Yaml(format!("YAML 解析失败：{e}")))?
    };
    let present = doc.group_all_position.is_some();
    Ok((doc.into(), present))
}
fn serialize_watchlist(list: &Watchlist) -> Result<String> {
    let mut text = serde_yaml_ng::to_string(&WatchlistFile::from(list))
        .map_err(|e| Error::Yaml(format!("YAML 序列化失败：{e}")))?;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn security(code: &str) -> mystocks_domain::SecurityId {
        mystocks_domain::SecurityId::parse(code).unwrap()
    }
    #[test]
    fn typed_yaml_roundtrip_order_cost_and_placeholders() {
        let input = "version: 1\ngroup_all_position: 1\nstocks:\n  - security: 'tdx:main:1:000001'\n    name: Bank\n    cost: 12.5\n  - security: '90.BK0420'\ngroups:\n  - name: Main\n    stock_codes: ['tdx:main:1:000001']\n";
        let list = DataStore::canonicalize_text(input).unwrap();
        let loaded = parse_watchlist(list.as_bytes()).unwrap().0;
        assert_eq!(loaded.stocks.len(), 2);
        assert_eq!(loaded.stocks[0].security, security("tdx:main:1:000001"));
        assert!(!loaded.stocks[1].security.is_supported());
        assert_eq!(loaded.group_all_position, 1);
        assert_eq!(
            loaded.groups[0].stock_codes,
            [security("tdx:main:1:000001")]
        );
    }
    #[test]
    fn rejects_old_yaml_shapes_and_does_not_overwrite_corrupt_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("watchlist.yaml");
        fs::write(&path, "ver: 1\nstocks: [{code: sh600519}]\n").unwrap();
        let store = DataStore::new(&path);
        assert!(store.load().is_err());
        assert!(store.save(&Watchlist::default()).is_err());
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            "ver: 1\nstocks: [{code: sh600519}]\n"
        );
    }
    #[test]
    fn atomic_write_backs_up_and_preserves_typed_placeholders_on_partial_edit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("watchlist.yaml");
        let store = DataStore::new(&path);
        store
            .save_text("version: 1\nstocks:\n  - security: '90.BK0420'\n  - security: 'tdx:main:1:600519'\n")
            .unwrap();
        let report = store.save_stocks(&[]).unwrap();
        assert!(report.backup.is_some());
        assert_eq!(store.load_watchlist().unwrap().stocks.len(), 1);
    }
    #[test]
    fn bad_syntax_and_wrong_types_are_rejected() {
        assert!(DataStore::canonicalize_text("stocks: wrong_type").is_err());
        assert!(DataStore::canonicalize_text("stocks: [unterminated").is_err());
        assert!(DataStore::canonicalize_text("stocks: [{security: not-a-security}]").is_err());
    }
}
