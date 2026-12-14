//! 普通日志的有界滚动与保留，只处理本应用命名的普通文件。
use chrono::{Days, Local, NaiveDate};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy)]
pub(crate) struct LogPolicy {
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
    pub retention_days: u64,
}

impl Default for LogPolicy {
    fn default() -> Self {
        Self {
            max_file_bytes: 10 * 1024 * 1024,
            max_total_bytes: 100 * 1024 * 1024,
            retention_days: 14,
        }
    }
}

struct Segment {
    date: NaiveDate,
    path: PathBuf,
    bytes: u64,
    file: BufWriter<File>,
}

pub(crate) struct RollingLog {
    directory: PathBuf,
    policy: LogPolicy,
    current: Option<Segment>,
}

impl RollingLog {
    pub fn new(directory: &Path, policy: LogPolicy) -> io::Result<Self> {
        let output = Self {
            directory: directory.into(),
            policy,
            current: None,
        };
        output.prune(Local::now().date_naive())?;
        Ok(output)
    }

    pub fn write(&mut self, date: &str, line: &[u8]) -> io::Result<()> {
        let date = NaiveDate::parse_from_str(date, "%Y%m%d")
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        let rotate = self.current.as_ref().is_none_or(|segment| {
            segment.date != date
                || (segment.bytes > 0
                    && segment.bytes.saturating_add(line.len() as u64) > self.policy.max_file_bytes)
        });
        if rotate {
            self.flush(true)?;
            self.current = None;
            self.open_segment(date)?;
        }
        let segment = self.current.as_mut().expect("a segment was opened");
        segment.file.write_all(line)?;
        segment.bytes = segment.bytes.saturating_add(line.len() as u64);
        Ok(())
    }

    pub fn flush(&mut self, sync: bool) -> io::Result<()> {
        if let Some(segment) = self.current.as_mut() {
            segment.file.flush()?;
            if sync {
                segment.file.get_ref().sync_all()?;
            }
        }
        Ok(())
    }

    fn open_segment(&mut self, date: NaiveDate) -> io::Result<()> {
        let mut next = 0;
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            if let Some((found_date, index)) = log_name(&entry.file_name().to_string_lossy())
                && found_date == date
            {
                next = next.max(index.checked_add(1).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "log segment number overflow")
                })?);
            }
        }
        loop {
            let name = if next == 0 {
                format!("myStocks_{}.log", date.format("%Y%m%d"))
            } else {
                format!("myStocks_{}_{next:04}.log", date.format("%Y%m%d"))
            };
            let path = self.directory.join(name);
            // create_new 不跟随已存在的链接，也不会截断另一个会话的文件。
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => {
                    self.current = Some(Segment {
                        date,
                        path,
                        bytes: 0,
                        file: BufWriter::with_capacity(64 * 1024, file),
                    });
                    // 清理失败不阻止新文件继续记录，由后续写入/刷新报告磁盘问题。
                    let _ = self.prune(Local::now().date_naive());
                    return Ok(());
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    next = next.checked_add(1).ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, "log segment number overflow")
                    })?;
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn prune(&self, today: NaiveDate) -> io::Result<()> {
        let cutoff = today
            .checked_sub_days(Days::new(self.policy.retention_days))
            .unwrap_or(NaiveDate::MIN);
        let active = self.current.as_ref().map(|segment| segment.path.as_path());
        let mut files = Vec::new();
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            let Some((date, index)) = log_name(&entry.file_name().to_string_lossy()) else {
                continue;
            };
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path)?;
            if !metadata.file_type().is_file() {
                continue;
            }
            let is_active = active == Some(path.as_path());
            if date < cutoff && !is_active && fs::remove_file(&path).is_ok() {
                continue;
            }
            files.push((date, index, path, metadata.len(), is_active));
        }
        files.sort_by(|a, b| (&a.0, &a.1, &a.2).cmp(&(&b.0, &b.1, &b.2)));
        let mut total = files
            .iter()
            .fold(0u64, |total, entry| total.saturating_add(entry.3));
        for (_, _, path, bytes, is_active) in files {
            if total <= self.policy.max_total_bytes {
                break;
            }
            if !is_active && fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(bytes);
            }
        }
        Ok(())
    }
}

