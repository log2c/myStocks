//! 原生异常的最小补充记录；不安装 Rust panic hook，不生成 dump。
//!
//! 调用者在启动时准备父目录及完整的 `myStocks_native_<unique>.log` 路径，
//! 调用 [`install`]，并持有 [`Guard`] 至退出。Windows 使用 create-new 打开文件，
//! 不覆盖已有日志；版本、会话必须为 1..=96 字节的 ASCII 字母、数字或 `._+-`。
//! 文件句柄、元数据及固定缓冲区均在注册回调前准备。
//!
//! # 全局所有权与边界
//!
//! Windows 同时只允许一个 guard；本模块持有期间，其他组件不得调用
//! SetUnhandledExceptionFilter。Drop 恢复安装前的 filter，但回调不调用旧 filter，
//! 始终返回 EXCEPTION_CONTINUE_SEARCH，交由 Windows 默认处理。Win32 没有原子
//! compare-and-restore filter API，因此无法与其他 filter 安装者协调。
//! 本模块所在的可执行映像必须保持加载至进程退出；卸载 DLL 不在支持范围内。
//!
//! 回调不分配堆内存、不使用格式化/日志框架、用户态锁、符号解析或 UI。
//! 并发或重入回调直接跳过；写入和 flush 失败仅作 best effort，不尝试恢复运行。
//! 静态存储及延迟关闭防止 guard drop 与在途回调之间的 UAF；drop 不等待在途回调。
//! 同步 WriteFile/FlushFileBuffers 自身可能阻塞。该方案不能保证捕获 fail-fast、
//! 进程强杀、栈耗尽、已损坏的内存或绕过此 filter 的异常，也不是崩溃安全的存储事务。
//!
//! 非 Windows 返回明确的 no-op guard，不访问文件、不修改信号/异常处理。
//! macOS 依赖系统 crash reports：在 Console 的 Crash Reports 或
//! `~/Library/Logs/DiagnosticReports/` 查阅；不在此处安装 signal handler。
//!
//! # 集成所需 windows-sys 0.61.2 features
//!
//! Win32_Foundation、Win32_System_Threading、Win32_System_LibraryLoader（现有），以及新增的
//! Win32_System_Diagnostics_Debug、Win32_System_Kernel、Win32_Storage_FileSystem、
//! Win32_System_IO。WriteFile 导出于 Storage::FileSystem，但还受 System_IO gating。
//! 本文件刻意不自行注册模块或修改 manifest。

use std::{io, path::Path};

pub use imp::Guard;

