//! 系统 URL/目录打开和通知。所有操作均显式返回 OS 错误，不启动 shell。
use crate::{Error, Result, threading::MainThread};
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, TryRecvError},
};
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
pub(crate) mod windows;

/// Hidden arguments consumed by the application entry point's update helper.
/// They are passed as separate process arguments; no shell command is built.
pub const APPLY_UPDATE_ARGUMENT: &str = "--apply-update";
pub const UPDATE_STAGING_ARGUMENT: &str = "--update-staging";
pub const UPDATE_TARGET_ARGUMENT: &str = "--update-target";
pub const UPDATE_PARENT_PID_ARGUMENT: &str = "--update-parent-pid";
pub const UPDATE_WORKING_DIR_ARGUMENT: &str = "--update-working-dir";
pub const UPDATE_LAUNCH_ARGUMENTS_MARKER: &str = "--update-launch-args";

#[derive(Clone, Debug)]
pub struct UpdateRestart {
    pub helper_path: PathBuf,
    pub staged_bundle: PathBuf,
    pub target_bundle: PathBuf,
    pub parent_pid: u32,
    pub launch_args: Vec<OsString>,
    /// Original application working directory. The helper runs from the
    /// target's parent directory so Windows can rename the target directory.
    pub working_dir: Option<PathBuf>,
}

/// Return the installed application bundle containing an executable.
///
/// On Windows this is the executable's parent directory (`MyStocks/`); on
/// macOS it is the enclosing `.app` directory. The executable must already
/// exist and may not be a symlink.
pub fn current_application_bundle(executable: impl AsRef<Path>) -> Result<PathBuf> {
    let executable = executable.as_ref();
    let metadata = std::fs::symlink_metadata(executable)
        .map_err(|error| Error::io("resolve application executable", error))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(Error::invalid(
            "application executable",
            "executable must be a regular file",
        ));
    }
    let executable = executable
        .canonicalize()
        .map_err(|error| Error::io("canonicalize application executable", error))?;
    #[cfg(target_os = "macos")]
    {
        macos::bundle_path(&executable)
    }
    #[cfg(windows)]
    {
        windows::bundle_path(&executable)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = executable;
        Err(Error::unsupported("application bundle updates"))
    }
}

/// Resolve the launch executable inside an application bundle and verify it exists.
pub fn application_bundle_executable(bundle: impl AsRef<Path>) -> Result<PathBuf> {
    let bundle = require_absolute_path(bundle.as_ref(), "application bundle")?;
    #[cfg(target_os = "macos")]
    let executable = macos::bundle_executable(&bundle);
    #[cfg(windows)]
    let executable = windows::bundle_executable(&bundle);
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = bundle;
        return Err(Error::unsupported("application bundle updates"));
    }
    if !executable.is_file() {
        return Err(Error::invalid(
            "application executable",
            "application bundle executable is missing",
        ));
    }
    Ok(executable)
}

/// Remove update helper executables left next to an installed application
/// bundle. Returns `true` while a matching helper still exists, allowing the
/// just-launched application to retry cleanup after the helper exits.
pub fn cleanup_update_helpers(executable: impl AsRef<Path>) -> Result<bool> {
    let bundle = current_application_bundle(executable.as_ref())?;
    let parent = bundle
        .parent()
        .ok_or_else(|| Error::invalid("application bundle", "bundle has no parent"))?;
    let mut remaining = false;
    let entries = std::fs::read_dir(parent)
        .map_err(|error| Error::io("scan update helper directory", error))?;
    for entry in entries {
        let entry = entry.map_err(|error| Error::io("scan update helper directory", error))?;
        let name = entry.file_name();
        if !name.to_string_lossy().contains(".mystocks-update-helper-") {
            continue;
        }
        let path = entry.path();
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(Error::io("read update helper", error)),
        };
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            continue;
        }
        if std::fs::remove_file(&path).is_err() {
            remaining = true;
        }
    }
    Ok(remaining)
}

