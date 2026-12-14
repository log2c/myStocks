//! 独立 panic 文本及本地诊断导出；接入前无需修改普通 logger。
//!
//! main 在初始化日志目录后创建 `DiagnosticSession`、安装一次 hook 并持有
//! `PanicGuard`。hook 预先打开自己的文件，不访问 logger、队列或其锁，也不调用
//! 旧 hook；guard 释放后恢复旧 hook 的行为（不再次修改全局 hook）。
//! 安装时会留下一个零字节的活动文件；没有 panic 时导出会跳过它。
//!
//! 导出只读指定目录的第一层白名单普通文件，不读取配置、环境或系统 crash 目录。
//! 输入/输出均有限额；超长或非 UTF-8 行整行丢弃，避免从凭证中间截断后泄漏。
//! 输出文件用顺序号命名，manifest 不含源路径、源文件名、原始错误或任意附加字段。
//! 路径中的 symlink/reparse point 被拒绝，读取句柄也使用 no-follow；目录应由
//! 应用控制。Unix 的 std 路径 API 无法防御恶意进程并发重命名祖先目录，调用者
//! 须保证操作期间目录树不被替换。Windows 操作期间持有禁止删除共享的目录句柄。
//! 不提供 minidump、native hook、上传或普通日志 rolling。

use crate::{Error, Result, logging::redact_message};
use chrono::Utc;
use serde_json::json;
use std::{
    backtrace::Backtrace,
    fmt::{self, Write as _},
    fs::{self, File, Metadata, OpenOptions},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    panic,
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

pub const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
pub const MAX_EXPORT_FILES: usize = 64;
/// 日志文本总量；manifest 另有 64 KiB 独立上限。
pub const MAX_EXPORT_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024;
pub const MAX_INPUT_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// 含换行符的输出行上限；输入行最多读取这么多字节再整行丢弃。
pub const MAX_LINE_BYTES: usize = 16 * 1024;
pub const MAX_DIRECTORY_ENTRIES: usize = 4096;
pub const MAX_CRASH_FILES: usize = 20;
const MAX_PAYLOAD_BYTES: usize = 4096;
const MAX_PANIC_RECORD_BYTES: usize = 64 * 1024;
const MAX_BACKTRACE_BYTES: usize = 48 * 1024;
static SEQUENCE: AtomicU64 = AtomicU64::new(0);
static HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);

/// 会话 ID 只由时间、进程号和递增计数组成，不读取用户或环境信息。
#[derive(Clone, Debug)]
pub struct DiagnosticSession {
    version: String,
    id: String,
}
impl DiagnosticSession {
    /// version 应传编译时的包版本；拒绝路径、空白及非版本字符。
    pub fn new(version: &str) -> Result<Self> {
        if version.is_empty()
            || version.len() > 64
            || !version.as_bytes()[0].is_ascii_digit()
            || !version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-+_".contains(&b))
            || redact_message(version) != version
        {
            return Err(Error::Config("诊断版本号格式无效".into()));
        }
        Ok(Self {
            version: version.into(),
            id: format!(
                "{}-{}-{}",
                Utc::now().format("%Y%m%dT%H%M%S%.9fZ"),
                std::process::id(),
                SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ),
        })
    }
    pub fn id(&self) -> &str {
        &self.id
    }
}

/// 调用者从普通 logger 取快照后传入；不传递 logger 或自由文本错误。
#[derive(Clone, Copy, Debug, Default)]
pub struct LogHealth {
    pub logs_dropped: u64,
    pub write_error: bool,
}

struct PanicState {
    file: File,
    enabled: AtomicBool,
    busy: AtomicBool,
    bytes: AtomicU64,
    dropped: AtomicU64,
    write_error: AtomicBool,
}

/// main 持有到关闭完成。进程内只允许安装一次；Drop 仅禁用本模块并让旧 hook
/// 重新接收 panic，避免 Drop 时线程正在 unwind 导致 set_hook 二次 panic。
/// 安装须在启动阶段串行执行，安装之后不要再被其他库替换全局 hook。
pub struct PanicGuard {
    state: Arc<PanicState>,
    path: PathBuf,
}
impl PanicGuard {
    /// 保留清理时须保护的活动文件路径。
    pub fn active_file(&self) -> &Path {
        &self.path
    }
    pub fn dropped_panics(&self) -> u64 {
        self.state.dropped.load(Ordering::Relaxed)
    }
    pub fn write_error(&self) -> bool {
        self.state.write_error.load(Ordering::Relaxed)
    }
}
impl Drop for PanicGuard {
    fn drop(&mut self) {
        self.state.enabled.store(false, Ordering::Release);
    }
}

