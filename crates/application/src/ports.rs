//! 应用依赖的端口。实现位于基础设施和可执行程序的组装层。

use crate::ui::{
    Candle, ChartPeriod, ConstituentView, KlineAdjustment, MarketView, RankedRow, TimelinePoint,
    UpdateInstallProgress, WatchEntry,
};
use async_trait::async_trait;
use mystocks_domain::{Config, QuotePatch, WatchItem, Watchlist};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug, thiserror::Error)]
#[error("{message}")]
pub struct ServiceError {
    pub message: String,
    pub retryable: bool,
}

impl ServiceError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: false,
        }
    }
    pub fn retryable(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: true,
        }
    }
}

pub type ServiceResult<T> = Result<T, ServiceError>;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkInterfaceChoice {
    pub value: String,
    pub label: String,
}

#[derive(Clone, Debug)]
pub struct LoadedState {
    pub config: Config,
    pub watchlist: Watchlist,
    pub indexes: Vec<WatchItem>,
    pub notices: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct QuoteBatch {
    pub patches: Vec<QuotePatch>,
    pub breadth: Option<mystocks_domain::MarketBreadthCounts>,
    pub errors: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct ChartData {
    /// API 返回的证券真实名称；不携带自选别名，缺失时保留已知名称。
    pub instrument_name: Option<String>,
    pub timeline: Vec<TimelinePoint>,
    pub trade_periods: Vec<crate::ui::ChartTradePeriod>,
    pub timeline_sessions: Vec<crate::ui::TimelineSession>,
    pub timeline_high: Option<f64>,
    pub timeline_low: Option<f64>,
    pub quote_updated_at_ms: Option<i64>,
    pub candles: Vec<Candle>,
    pub pre_close: Option<f64>,
    pub total_shares: Option<f64>,
    pub float_shares: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct RemoteData {
    pub content: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UpdateRelease {
    pub version: String,
    pub notes: String,
    pub download_url: String,
    pub filename: String,
}

#[derive(Clone, Debug, Default)]
pub struct DownloadProgress {
    pub downloaded: u64,
    pub total: Option<u64>,
}

/// 所有耗时操作均为异步；实现不能假定调用者位于图形线程。
#[async_trait]
pub trait AppServices: Send + Sync + 'static {
    async fn load(&self) -> ServiceResult<LoadedState>;
    async fn configure(&self, config: &Config) -> ServiceResult<()>;
    async fn network_interfaces(&self) -> ServiceResult<Vec<NetworkInterfaceChoice>> {
        Ok(Vec::new())
    }
    async fn prepare(&self, extended: bool) -> ServiceResult<String>;
    async fn save_config(&self, config: &Config, indexes: &[WatchItem]) -> ServiceResult<()>;
    async fn save_watchlist(&self, watchlist: &Watchlist) -> ServiceResult<()>;
    /// Explicitly merge an old data.yaml file; returns a user-visible summary and warnings.
    async fn import_legacy_watchlist(&self, _path: &str) -> ServiceResult<String> {
        Err(ServiceError::new("旧自选导入不受支持 (unsupported)"))
    }
    async fn quotes(&self, items: &[WatchItem], force: bool) -> ServiceResult<QuoteBatch>;
    async fn chart(
        &self,
        item: &WatchItem,
        period: ChartPeriod,
        adjustment: KlineAdjustment,
        cancel: CancellationToken,
    ) -> ServiceResult<ChartData>;
    async fn market(&self, force: bool) -> ServiceResult<MarketView>;
    async fn constituents(&self, code: &str, name: &str) -> ServiceResult<ConstituentView>;
    async fn search(&self, query: &str) -> ServiceResult<Vec<WatchEntry>>;
    async fn probe_servers(&self, extended: bool) -> ServiceResult<Vec<RankedRow>>;
    async fn trading_day(&self, hong_kong: bool) -> ServiceResult<bool>;
    async fn remote_fetch(&self) -> ServiceResult<RemoteData>;
    async fn remote_upload(&self, content: &str) -> ServiceResult<RemoteData>;
    async fn watchlist_text(&self) -> ServiceResult<String>;
    async fn replace_watchlist_text(&self, content: &str) -> ServiceResult<()>;
    async fn watchlist_modified(&self) -> ServiceResult<Option<std::time::SystemTime>>;
    async fn check_update(&self, beta: bool) -> ServiceResult<Option<UpdateRelease>>;
    async fn download_update(
        &self,
        release: &UpdateRelease,
        accelerated: bool,
        progress: mpsc::Sender<DownloadProgress>,
        cancel: CancellationToken,
    ) -> ServiceResult<PathBuf>;
    /// 安装已完成下载的更新并安排应用重启；不支持时由调用方保留手动打开入口。
    async fn install_update(
        &self,
        _path: PathBuf,
        _progress: mpsc::UnboundedSender<UpdateInstallProgress>,
    ) -> ServiceResult<()> {
        Err(ServiceError::new("自动安装更新不受支持 (unsupported)"))
    }
    /// 导出本地诊断信息，返回已完成导出的文件夹；默认实现不支持此功能。
    async fn export_diagnostics(&self) -> ServiceResult<PathBuf> {
        Err(ServiceError::new("诊断导出不受支持 (unsupported)"))
    }
    async fn open_path(&self, path: &str) -> ServiceResult<()>;
    async fn open_directory(&self, name: &str) -> ServiceResult<()>;
    async fn shutdown(&self);
}
