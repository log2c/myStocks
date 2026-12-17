//! Explicit, read-only conversion of old data.yaml documents. Normal storage never uses this reader.

use crate::{Error, Result, atomic_file::WriteReport, storage::CodeMigration};
use mystocks_domain::{SecurityId, StockGroup, WatchItem, Watchlist};
use serde::Deserialize;
use std::collections::BTreeSet;

const MAX_YAML_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct LegacyImportReport {
    pub write: WriteReport,
    pub stocks_added: usize,
    pub stocks_existing: usize,
    pub groups_added: usize,
    pub memberships_added: usize,
    pub migrations: Vec<CodeMigration>,
    pub warnings: Vec<String>,
}
impl LegacyImportReport {
    pub fn summary(&self) -> String {
        let mut text = format!(
            "旧自选导入完成：新增 {} 个证券，保留 {} 个已有证券，新增 {} 个分组、{} 个成员；{}",
            self.stocks_added,
            self.stocks_existing,
            self.groups_added,
            self.memberships_added,
            self.write.path.display(),
        );
        if let Some(backup) = &self.write.backup {
            text.push_str(&format!("；备份：{}", backup.display()));
        }
        for warning in &self.warnings {
            text.push_str("；");
            text.push_str(warning);
        }
        text
    }
}

