//! 不安全 Win32 Shell 调用集中在此；所有字符串均使用 NUL 结尾 UTF-16。
use crate::{Error, Result};
use std::path::Path;
use windows_sys::Win32::UI::{Shell::*, WindowsAndMessaging::SW_SHOWNORMAL};

pub(crate) fn bundle_path(executable: &Path) -> Result<std::path::PathBuf> {
    let executable_name = executable
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| Error::invalid("application executable", "invalid executable name"))?;
    if !executable_name.eq_ignore_ascii_case("MyStocks.exe") {
        return Err(Error::invalid(
            "application executable",
            "self-update requires the packaged MyStocks.exe executable",
        ));
    }
    let parent = executable
        .parent()
        .ok_or_else(|| Error::invalid("application executable", "executable has no parent"))?;
    let bundle_name = parent
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| Error::invalid("application bundle", "bundle directory has no name"))?;
    if !bundle_name.to_ascii_lowercase().starts_with("mystocks") {
        return Err(Error::invalid(
            "application bundle",
            "self-update requires a dedicated MyStocks directory",
        ));
    }
    Ok(parent.to_path_buf())
}

pub(crate) fn bundle_executable(bundle: &Path) -> std::path::PathBuf {
    bundle.join("MyStocks.exe")
}

pub(crate) fn wait_for_process_exit(pid: u32) -> Result<()> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };
    // SAFETY: PID is supplied by the current process; the handle is closed on every path.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        return Ok(());
    }
    // SAFETY: handle is a valid synchronization handle returned by OpenProcess.
    let result = unsafe { WaitForSingleObject(handle, 30_000) };
    // SAFETY: this module owns the opened handle.
    unsafe { CloseHandle(handle) };
    if result == windows_sys::Win32::Foundation::WAIT_OBJECT_0 {
        Ok(())
    } else {
        Err(Error::native(
            "wait for previous application",
            "timeout or wait failure",
        ))
    }
}

pub(super) fn open_url(url: &str) -> Result<()> {
    let url = wide(url)?;
    let verb = wide("open")?;
    // SAFETY: both strings are NUL terminated and ShellExecuteW does not retain them.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            url.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if (result as isize) <= 32 {
        Err(Error::native(
            "open URL",
            format!("ShellExecuteW returned {}", result as isize),
        ))
    } else {
        Ok(())
    }
}

pub(super) fn open_path(path: &Path) -> Result<()> {
    let path = path
        .to_str()
        .ok_or_else(|| Error::invalid("path", "path is not valid UTF-8"))?;
    let path = wide(path)?;
    let verb = wide("open")?;
    // SAFETY: both strings are NUL terminated and ShellExecuteW does not retain them.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if (result as isize) <= 32 {
        Err(Error::native(
            "open path",
            format!("ShellExecuteW returned {}", result as isize),
        ))
    } else {
        Ok(())
    }
}

fn wide(value: &str) -> Result<Vec<u16>> {
    if value.contains('\0') {
        return Err(Error::invalid("system target", "NUL is not allowed"));
    }
    Ok(value.encode_utf16().chain(std::iter::once(0)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_update_bundle_requires_dedicated_application_directory() {
        let root = tempfile::tempdir().unwrap();
        let bundle = root.path().join("MyStocks");
        std::fs::create_dir(&bundle).unwrap();
        let executable = bundle.join("MyStocks.exe");
        std::fs::write(&executable, b"binary").unwrap();
        assert_eq!(bundle_path(&executable).unwrap(), bundle);
        assert!(bundle_path(&root.path().join("ordinary/MyStocks.exe")).is_err());
    }
}
