//! 不安全 Win32 Shell 调用集中在此；所有字符串均使用 NUL 结尾 UTF-16。
use super::{Notification, NotificationLevel, NotificationTicket};
use crate::{Error, Result};
use std::{ffi::OsStr, os::windows::ffi::OsStrExt, path::Path};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{Shell::*, WindowsAndMessaging::SW_SHOWNORMAL},
};

/// 与 tray/native.rs 的 with_guid 保持同一个稳定标识。
pub(crate) const TRAY_GUID: u128 = 0x4747ec8a_155e_4c74_a42a_8248a8d2ac06;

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
    // SAFETY: PID is supplied by the current process, and the handle is closed
    // on every return path. No process memory is accessed.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        return Ok(());
    }
    // SAFETY: handle was returned by OpenProcess and remains valid until close.
    let status = unsafe { WaitForSingleObject(handle, 30_000) };
    // SAFETY: matching close for the handle above.
    unsafe { CloseHandle(handle) };
    match status {
        0 => Ok(()),
        258 => Err(Error::native(
            "wait for previous application",
            "previous process did not exit within 30 seconds",
        )),
        _ => Err(Error::io(
            "wait for previous application",
            std::io::Error::last_os_error(),
        )),
    }
}

pub(super) fn open_url(url: &str) -> Result<()> {
    execute(OsStr::new(url))
}
pub(super) fn open_path(path: &Path) -> Result<()> {
    execute(path.as_os_str())
}
fn wide(value: &OsStr) -> Result<Vec<u16>> {
    let mut encoded = value.encode_wide().collect::<Vec<_>>();
    if encoded.contains(&0) {
        return Err(Error::invalid("system opener", "NUL is not allowed"));
    }
    encoded.push(0);
    Ok(encoded)
}
fn execute(target: &OsStr) -> Result<()> {
    let _com = ComApartment::initialize()?;
    let target = wide(target)?;
    let verb = wide(OsStr::new("open"))?;
    // SAFETY: 字符串为有效 NUL 结尾 UTF-16，所有指针同步借用；不传参数、不使用命令解释器。
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if result <= 32 {
        return Err(Error::native(
            "system opener",
            format!("ShellExecuteW error code {result}"),
        ));
    }
    Ok(())
}

struct ComApartment {
    uninitialize: bool,
}
impl ComApartment {
    fn initialize() -> Result<Self> {
        use windows_sys::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx,
        };
        // SAFETY: 每次调用仅初始化当前线程，保留匹配的 CoUninitialize；不修改已有 apartment 模式。
        let result = unsafe {
            CoInitializeEx(
                std::ptr::null(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            )
        };
        if result >= 0 {
            return Ok(Self { uninitialize: true });
        }
        // RPC_E_CHANGED_MODE 表示已有有效的 MTA；ShellExecuteW 可在现有 COM apartment 调用。
        if result == 0x80010106_u32 as i32 {
            return Ok(Self {
                uninitialize: false,
            });
        }
        Err(Error::native(
            "initialize COM for system opener",
            format!("HRESULT {result:#x}"),
        ))
    }
}
impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.uninitialize {
            // SAFETY: 与当前线程成功的 CoInitializeEx 一一对应，不跨线程销毁。
            unsafe {
                windows_sys::Win32::System::Com::CoUninitialize();
            }
        }
    }
}

pub(crate) fn notify_tray(hwnd: HWND, notification: &Notification) -> Result<NotificationTicket> {
    notification.validate()?;
    let title = fixed_utf16::<64>(&notification.title)?;
    let body = fixed_utf16::<256>(&notification.body)?;
    let data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uFlags: NIF_INFO | NIF_GUID,
        guidItem: windows_sys::core::GUID::from_u128(TRAY_GUID),
        szInfoTitle: title,
        szInfo: body,
        dwInfoFlags: match notification.level {
            NotificationLevel::Information => NIIF_INFO,
            NotificationLevel::Warning => NIIF_WARNING,
            NotificationLevel::Error => NIIF_ERROR,
        },
        ..Default::default()
    };
    // SAFETY: HWND 来自仍然存活的 TrayIcon，GUID 与创建托盘时一致，完整初始化的 data 只借用至调用结束。
    let success = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    if success == 0 {
        return Err(Error::io(
            "submit tray notification",
            std::io::Error::last_os_error(),
        ));
    }
    Ok(NotificationTicket::completed(Ok(())))
}
fn fixed_utf16<const N: usize>(text: &str) -> Result<[u16; N]> {
    let encoded = text.encode_utf16().collect::<Vec<_>>();
    if encoded.len() >= N {
        return Err(Error::invalid(
            "notification text",
            format!("requires fewer than {N} UTF-16 units"),
        ));
    }
    let mut output = [0; N];
    output[..encoded.len()].copy_from_slice(&encoded);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notification_strings_are_never_silently_truncated() {
        assert!(fixed_utf16::<4>("abc").is_ok());
        assert!(fixed_utf16::<4>("abcd").is_err());
        assert!(fixed_utf16::<4>("𠮷𠮷").is_err());
    }

    #[test]
    fn self_update_bundle_requires_dedicated_application_directory() {
        let root = tempfile::tempdir().unwrap();
        let bundle = root.path().join("MyStocks");
        std::fs::create_dir(&bundle).unwrap();
        let executable = bundle.join("MyStocks.exe");
        std::fs::write(&executable, b"binary").unwrap();
        assert_eq!(bundle_path(&executable).unwrap(), bundle);

        let ordinary = root.path().join("ordinary");
        std::fs::create_dir(&ordinary).unwrap();
        let misplaced = ordinary.join("MyStocks.exe");
        std::fs::write(&misplaced, b"binary").unwrap();
        assert!(bundle_path(&misplaced).is_err());
        assert!(bundle_path(&bundle.join("other.exe")).is_err());
    }
}