/// 目录须已存在。预开文件失败直接返回 Error；hook 内的写入失败仅置状态位。
/// 同时 panic/重入不等待，计入 dropped_panics；Backtrace 始终 force_capture。
pub fn install_panic_hook(directory: &Path, session: &DiagnosticSession) -> Result<PanicGuard> {
    if std::thread::panicking() {
        return Err(Error::Config("不能在 panic 期间安装诊断 hook".into()));
    }
    // 后续 logging 的脱敏实现可能使用 OnceLock<Regex>；首次初始化留在正常路径。
    let _ = redact_message("");
    let directory = CheckedDirectory::open(directory)
        .map_err(|e| Error::io("检查 panic 目录", directory, e))?;
    if HOOK_INSTALLED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err(Error::Config(
            "诊断 panic hook 已安装（每个进程仅一次）".into(),
        ));
    }
    let path = directory
        .path
        .join(format!("myStocks_panic_{}.log", session.id));
    let file = match new_file(&path) {
        Ok(file) => file,
        Err(error) => {
            HOOK_INSTALLED.store(false, Ordering::Release);
            return Err(Error::io("创建 panic 文件", &path, error));
        }
    };
    let state = Arc::new(PanicState {
        file,
        enabled: AtomicBool::new(true),
        busy: AtomicBool::new(false),
        bytes: AtomicU64::new(0),
        dropped: AtomicU64::new(0),
        write_error: AtomicBool::new(false),
    });
    let hook_state = state.clone();
    let session = session.clone();
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        if !hook_state.enabled.load(Ordering::Acquire) {
            previous(info);
            return;
        }
        if hook_state.busy.swap(true, Ordering::AcqRel) {
            hook_state.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        // 此 guard 即使后续代码意外 unwind 也释放 busy；不使用任何 Mutex。
        struct Busy<'a>(&'a AtomicBool);
        impl Drop for Busy<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _busy = Busy(&hook_state.busy);
        if hook_state.bytes.load(Ordering::Relaxed) >= MAX_FILE_BYTES {
            hook_state.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("<non-string panic payload>");
        let thread = std::thread::current();
        let mut record = format!(
            "panic timestamp={} session={} version={}\nthread_id={:?} thread_name={}\npayload={}\n",
            Utc::now().to_rfc3339(),
            session.id,
            session.version,
            thread.id(),
            safe_field(thread.name().unwrap_or("<unnamed>"), 256),
            safe_field(payload, MAX_PAYLOAD_BYTES),
        );
        if let Some(location) = info.location() {
            let _ = writeln!(
                record,
                "location={}:{}:{}",
                safe_field(location.file(), 1024),
                location.line(),
                location.column()
            );
        } else {
            record.push_str("location=<unknown>\n");
        }
        record.push_str("backtrace (force_capture):\n");
        let mut backtrace = BoundedText {
            text: String::new(),
            remaining: MAX_BACKTRACE_BYTES,
        };
        let _ = write!(backtrace, "{}", Backtrace::force_capture());
        // 每行再次脱敏；非标准/超长符号行也不会逃过行限制。
        for line in backtrace.text.lines() {
            record.push_str(&safe_field(line, MAX_LINE_BYTES / 4));
            record.push('\n');
            if record.len() >= MAX_PANIC_RECORD_BYTES - MAX_LINE_BYTES {
                break;
            }
        }
        record.truncate(char_boundary(&record, MAX_PANIC_RECORD_BYTES - 1));
        record.push('\n');
        let remaining = MAX_FILE_BYTES - hook_state.bytes.load(Ordering::Relaxed);
        if record.len() as u64 > remaining {
            hook_state.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        // File 句柄仅由 busy 获得者写入。没有 logger、stderr 或旧 hook 调用。
        let mut file = &hook_state.file;
        hook_state
            .bytes
            .fetch_add(record.len() as u64, Ordering::Relaxed);
        if file
            .write_all(record.as_bytes())
            .and_then(|_| file.sync_data())
            .is_err()
        {
            hook_state.write_error.store(true, Ordering::Relaxed);
        }
    }));
    Ok(PanicGuard { state, path })
}

fn safe_field(text: &str, limit: usize) -> String {
    if text.len() > limit {
        return "<omitted: oversized>".into();
    }
    let redacted = redact_message(text);
    let mut output = String::new();
    for c in redacted.chars() {
        match c {
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(output, "\\u{{{:x}}}", c as u32);
            }
            c => output.push(c),
        }
    }
    output
}
fn char_boundary(text: &str, maximum: usize) -> usize {
    let mut end = text.len().min(maximum);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}
struct BoundedText {
    text: String,
    remaining: usize,
}
impl fmt::Write for BoundedText {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if text.len() > self.remaining {
            return Err(fmt::Error);
        }
        self.text.push_str(text);
        self.remaining -= text.len();
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Log,
    Panic,
    Native,
    Error,
}
impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Log => "log",
            Self::Panic => "panic",
            Self::Native => "native",
            Self::Error => "error",
        }
    }
}
fn allowed_kind(name: &str) -> Option<Kind> {
    let stem = name.strip_suffix(".log")?;
    if !stem
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return None;
    }
    for (prefix, kind) in [
        ("myStocks_panic_", Kind::Panic),
        ("myStocks_native_", Kind::Native),
        ("myStocks_error_", Kind::Error),
    ] {
        if let Some(suffix) = stem.strip_prefix(prefix) {
            return (!suffix.is_empty() && suffix.len() <= 128).then_some(kind);
        }
    }
    crate::log_files::log_name(name).map(|_| Kind::Log)
}

