//! 进程启动时建立日志和紧急记录，生命周期独立于后台应用任务。
use anyhow::{Context, Result};
use mystocks_domain::LogConfig;
use mystocks_infrastructure::{
    diagnostics::{self, DiagnosticSession, PanicGuard},
    logging::{FileLogger, LogLevel, redact_message},
};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};

pub(crate) struct StartupDiagnostics {
    pub logger: FileLogger,
    pub session: DiagnosticSession,
    directory: PathBuf,
    _panic: Option<PanicGuard>,
    _native: Option<mystocks_platform::crash::Guard>,
}

impl StartupDiagnostics {
    pub fn install(directory: &Path) -> Result<Self> {
        fs::create_dir_all(directory).context("无法创建诊断日志目录")?;
        let logger = FileLogger::with_stderr(directory, &LogConfig::default(), false)
            .context("无法初始化普通日志")?;
        if let Err(error) = logger.install_global() {
            let _ = logger.log(LogLevel::Warn, &error.to_string());
        }
        let session = DiagnosticSession::new(env!("CARGO_PKG_VERSION"))?;
        let panic = match diagnostics::install_panic_hook(directory, &session) {
            Ok(guard) => Some(guard),
            Err(error) => {
                let _ = logger.log(
                    LogLevel::Error,
                    &format!("panic_handler_setup_failed: {error}"),
                );
                None
            }
        };
        let native_path = directory.join(format!("myStocks_native_{}.log", session.id()));
        let native = match mystocks_platform::crash::install(
            &native_path,
            env!("CARGO_PKG_VERSION"),
            session.id(),
        ) {
            Ok(guard) => Some(guard),
            Err(error) => {
                let _ = logger.log(
                    LogLevel::Error,
                    &format!("native_handler_setup_failed: {error}"),
                );
                None
            }
        };
        let mut active = vec![native_path.as_path()];
        if let Some(guard) = &panic {
            active.push(guard.active_file());
        }
        if let Err(error) = diagnostics::cleanup_crash_files(directory, &active) {
            let _ = logger.log(
                LogLevel::Warn,
                &format!("crash_log_cleanup_failed: {error}"),
            );
        }
        let _ = logger.log(
            LogLevel::Info,
            &format!(
                "session_started version={} session={} os={} arch={} pid={}",
                env!("CARGO_PKG_VERSION"),
                session.id(),
                std::env::consts::OS,
                std::env::consts::ARCH,
                std::process::id()
            ),
        );
        Ok(Self {
            logger,
            session,
            directory: directory.into(),
            _panic: panic,
            _native: native,
        })
    }

    pub fn record_event(&self, message: &str) {
        let _ = self.logger.log(LogLevel::Info, message);
    }

    pub fn record_error(&self, operation: &str, message: &str) {
        let message = redact_message(message)
            .replace('\r', "\\r")
            .replace('\n', "\\n");
        let line = format!("operation={operation} error={message}");
        let _ = self.logger.log(LogLevel::Fatal, &line);
        // 致命返回错误另写一份小文本；普通队列过载或已关闭时仍有记录。
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let path = self.directory.join(format!(
            "myStocks_error_{}_{}.log",
            self.session.id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        if let Ok(mut file) = OpenOptions::new().write(true).create_new(true).open(path) {
            let _ = writeln!(
                file,
                "version={} session={} {line}",
                env!("CARGO_PKG_VERSION"),
                self.session.id()
            );
            // Do not fsync on this error path; normal draining is bounded below.
        }
    }
}

impl Drop for StartupDiagnostics {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let _ = self.logger.log(
            LogLevel::Info,
            &format!("session_finished session={}", self.session.id()),
        );
        // shutdown() joins the disk writer; keep that wait off the exit thread
        // and bound it even if an earlier async flush/shutdown is still blocked.
        let logger = self.logger.clone();
        let (finished, wait) = mpsc::sync_channel(1);
        if std::thread::Builder::new()
            .name("mystocks-log-shutdown".into())
            .spawn(move || {
                let _ = logger.shutdown();
                let _ = finished.send(());
            })
            .is_ok()
        {
            let _ = wait.recv_timeout(Duration::from_millis(250));
        }
    }
}