/// Copy the currently running executable to a unique helper path and prepare
/// the direct-process arguments used to apply a staged update after exit.
/// `launch_args` should be the original process arguments excluding argv[0].
pub fn prepare_update_restart(
    executable: impl AsRef<Path>,
    staged_bundle: impl AsRef<Path>,
    target_bundle: impl AsRef<Path>,
    launch_args: &[OsString],
) -> Result<UpdateRestart> {
    let executable = executable.as_ref();
    let source_metadata = std::fs::symlink_metadata(executable)
        .map_err(|error| Error::io("read update helper source", error))?;
    if !source_metadata.is_file() || source_metadata.file_type().is_symlink() {
        return Err(Error::invalid(
            "update helper source",
            "source must be a regular file",
        ));
    }
    let executable = executable
        .canonicalize()
        .map_err(|error| Error::io("canonicalize update helper source", error))?;
    let staged_bundle = require_absolute_directory(staged_bundle.as_ref(), "staged bundle")?;
    let target_bundle = require_absolute_path(target_bundle.as_ref(), "target bundle")?;
    if staged_bundle == target_bundle {
        return Err(Error::invalid(
            "target bundle",
            "staged and target bundles must differ",
        ));
    }
    // Keep the helper outside the bundle being replaced so backing up the
    // target directory does not move the process performing the replacement.
    let helper_parent = target_bundle
        .parent()
        .ok_or_else(|| Error::invalid("target bundle", "target bundle has no parent"))?;
    let helper_path = copy_helper(&executable, helper_parent)?;
    Ok(UpdateRestart {
        helper_path,
        staged_bundle,
        target_bundle,
        parent_pid: std::process::id(),
        launch_args: launch_args.to_vec(),
        working_dir: std::env::current_dir().ok(),
    })
}

/// Spawn the prepared helper with direct argv passing. The caller must stop
/// using the target bundle and exit promptly after this returns successfully.
pub fn spawn_update_restart(request: &UpdateRestart) -> Result<Child> {
    request.validate()?;
    let helper_working_dir = request
        .target_bundle
        .parent()
        .filter(|directory| directory.is_dir())
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir);
    let mut command = Command::new(&request.helper_path);
    command
        .current_dir(helper_working_dir)
        .arg(APPLY_UPDATE_ARGUMENT)
        .arg(UPDATE_STAGING_ARGUMENT)
        .arg(&request.staged_bundle)
        .arg(UPDATE_TARGET_ARGUMENT)
        .arg(&request.target_bundle)
        .arg(UPDATE_PARENT_PID_ARGUMENT)
        .arg(request.parent_pid.to_string());
    if let Some(working_dir) = &request.working_dir {
        command.arg(UPDATE_WORKING_DIR_ARGUMENT).arg(working_dir);
    }
    command
        .arg(UPDATE_LAUNCH_ARGUMENTS_MARKER)
        .args(&request.launch_args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
        .spawn()
        .map_err(|error| Error::io("spawn update helper", error))
}

impl UpdateRestart {
    fn validate(&self) -> Result<()> {
        require_absolute_file(&self.helper_path, "update helper")?;
        require_absolute_directory(&self.staged_bundle, "staged bundle")?;
        require_absolute_path(&self.target_bundle, "target bundle")?;
        if self.staged_bundle == self.target_bundle {
            return Err(Error::invalid(
                "target bundle",
                "staged and target bundles must differ",
            ));
        }
        Ok(())
    }
}

fn require_absolute_path(path: &Path, field: &'static str) -> Result<PathBuf> {
    if path.as_os_str().is_empty() || path.to_string_lossy().contains('\0') || !path.is_absolute() {
        return Err(Error::invalid(
            field,
            "an absolute path without NUL is required",
        ));
    }
    Ok(path.to_path_buf())
}

fn require_absolute_file(path: &Path, field: &'static str) -> Result<PathBuf> {
    let path = require_absolute_path(path, field)?;
    let metadata =
        std::fs::symlink_metadata(&path).map_err(|error| Error::io("read update helper", error))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(Error::invalid(field, "a regular file is required"));
    }
    Ok(path)
}