struct Candidate {
    path: PathBuf,
    kind: Kind,
    modified: SystemTime,
    len: u64,
}
fn recent(modified: SystemTime, now: SystemTime) -> bool {
    // 允许小量时间漂移，拒绝任意未来时间绕过近期限制。
    match now.duration_since(modified) {
        Ok(age) => age <= MAX_AGE,
        Err(error) => error.duration() <= Duration::from_secs(5 * 60),
    }
}

/// 固定限额的同步本地导出，建议在后台调用；读取固定快照尾部，非零起点首行丢弃。
/// 返回新的持久化目录，内含 entry_NNN.log 和 manifest.json。失败时临时目录
/// 自动删除，不返回半成品。
/// 不 flush 普通 logger；调用者可先完成自己的后台 flush，再传 health 快照。
pub fn export_diagnostics(
    log_directory: &Path,
    destination_parent: &Path,
    session: &DiagnosticSession,
    health: LogHealth,
) -> Result<PathBuf> {
    let source = CheckedDirectory::open(log_directory)
        .map_err(|e| Error::io("检查诊断日志目录", log_directory, e))?;
    let destination = CheckedDirectory::open(destination_parent)
        .map_err(|e| Error::io("检查诊断导出目录", destination_parent, e))?;
    let output = tempfile::Builder::new()
        .prefix("myStocks_diagnostics_")
        .tempdir_in(&destination.path)
        .map_err(|e| Error::io("创建诊断导出目录", &destination.path, e))?;
    let entries =
        fs::read_dir(&source.path).map_err(|e| Error::io("枚举诊断日志", &source.path, e))?;
    let now = SystemTime::now();
    let mut candidates = Vec::new();
    let mut skipped = 0u64;
    let mut scan_limited = false;
    let mut read_errors = 0u64;
    for (index, entry) in entries.enumerate() {
        if index >= MAX_DIRECTORY_ENTRIES {
            scan_limited = true;
            break;
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => {
                read_errors += 1;
                continue;
            }
        };
        let name = entry.file_name();
        let Some(kind) = name.to_str().and_then(allowed_kind) else {
            continue;
        };
        let metadata = match fs::symlink_metadata(entry.path()) {
            Ok(metadata) => metadata,
            Err(_) => {
                read_errors += 1;
                continue;
            }
        };
        if linked(&metadata) || !metadata.is_file() || metadata.len() == 0 {
            skipped += 1;
            continue;
        }
        let modified = match metadata.modified() {
            Ok(value) => value,
            Err(_) => {
                read_errors += 1;
                continue;
            }
        };
        if !recent(modified, now) {
            skipped += 1;
            continue;
        }
        candidates.push(Candidate {
            path: entry.path(),
            kind,
            modified,
            len: metadata.len(),
        });
    }
    candidates.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| a.path.cmp(&b.path))
    });
    let mut files = Vec::new();
    let mut output_bytes = 0usize;
    let mut input_bytes = 0u64;
    let mut dropped_lines = 0u64;
    let mut truncated_files = 0u64;
    for candidate in candidates {
        if files.len() >= MAX_EXPORT_FILES
            || output_bytes >= MAX_EXPORT_BYTES
            || input_bytes >= MAX_INPUT_BYTES
        {
            skipped += 1;
            continue;
        }
        let mut file = match read_file(&candidate.path) {
            Ok(file) => file,
            Err(_) => {
                read_errors += 1;
                continue;
            }
        };
        let metadata = match file.metadata() {
            Ok(metadata) => metadata,
            Err(_) => {
                read_errors += 1;
                continue;
            }
        };
        if !metadata.modified().is_ok_and(|value| recent(value, now)) {
            skipped += 1;
            continue;
        }
        // 固定读取快照的尾部；若 logger 同时追加，不越过 snapshot_len。
        let snapshot_len = candidate.len.min(metadata.len());
        let budget = snapshot_len
            .min(MAX_FILE_BYTES)
            .min(MAX_INPUT_BYTES - input_bytes);
        let start = snapshot_len - budget;
        if file.seek(SeekFrom::Start(start)).is_err() {
            read_errors += 1;
            continue;
        }
        let mut reader = BufReader::new(file.take(budget));
        let mut skip_first = start > 0;
        let mut text = Vec::new();
        let mut file_read = 0u64;
        let mut file_dropped = 0u64;
        let mut read_failed = false;
        let mut complete = true;
        loop {
            match bounded_line(&mut reader) {
                Ok(Some(line)) => {
                    file_read += line.bytes;
                    // 非零起点可能位于凭证或 UTF-8 字符中间，首行一律整行丢弃。
                    if skip_first {
                        skip_first = false;
                        file_dropped += 1;
                        continue;
                    }
                    if line.discarded {
                        file_dropped += 1;
                        continue;
                    }
                    let Ok(line_text) = std::str::from_utf8(&line.text) else {
                        file_dropped += 1;
                        continue;
                    };
                    // 快照末尾或并发缩短造成的半行整行丢弃；真实 EOF 短末行可保留。
                    if !line.terminated && (metadata.len() > snapshot_len || file_read < budget) {
                        file_dropped += 1;
                        complete = false;
                        continue;
                    }
                    let mut redacted =
                        safe_field(line_text.trim_end_matches(['\r', '\n']), MAX_LINE_BYTES);
                    redacted.push('\n');
                    if redacted.len() > MAX_LINE_BYTES {
                        file_dropped += 1;
                        continue;
                    }
                    if text.len() + redacted.len() > MAX_EXPORT_BYTES - output_bytes {
                        complete = false;
                        break;
                    }
                    text.extend_from_slice(redacted.as_bytes());
                }
                Ok(None) => break,
                Err(_) => {
                    read_failed = true;
                    read_errors += 1;
                    break;
                }
            }
        }
        // 把 BufReader 已经预读但尚未解析的字节也计入输入上限。
        input_bytes += budget - reader.get_ref().limit();
        dropped_lines += file_dropped;
        let truncated = !complete || read_failed || metadata.len() > budget;
        if truncated {
            truncated_files += 1;
        }
        if text.is_empty() {
            skipped += 1;
            continue;
        }
        let name = format!("entry_{:03}.log", files.len() + 1);
        let path = output.path().join(&name);
        let mut file = new_file(&path).map_err(|e| Error::io("创建诊断副本", &path, e))?;
        file.write_all(&text)
            .and_then(|_| file.sync_all())
            .map_err(|e| Error::io("写入诊断副本", &path, e))?;
        output_bytes += text.len();
        files.push(json!({"file": name, "kind": candidate.kind.name(), "bytes": text.len(), "truncated": truncated, "dropped_lines": file_dropped}));
    }
    let manifest = json!({
        "schema_version": 1,
        "application_version": session.version,
        "session": session.id,
        "created_utc": Utc::now().to_rfc3339(),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "logs_dropped": health.logs_dropped,
        "write_error": health.write_error,
        "read_errors": read_errors,
        "skipped_files": skipped,
        "scan_limited": scan_limited,
        "truncated_files": truncated_files,
        "dropped_lines": dropped_lines,
        "input_bytes": input_bytes,
        "output_bytes": output_bytes,
        "limits": {"age_seconds": MAX_AGE.as_secs(), "files": MAX_EXPORT_FILES, "output_bytes": MAX_EXPORT_BYTES, "input_bytes": MAX_INPUT_BYTES, "file_bytes": MAX_FILE_BYTES, "line_bytes": MAX_LINE_BYTES, "directory_entries": MAX_DIRECTORY_ENTRIES},
        "files": files,
    });
    let bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|_| Error::Config("生成诊断 manifest 失败".into()))?;
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(Error::Config("诊断 manifest 超过大小上限".into()));
    }
    let path = output.path().join("manifest.json");
    let mut file = new_file(&path).map_err(|e| Error::io("创建诊断 manifest", &path, e))?;
    file.write_all(&bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| Error::io("写入诊断 manifest", &path, e))?;
    Ok(output.keep())
}

