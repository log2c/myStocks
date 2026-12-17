use std::path::PathBuf;

/// 错误信息不包含 HTTP 请求正文、凭证或远端返回的私密文件内容。
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{operation}失败（{path}）：{source}")]
    Io {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("无效的 INI（第 {line} 行）：{reason}")]
    Ini { line: usize, reason: String },
    #[error("无效的 watchlist.yaml：{0}")]
    Yaml(String),
    #[error("现有文件损坏，已保持原样：{path}（{reason}）")]
    CorruptFile { path: PathBuf, reason: String },
    #[error("文件在读取后被其他程序修改，未覆盖：{0}")]
    ConcurrentModification(PathBuf),
    #[error("无效配置：{0}")]
    Config(String),
    #[error("HTTP {operation} 请求失败：{kind}")]
    Network {
        operation: String,
        kind: &'static str,
    },
    #[error("HTTP {operation} 返回状态 {status}")]
    HttpStatus { operation: String, status: u16 },
    #[error("HTTP {operation} 返回状态 {status}（GitHub：{reason}）")]
    HttpStatusReason {
        operation: String,
        status: u16,
        reason: &'static str,
    },
    #[error("{operation} 返回格式不正确：{reason}")]
    Payload { operation: String, reason: String },
    #[error("响应超过允许的 {limit} 字节（{operation}）")]
    BodyTooLarge { operation: String, limit: usize },
    #[error("操作已取消")]
    Canceled,
    #[error("远端数据已改变，需要重新选择同步方向")]
    SyncConflict,
    #[error("无法取得 {0} 的路径")]
    MissingPath(&'static str),
}

impl Error {
    pub(crate) fn io(
        operation: &'static str,
        path: impl Into<PathBuf>,
        source: std::io::Error,
    ) -> Self {
        Self::Io {
            operation,
            path: path.into(),
            source,
        }
    }

    pub(crate) fn network(operation: impl Into<String>, source: &reqwest::Error) -> Self {
        let kind = if source.is_timeout() {
            "超时"
        } else if source.is_connect() {
            "无法连接"
        } else if source.is_redirect() {
            "重定向被拒绝"
        } else if source.is_body() {
            "响应读取中断"
        } else if source.is_builder() {
            "请求参数无效"
        } else {
            "传输错误"
        };
        Self::Network {
            operation: operation.into(),
            kind,
        }
    }

    pub(crate) fn payload(operation: impl Into<String>, reason: impl Into<String>) -> Self {
        Self::Payload {
            operation: operation.into(),
            reason: reason.into(),
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;