fn require_absolute_directory(path: &Path, field: &'static str) -> Result<PathBuf> {
    let path = require_absolute_path(path, field)?;
    let metadata =
        std::fs::symlink_metadata(&path).map_err(|error| Error::io("read staged bundle", error))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(Error::invalid(field, "a regular directory is required"));
    }
    Ok(path)
}

fn copy_helper(executable: &Path, parent: &Path) -> Result<PathBuf> {
    let stem = executable
        .file_name()
        .unwrap_or_else(|| OsStr::new("mystocks"))
        .to_string_lossy();
    for sequence in 0..100u32 {
        let path = parent.join(format!(
            ".{stem}.mystocks-update-helper-{}-{sequence}",
            std::process::id()
        ));
        let created = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path);
        match created {
            Ok(file) => drop(file),
            Err(_) => continue,
        }
        if let Err(error) = std::fs::copy(executable, &path) {
            let _ = std::fs::remove_file(&path);
            return Err(Error::io("copy update helper", error));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(metadata) = std::fs::metadata(executable) {
                let _ = std::fs::set_permissions(&path, metadata.permissions());
            } else {
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
            }
        }
        return Ok(path);
    }
    Err(Error::native(
        "copy update helper",
        "could not allocate a unique helper path",
    ))
}

#[derive(Clone, Debug)]
pub struct UpdateApplyRequest {
    pub staged_bundle: PathBuf,
    pub target_bundle: PathBuf,
    pub parent_pid: u32,
    pub launch_args: Vec<OsString>,
    pub working_dir: Option<PathBuf>,
}

/// Apply a staged bundle after the old process exits, then launch the new
/// executable with the original arguments. Replacement is rollback-safe: the
/// old bundle is restored if either rename or launch fails.
pub fn apply_update_and_restart(request: &UpdateApplyRequest) -> Result<Child> {
    let staged = require_absolute_directory(&request.staged_bundle, "staged bundle")?;
    let target = require_absolute_path(&request.target_bundle, "target bundle")?;
    if staged == target {
        return Err(Error::invalid(
            "target bundle",
            "staged and target bundles must differ",
        ));
    }
    let staged_parent = staged
        .parent()
        .ok_or_else(|| Error::invalid("staged bundle", "bundle has no parent"))?;
    let target_parent = target
        .parent()
        .ok_or_else(|| Error::invalid("target bundle", "bundle has no parent"))?;
    let _staged_parent = staged_parent
        .canonicalize()
        .map_err(|error| Error::io("resolve staged bundle parent", error))?;
    let target_parent = target_parent
        .canonicalize()
        .map_err(|error| Error::io("resolve target bundle parent", error))?;
    if staged.starts_with(&target) || target.starts_with(&staged) {
        return Err(Error::invalid(
            "target bundle",
            "staged and target bundles must not contain each other",
        ));
    }
    if request.parent_pid == std::process::id() {
        return Err(Error::invalid(
            "parent process",
            "update helper cannot wait for itself",
        ));
    }
    // A Windows process with its current directory inside the target bundle
    // prevents that directory from being renamed. Leave the target before
    // waiting for the old application to exit and replacing it.
    std::env::set_current_dir(&target_parent)
        .map_err(|error| Error::io("leave target bundle working directory", error))?;
    wait_for_parent(request.parent_pid)?;
    let backup = unique_sibling(&target, "backup")?;
    let had_target = std::fs::symlink_metadata(&target).is_ok();
    if had_target {
        let metadata = std::fs::symlink_metadata(&target)
            .map_err(|error| Error::io("read current application bundle", error))?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(Error::invalid(
                "target bundle",
                "target must be a regular directory",
            ));
        }
        std::fs::rename(&target, &backup)
            .map_err(|error| Error::io("backup current application bundle", error))?;
    }
    if let Err(error) = std::fs::rename(&staged, &target) {
        if had_target {
            let _ = std::fs::rename(&backup, &target);
        }
        return Err(Error::io("install staged application bundle", error));
    }

    let executable = {
        #[cfg(target_os = "macos")]
        {
            macos::bundle_executable(&target)
        }
        #[cfg(windows)]
        {
            windows::bundle_executable(&target)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = &target;
            return Err(Error::unsupported("application bundle updates"));
        }
    };
    let mut launch_command = Command::new(&executable);
    launch_command
        .args(&request.launch_args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(working_dir) = request.working_dir.as_ref().filter(|path| path.is_dir()) {
        launch_command.current_dir(working_dir);
    }
    let launch = launch_command.spawn();
    let child = match launch {
        Ok(child) => child,
        Err(error) => {
            let _ = std::fs::rename(&target, &staged);
            if had_target {
                let _ = std::fs::rename(&backup, &target);
            }
            return Err(Error::io("launch updated application", error));
        }
    };
    if had_target {
        let _ = std::fs::remove_dir_all(&backup);
    }
    if let Some(parent) = staged.parent()
        && parent != target_parent
        && parent
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with(".mystocks-update-"))
    {
        let _ = std::fs::remove_dir(parent);
    }
    Ok(child)
}