pub(crate) fn log_name(name: &str) -> Option<(NaiveDate, u32)> {
    let body = name.strip_prefix("myStocks_")?.strip_suffix(".log")?;
    let (date, index) = match body.split_once('_') {
        Some((date, index)) => {
            if index.is_empty() || !index.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            (date, index.parse().ok()?)
        }
        None => (body, 0),
    };
    if date.len() != 8 || !date.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((NaiveDate::parse_from_str(date, "%Y%m%d").ok()?, index))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rolls_files_without_truncating_previous_sessions() {
        let directory = tempfile::tempdir().unwrap();
        let policy = LogPolicy {
            max_file_bytes: 8,
            ..Default::default()
        };
        let date = Local::now().format("%Y%m%d").to_string();
        let mut output = RollingLog::new(directory.path(), policy).unwrap();
        for _ in 0..3 {
            output.write(&date, b"line\n").unwrap();
        }
        output.flush(true).unwrap();
        drop(output);
        let first = directory.path().join(format!("myStocks_{date}.log"));
        assert_eq!(fs::read(&first).unwrap(), b"line\n");
        let mut restarted = RollingLog::new(directory.path(), policy).unwrap();
        restarted.write(&date, b"next\n").unwrap();
        restarted.flush(true).unwrap();
        assert_eq!(fs::read(&first).unwrap(), b"line\n");
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 4);
    }

    #[test]
    fn retention_and_total_budget_only_remove_owned_regular_logs() {
        let directory = tempfile::tempdir().unwrap();
        let today = Local::now().date_naive();
        let expired = today.checked_sub_days(Days::new(30)).unwrap();
        let old = directory
            .path()
            .join(format!("myStocks_{}.log", expired.format("%Y%m%d")));
        fs::write(&old, b"expired").unwrap();
        let unrelated = directory.path().join("settings.ini");
        fs::write(&unrelated, b"untouched").unwrap();
        let nested = directory
            .path()
            .join(format!("myStocks_{}_9999.log", today.format("%Y%m%d")));
        fs::create_dir(&nested).unwrap();
        let policy = LogPolicy {
            max_file_bytes: 5,
            max_total_bytes: 10,
            retention_days: 14,
        };
        let mut output = RollingLog::new(directory.path(), policy).unwrap();
        assert!(!old.exists());
        for _ in 0..5 {
            output
                .write(&today.format("%Y%m%d").to_string(), b"line\n")
                .unwrap();
        }
        output.flush(true).unwrap();
        let total: u64 = fs::read_dir(directory.path())
            .unwrap()
            .filter_map(|entry| {
                let entry = entry.unwrap();
                let metadata = fs::symlink_metadata(entry.path()).unwrap();
                (metadata.is_file() && log_name(&entry.file_name().to_string_lossy()).is_some())
                    .then_some(metadata.len())
            })
            .sum();
        // 清理发生在打开新段时，活动段最多再增长一个文件上限。
        assert!(total <= policy.max_total_bytes + policy.max_file_bytes);
        assert_eq!(fs::read(unrelated).unwrap(), b"untouched");
        assert!(nested.is_dir());
    }

    #[test]
    fn log_names_exclude_crash_exports_and_arbitrary_files() {
        assert!(log_name("myStocks_20261209.log").is_some());
        assert!(log_name("myStocks_20261209_0001.log").is_some());
        for name in [
            "myStocks_20261309.log",
            "myStocks_20261209_extra.log",
            "myStocks_panic_20261209.log",
            "myStocks_20261209.log.bak",
            "other_20261209.log",
        ] {
            assert!(log_name(name).is_none());
        }
    }

    #[cfg(unix)]
    #[test]
    fn existing_log_symlinks_are_neither_opened_nor_removed() {
        let directory = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let target = other.path().join("private.txt");
        fs::write(&target, b"untouched").unwrap();
        let date = Local::now().format("%Y%m%d").to_string();
        let link = directory.path().join(format!("myStocks_{date}.log"));
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let mut output = RollingLog::new(directory.path(), LogPolicy::default()).unwrap();
        output.write(&date, b"safe\n").unwrap();
        output.flush(true).unwrap();
        assert_eq!(fs::read(target).unwrap(), b"untouched");
        assert!(fs::symlink_metadata(link).unwrap().file_type().is_symlink());
    }
}