struct Line {
    text: Vec<u8>,
    bytes: u64,
    discarded: bool,
    terminated: bool,
}
/// 不使用 read_line/read_until，防止无换行的巨大文件导致无界分配。
fn bounded_line(reader: &mut impl BufRead) -> io::Result<Option<Line>> {
    let mut line = Line {
        text: Vec::new(),
        bytes: 0,
        discarded: false,
        terminated: false,
    };
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok((line.bytes > 0).then_some(line));
        }
        let count = available
            .iter()
            .position(|b| *b == b'\n')
            .map_or(available.len(), |n| n + 1);
        line.terminated = available[count - 1] == b'\n';
        line.bytes += count as u64;
        if line.bytes > MAX_LINE_BYTES as u64 {
            line.discarded = true;
            line.text.clear();
        }
        if !line.discarded {
            line.text.extend_from_slice(&available[..count]);
        }
        reader.consume(count);
        if line.terminated {
            return Ok(Some(line));
        }
    }
}

/// 启动/后台时清理第一层 panic/native/error 文本，总计最多保留 20 个。
/// active_files 必须列出父项目当前仍可能写入的所有 crash 文件；活动文件计入
/// 20 个名额，但永不删除（活动文件本身超过 20 个时不能强行满足上限）。
/// 超过目录扫描上限时返回错误并完全不删除。普通日滚日志完全不参与。
pub fn cleanup_crash_files(directory: &Path, active_files: &[&Path]) -> Result<usize> {
    let directory = CheckedDirectory::open(directory)
        .map_err(|e| Error::io("检查 crash 清理目录", directory, e))?;
    let mut files = Vec::new();
    let entries = fs::read_dir(&directory.path)
        .map_err(|e| Error::io("枚举 crash 文件", &directory.path, e))?;
    for (index, entry) in entries.enumerate() {
        if index >= MAX_DIRECTORY_ENTRIES {
            return Err(Error::Config("crash 清理目录条目超过上限".into()));
        }
        let entry = entry.map_err(|e| Error::io("枚举 crash 文件", &directory.path, e))?;
        let Some(kind) = entry.file_name().to_str().and_then(allowed_kind) else {
            continue;
        };
        if matches!(kind, Kind::Log) {
            continue;
        }
        let path = entry.path();
        let metadata =
            fs::symlink_metadata(&path).map_err(|e| Error::io("检查 crash 文件", &path, e))?;
        if linked(&metadata) || !metadata.is_file() {
            continue;
        }
        let active = active_files.iter().any(|active| {
            // 同目录调用者可传完整路径或 basename；不 canonicalize 活动文件。
            active.file_name() == path.file_name()
        });
        let modified = metadata
            .modified()
            .map_err(|e| Error::io("检查 crash 时间", &path, e))?;
        files.push((path, modified, active));
    }
    files.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.0.cmp(&b.0))
    });
    let mut removed = 0;
    for (path, _, active) in files.into_iter().skip(MAX_CRASH_FILES) {
        if active {
            continue;
        }
        let metadata = fs::symlink_metadata(&path)
            .map_err(|e| Error::io("检查待清理 crash 文件", &path, e))?;
        if linked(&metadata) || !metadata.is_file() {
            continue;
        }
        fs::remove_file(&path).map_err(|e| Error::io("清理 crash 文件", &path, e))?;
        removed += 1;
    }
    Ok(removed)
}