fn unique_sibling(path: &Path, suffix: &str) -> Result<PathBuf> {
    let parent = path
        .parent()
        .ok_or_else(|| Error::invalid("target bundle", "bundle has no parent"))?;
    let name = path
        .file_name()
        .unwrap_or_else(|| OsStr::new("MyStocks"))
        .to_string_lossy();
    for sequence in 0..100u32 {
        let candidate = parent.join(format!(
            ".{name}.mystocks-{suffix}-{}-{sequence}",
            std::process::id()
        ));
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(Error::native(
        "prepare application bundle replacement",
        "could not allocate a unique backup path",
    ))
}

fn wait_for_parent(pid: u32) -> Result<()> {
    if pid == 0 {
        return Ok(());
    }
    #[cfg(windows)]
    {
        windows::wait_for_process_exit(pid)
    }
    #[cfg(target_os = "macos")]
    {
        macos::wait_for_process_exit(pid)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = pid;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotificationLevel {
    #[default]
    Information,
    Warning,
    Error,
}
#[derive(Debug, Clone)]
pub struct Notification {
    pub title: String,
    pub body: String,
    pub level: NotificationLevel,
}
impl Notification {
    pub fn new(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            level: NotificationLevel::Information,
        }
    }
    pub(crate) fn validate(&self) -> Result<()> {
        if self.title.trim().is_empty() {
            return Err(Error::invalid("notification", "title is required"));
        }
        if self.title.contains('\0') || self.body.contains('\0') {
            return Err(Error::invalid("notification", "NUL is not allowed"));
        }
        Ok(())
    }
}

/// 异步通知提交结果，成功表示系统接受请求，不代表用户已阅读或显示了 banner。
/// 必须轮询至收到一个结果，否则异步权限/提交错误无法报告给 UI。
#[must_use = "poll the notification ticket to observe asynchronous submission errors"]
pub struct NotificationTicket {
    receiver: Receiver<Result<()>>,
    finished: bool,
}
impl NotificationTicket {
    pub fn try_recv(&mut self) -> Option<Result<()>> {
        if self.finished {
            return None;
        }
        match self.receiver.try_recv() {
            Ok(result) => {
                self.finished = true;
                Some(result)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.finished = true;
                Some(Err(Error::native(
                    "submit system notification",
                    "completion channel closed before a result",
                )))
            }
        }
    }
    pub fn is_finished(&self) -> bool {
        self.finished
    }
    pub(crate) fn from_receiver(receiver: Receiver<Result<()>>) -> Self {
        Self {
            receiver,
            finished: false,
        }
    }
    #[cfg(windows)]
    pub(crate) fn completed(result: Result<()>) -> Self {
        let (sender, receiver) = std::sync::mpsc::channel();
        if let Err(error) = sender.send(result) {
            tracing::error!(%error, "notification completion channel disconnected");
        }
        Self::from_receiver(receiver)
    }
}

/// 打开 http/https/mailto 等显式 URL，拒绝 file:// 与脚本 scheme；文件请用 open_path。
pub fn open_url(thread: &MainThread, url: &str) -> Result<()> {
    thread.check("open system URL")?;
    validate_url(url)?;
    #[cfg(target_os = "macos")]
    {
        macos::open_url(url)
    }
    #[cfg(windows)]
    {
        windows::open_url(url)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    Err(Error::unsupported("system URL opener"))
}

pub fn open_path(thread: &MainThread, path: impl AsRef<Path>) -> Result<()> {
    thread.check("open system path")?;
    let path = path
        .as_ref()
        .canonicalize()
        .map_err(|e| Error::io("resolve system path", e))?;
    #[cfg(target_os = "macos")]
    {
        macos::open_path(&path)
    }
    #[cfg(windows)]
    {
        windows::open_path(&path)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = path;
        Err(Error::unsupported("system path opener"))
    }
}

/// 与旧版一致先创建目录，目录创建或打开失败均返回 Err。
pub fn open_directory(thread: &MainThread, path: impl AsRef<Path>) -> Result<()> {
    thread.check("open system directory")?;
    let path = path.as_ref();
    if path.as_os_str().is_empty() {
        return Err(Error::invalid("directory", "empty path"));
    }
    std::fs::create_dir_all(path)
        .map_err(|e| Error::io("create directory for system opener", e))?;
    open_path(thread, path)
}

/// 不依赖 UI 线程的系统 URL 启动器，可从 Tokio spawn_blocking 调用。
/// 此函数等待系统启动器返回；不会通过 shell 解释 URL。
pub fn open_url_background(url: &str) -> Result<()> {
    validate_url(url)?;
    #[cfg(target_os = "macos")]
    {
        macos::open_background(std::ffi::OsStr::new(url))
    }
    #[cfg(windows)]
    {
        windows::open_url(url)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    Err(Error::unsupported("background system URL opener"))
}

/// 可从任意线程调用；路径必须存在，系统启动失败返回 Err。
pub fn open_path_background(path: impl AsRef<Path>) -> Result<()> {
    let path = path
        .as_ref()
        .canonicalize()
        .map_err(|e| Error::io("resolve system path", e))?;
    #[cfg(target_os = "macos")]
    {
        macos::open_background(path.as_os_str())
    }
    #[cfg(windows)]
    {
        windows::open_path(&path)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = path;
        Err(Error::unsupported("background system path opener"))
    }
}

pub fn open_directory_background(path: impl AsRef<Path>) -> Result<()> {
    let path = path.as_ref();
    if path.as_os_str().is_empty() {
        return Err(Error::invalid("directory", "empty path"));
    }
    std::fs::create_dir_all(path)
        .map_err(|e| Error::io("create directory for system opener", e))?;
    open_path_background(path)
}

/// macOS 使用 UserNotifications；必须是带 bundle identifier 的 .app。
/// Windows 使用 Tray::notify（与已有托盘绑定，避免瞬时托盘消失导致通知失效）。
pub fn notify(thread: &MainThread, notification: &Notification) -> Result<NotificationTicket> {
    thread.check("submit system notification")?;
    notification.validate()?;
    #[cfg(target_os = "macos")]
    {
        macos::notify(notification)
    }
    #[cfg(windows)]
    {
        Err(Error::unsupported(
            "standalone Windows notification; use Tray::notify",
        ))
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        Err(Error::unsupported("system notification"))
    }
}

/// macOS 仅在 UI 明确发起授权流程时调用；notify 自身不弹出授权框。
/// Windows balloon 无此独立授权接口，返回 Unsupported。
pub fn request_notification_permission(thread: &MainThread) -> Result<NotificationTicket> {
    thread.check("request notification permission")?;
    #[cfg(target_os = "macos")]
    {
        macos::request_permission()
    }
    #[cfg(not(target_os = "macos"))]
    Err(Error::unsupported("notification authorization request"))
}

fn validate_url(url: &str) -> Result<()> {
    if url.is_empty() || url.chars().any(char::is_control) {
        return Err(Error::invalid("URL", "empty URL or control character"));
    }
    let (scheme, tail) = url
        .split_once(':')
        .ok_or_else(|| Error::invalid("URL", "a URL scheme is required"))?;
    if tail.is_empty() {
        return Err(Error::invalid("URL", "URL target is empty"));
    }
    if !["http", "https", "mailto"]
        .iter()
        .any(|allowed| scheme.eq_ignore_ascii_case(allowed))
    {
        return Err(Error::invalid(
            "URL",
            "supported schemes are http, https and mailto",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn system_url_input_is_not_a_shell_command() {
        assert!(validate_url("https://example.com/a?q=$HOME").is_ok());
        assert!(validate_url("mailto:a@example.com").is_ok());
        for invalid in [
            "",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "https:",
            "https://a\nopen",
        ] {
            assert!(validate_url(invalid).is_err());
        }
    }
    #[cfg(windows)]
    #[test]
    fn self_update_cleanup_removes_stale_helpers_only() {
        let root = tempfile::tempdir().unwrap();
        let bundle = root.path().join("MyStocks");
        std::fs::create_dir(&bundle).unwrap();
        let executable = bundle.join("MyStocks.exe");
        std::fs::write(&executable, b"binary").unwrap();
        let helper = root.path().join(".MyStocks.exe.mystocks-update-helper-1-0");
        std::fs::write(&helper, b"helper").unwrap();
        let unrelated = root.path().join("user-file.txt");
        std::fs::write(&unrelated, b"keep").unwrap();

        assert!(!cleanup_update_helpers(&executable).unwrap());
        assert!(!helper.exists());
        assert!(unrelated.exists());
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn update_helper_is_created_outside_target_bundle() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("MyStocks");
        std::fs::create_dir(&target).unwrap();
        let staged_parent = root.path().join(".mystocks-update-test");
        std::fs::create_dir(&staged_parent).unwrap();
        let staged = staged_parent.join("MyStocks");
        std::fs::create_dir(&staged).unwrap();
        let source = root.path().join("source-helper");
        std::fs::write(&source, b"helper").unwrap();
        let launch_args = vec![OsString::from("--settings")];

        let request = prepare_update_restart(&source, &staged, &target, &launch_args).unwrap();
        assert_eq!(request.helper_path.parent(), Some(root.path()));
        assert!(!request.helper_path.starts_with(&target));
        assert_eq!(request.parent_pid, std::process::id());
        assert_eq!(request.launch_args, launch_args);
        let _ = std::fs::remove_file(request.helper_path);
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn update_apply_rejects_nested_staging_and_self_parent() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("MyStocks");
        std::fs::create_dir(&target).unwrap();
        let nested = target.join("nested");
        std::fs::create_dir(&nested).unwrap();
        let staged = nested.join("MyStocks");
        std::fs::create_dir(&staged).unwrap();
        let nested_request = UpdateApplyRequest {
            staged_bundle: staged,
            target_bundle: target.clone(),
            parent_pid: 0,
            launch_args: vec![],
            working_dir: None,
        };
        assert!(apply_update_and_restart(&nested_request).is_err());

        let sibling_staged = root.path().join("second").join("MyStocks");
        std::fs::create_dir_all(&sibling_staged).unwrap();
        let self_parent = UpdateApplyRequest {
            staged_bundle: sibling_staged,
            target_bundle: target,
            parent_pid: std::process::id(),
            launch_args: vec![],
            working_dir: None,
        };
        assert!(apply_update_and_restart(&self_parent).is_err());
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn applies_staged_bundle_and_launches_updated_executable() {
        let root = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let (target_name, executable_rel, source_executable, parent_program, parent_args) = (
            "MyStocks",
            "MyStocks.exe",
            std::env::var_os("SystemRoot")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:Windows"))
                .join("System32")
                .join("whoami.exe"),
            "cmd",
            vec!["/C", "exit", "0"],
        );
        #[cfg(target_os = "macos")]
        let (target_name, executable_rel, source_executable, parent_program, parent_args) = (
            "MyStocks.app",
            "Contents/MacOS/MyStocks",
            PathBuf::from("/usr/bin/true"),
            "/usr/bin/true",
            Vec::<&str>::new(),
        );
        let target = root.path().join(target_name);
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("old.txt"), b"old").unwrap();
        let staged_parent = root.path().join(".mystocks-update-test");
        let staged = staged_parent.join(target_name);
        let staged_executable = staged.join(executable_rel);
        std::fs::create_dir_all(staged_executable.parent().unwrap()).unwrap();
        std::fs::copy(&source_executable, &staged_executable).unwrap();
        std::fs::write(staged.join("new.txt"), b"new").unwrap();
        let parent_pid = {
            let mut parent = Command::new(parent_program)
                .args(parent_args)
                .spawn()
                .unwrap();
            let pid = parent.id();
            let _ = parent.wait();
            pid
        };

        let mut child = apply_update_and_restart(&UpdateApplyRequest {
            staged_bundle: staged,
            target_bundle: target.clone(),
            parent_pid,
            launch_args: vec![],
            working_dir: None,
        })
        .unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(std::fs::read(target.join("new.txt")).unwrap(), b"new");
        assert!(!target.join("old.txt").exists());
        assert!(target.join(executable_rel).is_file());
        assert!(!staged_parent.exists());
        assert!(
            !root
                .path()
                .join(format!(
                    ".{target_name}.mystocks-backup-{}",
                    std::process::id()
                ))
                .exists()
        );
    }

    #[test]
    fn asynchronous_errors_are_observable_once() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut ticket = NotificationTicket::from_receiver(receiver);
        assert!(ticket.try_recv().is_none());
        sender
            .send(Err(Error::native("mock notification", "permission denied")))
            .unwrap();
        assert!(ticket.try_recv().unwrap().is_err());
        assert!(ticket.is_finished());
        assert!(ticket.try_recv().is_none());
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn update_apply_child_entry() {
        let Some(root) = std::env::var_os("MYSTOCKS_UPDATE_APPLY_CHILD_ROOT").map(PathBuf::from)
        else {
            return;
        };
        let target_name = if cfg!(windows) {
            "MyStocks"
        } else {
            "MyStocks.app"
        };
        let target = root.join(target_name);
        let staged = root.join(".mystocks-update-test").join(target_name);
        let mut child = apply_update_and_restart(&UpdateApplyRequest {
            staged_bundle: staged,
            target_bundle: target,
            parent_pid: 0,
            launch_args: vec![],
            working_dir: Some(root),
        })
        .expect("update apply from a target working directory must succeed");
        assert!(child.wait().unwrap().success());
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn update_apply_releases_target_working_directory_before_rename() {
        let root = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let (target_name, executable_rel, source_executable) = (
            "MyStocks",
            "MyStocks.exe",
            std::env::var_os("SystemRoot")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
                .join("System32")
                .join("whoami.exe"),
        );
        #[cfg(target_os = "macos")]
        let (target_name, executable_rel, source_executable) = (
            "MyStocks.app",
            "Contents/MacOS/MyStocks",
            PathBuf::from("/usr/bin/true"),
        );
        let target = root.path().join(target_name);
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("old.txt"), b"old").unwrap();
        let staged_parent = root.path().join(".mystocks-update-test");
        let staged = staged_parent.join(target_name);
        let staged_executable = staged.join(executable_rel);
        std::fs::create_dir_all(staged_executable.parent().unwrap()).unwrap();
        std::fs::copy(&source_executable, &staged_executable).unwrap();
        std::fs::write(staged.join("new.txt"), b"new").unwrap();

        let (_, module) = module_path!().split_once("::").unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("{module}::update_apply_child_entry"),
                "--nocapture",
            ])
            .current_dir(&target)
            .env("MYSTOCKS_UPDATE_APPLY_CHILD_ROOT", root.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(std::fs::read(target.join("new.txt")).unwrap(), b"new");
        assert!(!target.join("old.txt").exists());
        assert!(target.join(executable_rel).is_file());
        assert!(!staged_parent.exists());
    }
}
