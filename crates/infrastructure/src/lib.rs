//! 与旧版 Qt 客户端兼容的持久化和网络服务。
//!
//! 所有 I/O 都由显式方法触发；构造服务不会访问用户目录、发起请求或上传数据。

pub mod atomic_file;
pub mod config;
pub mod diagnostics;
pub mod eastmoney;
pub mod error;
pub mod gist;
pub mod http;
mod legacy_import;
mod log_files;
pub mod logging;
pub mod paths;
pub mod qt_ini;
mod redaction;
pub mod storage;
pub mod ths;
pub mod updater;

pub use config::{ConfigLoad, ConfigStore, ConnectionConfig, WatchIndexes};
pub use eastmoney::{
    EastMoneyBoardItem, EastMoneyBoardKind, EastMoneyBoardSort, EastMoneyEndpoints,
};
pub use error::{Error, Result};
pub use http::HttpClient;
pub use legacy_import::LegacyImportReport;
pub use paths::{AppPaths, DesktopPlatform, PathContext};
pub use storage::{DataLoad, DataStore};
pub use ths::ThsClient;
pub use updater::Updater;
