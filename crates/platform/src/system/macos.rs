//! macOS bundle and URL/path integration for packaged terminal releases.
use crate::{Error, Result};
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSString, NSURL};
use std::path::Path;

pub(crate) fn bundle_executable(bundle: &Path) -> std::path::PathBuf {
    bundle.join("Contents/MacOS/MyStocks")
}

pub(crate) fn wait_for_process_exit(pid: u32) -> Result<()> {
    if pid > i32::MAX as u32 {
        return Err(Error::invalid("parent process", "process id is out of range"));
    }
    for _ in 0..60 {
        // SAFETY: kill(pid, 0) only probes process existence and sends no signal.
        let result = unsafe { libc::kill(pid as i32, 0) };
        if result != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    Err(Error::native("wait for previous application", "previous process did not exit within 30 seconds"))
}

pub(crate) fn bundle_path(executable: &Path) -> Result<std::path::PathBuf> {
    executable.ancestors()
        .find(|path| path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("app")))
        .map(Path::to_path_buf)
        .ok_or_else(|| Error::invalid("application executable", "executable is not inside an .app bundle"))
}

pub(super) fn open_url(url: &str) -> Result<()> {
    let url = NSURL::URLWithString(&NSString::from_str(url))
        .ok_or_else(|| Error::invalid("URL", "Foundation rejected URL"))?;
    if !NSWorkspace::sharedWorkspace().openURL(&url) {
        return Err(Error::native("open URL", "NSWorkspace rejected URL"));
    }
    Ok(())
}

pub(super) fn open_path(path: &Path) -> Result<()> {
    let path_text = path.to_str().ok_or_else(|| Error::invalid("path", "path is not valid UTF-8 for Foundation"))?;
    let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(path_text), path.is_dir());
    if !NSWorkspace::sharedWorkspace().openURL(&url) {
        return Err(Error::native("open path", "NSWorkspace rejected path"));
    }
    Ok(())
}

pub(super) fn open_background(target: &std::ffi::OsStr) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    if target.as_bytes().contains(&0) {
        return Err(Error::invalid("system opener", "NUL is not allowed"));
    }
    let output = std::process::Command::new("/usr/bin/open")
        .arg("--")
        .arg(target)
        .output()
        .map_err(|e| Error::io("start system opener", e))?;
    if !output.status.success() {
        return Err(Error::native("system opener", format!("{}: {}", output.status, String::from_utf8_lossy(&output.stderr).trim())));
    }
    Ok(())
}
