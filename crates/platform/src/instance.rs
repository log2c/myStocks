//! 基于操作系统排他文件锁的单实例保护。持有 guard 至应用退出；不可删除锁文件。
//! 进程崩溃后系统自动释放锁，不依赖 PID 探测或删除陈旧文件。
use crate::{Error, Result};
use std::{
    fs::{File, OpenOptions},
    io::{Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub struct SingleInstance {
    _file: File,
    path: PathBuf,
}

impl SingleInstance {
    /// 使用稳定的用户数据目录路径，例如 ~/.myStocks/myStocks.lock。
    /// 父目录须由调用者准备；权限、路径或锁操作错误绝不作为成功处理。
    pub fn acquire(path: impl AsRef<Path>) -> Result<Self> {
        Self::try_acquire(path.as_ref())?
            .ok_or_else(|| Error::AlreadyRunning(path.as_ref().display().to_string()))
    }

    /// Ok(None) 仅表示另一进程持有锁；其他错误均为 Err。
    pub fn try_acquire(path: impl AsRef<Path>) -> Result<Option<Self>> {
        #[cfg(any(target_os = "macos", windows))]
        {
            let path = path.as_ref();
            if path.file_name().is_none() {
                return Err(Error::invalid(
                    "instance lock",
                    "a lock file path is required",
                ));
            }
            let mut options = OpenOptions::new();
            options.read(true).write(true).create(true).truncate(false);
            #[cfg(target_os = "macos")]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
            }
            let mut file = options
                .open(path)
                .map_err(|e| Error::io("open single-instance lock", e))?;
            match file.try_lock() {
                Ok(()) => {}
                Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
                Err(std::fs::TryLockError::Error(error)) => {
                    return Err(Error::io("acquire single-instance lock", error));
                }
            }
            file.set_len(0)
                .map_err(|e| Error::io("write single-instance owner", e))?;
            file.seek(SeekFrom::Start(0))
                .map_err(|e| Error::io("seek single-instance lock", e))?;
            writeln!(file, "{}", std::process::id())
                .map_err(|e| Error::io("write single-instance owner", e))?;
            file.flush()
                .map_err(|e| Error::io("flush single-instance lock", e))?;
            Ok(Some(Self {
                _file: file,
                path: path.to_path_buf(),
            }))
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = path;
            Err(Error::unsupported("single-instance desktop lock"))
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(all(test, any(target_os = "macos", windows)))]
mod tests {
    use super::*;
    #[test]
    fn lock_is_exclusive_and_recoverable_without_unlinking() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("instance.lock");
        let first = SingleInstance::acquire(&path).unwrap();
        assert!(SingleInstance::try_acquire(&path).unwrap().is_none());
        drop(first);
        let next = SingleInstance::acquire(&path).unwrap();
        assert_eq!(next.path(), path);
        assert!(path.is_file());
    }
}
