//! 有界后台文件日志及 tracing 适配。GUI 线程只做脱敏和非阻塞入队，不写盘。

use crate::{Error, Result};
use chrono::Local;
use mystocks_domain::LogConfig;
use std::{
    fs::{File, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::JoinHandle,
    time::Duration,
};
use tracing::{
    Event, Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::{Layer, layer::Context, prelude::*};

const QUEUE_CAPACITY: usize = 1024;
const MAX_LINE_BYTES: usize = 16 * 1024;
const FLUSH_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum LogLevel {
    Debug = 0,
    Info = 1,
    Warn = 2,
    Error = 3,
    Fatal = 4,
}
impl LogLevel {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "debug" => Self::Debug,
            "warn" | "warning" => Self::Warn,
            "error" | "critical" => Self::Error,
            _ => Self::Info,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
            Self::Fatal => "FATAL",
        }
    }
}
struct Record {
    date: String,
    line: String,
}
enum Command {
    Record(Record),
    Flush(SyncSender<()>),
    Shutdown(SyncSender<()>),
}
struct Inner {
    directory: PathBuf,
    sender: SyncSender<Command>,
    enqueue: Mutex<()>,
    worker: Mutex<Option<JoinHandle<()>>>,
    enabled: AtomicBool,
    minimum: AtomicU8,
    closed: AtomicBool,
    dropped: Arc<AtomicU64>,
    worker_error: Arc<Mutex<Option<String>>>,
}
#[derive(Clone)]
pub struct FileLogger {
    inner: Arc<Inner>,
}
impl std::fmt::Debug for FileLogger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileLogger")
            .field("directory", &self.inner.directory)
            .field("dropped", &self.dropped_records())
            .finish_non_exhaustive()
    }
}
impl FileLogger {
    pub fn new(directory: impl Into<PathBuf>, config: &LogConfig) -> Result<Self> {
        Self::with_stderr(directory, config, true)
    }
    pub fn with_stderr(
        directory: impl Into<PathBuf>,
        config: &LogConfig,
        mirror_stderr: bool,
    ) -> Result<Self> {
        let directory = directory.into();
        if directory.as_os_str().is_empty() {
            return Err(Error::MissingPath("日志目录"));
        }
        std::fs::create_dir_all(&directory)
            .map_err(|e| Error::io("创建日志目录", &directory, e))?;
        let (sender, receiver) = mpsc::sync_channel(QUEUE_CAPACITY);
        let dropped = Arc::new(AtomicU64::new(0));
        let worker_error = Arc::new(Mutex::new(None));
        let worker_directory = directory.clone();
        let error = worker_error.clone();
        let worker = std::thread::Builder::new()
            .name("mystocks-log-writer".into())
            .spawn(move || write_worker(receiver, &worker_directory, mirror_stderr, error))
            .map_err(|e| Error::io("启动日志写入线程", &directory, e))?;
        Ok(Self {
            inner: Arc::new(Inner {
                directory,
                sender,
                enqueue: Mutex::new(()),
                worker: Mutex::new(Some(worker)),
                enabled: AtomicBool::new(config.enabled),
                minimum: AtomicU8::new(LogLevel::parse(&config.level) as u8),
                closed: AtomicBool::new(false),
                dropped,
                worker_error,
            }),
        })
    }
    pub fn directory(&self) -> &Path {
        &self.inner.directory
    }
    pub fn set_config(&self, config: &LogConfig) {
        self.inner.enabled.store(config.enabled, Ordering::Relaxed);
        self.inner
            .minimum
            .store(LogLevel::parse(&config.level) as u8, Ordering::Relaxed);
    }
    pub fn dropped_records(&self) -> u64 {
        self.inner.dropped.load(Ordering::Relaxed)
    }
    pub fn log(&self, level: LogLevel, message: &str) -> Result<()> {
        if level != LogLevel::Fatal
            && (!self.inner.enabled.load(Ordering::Relaxed)
                || (level as u8) < self.inner.minimum.load(Ordering::Relaxed))
        {
            return Ok(());
        }
        if self.inner.closed.load(Ordering::Acquire) {
            return Err(Error::Config("日志服务已关闭".into()));
        }
        let now = Local::now();
        let message = redact_message(message)
            .replace('\r', "\\r")
            .replace('\n', "\\n");
        let line = bounded(format!(
            "[{}][{}] {}\n",
            now.format("%Y-%m-%d %H:%M:%S%.3f"),
            level.name(),
            message
        ));
        // try_lock/try_send 都不等待磁盘或队列；过载只累计计数，不递归记录错误。
        let Ok(_guard) = self.inner.enqueue.try_lock() else {
            self.inner.dropped.fetch_add(1, Ordering::Relaxed);
            return Ok(());
        };
        if self.inner.closed.load(Ordering::Acquire) {
            return Err(Error::Config("日志服务已关闭".into()));
        }
        match self.inner.sender.try_send(Command::Record(Record {
            date: now.format("%Y%m%d").to_string(),
            line,
        })) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => {
                self.inner.dropped.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
            Err(TrySendError::Disconnected(_)) => Err(Error::Config("日志写入线程已停止".into())),
        }
    }
    /// 等待调用前已入队日志落盘；请由服务层后台关闭流程调用，不在 tracing on_event 中调用。
    pub fn flush(&self) -> Result<()> {
        if self.inner.closed.load(Ordering::Acquire) {
            return self.worker_result();
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        self.inner
            .sender
            .send(Command::Flush(sender))
            .map_err(|_| Error::Config("日志写入线程已停止".into()))?;
        receiver
            .recv()
            .map_err(|_| Error::Config("日志刷新未完成".into()))?;
        self.worker_result()
    }
    /// 排空队列、fsync 并回收线程；可重复调用，全部 clone 共享关闭状态。
    pub fn shutdown(&self) -> Result<()> {
        let mut worker = self
            .inner
            .worker
            .lock()
            .map_err(|_| Error::Config("日志线程锁损坏".into()))?;
        if let Some(handle) = worker.take() {
            let _guard = self
                .inner
                .enqueue
                .lock()
                .map_err(|_| Error::Config("日志队列锁损坏".into()))?;
            self.inner.closed.store(true, Ordering::Release);
            let (sender, receiver) = mpsc::sync_channel(1);
            let sent = self.inner.sender.send(Command::Shutdown(sender)).is_ok();
            drop(_guard);
            if sent {
                let _ = receiver.recv();
            }
            handle
                .join()
                .map_err(|_| Error::Config("日志写入线程异常退出".into()))?;
        }
        self.worker_result()
    }
    pub async fn flush_async(&self) -> Result<()> {
        let logger = self.clone();
        tokio::task::spawn_blocking(move || logger.flush())
            .await
            .map_err(|_| Error::Config("日志刷新任务失败".into()))?
    }
    pub async fn shutdown_async(&self) -> Result<()> {
        let logger = self.clone();
        tokio::task::spawn_blocking(move || logger.shutdown())
            .await
            .map_err(|_| Error::Config("日志关闭任务失败".into()))?
    }
    fn worker_result(&self) -> Result<()> {
        let error = self
            .inner
            .worker_error
            .lock()
            .map_err(|_| Error::Config("日志状态锁损坏".into()))?;
        if let Some(error) = error.as_ref() {
            Err(Error::Config(error.clone()))
        } else {
            Ok(())
        }
    }
    pub fn install_global(&self) -> Result<()> {
        tracing::subscriber::set_global_default(tracing_subscriber::registry().with(self.layer()))
            .map_err(|_| Error::Config("全局 tracing subscriber 已安装".into()))
    }
    pub fn layer(&self) -> FileLogLayer {
        FileLogLayer {
            logger: self.clone(),
        }
    }
}

struct Output {
    date: String,
    file: BufWriter<File>,
}
fn write_worker(
    receiver: Receiver<Command>,
    directory: &Path,
    mirror_stderr: bool,
    error: Arc<Mutex<Option<String>>>,
) {
    let mut output: Option<Output> = None;
    loop {
        match receiver.recv_timeout(FLUSH_INTERVAL) {
            Ok(Command::Record(record)) => {
                if output.as_ref().is_none_or(|out| out.date != record.date) {
                    if let Some(out) = output.as_mut() {
                        remember_error(out.file.flush(), &error);
                    }
                    let path = directory.join(format!("myStocks_{}.log", record.date));
                    match OpenOptions::new().append(true).create(true).open(path) {
                        Ok(file) => {
                            output = Some(Output {
                                date: record.date,
                                file: BufWriter::with_capacity(64 * 1024, file),
                            })
                        }
                        Err(err) => {
                            remember_error(Err(err), &error);
                            output = None;
                        }
                    }
                }
                if let Some(out) = output.as_mut() {
                    remember_error(out.file.write_all(record.line.as_bytes()), &error);
                }
                if mirror_stderr {
                    let _ = std::io::stderr().write_all(record.line.as_bytes());
                }
            }
            Ok(Command::Flush(done)) => {
                flush_output(&mut output, &error);
                let _ = done.send(());
            }
            Ok(Command::Shutdown(done)) => {
                flush_output(&mut output, &error);
                let _ = done.send(());
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(out) = output.as_mut() {
                    remember_error(out.file.flush(), &error);
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                flush_output(&mut output, &error);
                break;
            }
        }
    }
}
fn flush_output(output: &mut Option<Output>, error: &Mutex<Option<String>>) {
    if let Some(out) = output.as_mut() {
        remember_error(
            out.file.flush().and_then(|_| out.file.get_ref().sync_all()),
            error,
        );
    }
}
fn remember_error(result: std::io::Result<()>, error: &Mutex<Option<String>>) {
    if result.is_err()
        && let Ok(mut error) = error.lock()
    {
        *error = Some("后台日志写入失败，请检查目录权限和可用空间".into());
    }
}
fn bounded(mut text: String) -> String {
    if text.len() > MAX_LINE_BYTES {
        let mut end = MAX_LINE_BYTES - 20;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str(" …<truncated>\n");
    }
    text
}

#[derive(Clone)]
pub struct FileLogLayer {
    logger: FileLogger,
}
impl<S: Subscriber> Layer<S> for FileLogLayer {
    fn on_event(&self, event: &Event<'_>, _context: Context<'_, S>) {
        let level = match *event.metadata().level() {
            tracing::Level::DEBUG | tracing::Level::TRACE => LogLevel::Debug,
            tracing::Level::INFO => LogLevel::Info,
            tracing::Level::WARN => LogLevel::Warn,
            tracing::Level::ERROR => LogLevel::Error,
        };
        if !self.logger.inner.enabled.load(Ordering::Relaxed)
            || (level as u8) < self.logger.inner.minimum.load(Ordering::Relaxed)
        {
            return;
        }
        let mut visitor = SafeVisitor {
            fields: Vec::new(),
            bytes: 0,
        };
        event.record(&mut visitor);
        let _ = self.logger.log(
            level,
            &format!("{} {}", event.metadata().target(), visitor.fields.join(" ")),
        );
    }
}
struct SafeVisitor {
    fields: Vec<String>,
    bytes: usize,
}
impl SafeVisitor {
    fn push(&mut self, value: String) {
        if self.bytes < MAX_LINE_BYTES {
            let value = bounded(value);
            self.bytes += value.len();
            self.fields.push(value);
        }
    }
}
impl Visit for SafeVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if secret_field(field.name()) {
            self.push(format!("{}=<redacted>", field.name()));
        } else {
            self.push(format!(
                "{}={}",
                field.name(),
                redact_message(&format!("{value:?}"))
            ));
        }
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        if secret_field(field.name()) {
            self.push(format!("{}=<redacted>", field.name()));
        } else {
            self.push(format!("{}={}", field.name(), redact_message(value)));
        }
    }
}
fn secret_field(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "token",
        "password",
        "secret",
        "authorization",
        "cookie",
        "credential",
        "body",
        "content",
    ]
    .iter()
    .any(|word| lower.contains(word))
}
pub fn redact_message(message: &str) -> String {
    let mut output = String::with_capacity(message.len().min(MAX_LINE_BYTES));
    let mut redact_next = false;
    for (index, word) in message.split_whitespace().enumerate() {
        if output.len() >= MAX_LINE_BYTES {
            output.push_str(" …<truncated>");
            break;
        }
        if index > 0 {
            output.push(' ');
        }
        let lower = word.to_ascii_lowercase();
        let token_prefix = ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"]
            .iter()
            .any(|prefix| lower.contains(prefix));
        if redact_next || token_prefix {
            output.push_str("<redacted>");
            redact_next = false;
            continue;
        }
        if lower == "bearer" {
            output.push_str("Bearer");
            redact_next = true;
            continue;
        }
        if let Some((name, _)) = word.split_once('=').or_else(|| word.split_once(':'))
            && secret_field(name.trim_matches(['"', '\'', '{', ',']))
        {
            output.push_str(name);
            output.push_str("=<redacted>");
            continue;
        }
        output.push_str(word);
    }
    bounded(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn level_reload_daily_output_and_token_redaction() {
        let dir = tempfile::tempdir().unwrap();
        let logger = FileLogger::with_stderr(
            dir.path(),
            &LogConfig {
                enabled: true,
                level: "warn".into(),
            },
            false,
        )
        .unwrap();
        logger.log(LogLevel::Info, "hidden").unwrap();
        logger
            .log(LogLevel::Warn, "Bearer ghp_fixture-secret")
            .unwrap();
        logger.set_config(&LogConfig {
            enabled: false,
            level: "debug".into(),
        });
        logger.log(LogLevel::Error, "disabled").unwrap();
        logger.log(LogLevel::Fatal, "fatal is retained").unwrap();
        logger.flush().unwrap();
        logger.shutdown().unwrap();
        logger.shutdown().unwrap();
        let path = std::fs::read_dir(dir.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let text = std::fs::read_to_string(path).unwrap();
        assert!(!text.contains("hidden"));
        assert!(!text.contains("disabled"));
        assert!(!text.contains("fixture-secret"));
        assert!(text.contains("fatal is retained"));
    }
    #[test]
    fn bounded_queue_drops_without_blocking_and_shutdown_drains() {
        let dir = tempfile::tempdir().unwrap();
        let logger = FileLogger::with_stderr(
            dir.path(),
            &LogConfig {
                enabled: true,
                level: "debug".into(),
            },
            false,
        )
        .unwrap();
        let guard = logger.inner.enqueue.lock().unwrap();
        logger
            .log(LogLevel::Error, "drop during contention")
            .unwrap();
        drop(guard);
        assert_eq!(logger.dropped_records(), 1);
        logger
            .log(LogLevel::Error, "accepted before shutdown")
            .unwrap();
        logger.shutdown().unwrap();
        assert!(logger.log(LogLevel::Error, "after shutdown").is_err());
        let path = std::fs::read_dir(dir.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert!(
            std::fs::read_to_string(path)
                .unwrap()
                .contains("accepted before shutdown")
        );
        assert!(redact_message(&"x".repeat(1024 * 1024)).len() <= MAX_LINE_BYTES);
    }
}
