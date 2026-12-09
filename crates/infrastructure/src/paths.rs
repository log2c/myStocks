use crate::{Error, Result};
use std::{
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DesktopPlatform {
    MacOs,
    Windows,
    Linux,
}

impl DesktopPlatform {
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

/// 将环境作为参数注入，测试不需要改 HOME，也不会访问真实用户目录。
#[derive(Clone, Debug)]
pub struct PathContext {
    pub platform: DesktopPlatform,
    pub home: PathBuf,
    pub organization: String,
    pub application: String,
    pub environment: BTreeMap<String, String>,
    pub qt_test_mode: bool,
    /// 沙盒中的 Qt/Foundation/Windows KnownFolder 路径可由平台层显式传入。
    pub cache_location: Option<PathBuf>,
    pub app_data_location: Option<PathBuf>,
    pub downloads_location: Option<PathBuf>,
}

impl PathContext {
    pub fn from_environment() -> Result<Self> {
        let environment: BTreeMap<String, String> = std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
            .collect();
        let home = environment
            .get(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .ok_or(Error::MissingPath("用户主目录"))?;
        Ok(Self {
            platform: DesktopPlatform::current(),
            home,
            organization: "myStocks".into(),
            application: "myStocks".into(),
            environment,
            qt_test_mode: false,
            cache_location: None,
            app_data_location: None,
            downloads_location: None,
        })
    }

    fn env_path(&self, key: &str) -> Option<PathBuf> {
        self.environment
            .get(key)
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    }

    fn append_names(&self, base: PathBuf) -> PathBuf {
        let base = if self.organization.is_empty() {
            base
        } else {
            base.join(&self.organization)
        };
        if self.application.is_empty() {
            base
        } else {
            base.join(&self.application)
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppPaths {
    pub settings_file: PathBuf,
    pub data_file: PathBuf,
    pub cache_dir: PathBuf,
    pub log_dir: PathBuf,
    pub downloads_dir: PathBuf,
}

impl AppPaths {
    /// 只计算路径，不创建目录。兼容 Qt 6 QStandardPaths 的 organization/application 两层规则。
    pub fn resolve(context: &PathContext) -> Result<Self> {
        if context.home.as_os_str().is_empty() {
            return Err(Error::MissingPath("用户主目录"));
        }
        for component in [&context.organization, &context.application] {
            if Path::new(component)
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
            {
                return Err(Error::Config("组织名和应用名不能包含路径分隔符".into()));
            }
        }
        let home = &context.home;
        let (cache_dir, app_data_dir, settings_file) = match context.platform {
            DesktopPlatform::MacOs => {
                let root = if context.qt_test_mode {
                    home.join(".qttest")
                } else {
                    home.to_path_buf()
                };
                let cache = context
                    .cache_location
                    .clone()
                    .unwrap_or_else(|| context.append_names(root.join("Library/Caches")));
                let data = context.app_data_location.clone().unwrap_or_else(|| {
                    context.append_names(root.join("Library/Application Support"))
                });
                let settings = cache.join("settings.ini");
                (cache, data, settings)
            }
            DesktopPlatform::Windows => {
                let local = context
                    .env_path("LOCALAPPDATA")
                    .unwrap_or_else(|| home.join("AppData/Local"));
                let roaming = context
                    .env_path("APPDATA")
                    .unwrap_or_else(|| home.join("AppData/Roaming"));
                let local = if context.qt_test_mode {
                    local.join("qttest")
                } else {
                    local
                };
                let roaming = if context.qt_test_mode {
                    roaming.join("qttest")
                } else {
                    roaming
                };
                let cache = context
                    .cache_location
                    .clone()
                    .unwrap_or_else(|| context.append_names(local).join("cache"));
                let data = context
                    .app_data_location
                    .clone()
                    .unwrap_or_else(|| context.append_names(roaming));
                let settings = cache.join("settings.ini");
                (cache, data, settings)
            }
            DesktopPlatform::Linux => {
                let cache_base = if context.qt_test_mode {
                    home.join(".qttest/cache")
                } else {
                    context
                        .env_path("XDG_CACHE_HOME")
                        .unwrap_or_else(|| home.join(".cache"))
                };
                let config_base = if context.qt_test_mode {
                    home.join(".qttest/config")
                } else {
                    context
                        .env_path("XDG_CONFIG_HOME")
                        .unwrap_or_else(|| home.join(".config"))
                };
                let data_base = if context.qt_test_mode {
                    home.join(".qttest/share")
                } else {
                    context
                        .env_path("XDG_DATA_HOME")
                        .unwrap_or_else(|| home.join(".local/share"))
                };
                let cache = context
                    .cache_location
                    .clone()
                    .unwrap_or_else(|| context.append_names(cache_base));
                let data = context
                    .app_data_location
                    .clone()
                    .unwrap_or_else(|| context.append_names(data_base));
                // Unix QSettings NativeFormat 是 INI；应用名后缀为 .conf，不是 settings.ini。
                let config = if context.organization.is_empty() {
                    config_base
                } else {
                    config_base.join(&context.organization)
                };
                (
                    cache,
                    data,
                    config.join(format!("{}.conf", context.application)),
                )
            }
        };
        let data_dir = if context.qt_test_mode {
            app_data_dir.join("myStocks-test-data")
        } else {
            home.join(".myStocks")
        };
        let log_dir = match context.platform {
            DesktopPlatform::MacOs => home.join("Library/Logs/myStocks"),
            DesktopPlatform::Windows => context
                .env_path("LOCALAPPDATA")
                .map(|p| p.join("myStocks/logs"))
                .unwrap_or_else(|| home.join(".local/share/myStocks/logs")),
            DesktopPlatform::Linux => home.join(".local/share/myStocks/logs"),
        };
        let downloads_dir = context
            .downloads_location
            .clone()
            .or_else(|| {
                context
                    .environment
                    .get("XDG_DOWNLOAD_DIR")
                    .and_then(|s| expand_download_dir(s, home))
            })
            .unwrap_or_else(|| home.join("Downloads"));
        Ok(Self {
            settings_file,
            data_file: data_dir.join("data.yaml"),
            cache_dir,
            log_dir: if context.qt_test_mode {
                data_dir.join("logs")
            } else {
                log_dir
            },
            downloads_dir,
        })
    }

    /// 所有测试和便携实例可直接使用此入口，绝不读取用户环境或默认配置。
    pub fn isolated(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        Self {
            settings_file: root.join("config/settings.ini"),
            data_file: root.join("data/data.yaml"),
            cache_dir: root.join("cache"),
            log_dir: root.join("logs"),
            downloads_dir: root.join("downloads"),
        }
    }

    pub fn discover() -> Result<Self> {
        Self::resolve(&PathContext::from_environment()?)
    }
}

fn expand_download_dir(value: &str, home: &Path) -> Option<PathBuf> {
    let value = value.trim().trim_matches('"');
    let path = if value == "$HOME" {
        home.to_path_buf()
    } else if let Some(tail) = value
        .strip_prefix("$HOME/")
        .or_else(|| value.strip_prefix("${HOME}/"))
    {
        home.join(tail)
    } else {
        PathBuf::from(value)
    };
    path.is_absolute().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(r"C:\isolated")
        } else {
            PathBuf::from("/isolated")
        }
    }

    fn joined(base: &Path, parts: &[&str]) -> PathBuf {
        parts
            .iter()
            .fold(base.to_path_buf(), |path, part| path.join(part))
    }

    fn context(platform: DesktopPlatform) -> PathContext {
        PathContext {
            platform,
            home: root().join("home"),
            organization: "myStocks".into(),
            application: "myStocks".into(),
            environment: BTreeMap::new(),
            qt_test_mode: false,
            cache_location: None,
            app_data_location: None,
            downloads_location: None,
        }
    }

    #[test]
    fn exact_qt_paths_and_legacy_data_location() {
        let root = root();
        let mac = AppPaths::resolve(&context(DesktopPlatform::MacOs)).unwrap();
        assert_eq!(
            mac.settings_file,
            joined(
                &root,
                &[
                    "home",
                    "Library",
                    "Caches",
                    "myStocks",
                    "myStocks",
                    "settings.ini"
                ]
            )
        );
        assert_eq!(
            mac.data_file,
            joined(&root, &["home", ".myStocks", "data.yaml"])
        );
        let linux = AppPaths::resolve(&context(DesktopPlatform::Linux)).unwrap();
        assert_eq!(
            linux.settings_file,
            joined(&root, &["home", ".config", "myStocks", "myStocks.conf"])
        );
        let mut windows = context(DesktopPlatform::Windows);
        windows.environment.insert(
            "LOCALAPPDATA".into(),
            root.join("local").to_string_lossy().into_owned(),
        );
        assert_eq!(
            AppPaths::resolve(&windows).unwrap().settings_file,
            joined(
                &root,
                &["local", "myStocks", "myStocks", "cache", "settings.ini"]
            )
        );
    }

    #[test]
    fn xdg_test_mode_and_platform_overrides() {
        let root = root();
        let mut linux = context(DesktopPlatform::Linux);
        linux.environment.insert(
            "XDG_CONFIG_HOME".into(),
            root.join("custom/config").to_string_lossy().into_owned(),
        );
        linux.environment.insert(
            "XDG_CACHE_HOME".into(),
            root.join("custom/cache").to_string_lossy().into_owned(),
        );
        assert_eq!(
            AppPaths::resolve(&linux).unwrap().settings_file,
            joined(&root, &["custom", "config", "myStocks", "myStocks.conf"])
        );
        linux.qt_test_mode = true;
        let paths = AppPaths::resolve(&linux).unwrap();
        assert_eq!(
            paths.data_file,
            joined(
                &root,
                &[
                    "home",
                    ".qttest",
                    "share",
                    "myStocks",
                    "myStocks",
                    "myStocks-test-data",
                    "data.yaml",
                ]
            )
        );
        assert!(!paths.log_dir.starts_with(root.join("home/.local")));
        let mut mac = context(DesktopPlatform::MacOs);
        mac.cache_location = Some(root.join("sandbox/Cache"));
        assert_eq!(
            AppPaths::resolve(&mac).unwrap().settings_file,
            joined(&root, &["sandbox", "Cache", "settings.ini"])
        );
    }
}