fn linked(metadata: &Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        } // FILE_ATTRIBUTE_REPARSE_POINT
    }
    false
}
fn directory_validation_path(path: &Path) -> io::Result<PathBuf> {
    #[cfg(target_os = "macos")]
    for (alias, target) in [("/var", "/private/var"), ("/tmp", "/private/tmp")] {
        if let Ok(suffix) = path.strip_prefix(alias)
            && fs::symlink_metadata(alias)?.file_type().is_symlink()
        {
            let link = fs::read_link(alias)?;
            let resolved = if link.is_absolute() {
                link
            } else {
                Path::new("/").join(link)
            };
            if resolved != Path::new(target) {
                return Err(io::Error::other("unexpected system directory alias"));
            }
            return Ok(Path::new(target).join(suffix));
        }
    }
    Ok(path.to_owned())
}

struct CheckedDirectory {
    path: PathBuf,
    #[cfg(windows)]
    _pins: Vec<File>,
}
impl CheckedDirectory {
    fn open(path: &Path) -> io::Result<Self> {
        if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "requires absolute directory without parent traversal",
            ));
        }
        // macOS 的受保护系统别名可作为根目录；其后的自定义链接仍逐段拒绝。
        let validation_path = directory_validation_path(path)?;
        let mut current = PathBuf::new();
        #[cfg(windows)]
        let mut pins = Vec::new();
        for component in validation_path.components() {
            current.push(component);
            if matches!(component, Component::Prefix(_)) {
                continue;
            }
            let metadata = fs::symlink_metadata(&current)?;
            if linked(&metadata) || !metadata.is_dir() {
                return Err(io::Error::other("linked or non-directory component"));
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                // BACKUP_SEMANTICS | OPEN_REPARSE_POINT，禁止 FILE_SHARE_DELETE，
                // 持有句柄期间祖先不能被重命名/替换为 junction。
                let pin = OpenOptions::new()
                    .read(true)
                    .share_mode(1 | 2)
                    .custom_flags(0x02000000 | 0x00200000)
                    .open(&current)?;
                if linked(&pin.metadata()?) {
                    return Err(io::Error::other("reparse directory"));
                }
                pins.push(pin);
            }
        }
        Ok(Self {
            path: path.to_owned(),
            #[cfg(windows)]
            _pins: pins,
        })
    }
}
fn no_follow(options: &mut OpenOptions) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
        options.share_mode(1 | 2); // 读取期间不允许删除/替换
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(0x20000 | 0x800); // O_NOFOLLOW | O_NONBLOCK (拒绝 FIFO 阻塞)
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(0x100 | 0x4); // O_NOFOLLOW | O_NONBLOCK
    }
    #[cfg(not(any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    )))]
    {
        let _ = options;
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "no-follow unsupported on this platform",
        ));
    }
    Ok(())
}
fn read_file(path: &Path) -> io::Result<File> {
    let metadata = fs::symlink_metadata(path)?;
    if linked(&metadata) || !metadata.is_file() {
        return Err(io::Error::other("not a regular unlinked file"));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    no_follow(&mut options)?;
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if linked(&metadata) || !metadata.is_file() {
        return Err(io::Error::other("not a regular unlinked handle"));
    }
    Ok(file)
}
fn new_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    no_follow(&mut options)?;
    options.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::process::{Command, Stdio};

    fn session() -> DiagnosticSession {
        DiagnosticSession::new("0.0.7-beta.7").unwrap()
    }
    fn daily() -> String {
        format!("myStocks_{}.log", Utc::now().format("%Y%m%d"))
    }
    fn manifest(path: &Path) -> Value {
        serde_json::from_slice(&fs::read(path.join("manifest.json")).unwrap()).unwrap()
    }
    fn exported(path: &Path) -> String {
        let value = manifest(path);
        value["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| fs::read_to_string(path.join(file["file"].as_str().unwrap())).unwrap())
            .collect::<Vec<_>>()
            .join("")
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_system_temp_aliases_allow_export_but_reject_nested_links() {
        for root in ["/tmp", "/var/tmp"] {
            let source = tempfile::tempdir_in(root).unwrap();
            let destination = tempfile::tempdir_in(root).unwrap();
            fs::write(source.path().join(daily()), "system alias diagnostic\n").unwrap();
            let bundle = export_diagnostics(
                source.path(),
                destination.path(),
                &session(),
                LogHealth::default(),
            )
            .unwrap();
            assert_eq!(bundle.parent(), Some(destination.path()));
            assert!(exported(&bundle).contains("system alias diagnostic"));
            cleanup_crash_files(source.path(), &[]).unwrap();
            let linked = source.path().join("custom-link");
            std::os::unix::fs::symlink(destination.path(), &linked).unwrap();
            assert!(CheckedDirectory::open(&linked).is_err());
        }
    }

    #[test]
    fn export_whitelist_recency_and_manifest_allowlist() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        for name in [
            daily(),
            format!("{}_0001.log", daily().trim_end_matches(".log")),
            "myStocks_panic_fixture.log".into(),
            "myStocks_native_fixture.log".into(),
            "myStocks_error_fixture.log".into(),
        ] {
            fs::write(source.path().join(name), "allowed\n").unwrap();
        }
        for name in [
            "data.yaml",
            "config.ini",
            "other.log",
            "error.log",
            "myStocks_20260230.log",
            "myStocks_20261209_private.log",
            "myStocks_panic_.log",
            "myStocks_native_test.dmp",
            "myStocks_panic_fixture.log.bak",
        ] {
            fs::write(source.path().join(name), "private-user-data\n").unwrap();
        }
        let old = source.path().join("myStocks_panic_old.log");
        fs::write(&old, "stale-private\n").unwrap();
        File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_times(
                fs::FileTimes::new()
                    .set_modified(SystemTime::now() - MAX_AGE - Duration::from_secs(60)),
            )
            .unwrap();
        fs::create_dir(source.path().join("myStocks_panic_directory.log")).unwrap();
        let export = export_diagnostics(
            source.path(),
            target.path(),
            &session(),
            LogHealth {
                logs_dropped: 17,
                write_error: true,
            },
        )
        .unwrap();
        let value = manifest(&export);
        assert_eq!(value["files"].as_array().unwrap().len(), 5);
        assert_eq!(value["logs_dropped"], 17);
        assert_eq!(value["write_error"], true);
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["os"], std::env::consts::OS);
        let keys = [
            "schema_version",
            "application_version",
            "session",
            "created_utc",
            "os",
            "arch",
            "logs_dropped",
            "write_error",
            "read_errors",
            "skipped_files",
            "scan_limited",
            "truncated_files",
            "dropped_lines",
            "input_bytes",
            "output_bytes",
            "limits",
            "files",
        ];
        assert_eq!(value.as_object().unwrap().len(), keys.len());
        assert!(
            value
                .as_object()
                .unwrap()
                .keys()
                .all(|key| keys.contains(&key.as_str()))
        );
        let json = value.to_string();
        assert!(!json.contains("fixture"));
        assert!(!json.contains(source.path().to_str().unwrap()));
        assert_eq!(exported(&export), "allowed\n".repeat(5));
        let second = export_diagnostics(
            source.path(),
            target.path(),
            &session(),
            LogHealth::default(),
        )
        .unwrap();
        assert_ne!(export, second);
    }

    #[test]
    fn export_redacts_sensitive_lines_and_discards_oversize_invalid_and_split_lines() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let mut input = b"Bearer plain-private\npassword=private-pass token=private-token\nghp_fixture-private\n".to_vec();
        let escaped = format!("{:?}\n", r#"{"proxy_password":"export-escaped-private"}"#);
        input.extend_from_slice(escaped.as_bytes());
        input.extend_from_slice(
            b"Cookie: session=export-cookie-private; auth=export-auth-private\n",
        );
        input.extend_from_slice("中".repeat(MAX_LINE_BYTES).as_bytes());
        input.extend_from_slice(b" ghp_long-secret\n");
        input.extend_from_slice(&[0xff, 0xfe, b'\n']);
        input.extend_from_slice(b"visible\r\nlast-line");
        fs::write(source.path().join(daily()), input).unwrap();
        let export = export_diagnostics(
            source.path(),
            target.path(),
            &session(),
            LogHealth::default(),
        )
        .unwrap();
        let text = exported(&export);
        for private in [
            "plain-private",
            "private-pass",
            "private-token",
            "fixture-private",
            "long-secret",
            "export-escaped-private",
            "export-cookie-private",
            "export-auth-private",
        ] {
            assert!(!text.contains(private));
        }
        assert!(text.contains("<redacted>"));
        assert!(text.contains("visible\nlast-line\n"));
        assert!(text.lines().all(|line| line.len() < MAX_LINE_BYTES));
        assert_eq!(manifest(&export)["dropped_lines"], 2);
        assert_eq!(
            safe_field(&"x".repeat(MAX_PAYLOAD_BYTES + 1), MAX_PAYLOAD_BYTES),
            "<omitted: oversized>"
        );
        assert!(!safe_field("Bearer\nplain-private", 100).contains("plain-private"));
        assert!(!safe_field("abc\u{0}def", 100).contains('\0'));
    }

    #[test]
    fn export_bounds_total_input_output_and_file_count() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let line = format!("{}\n", "x".repeat(1023));
        let content = line.repeat(MAX_FILE_BYTES as usize / line.len() + 1);
        for index in 0..12 {
            fs::write(
                source.path().join(format!("myStocks_native_{index}.log")),
                &content,
            )
            .unwrap();
        }
        let export = export_diagnostics(
            source.path(),
            target.path(),
            &session(),
            LogHealth::default(),
        )
        .unwrap();
        let value = manifest(&export);
        assert!(value["output_bytes"].as_u64().unwrap() <= MAX_EXPORT_BYTES as u64);
        assert!(value["input_bytes"].as_u64().unwrap() <= MAX_INPUT_BYTES);
        assert!(value["truncated_files"].as_u64().unwrap() > 0);
        assert!(value["skipped_files"].as_u64().unwrap() > 0);
        assert!(exported(&export).len() <= MAX_EXPORT_BYTES);
        let many = tempfile::tempdir().unwrap();
        for index in 0..MAX_EXPORT_FILES + 3 {
            fs::write(
                many.path().join(format!("myStocks_error_{index}.log")),
                "small\n",
            )
            .unwrap();
        }
        let export =
            export_diagnostics(many.path(), target.path(), &session(), LogHealth::default())
                .unwrap();
        assert_eq!(
            manifest(&export)["files"].as_array().unwrap().len(),
            MAX_EXPORT_FILES
        );
        assert_eq!(manifest(&export)["skipped_files"], 3);
    }

    #[test]
    fn export_discards_first_tail_fragment_and_keeps_redacted_last_line() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let mut input = b"ok\n".repeat(MAX_FILE_BYTES as usize / 3);
        input.extend_from_slice(b"Bearer plain-secret\n");
        fs::write(source.path().join(daily()), input).unwrap();
        let export = export_diagnostics(
            source.path(),
            target.path(),
            &session(),
            LogHealth::default(),
        )
        .unwrap();
        let text = exported(&export);
        assert!(text.ends_with("Bearer <redacted>\n"));
        assert!(!text.contains("plain-secret"));
        assert_eq!(manifest(&export)["dropped_lines"], 1);
    }

    #[test]
    fn export_large_log_keeps_latest_tail_marker_within_budget() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let mut input = b"x".repeat(10 * MAX_FILE_BYTES as usize);
        for line in input.chunks_mut(1024) {
            *line.last_mut().unwrap() = b'\n';
        }
        let head = b"head-only-marker\n";
        input[..head.len()].copy_from_slice(head);
        input.extend_from_slice(b"tail-latest-error-marker Bearer latest-private\n");
        let start = input.len() - MAX_FILE_BYTES as usize;
        // seek 起点处在一行中间，模拟凭证前缀已被窗口切掉的情况。
        let fragment = b"partial-first-line-must-drop";
        input[start..start + fragment.len()].copy_from_slice(fragment);
        fs::write(source.path().join(daily()), input).unwrap();
        let export = export_diagnostics(
            source.path(),
            target.path(),
            &session(),
            LogHealth::default(),
        )
        .unwrap();
        let text = exported(&export);
        assert!(text.contains("tail-latest-error-marker Bearer <redacted>\n"));
        assert!(!text.contains("latest-private"));
        assert!(!text.contains("head-only-marker"));
        assert!(!text.contains("partial-first-line-must-drop"));
        assert!(text.lines().all(|line| line.len() < MAX_LINE_BYTES));
        assert!(text.len() <= MAX_EXPORT_BYTES);
        let value = manifest(&export);
        assert_eq!(value["input_bytes"], MAX_FILE_BYTES);
        assert_eq!(value["truncated_files"], 1);
        assert_eq!(value["dropped_lines"], 1);
        assert!(value["input_bytes"].as_u64().unwrap() <= MAX_INPUT_BYTES);
        assert!(value["output_bytes"].as_u64().unwrap() <= MAX_EXPORT_BYTES as u64);
    }

    #[test]
    fn cleanup_keeps_active_and_only_removes_crash_texts() {
        let directory = tempfile::tempdir().unwrap();
        for index in 0..25 {
            fs::write(
                directory
                    .path()
                    .join(format!("myStocks_panic_{index:02}.log")),
                "panic",
            )
            .unwrap();
        }
        let active = directory.path().join("myStocks_panic_00.log");
        let log = directory.path().join(daily());
        fs::write(&log, "ordinary").unwrap();
        fs::write(directory.path().join("data.yaml"), "private").unwrap();
        assert_eq!(
            cleanup_crash_files(directory.path(), &[&active]).unwrap(),
            5
        );
        assert!(active.exists());
        assert!(log.exists());
        assert!(directory.path().join("data.yaml").exists());
        assert_eq!(
            cleanup_crash_files(directory.path(), &[&active]).unwrap(),
            0
        );
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn symlinks_are_never_exported_or_cleaned() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let private = tempfile::tempdir().unwrap();
        let secret = private.path().join("private.txt");
        fs::write(&secret, "symlink-private").unwrap();
        let link = source.path().join("myStocks_panic_link.log");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        #[cfg(windows)]
        if let Err(error) = std::os::windows::fs::symlink_file(&secret, &link) {
            // ERROR_PRIVILEGE_NOT_HELD：Windows 未开启开发者模式/没有权限。
            if error.raw_os_error() == Some(1314) {
                return;
            }
            panic!("symlink fixture: {error}");
        }
        fs::write(source.path().join(daily()), "public\n").unwrap();
        assert!(read_file(&link).is_err());
        let export = export_diagnostics(
            source.path(),
            target.path(),
            &session(),
            LogHealth::default(),
        )
        .unwrap();
        assert_eq!(exported(&export), "public\n");
        for index in 0..25 {
            fs::write(
                source.path().join(format!("myStocks_error_{index}.log")),
                "error",
            )
            .unwrap();
        }
        cleanup_crash_files(source.path(), &[]).unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_to_string(&secret).unwrap(), "symlink-private");
        let dir_link = target.path().join("linked_dir");
        #[cfg(unix)]
        std::os::unix::fs::symlink(source.path(), &dir_link).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(source.path(), &dir_link).unwrap();
        assert!(
            export_diagnostics(&dir_link, target.path(), &session(), LogHealth::default()).is_err()
        );
        assert!(
            export_diagnostics(source.path(), &dir_link, &session(), LogHealth::default()).is_err()
        );
        assert!(install_panic_hook(&dir_link, &session()).is_err());
    }

    /// 该测试在 runner 中没有 hook 操作。父测试只启动本 test 的独立子进程。
    #[test]
    fn panic_child_entry() {
        let directory = std::env::current_dir().unwrap();
        if !directory.join("diagnostics-child-fixture").is_file() {
            return;
        }
        let directory = directory.as_path();
        let previous = directory.join("previous-hook-called");
        panic::set_hook(Box::new(move |_| {
            fs::write(&previous, "called").unwrap();
        }));
        let guard = install_panic_hook(directory, &session()).unwrap();
        assert!(install_panic_hook(directory, &session()).is_err());
        // 显式制造 busy 状态，验证 hook 不等待并统计丢弃。
        guard.state.busy.store(true, Ordering::Release);
        assert!(panic::catch_unwind(|| panic!("busy")).is_err());
        guard.state.busy.store(false, Ordering::Release);
        assert_eq!(guard.dropped_panics(), 1);
        let handle = std::thread::Builder::new()
            .name("diagnostic-worker".into())
            .spawn(|| {
                panic!(
                    "Bearer panic-private password=private-pass\n{:?}\nCookie: session=panic-cookie-private; auth=panic-auth-private",
                    r#"{"proxy_password":"panic-escaped-private"}"#
                );
            })
            .unwrap();
        assert!(handle.join().is_err());
        assert!(!guard.write_error());
        assert!(!directory.join("previous-hook-called").exists());
        let path = guard.active_file().to_owned();
        drop(guard);
        assert!(panic::catch_unwind(|| panic!("after guard")).is_err());
        assert!(directory.join("previous-hook-called").exists());
        let text = fs::read_to_string(path).unwrap();
        assert!(text.contains("diagnostic-worker"));
        assert!(text.contains("thread_id="));
        assert!(text.contains("location="));
        assert!(text.contains("backtrace (force_capture):"));
        assert!(text.contains("<redacted>"));
        assert!(!text.contains("panic-private"));
        assert!(!text.contains("private-pass"));
        assert!(!text.contains("panic-escaped-private"));
        assert!(!text.contains("panic-cookie-private"));
        assert!(!text.contains("panic-auth-private"));
        assert!(!text.contains("after guard"));
    }

    #[test]
    fn panic_hook_is_verified_in_a_child_process() {
        let directory = tempfile::tempdir().unwrap();
        // 只在子进程设置 cwd，不读取或修改环境变量，也不修改父 runner 的 hook。
        fs::write(
            directory.path().join("diagnostics-child-fixture"),
            "fixture",
        )
        .unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "diagnostics::tests::panic_child_entry",
                "--nocapture",
            ])
            .current_dir(directory.path())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "child: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(directory.path().join("previous-hook-called").exists());
    }
}