pub(crate) struct LegacyDocument {
    pub watchlist: Watchlist,
    pub migrations: Vec<CodeMigration>,
    pub warnings: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyFile {
    #[serde(default = "version_one", alias = "ver")]
    version: u32,
    stocks: Vec<LegacyStock>,
    #[serde(default)]
    groups: Vec<LegacyGroup>,
    #[serde(default)]
    group_all_position: usize,
}
fn version_one() -> u32 {
    1
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyStock {
    // String asks YAML for the original scalar text, before numeric conversion.
    #[serde(alias = "security")]
    code: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    cost: Option<LegacyCost>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum LegacyCost {
    Number(f64),
    Text(String),
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyGroup {
    name: String,
    #[serde(default, alias = "stocks", alias = "stockCodes")]
    stock_codes: Vec<String>,
}

pub(crate) fn parse_legacy(bytes: &[u8]) -> Result<LegacyDocument> {
    if bytes.len() > MAX_YAML_BYTES {
        return Err(Error::Yaml("旧文件超过 16 MiB 限制".into()));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Yaml("旧文件不是 UTF-8".into()))?;
    let doc: LegacyFile = serde_yaml_ng::from_str(text)
        .map_err(|e| Error::Yaml(format!("旧自选 YAML 解析失败：{e}")))?;
    if doc.version > 1 {
        return Err(Error::Yaml("不支持的旧文档版本（仅支持 0 或 1）".into()));
    }
    let mut result = LegacyDocument {
        watchlist: Watchlist::default(),
        migrations: Vec::new(),
        warnings: Vec::new(),
    };
    let mut unsupported = BTreeSet::new();
    for (index, row) in doc.stocks.into_iter().enumerate() {
        let security = parse_code(&row.code, &mut result.migrations, &mut unsupported)?;
        let cost = match row.cost {
            None => None,
            Some(cost) => {
                let number = match cost {
                    LegacyCost::Number(value) => Some(value),
                    LegacyCost::Text(value) => value.trim().parse::<f64>().ok(),
                }
                .filter(|value| value.is_finite() && *value > 0.)
                .ok_or_else(|| {
                    Error::Yaml(format!("第 {} 条证券成本必须为有限正数或 null", index + 1))
                })?;
                Some(number)
            }
        };
        result.watchlist.stocks.push(WatchItem {
            security,
            name: row.name,
            cost,
        });
    }
    for row in doc.groups {
        if row.name.trim().is_empty() {
            return Err(Error::Yaml("旧分组名称不能为空".into()));
        }
        let mut stock_codes = Vec::new();
        for code in row.stock_codes {
            stock_codes.push(parse_code(&code, &mut result.migrations, &mut unsupported)?);
        }
        result.watchlist.groups.push(StockGroup {
            name: row.name,
            stock_codes,
        });
    }
    result.watchlist.normalize();
    if doc.group_all_position > result.watchlist.groups.len() {
        return Err(Error::Yaml("group_all_position 超出导入分组范围".into()));
    }
    result.watchlist.group_all_position = doc.group_all_position;
    for code in unsupported {
        result.warnings.push(format!(
            "未支持代码 {code} 已保留为占位符，不请求行情，也不会猜测 TDX 映射"
        ));
    }
    Ok(result)
}

fn parse_code(
    raw: &str,
    migrations: &mut Vec<CodeMigration>,
    unsupported: &mut BTreeSet<String>,
) -> Result<SecurityId> {
    let security =
        SecurityId::parse(raw).map_err(|e| Error::Yaml(format!("旧证券代码 {raw:?} 无效：{e}")))?;
    let canonical = security.canonical();
    if !security.is_supported() {
        unsupported.insert(canonical.clone());
    }
    let migration = CodeMigration {
        from: raw.into(),
        to: canonical,
    };
    if migration.from != migration.to && !migrations.contains(&migration) {
        migrations.push(migration);
    }
    Ok(security)
}

/// Current rows win even when their name/cost is empty; only group membership is unioned.
pub(crate) fn merge_legacy(
    current: &Watchlist,
    legacy: &Watchlist,
    target_exists: bool,
) -> Watchlist {
    let mut next = current.clone();
    for item in &legacy.stocks {
        if next.get(&item.security).is_none() {
            next.stocks.push(item.clone());
        }
    }
    for group in &legacy.groups {
        if let Some(existing) = next
            .groups
            .iter_mut()
            .find(|existing| existing.name == group.name)
        {
            for code in &group.stock_codes {
                if !existing.stock_codes.contains(code) {
                    existing.stock_codes.push(code.clone());
                }
            }
        } else {
            next.groups.push(group.clone());
        }
    }
    if !target_exists {
        next.group_all_position = legacy.group_all_position;
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DataStore, atomic_file::backup_path};
    use std::fs;

    #[test]
    fn imports_repository_data_fixture() {
        let parsed = parse_legacy(include_bytes!("../../../data.yaml")).unwrap();
        assert_eq!(
            parsed.watchlist.stocks[0].security.canonical(),
            "tdx:main:1:600519"
        );
        assert_eq!(parsed.watchlist.stocks[0].name, "贵州茅台");
    }

    #[test]
    fn scalar_text_preserves_ids_names_and_all_group_aliases() {
        let source = "ver: 1\ngroup_all_position: 2\nstocks:\n  - {code: 1.000680, name: 000680, cost: '123.456789'}\n  - {code: '1.000680'}\n  - {code: 000001}\n  - {security: 00700}\n  - {code: '113.IFn0'}\n  - {code: 90.BK0420, name: 旧板块, cost: 1.5}\ngroups:\n  - {name: 一, stocks: [1.000680, '1.000680', 000001, 00700]}\n  - {name: 二, stockCodes: [90.BK0420]}\n  - {name: 三, stock_codes: ['113.IFn0']}\n";
        let parsed = parse_legacy(source.as_bytes()).unwrap();
        let list = parsed.watchlist;
        assert_eq!(
            list.stocks
                .iter()
                .map(|s| s.security.canonical())
                .collect::<Vec<_>>(),
            [
                "tdx:main:1:000680",
                "tdx:main:0:000001",
                "tdx:ex:31:00700",
                "tdx:ex:29:IFNL8",
                "90.BK0420"
            ]
        );
        assert_eq!(list.stocks[0].name, "000680");
        assert_eq!(list.stocks[0].cost, Some(123.456789));
        assert_eq!(list.stocks[4].name, "旧板块");
        assert_eq!(list.stocks[4].cost, Some(1.5));
        assert_eq!(
            list.groups[0].stock_codes,
            list.stocks[..3]
                .iter()
                .map(|s| s.security.clone())
                .collect::<Vec<_>>()
        );
        assert_eq!(list.groups[1].stock_codes[0], list.stocks[4].security);
        assert_eq!(list.group_all_position, 2);
        assert_eq!(parsed.warnings.len(), 1);
        assert!(parsed.warnings[0].contains("90.BK0420"));
        assert!(
            parsed
                .migrations
                .iter()
                .any(|m| m.from == "1.000680" && m.to == "tdx:main:1:000680")
        );
    }

    #[test]
    fn explicit_merge_preserves_current_fields_order_position_and_backup() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("data.yaml");
        let path = dir.path().join("watchlist.yaml");
        let store = DataStore::new(&path);
        store.save_text("version: 1\ngroup_all_position: 1\nstocks:\n  - {security: 'tdx:main:1:600519', name: Current, cost: 5.5}\n  - {security: 'tdx:main:0:000001'}\n  - {security: 90.BK0420, name: ExistingLegacy}\ngroups:\n  - {name: Current, stock_codes: ['tdx:main:1:600519']}\n  - {name: Shared, stock_codes: ['tdx:main:0:000001']}\n").unwrap();
        let before = fs::read(&path).unwrap();
        let source_text = "ver: 1\ngroup_all_position: 0\nstocks:\n  - {code: sh600519, name: Imported, cost: 9}\n  - {code: sz000001, name: MustNotFill, cost: 10}\n  - {code: hk00700, name: 腾讯, cost: '300.123456'}\n  - {code: hk00700, name: Duplicate, cost: 1}\n  - {code: 90.BK0420, name: Replaced}\ngroups:\n  - {name: Shared, stocks: [hk00700, sz000001, 90.BK0420]}\n  - {name: New, stock_codes: [hk00700]}\n";
        fs::write(&source, source_text).unwrap();
        let report = store.import_legacy(&source).unwrap();
        assert_eq!(
            (
                report.stocks_added,
                report.stocks_existing,
                report.groups_added,
                report.memberships_added
            ),
            (1, 3, 1, 3)
        );
        assert_eq!(fs::read(report.write.backup.unwrap()).unwrap(), before);
        assert_eq!(fs::read_to_string(&source).unwrap(), source_text);
        let list = store.load_watchlist().unwrap();
        assert_eq!(list.stocks[0].name, "Current");
        assert_eq!(list.stocks[0].cost, Some(5.5));
        assert_eq!(list.stocks[1].name, "");
        assert_eq!(list.stocks[1].cost, None);
        assert_eq!(list.stocks[2].name, "ExistingLegacy");
        assert_eq!(list.stocks[3].name, "腾讯");
        assert_eq!(list.stocks[3].cost, Some(300.123456));
        assert_eq!(list.group_all_position, 1);
        assert_eq!(
            list.groups
                .iter()
                .map(|g| g.name.as_str())
                .collect::<Vec<_>>(),
            ["Current", "Shared", "New"]
        );
        assert_eq!(
            list.groups[1]
                .stock_codes
                .iter()
                .map(|s| s.canonical())
                .collect::<Vec<_>>(),
            ["tdx:main:0:000001", "tdx:ex:31:00700", "90.BK0420"]
        );
        let imported = fs::read(&path).unwrap();
        let again = store.import_legacy(&source).unwrap();
        assert!(!again.write.changed);
        assert_eq!(
            (
                again.stocks_added,
                again.groups_added,
                again.memberships_added
            ),
            (0, 0, 0)
        );
        assert_eq!(fs::read(&path).unwrap(), imported);
        assert_eq!(fs::read(backup_path(&path)).unwrap(), before);
    }

    #[test]
    fn missing_target_uses_import_position_without_bootstrap_and_retains_group_only_codes() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("data.yaml");
        let store = DataStore::new(dir.path().join("watchlist.yaml"));
        fs::write(&source, "version: 0\nstocks: []\ngroups: [{name: Only, stockCodes: [90.BK0420]}]\ngroup_all_position: 1\n").unwrap();
        let report = store.import_legacy(&source).unwrap();
        assert!(report.write.backup.is_none());
        assert_eq!(report.warnings.len(), 1);
        let loaded = store.load_watchlist().unwrap();
        assert!(loaded.stocks.is_empty());
        assert_eq!(loaded.version, 1);
        assert_eq!(loaded.group_all_position, 1);
        assert_eq!(loaded.groups[0].stock_codes[0].canonical(), "90.BK0420");
        assert!(store.load_text().unwrap().contains("stock_codes:"));
    }

    #[test]
    fn malformed_source_rejects_entire_import_without_touching_files() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("data.yaml");
        let path = dir.path().join("watchlist.yaml");
        let store = DataStore::new(&path);
        store.save_text("version: 1\nstocks: []\n").unwrap();
        fs::write(backup_path(&path), "previous backup").unwrap();
        let before = fs::read(&path).unwrap();
        for text in [
            "",
            "null",
            "- root_sequence",
            "ver: 1",
            "stocks: wrong",
            "stocks: [unterminated",
            "ver: 2\nstocks: []",
            "ver: -1\nstocks: []",
            "stocks: [null]",
            "stocks: [{}]",
            "stocks: [{code: sh600519}, {code: not-a-security}]",
            "stocks: [{code: sh600519, cost: -1}]",
            "stocks: [{code: sh600519, cost: 0}]",
            "stocks: [{code: sh600519, cost: .nan}]",
            "stocks: [{code: sh600519, cost: .inf}]",
            "stocks: [{code: sh600519, cost: 'bad'}]",
            "stocks: [{code: [sh600519]}]",
            "stocks: [{code: true}]",
            "stocks: [{code: sh600519, name: []}]",
            "stocks: []\ngroups: [null]",
            "stocks: []\ngroups: [{name: ' '}]",
            "stocks: []\ngroups: [{name: G, stocks: wrong}]",
            "stocks: []\ngroups: [{name: G, stocks: [bad]}]",
            "stocks: []\ngroup_all_position: -1",
            "stocks: []\ngroup_all_position: 1",
            "stocks: []\ngroup_all_position: 1.5",
            "stocks: []\nunknown: keep",
            "stocks: [{code: sh600519, metadata: keep}]",
            "stocks: []\ngroups: [{name: G, other: keep}]",
            "stocks: []\nstocks: []",
            "ver: 1\nversion: 1\nstocks: []",
            "stocks: [{code: sh600519, security: sz000001}]",
            "stocks: []\ngroups: [{name: G, stocks: [], stock_codes: []}]",
            "stocks: []\n---\nstocks: []",
        ] {
            fs::write(&source, text).unwrap();
            assert!(store.import_legacy(&source).is_err(), "accepted {text:?}");
            assert_eq!(fs::read(&path).unwrap(), before, "{text:?}");
            assert_eq!(
                fs::read_to_string(backup_path(&path)).unwrap(),
                "previous backup"
            );
            assert_eq!(fs::read_to_string(&source).unwrap(), text);
        }
        for bytes in [vec![0xff, 0xfe], vec![b' '; MAX_YAML_BYTES + 1]] {
            fs::write(&source, &bytes).unwrap();
            assert!(store.import_legacy(&source).is_err());
            assert_eq!(fs::read(&source).unwrap(), bytes);
            assert_eq!(fs::read(&path).unwrap(), before);
        }
    }

    #[test]
    fn corrupt_current_target_and_source_aliases_are_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("data.yaml");
        let path = dir.path().join("watchlist.yaml");
        let store = DataStore::new(&path);
        fs::write(&source, "stocks: [{code: sh600519}]").unwrap();
        fs::write(&path, "ver: 1\nstocks: [{code: sz000001}]\n").unwrap();
        let before = fs::read(&path).unwrap();
        assert!(store.import_legacy(&source).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(!backup_path(&path).exists());
        assert!(store.import_legacy(&path).is_err());
        fs::write(backup_path(&path), "stocks: []").unwrap();
        assert!(store.import_legacy(backup_path(&path)).is_err());
        assert_eq!(
            fs::read_to_string(backup_path(&path)).unwrap(),
            "stocks: []"
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(
            store
                .import_legacy(dir.path().join("missing.yaml"))
                .is_err()
        );
    }
}
