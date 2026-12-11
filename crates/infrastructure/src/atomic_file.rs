//! 同目录临时文件、备份和排他事务。先落盘再改名，任何验证错误都不会碰原文件。

use crate::{Error, Result};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WriteReport {
    pub path: PathBuf,
    pub backup: Option<PathBuf>,
    pub bytes_written: usize,
    pub changed: bool,
}

pub(crate) fn sibling_with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name: OsString = path.file_name().unwrap_or_default().to_owned();
    name.push(suffix);
    path.with_file_name(name)
}

pub fn backup_path(path: &Path) -> PathBuf {
    sibling_with_suffix(path, ".bak")
}

/// 锁覆盖整个读-验证-合并-写事务；仍检查内容，避免不遵守锁的外部编辑器被覆盖。
pub struct FileTransaction {
    path: PathBuf,
    lock: File,
    original: Option<Vec<u8>>,
}

impl FileTransaction {
    pub fn begin(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if path.as_os_str().is_empty() || path.file_name().is_none() {
            return Err(Error::Config("文件路径为空或指向目录".into()));
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent).map_err(|e| Error::io("创建目录", parent, e))?;
        if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(Error::Config("持久化目标不能是符号链接".into()));
        }
        let lock_path = sibling_with_suffix(path, ".lock");
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| Error::io("打开事务锁", &lock_path, e))?;
        lock.lock()
            .map_err(|e| Error::io("锁定文件", &lock_path, e))?;
        let original = read_optional(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            lock,
            original,
        })
    }

    pub fn original(&self) -> Option<&[u8]> {
        self.original.as_deref()
    }

    pub fn commit(self, bytes: &[u8]) -> Result<WriteReport> {
        if read_optional(&self.path)? != self.original {
            return Err(Error::ConcurrentModification(self.path.clone()));
        }
        if self.original.as_deref() == Some(bytes) {
            return Ok(WriteReport {
                path: self.path.clone(),
                backup: None,
                bytes_written: bytes.len(),
                changed: false,
            });
        }
        let backup = if let Some(original) = &self.original {
            let backup = backup_path(&self.path);
            replace_bytes(&backup, original, Some(&self.path))?;
            Some(backup)
        } else {
            None
        };
        // 创建临时文件后再次核对，尽可能缩小与外部编辑器竞态的窗口。
        let mut temporary = prepared_temp(&self.path, bytes, Some(&self.path))?;
        if read_optional(&self.path)? != self.original {
            return Err(Error::ConcurrentModification(self.path.clone()));
        }
        temporary
            .as_file_mut()
            .sync_all()
            .map_err(|e| Error::io("同步临时文件", &self.path, e))?;
        temporary
            .persist(&self.path)
            .map_err(|e| Error::io("原子替换文件", &self.path, e.error))?;
        sync_parent(&self.path)?;
        Ok(WriteReport {
            path: self.path.clone(),
            backup,
            bytes_written: bytes.len(),
            changed: true,
        })
    }
}

impl Drop for FileTransaction {
    fn drop(&mut self) {
        let _ = self.lock.unlock();
    }
}

pub fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io("读取文件", path, e)),
    }
}

fn prepared_temp(
    path: &Path,
    bytes: &[u8],
    permissions_from: Option<&Path>,
) -> Result<NamedTempFile> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temporary = tempfile::Builder::new()
        .prefix(".mystocks-")
        .suffix(".tmp")
        .tempfile_in(parent)
        .map_err(|e| Error::io("创建临时文件", parent, e))?;
    if let Some(source) = permissions_from
        && let Ok(metadata) = fs::metadata(source)
    {
        temporary
            .as_file()
            .set_permissions(metadata.permissions())
            .map_err(|e| Error::io("保留文件权限", path, e))?;
    }
    temporary
        .write_all(bytes)
        .map_err(|e| Error::io("写入临时文件", path, e))?;
    temporary
        .as_file_mut()
        .sync_all()
        .map_err(|e| Error::io("同步临时文件", path, e))?;
    Ok(temporary)
}

fn replace_bytes(path: &Path, bytes: &[u8], permissions_from: Option<&Path>) -> Result<()> {
    prepared_temp(path, bytes, permissions_from)?
        .persist(path)
        .map_err(|e| Error::io("写入备份", path, e.error))?;
    sync_parent(path)
}

pub(crate) fn sync_parent(_path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        let parent = _path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        File::open(parent)
            .and_then(|f| f.sync_all())
            .map_err(|e| Error::io("同步目录", parent, e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn atomically_keeps_one_previous_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/data.yaml");
        assert!(FileTransaction::begin(&path).unwrap().original().is_none());
        let initial = FileTransaction::begin(&path)
            .unwrap()
            .commit(b"first")
            .unwrap();
        assert!(initial.backup.is_none());
        let second = FileTransaction::begin(&path)
            .unwrap()
            .commit(b"second")
            .unwrap();
        assert_eq!(fs::read(second.backup.unwrap()).unwrap(), b"first");
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert!(
            !FileTransaction::begin(&path)
                .unwrap()
                .commit(b"second")
                .unwrap()
                .changed
        );
    }
    #[test]
    fn detects_external_editor_and_leaves_original_intact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.ini");
        fs::write(&path, b"initial").unwrap();
        let transaction = FileTransaction::begin(&path).unwrap();
        fs::write(&path, b"external edit").unwrap();
        assert!(matches!(
            transaction.commit(b"overwrite"),
            Err(Error::ConcurrentModification(_))
        ));
        assert_eq!(fs::read(&path).unwrap(), b"external edit");
    }
}