/// 安装进程级原生异常记录。父目录必须已存在；完整文件名由调用者选择。
///
/// Windows 拒绝不安全的元数据、重复安装及覆盖已有文件。退役回调尚未完成时，
/// 再安装同样返回 AlreadyExists，调用方可以稍后重试。非 Windows 为 no-op。
pub fn install(path: &Path, version: &str, session: &str) -> io::Result<Guard> {
    imp::install(path, version, session)
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    /// 非 Windows 的 no-op 守卫；不创建日志文件。
    #[derive(Debug)]
    #[must_use = "hold the guard for the intended installation lifetime"]
    pub struct Guard {
        _private: (),
    }

    impl Guard {
        pub fn is_active(&self) -> bool {
            false
        }
    }

    pub(super) fn install(_: &Path, _: &str, _: &str) -> io::Result<Guard> {
        Ok(Guard { _private: () })
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::{
        cell::UnsafeCell,
        fs::OpenOptions,
        os::windows::{fs::OpenOptionsExt, io::IntoRawHandle},
        ptr,
        sync::{
            Mutex,
            atomic::{AtomicU8, Ordering},
        },
    };
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        Storage::FileSystem::{FILE_SHARE_READ, FlushFileBuffers, WriteFile},
        System::{
            Diagnostics::Debug::{
                EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS, LPTOP_LEVEL_EXCEPTION_FILTER,
                SetUnhandledExceptionFilter,
            },
            LibraryLoader::GetModuleHandleW,
            Threading::{GetCurrentProcessId, GetCurrentThreadId},
        },
    };

    const EMPTY: u8 = 0;
    const READY: u8 = 1;
    const WRITING: u8 = 2;
    const RETIRING: u8 = 3;
    const CAPACITY: usize = 512;

    // Only install/drop take this mutex. The exception callback never touches it.
    static CONTROL: Mutex<()> = Mutex::new(());
    static SLOT: Slot = Slot {
        phase: AtomicU8::new(EMPTY),
        data: UnsafeCell::new(Data {
            handle: ptr::null_mut(),
            buffer: Buffer {
                bytes: [0; CAPACITY],
                len: 0,
            },
            prefix_len: 0,
        }),
    };

    struct Slot {
        phase: AtomicU8,
        data: UnsafeCell<Data>,
    }

    // SAFETY: CONTROL serializes install/drop. EMPTY permits initialization under CONTROL;
    // READY -> WRITING grants a callback exclusive access. RETIRING denies new callbacks,
    // and its sole owner closes the handle before publishing EMPTY. Data never moves/frees.
    unsafe impl Sync for Slot {}

    struct Data {
        handle: HANDLE,
        buffer: Buffer,
        prefix_len: usize,
    }

    struct Buffer {
        bytes: [u8; CAPACITY],
        len: usize,
    }

    impl Buffer {
        fn push(&mut self, bytes: &[u8]) {
            for &byte in bytes {
                if let Some(destination) = self.bytes.get_mut(self.len) {
                    *destination = byte;
                    self.len += 1;
                }
            }
        }

        fn hex(&mut self, value: usize, digits: usize) {
            self.push(b"0x");
            // All callers use 8 or pointer-width digits; every shift is < usize::BITS.
            for index in (0..digits).rev() {
                let nibble = (value >> (index * 4)) & 15;
                self.push(&[b"0123456789ABCDEF"[nibble]]);
            }
        }
    }

    /// 持有进程级 filter 所有权。Drop 恢复旧 filter，关闭句柄或交由在途回调关闭。
    #[derive(Debug)]
    #[must_use = "dropping the guard uninstalls native exception recording"]
    pub struct Guard {
        previous: LPTOP_LEVEL_EXCEPTION_FILTER,
    }

    impl Guard {
        pub fn is_active(&self) -> bool {
            true
        }
    }

    fn valid_metadata(value: &str) -> bool {
        (1..=96).contains(&value.len())
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._+-".contains(&byte))
    }

    pub(super) fn install(path: &Path, version: &str, session: &str) -> io::Result<Guard> {
        if !valid_metadata(version) || !valid_metadata(session) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "version/session must contain 1..=96 ASCII letters, digits, or ._+-",
            ));
        }
        let _control = CONTROL.lock().unwrap_or_else(|error| error.into_inner());
        if SLOT.phase.load(Ordering::Acquire) != EMPTY {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "native exception recorder is installed or retiring",
            ));
        }
        // SAFETY: Null requests the main executable's module handle, without changing its
        // reference count. Cache only its address here; the callback never queries modules.
        let main_module = unsafe { GetModuleHandleW(ptr::null()) };
        if main_module.is_null() {
            return Err(io::Error::last_os_error());
        }
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            // Keep other writers/deletion away while this synchronous handle is live.
            .share_mode(FILE_SHARE_READ)
            .open(path)?;
        let mut buffer = Buffer {
            bytes: [0; CAPACITY],
            len: 0,
        };
        buffer.push(b"myStocks native exception v1\r\nversion=");
        buffer.push(version.as_bytes());
        buffer.push(b"\r\nsession=");
        buffer.push(session.as_bytes());
        buffer.push(b"\r\nmain_module_base=");
        buffer.hex(main_module as usize, size_of::<usize>() * 2);
        buffer.push(b"\r\nprocess_id=");
        // SAFETY: GetCurrentProcessId has no pointer or lifetime preconditions.
        buffer.hex(unsafe { GetCurrentProcessId() } as usize, 8);
        buffer.push(b"\r\n");
        let prefix_len = buffer.len;
        let data = Data {
            handle: file.into_raw_handle(),
            buffer,
            prefix_len,
        };
        // SAFETY: Under CONTROL, EMPTY excludes all readers/writers. Publishing READY
        // with Release below makes this fully prepared data visible to the callback.
        unsafe { *SLOT.data.get() = data };
        SLOT.phase.store(READY, Ordering::Release);
        // SAFETY: The callback has process-lifetime code/storage and the prepared slot
        // is already published. The caller grants exclusive ownership of this Win32 hook.
        let previous = unsafe { SetUnhandledExceptionFilter(Some(filter)) };
        Ok(Guard { previous })
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            let _control = CONTROL.lock().unwrap_or_else(|error| error.into_inner());
            // SAFETY: Guard owns the process hook; saved function pointer came from Win32.
            // Late calls to our old pointer remain safe because SLOT is process-static.
            unsafe { SetUnhandledExceptionFilter(self.previous) };
            let previous = SLOT.phase.swap(RETIRING, Ordering::AcqRel);
            if previous == READY {
                // SAFETY: The swap denied admission and found no writer. Drop exclusively
                // owns RETIRING; otherwise the WRITING callback performs deferred close.
                unsafe { close_retired() };
            }
        }
    }

    /// Caller exclusively owns RETIRING, either from READY in drop or WRITING in callback.
    unsafe fn close_retired() {
        // SAFETY: The caller owns RETIRING; no callback or installer can access data.
        let data = unsafe { &mut *SLOT.data.get() };
        // SAFETY: This handle came from into_raw_handle and is closed by exactly this owner,
        // after the last WriteFile/FlushFileBuffers. No File remains to close it again.
        unsafe { CloseHandle(data.handle) };
        data.handle = ptr::null_mut();
        // No data references may be used after this publication; an installer may reuse it.
        SLOT.phase.store(EMPTY, Ordering::Release);
    }

    fn release_writer() {
        if SLOT
            .phase
            .compare_exchange(WRITING, READY, Ordering::Release, Ordering::Relaxed)
            .is_err()
        {
            // SAFETY: Only drop can change WRITING, and only to RETIRING. In that case
            // it transfers exclusive ownership (including handle close) to this writer.
            unsafe { close_retired() };
        }
    }

    unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
        if SLOT
            .phase
            .compare_exchange(READY, WRITING, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        {
            // SAFETY: The successful CAS grants exclusive data access until release_writer.
            // Drop cannot close/mutate this data while the writer owns it.
            let data = unsafe { &mut *SLOT.data.get() };
            let mut code = 0;
            let mut address = 0;
            if !info.is_null() {
                // SAFETY: Win32 supplies a live EXCEPTION_POINTERS for this invocation.
                let record = unsafe { (*info).ExceptionRecord };
                if !record.is_null() {
                    // SAFETY: The pointed-to record belongs to the same Win32 invocation.
                    // Only scalar fields are read; no ContextRecord, chaining or memory walk.
                    code = unsafe { (*record).ExceptionCode };
                    // SAFETY: Same valid record; the address is recorded, never dereferenced.
                    address = unsafe { (*record).ExceptionAddress } as usize;
                }
            }
            let buffer = &mut data.buffer;
            buffer.len = data.prefix_len;
            buffer.push(b"exception_code=");
            buffer.hex(code as usize, 8);
            buffer.push(b"\r\nexception_address=");
            buffer.hex(address, size_of::<usize>() * 2);
            buffer.push(b"\r\nthread_id=");
            // SAFETY: GetCurrentThreadId has no pointer or lifetime preconditions.
            buffer.hex(unsafe { GetCurrentThreadId() } as usize, 8);
            buffer.push(b"\r\n\r\n");

            let mut offset = 0;
            while offset < buffer.len {
                let remaining = buffer.len - offset;
                let mut written = 0;
                // SAFETY: The synchronous handle stays open under writer ownership. The
                // buffer covers remaining <= CAPACITY bytes; written is a valid out pointer.
                // Null OVERLAPPED is required for this non-overlapped handle.
                let ok = unsafe {
                    WriteFile(
                        data.handle,
                        buffer.bytes.as_ptr().add(offset),
                        remaining as u32,
                        &mut written,
                        ptr::null_mut(),
                    )
                };
                if ok == 0 || written == 0 || written as usize > remaining {
                    break;
                }
                offset += written as usize;
            }
            // SAFETY: Writer still owns the open synchronous file, including on write error.
            // Flush any successfully written prefix; failure cannot be safely reported here.
            unsafe { FlushFileBuffers(data.handle) };
        }
        release_writer();
        EXCEPTION_CONTINUE_SEARCH
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::{
            fs,
            process::{Child, Command, ExitStatus, Stdio},
            sync::{Arc, Barrier},
            thread,
            time::{Duration, Instant},
        };
        use windows_sys::Win32::System::Diagnostics::Debug::{
            EXCEPTION_RECORD, RaiseException, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX,
            SEM_NOOPENFILEERRORBOX, SetErrorMode,
        };

        const CHILD_MODE: &str = "MYSTOCKS_NATIVE_CRASH_CHILD";
        const CHILD_PATH: &str = "MYSTOCKS_NATIVE_CRASH_PATH";
        const TEST_CODE: u32 = 0xE0424D53;

        struct OwnedChild(Child);

        impl Drop for OwnedChild {
            fn drop(&mut self) {
                // Only the exact process handle we spawned; no process-name/PID scanning.
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        fn spawn_child(mode: &str, path: &Path) -> OwnedChild {
            // libtest names omit the crate-name prefix of module_path!().
            let (_, module) = module_path!().split_once("::").unwrap();
            OwnedChild(
                Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", &format!("{module}::child_entry"), "--nocapture"])
                    .env(CHILD_MODE, mode)
                    .env(CHILD_PATH, path)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap(),
            )
        }

        fn wait_child(child: &mut OwnedChild) -> ExitStatus {
            let deadline = Instant::now() + Duration::from_secs(15);
            loop {
                if let Some(status) = child.0.try_wait().unwrap() {
                    return status;
                }
                assert!(Instant::now() < deadline, "native crash child timed out");
                thread::sleep(Duration::from_millis(20));
            }
            // On timeout or panic, OwnedChild kills/reaps just this child during unwinding.
        }

        #[test]
        fn synthetic_exception_is_recorded_in_child() {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("myStocks_native_synthetic.log");
            let mut child = spawn_child("raise", &path);
            let pid = child.0.id();
            let status = wait_child(&mut child);
            assert_eq!(status.code().map(|code| code as u32), Some(TEST_CODE));
            let report = fs::read_to_string(&path).unwrap();
            assert!(report.contains("version=test-1\r\nsession=child-1\r\n"));
            assert!(report.contains(&format!("process_id=0x{pid:08X}\r\n")));
            assert!(report.contains("exception_code=0xE0424D53\r\n"));
            for key in [
                "main_module_base=0x",
                "exception_address=0x",
                "thread_id=0x",
            ] {
                let value = report
                    .split(key)
                    .nth(1)
                    .unwrap()
                    .split("\r\n")
                    .next()
                    .unwrap();
                assert_ne!(u64::from_str_radix(value, 16).unwrap(), 0);
            }
        }

        #[test]
        fn lifecycle_and_concurrent_callbacks_stay_in_child() {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("myStocks_native_lifecycle.log");
            let mut child = spawn_child("lifecycle", &path);
            assert!(wait_child(&mut child).success());
            assert!(
                fs::read_to_string(path)
                    .unwrap()
                    .contains("exception_code=0xE0424D53")
            );
        }

        unsafe extern "system" fn previous_filter(_: *const EXCEPTION_POINTERS) -> i32 {
            EXCEPTION_CONTINUE_SEARCH
        }

        fn invoke_filter() {
            let mut record = EXCEPTION_RECORD {
                ExceptionCode: TEST_CODE as _,
                ExceptionAddress: 0x1234usize as *mut _,
                ..Default::default()
            };
            let info = EXCEPTION_POINTERS {
                ExceptionRecord: &mut record,
                ContextRecord: ptr::null_mut(),
            };
            // SAFETY: Both records live for the synchronous call; no referenced context is
            // needed. This exercises our callback, without raising an OS exception.
            assert_eq!(unsafe { filter(&info) }, EXCEPTION_CONTINUE_SEARCH);
        }

        #[test]
        fn child_entry() {
            let Some(mode) = std::env::var_os(CHILD_MODE) else {
                return;
            };
            // Only a child explicitly spawned by these tests can reach any native operation.
            let path = std::path::PathBuf::from(std::env::var_os(CHILD_PATH).unwrap());
            // SAFETY: This changes only this subprocess's error mode. In particular,
            // SEM_NOGPFAULTERRORBOX suppresses WER invocation/interactive fault dialogs.
            unsafe {
                SetErrorMode(
                    SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX,
                );
            }
            if mode == "raise" {
                let _guard = install(&path, "test-1", "child-1").unwrap();
                // SAFETY: Deliberate private, noncontinuable synthetic exception, exclusively
                // in this child process; zero arguments permits a null argument pointer.
                unsafe { RaiseException(TEST_CODE, 1, 0, ptr::null()) };
                std::process::exit(87); // Unexpected continuation must fail the parent's test.
            }
            assert_eq!(mode, "lifecycle");
            for invalid in ["", "bad\nsession", "nonascii-会话"] {
                assert_eq!(
                    install(&path, "test", invalid).unwrap_err().kind(),
                    io::ErrorKind::InvalidInput
                );
                assert!(!path.exists());
            }
            // SAFETY: This isolated lifecycle child owns its process hook. The static
            // sentinel lets us verify that Guard restores precisely the preceding filter.
            let original = unsafe { SetUnhandledExceptionFilter(Some(previous_filter)) };
            let guard = install(&path, "test-1", "child-1").unwrap();
            assert!(guard.is_active());
            let duplicate = path.with_file_name("myStocks_native_duplicate.log");
            assert_eq!(
                install(&duplicate, "test", "child").unwrap_err().kind(),
                io::ErrorKind::AlreadyExists
            );
            assert!(!duplicate.exists());
            invoke_filter();
            let barrier = Arc::new(Barrier::new(5));
            let writers: Vec<_> = (0..4)
                .map(|_| {
                    let barrier = barrier.clone();
                    thread::spawn(move || {
                        barrier.wait();
                        for _ in 0..32 {
                            invoke_filter();
                        }
                    })
                })
                .collect();
            barrier.wait();
            drop(guard);
            for writer in writers {
                writer.join().unwrap();
            }
            // SAFETY: All writer threads have joined, and this child exclusively owns the
            // hook. Restore the original filter while retrieving Guard's restored value.
            let restored = unsafe { SetUnhandledExceptionFilter(original) };
            assert!(restored.is_some_and(|value| ptr::fn_addr_eq(
                value,
                previous_filter as unsafe extern "system" fn(*const EXCEPTION_POINTERS) -> i32,
            )));
            // All admitted writers have finished. The old handle must now be closed:
            // FILE_SHARE_READ would prevent rename/delete if drop/deferred close leaked it.
            let closed = path.with_file_name("myStocks_native_closed.log");
            fs::rename(&path, &closed).unwrap();
            fs::rename(&closed, &path).unwrap();
            assert_eq!(
                install(&path, "test", "child").unwrap_err().kind(),
                io::ErrorKind::AlreadyExists
            );
            let next = install(&duplicate, "test", "child").unwrap();
            drop(next);
            fs::remove_file(duplicate).unwrap();
        }
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn unsupported_platform_is_explicitly_inactive() {
        let guard = install(Path::new("/nonexistent/myStocks_native_noop.log"), "", "").unwrap();
        assert!(!guard.is_active());
    }
}
