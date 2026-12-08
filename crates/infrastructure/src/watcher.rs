//! 监听父目录以跨越 QSaveFile/原子改名的 inode 替换；只返回事件，绝不发起同步。

use crate::{Error, Result};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileChangeKind {
    Created,
    Modified,
    Removed,
    Renamed,
}
#[derive(Clone, Debug)]
pub struct FileChange {
    pub path: PathBuf,
    pub kind: FileChangeKind,
}

pub struct FileWatcher {
    _watcher: RecommendedWatcher,
    receiver: mpsc::Receiver<std::result::Result<FileChange, String>>,
    suppressed_until_ms: Arc<AtomicU64>,
    debounce: Duration,
}
impl std::fmt::Debug for FileWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileWatcher")
            .field("debounce", &self.debounce)
            .finish_non_exhaustive()
    }
}
impl FileWatcher {
    pub fn new(path: impl AsRef<Path>) -> Result<Self> {
        Self::with_debounce(path, Duration::from_millis(150))
    }
    pub fn with_debounce(path: impl AsRef<Path>, debounce: Duration) -> Result<Self> {
        let path = absolute_path(path.as_ref())?;
        let parent = path
            .parent()
            .ok_or_else(|| Error::Config("监听文件没有父目录".into()))?;
        if !parent.is_dir() {
            return Err(Error::io(
                "监听目录",
                parent,
                std::io::Error::new(std::io::ErrorKind::NotFound, "目录不存在"),
            ));
        }
        let (sender, receiver) = mpsc::channel(128);
        let suppressed_until_ms = Arc::new(AtomicU64::new(0));
        let suppressed = suppressed_until_ms.clone();
        let watched = path.clone();
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                if now_ms() < suppressed.load(Ordering::Relaxed) {
                    return;
                }
                match event {
                    Ok(event) => {
                        if !event
                            .paths
                            .iter()
                            .any(|event_path| canonical_event_path(event_path) == watched)
                        {
                            return;
                        }
                        let kind = match event.kind {
                            EventKind::Create(_) => FileChangeKind::Created,
                            EventKind::Modify(notify::event::ModifyKind::Name(_)) => {
                                FileChangeKind::Renamed
                            }
                            EventKind::Modify(_) => FileChangeKind::Modified,
                            EventKind::Remove(_) => FileChangeKind::Removed,
                            EventKind::Any | EventKind::Other => FileChangeKind::Modified,
                            _ => return,
                        };
                        let _ = sender.try_send(Ok(FileChange {
                            path: watched.clone(),
                            kind,
                        }));
                    }
                    Err(_) => {
                        let _ = sender.try_send(Err("文件监听后端报告错误".into()));
                    }
                }
            })
            .map_err(|_| Error::Config("无法创建文件监听服务".into()))?;
        watcher
            .watch(parent, RecursiveMode::NonRecursive)
            .map_err(|_| Error::Config("无法监听文件所在目录".into()))?;
        Ok(Self {
            _watcher: watcher,
            receiver,
            suppressed_until_ms,
            debounce,
        })
    }
    /// 应用刚应用远端文件时可暂停本地变更事件；不影响文件写入，结束后无需重建 watcher。
    pub fn suppress_for(&mut self, duration: Duration) {
        self.suppressed_until_ms.store(
            now_ms().saturating_add(duration.as_millis().min(u64::MAX as u128) as u64),
            Ordering::Relaxed,
        );
        while self.receiver.try_recv().is_ok() {}
    }
    pub fn resume(&self) {
        self.suppressed_until_ms.store(0, Ordering::Relaxed);
    }
    pub async fn next_change(&mut self, cancel: &CancellationToken) -> Result<Option<FileChange>> {
        loop {
            let first = tokio::select! { biased; _ = cancel.cancelled() => return Err(Error::Canceled), event = self.receiver.recv() => event };
            let Some(first) = first else { return Ok(None) };
            let mut change = first.map_err(Error::Config)?;
            loop {
                let next = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Err(Error::Canceled),
                    event = self.receiver.recv() => event,
                    _ = tokio::time::sleep(self.debounce) => break,
                };
                match next {
                    Some(Ok(event)) => change = event,
                    Some(Err(error)) => return Err(Error::Config(error)),
                    None => break,
                }
            }
            if now_ms() >= self.suppressed_until_ms.load(Ordering::Relaxed) {
                return Ok(Some(change));
            }
        }
    }
}
fn absolute_path(path: &Path) -> Result<PathBuf> {
    if path.as_os_str().is_empty() {
        return Err(Error::Config("监听路径为空".into()));
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .map_err(|e| Error::io("取得当前目录", path, e))?
    };
    Ok(canonical_event_path(&absolute))
}
/// macOS FSEvents 返回 /private/var，而临时目录常以 /var 创建；统一真实父目录，
/// 删除/改名后的目标虽已不存在，父目录仍可以规范化。
fn canonical_event_path(path: &Path) -> PathBuf {
    if let Some(parent) = path.parent()
        && let Ok(parent) = std::fs::canonicalize(parent)
        && let Some(name) = path.file_name()
    {
        return parent.join(name);
    }
    path.to_path_buf()
}
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn observes_atomic_replacement_and_next_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.yaml");
        std::fs::write(&path, b"first").unwrap();
        let mut watcher = FileWatcher::with_debounce(&path, Duration::from_millis(20)).unwrap();
        let cancel = CancellationToken::new();
        let replacement = dir.path().join("replacement");
        std::fs::write(&replacement, b"second").unwrap();
        std::fs::rename(replacement, &path).unwrap();
        let first = tokio::time::timeout(Duration::from_secs(5), watcher.next_change(&cancel))
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(first.path, std::fs::canonicalize(&path).unwrap());
        std::fs::write(&path, b"third").unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(5), watcher.next_change(&cancel))
                .await
                .unwrap()
                .unwrap()
                .is_some()
        );
        cancel.cancel();
        assert!(matches!(
            watcher.next_change(&cancel).await,
            Err(Error::Canceled)
        ));
    }
}
