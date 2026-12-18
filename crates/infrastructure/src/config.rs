//! Typed TOML configuration persistence with atomic replacement.

use crate::{
    Error, Result,
    atomic_file::{FileTransaction, WriteReport, read_optional},
};
use mystocks_domain::{Config, LogConfig, NetworkConfig, SecurityId, TdxConfig, WatchItem};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct ConfigLoad {
    pub config: Config,
    pub missing: bool,
    pub migrations: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ConnectionConfig {
    pub network: NetworkConfig,
    pub tdx: TdxConfig,
    pub language: String,
    pub log: LogConfig,
}
impl ConnectionConfig {
    pub fn into_config(self) -> Config {
        Config {
            network: self.network,
            tdx: self.tdx,
            appearance: mystocks_domain::AppearanceConfig {
                language: self.language,
                ..Default::default()
            },
            log: self.log,
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug)]
pub struct WatchIndexes {
    pub items: Vec<WatchItem>,
    pub hidden: Vec<WatchItem>,
    pub missing: bool,
    pub migrated: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ConfigDocument {
    config: Config,
    watch_indexes: Option<Vec<WatchItem>>,
}

#[derive(Clone, Debug)]
pub struct ConfigStore {
    path: PathBuf,
}
impl ConfigStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn load(&self) -> Result<ConfigLoad> {
        let bytes = read_optional(&self.path)?;
        let doc =
            parse_config(bytes.as_deref().unwrap_or_default()).map_err(|e| self.corrupt(e))?;
        Ok(ConfigLoad {
            config: doc.config,
            missing: bytes.is_none(),
            migrations: vec![],
            warnings: vec![],
        })
    }
    pub fn load_config(&self) -> Result<Config> {
        Ok(self.load()?.config)
    }
    pub fn load_connection(&self) -> Result<ConnectionConfig> {
        let config = self.load()?.config;
        Ok(ConnectionConfig {
            network: config.network,
            tdx: config.tdx,
            language: config.appearance.language,
            log: config.log,
        })
    }
    pub fn save(&self, config: &Config) -> Result<WriteReport> {
        self.update(|doc| {
            doc.config = config.for_persistence();
            Ok(())
        })
    }
    pub fn save_with_indexes(&self, config: &Config, items: &[WatchItem]) -> Result<WriteReport> {
        self.update(|doc| {
            doc.config = config.for_persistence();
            doc.watch_indexes = Some(preserve_unsupported(
                items,
                doc.watch_indexes.as_deref().unwrap_or_default(),
            ));
            Ok(())
        })
    }
    pub fn load_watch_indexes(&self) -> Result<WatchIndexes> {
        let bytes = read_optional(&self.path)?;
        let doc =
            parse_config(bytes.as_deref().unwrap_or_default()).map_err(|e| self.corrupt(e))?;
        let missing = bytes.is_none();
        let source = match doc.watch_indexes {
            Some(items) => items,
            None if missing => default_indexes(),
            None => Vec::new(),
        };
        let (items, hidden): (Vec<_>, Vec<_>) = source
            .into_iter()
            .partition(|i| i.security.is_supported() && i.security.is_predefined_index());
        Ok(WatchIndexes {
            items,
            hidden,
            missing,
            migrated: false,
        })
    }
    pub fn save_watch_indexes(&self, items: &[WatchItem]) -> Result<WriteReport> {
        self.update(|doc| {
            doc.watch_indexes = Some(preserve_unsupported(
                items,
                doc.watch_indexes.as_deref().unwrap_or_default(),
            ));
            Ok(())
        })
    }
    pub fn save_sync_state(
        &self,
        local_time: &str,
        remote_updated_at: &str,
    ) -> Result<WriteReport> {
        self.update(|doc| {
            doc.config.sync.gist_last_sync_time = local_time.into();
            doc.config.sync.gist_remote_updated_at = remote_updated_at.into();
            Ok(())
        })
    }
    fn update(&self, edit: impl FnOnce(&mut ConfigDocument) -> Result<()>) -> Result<WriteReport> {
        let transaction = FileTransaction::begin(&self.path)?;
        let mut doc = parse_config(transaction.original().unwrap_or_default())
            .map_err(|e| self.corrupt(e))?;
        edit(&mut doc)?;
        doc.config = doc.config.for_persistence();
        let text = toml::to_string_pretty(&doc)
            .map_err(|e| Error::Config(format!("配置序列化失败：{e}")))?;
        transaction.commit(text.as_bytes())
    }
    fn corrupt(&self, error: Error) -> Error {
        Error::CorruptFile {
            path: self.path.clone(),
            reason: error.to_string(),
        }
    }
}

fn parse_config(bytes: &[u8]) -> Result<ConfigDocument> {
    if bytes.is_empty() {
        return Ok(ConfigDocument::default());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Config("配置不是 UTF-8".into()))?;
    let mut doc: ConfigDocument =
        toml::from_str(text).map_err(|e| Error::Config(format!("TOML 解析失败：{e}")))?;
    doc.config.normalize();
    if !doc.config.tdx.remember_token {
        doc.config.tdx.token.clear();
    }
    Ok(doc)
}
fn preserve_unsupported(items: &[WatchItem], existing: &[WatchItem]) -> Vec<WatchItem> {
    let mut result = items.to_vec();
    let mut seen: BTreeSet<_> = result.iter().map(|i| i.security.clone()).collect();
    result.extend(
        existing
            .iter()
            .filter(|i| !i.security.is_supported() && seen.insert(i.security.clone()))
            .cloned(),
    );
    result
}
fn default_indexes() -> Vec<WatchItem> {
    [
        ("tdx:main:1:000001", "上证指数"),
        ("tdx:main:0:399006", "创业板指"),
        ("tdx:main:1:000688", "科创50"),
    ]
    .into_iter()
    .filter_map(|(code, name)| {
        SecurityId::parse(code)
            .ok()
            .map(|id| WatchItem::new(id, name))
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn typed_toml_roundtrip_secret_policy_and_backup() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().join("config.toml"));
        let mut cfg = Config::default();
        cfg.network.proxy_host = "proxy.local".into();
        cfg.sync.gist_id = "abc".into();
        cfg.tdx.token = "secret".into();
        store.save(&cfg).unwrap();
        assert!(store.load_config().unwrap().tdx.token.is_empty());
        assert_eq!(store.load_config().unwrap().sync.gist_id, "abc");
        cfg.tdx.remember_token = true;
        store.save(&cfg).unwrap();
        assert_eq!(store.load_config().unwrap().tdx.token, "secret");
        assert!(store.path().with_file_name("config.toml.bak").exists());
        let text = fs::read_to_string(store.path()).unwrap();
        assert!(text.contains("[config."));
    }
    #[test]
    fn first_run_indexes_are_seeded_only_when_the_config_file_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let store = ConfigStore::new(&path);

        let initial = store.load_watch_indexes().unwrap();
        assert!(initial.missing);
        assert_eq!(
            initial
                .items
                .iter()
                .map(|item| (item.security.canonical(), item.name.as_str()))
                .collect::<Vec<_>>(),
            [
                ("tdx:main:1:000001".into(), "上证指数"),
                ("tdx:main:0:399006".into(), "创业板指"),
                ("tdx:main:1:000688".into(), "科创50"),
            ]
        );

        store.save(&Config::default()).unwrap();
        let existing_without_indexes = store.load_watch_indexes().unwrap();
        assert!(!existing_without_indexes.missing);
        assert!(existing_without_indexes.items.is_empty());

        store.save_watch_indexes(&[]).unwrap();
        let explicitly_empty = store.load_watch_indexes().unwrap();
        assert!(explicitly_empty.items.is_empty());
    }

    #[test]
    fn rejects_ini_without_compatibility_and_preserves_corrupt_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "[General]\npollMs=700\n").unwrap();
        let store = ConfigStore::new(&path);
        assert!(store.load().is_err());
        assert!(store.save(&Config::default()).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "[General]\npollMs=700\n");
    }
    #[test]
    fn settings_and_indexes_share_atomic_typed_document() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().join("config.toml"));
        let item = WatchItem::new(SecurityId::parse("tdx:main:1:000001").unwrap(), "index");
        store
            .save_with_indexes(&Config::default(), std::slice::from_ref(&item))
            .unwrap();
        assert_eq!(store.load_watch_indexes().unwrap().items, [item]);
    }
}
