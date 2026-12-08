//! 系统 URL/目录打开和通知。所有操作均显式返回 OS 错误，不启动 shell。
use crate::{Error, Result, threading::MainThread};
use std::{
    path::Path,
    sync::mpsc::{Receiver, TryRecvError},
};
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
pub(crate) mod windows;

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
}
