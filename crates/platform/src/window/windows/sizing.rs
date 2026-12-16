//! Per-HWND constraints. No window mutation or GPUI callback from the subclass.
use super::{Window, last_error};
use crate::{Error, Result, window::SizeConstraints};
use std::sync::OnceLock;
use windows_sys::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE, HWND, LPARAM, LRESULT, RECT, WPARAM},
        System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        UI::{HiDpi::GetDpiForWindow, Shell::SUBCLASSPROC, WindowsAndMessaging::*},
    },
    core::BOOL,
};

type SetSubclass = unsafe extern "system" fn(HWND, SUBCLASSPROC, usize, usize) -> BOOL;
type GetSubclass = unsafe extern "system" fn(HWND, SUBCLASSPROC, usize, *mut usize) -> BOOL;
type RemoveSubclass = unsafe extern "system" fn(HWND, SUBCLASSPROC, usize) -> BOOL;
type DefaultSubclass = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

struct SubclassApi {
    set: SetSubclass,
    get: GetSubclass,
    remove: RemoveSubclass,
    default: DefaultSubclass,
}

static SUBCLASS_API: OnceLock<std::result::Result<SubclassApi, String>> = OnceLock::new();

fn subclass_api() -> Result<&'static SubclassApi> {
    SUBCLASS_API
        .get_or_init(SubclassApi::load)
        .as_ref()
        .map_err(|message| Error::native("load common-controls subclass APIs", message.clone()))
}

impl SubclassApi {
    fn load() -> std::result::Result<Self, String> {
        let path: Vec<u16> = "comctl32.dll\0".encode_utf16().collect();
        // SAFETY: null-terminated system DLL name; restrict lookup to System32
        // (and activation-context redirection), never the working directory.
        // Keep the successful reference for process lifetime so pointers stay valid.
        let module = unsafe {
            LoadLibraryExW(
                path.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            return Err(format!(
                "LoadLibraryExW(comctl32.dll) failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let loaded = (|| {
            // SAFETY: each symbol/ordinal has the exact Win32 ABI below. Local PE
            // export verification: System32 v5.82.26100.8328 has unnamed ordinal
            // 411; WinSxS v6.0.26100.8457 names 410 SetWindowSubclass, 411
            // GetWindowSubclass, 412 RemoveWindowSubclass, 413 DefSubclassProc.
            unsafe {
                Ok(Self {
                    set: std::mem::transmute::<unsafe extern "system" fn() -> isize, SetSubclass>(
                        resolve(module, b"SetWindowSubclass\0", 410)?,
                    ),
                    get: std::mem::transmute::<unsafe extern "system" fn() -> isize, GetSubclass>(
                        resolve(module, b"GetWindowSubclass\0", 411)?,
                    ),
                    remove: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        RemoveSubclass,
                    >(resolve(module, b"RemoveWindowSubclass\0", 412)?),
                    default: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        DefaultSubclass,
                    >(resolve(module, b"DefSubclassProc\0", 413)?),
                })
            }
        })();
        if loaded.is_err() {
            // SAFETY: no function table/state escaped on failure; release our reference.
            unsafe { FreeLibrary(module) };
        }
        loaded
    }
}

fn resolve(
    module: HMODULE,
    name: &'static [u8],
    ordinal: usize,
) -> std::result::Result<unsafe extern "system" fn() -> isize, String> {
    // SAFETY: module is retained by load(); names are static C strings. Win32
    // interprets pointers with a zero high word as export ordinals, not memory.
    unsafe { GetProcAddress(module, name.as_ptr()) }
        .or_else(|| unsafe { GetProcAddress(module, ordinal as *const u8) })
        .ok_or_else(|| {
            format!(
                "comctl32.dll is missing {} (name and ordinal {ordinal})",
                String::from_utf8_lossy(&name[..name.len() - 1]),
            )
        })
}

// The callback address and ID together identify our subclass, independent of
// GPUI/other libraries. One allocation survives every temporary NativeWindow.
const SUBCLASS_ID: usize = 0x4d53_535a;

// Private message: reapply the frame after the subclass is installed. Posting
// keeps WM_NCCALCSIZE out of the GPUI callback that installed the subclass.
const WM_APP_FRAME_REFRESH: u32 = WM_APP + 0x535a;

struct State {
    constraints: SizeConstraints,
    api: &'static SubclassApi,
}

impl Window {
    pub(in crate::window) fn set_size_constraints(
        &self,
        constraints: SizeConstraints,
    ) -> Result<()> {
        self.validate()?;
        let api = subclass_api()?;
        let mut data = 0;
        // SAFETY: this HWND belongs to the current UI thread; data is valid output.
        if unsafe { (api.get)(self.hwnd, Some(subclass), SUBCLASS_ID, &mut data) } != 0 {
            // SAFETY: only this module installs this callback/ID, with a Box<State>.
            // No references survive native calls or a later reapplication.
            unsafe { (*(data as *mut State)).constraints = constraints };
            return Ok(());
        }
        let state = Box::into_raw(Box::new(State { constraints, api }));
        // SAFETY: HWND was validated on its owner thread. The allocation lives
        // until WM_NCDESTROY; failed installation reclaims it immediately.
        if unsafe { (api.set)(self.hwnd, Some(subclass), SUBCLASS_ID, state as usize) } == 0 {
            // SAFETY: ownership has not transferred to an installed subclass.
            unsafe { drop(Box::from_raw(state)) };
            return Err(Error::native(
                "install size constraints subclass",
                "SetWindowSubclass failed",
            ));
        }
        // 子类刚安装，已有窗口仍按旧的非客户区布局。投递消息异步触发一次
        // 边框重算，避免在 GPUI 回调内同步发送 WM_NCCALCSIZE 造成重入。
        // SAFETY: 只向本线程的已验证 HWND 投递无参数通知；失败时保留旧布局，
        // 下次系统重算边框时自然生效。
        unsafe {
            PostMessageW(self.hwnd, WM_APP_FRAME_REFRESH, 0, 0);
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Metrics {
    frame_width: i32,
    frame_height: i32,
    scale: f64,
}

fn metrics(hwnd: HWND) -> Result<Metrics> {
    // SAFETY: zero is valid for every field of RECT; native calls fill the outputs.
    let mut outer: RECT = unsafe { std::mem::zeroed() };
    // SAFETY: same RECT representation as above.
    let mut client: RECT = unsafe { std::mem::zeroed() };
    // SAFETY: hwnd is live on its owner thread; outer is initialized output storage.
    let outer_ok = unsafe { GetWindowRect(hwnd, &mut outer) } != 0;
    // SAFETY: the same live hwnd and initialized client output; preserve short-circuiting.
    let client_ok = outer_ok && unsafe { GetClientRect(hwnd, &mut client) } != 0;
    if !outer_ok || !client_ok {
        return Err(last_error("read window/client size for constraints"));
    }
    // SAFETY: read-only query for the same live window. Do not cache across DPI changes.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        return Err(Error::native(
            "query window DPI",
            "GetDpiForWindow returned zero",
        ));
    }
    Ok(Metrics {
        // Use the current *actual* outer/client delta, including custom NCCALCSIZE.
        frame_width: (outer.right - outer.left - (client.right - client.left)).max(0),
        frame_height: (outer.bottom - outer.top - (client.bottom - client.top)).max(0),
        scale: f64::from(dpi) / 96.,
    })
}

fn constrain_rect(
    rect: &mut RECT,
    edge: u32,
    constraints: SizeConstraints,
    metrics: Metrics,
) -> bool {
    if !(WMSZ_LEFT..=WMSZ_BOTTOMRIGHT).contains(&edge) {
        return false;
    }
    let width = (f64::from(rect.right) - f64::from(rect.left) - f64::from(metrics.frame_width))
        .max(0.)
        / metrics.scale;
    let height = (f64::from(rect.bottom) - f64::from(rect.top) - f64::from(metrics.frame_height))
        .max(0.)
        / metrics.scale;
    let (width, height) = match edge {
        WMSZ_LEFT | WMSZ_RIGHT => constraints.from_width(width),
        WMSZ_TOP | WMSZ_BOTTOM => constraints.from_height(height),
        _ => {
            // Orthogonal projection for corners follows either axis smoothly.
            let ratio = constraints.ratio();
            constraints.from_height((width * ratio + height) / (ratio * ratio + 1.))
        }
    };
    let (minimum_width, minimum_height) = constraints.minimum_size();
    let width = ((width * metrics.scale)
        .round()
        .max((minimum_width * metrics.scale).ceil()) as i32)
        .saturating_add(metrics.frame_width);
    let height = ((height * metrics.scale)
        .round()
        .max((minimum_height * metrics.scale).ceil()) as i32)
        .saturating_add(metrics.frame_height);
    // Opposite corner/edge remains fixed. For a single horizontal edge keep the
    // top fixed; for a single vertical edge keep the left fixed.
    if matches!(edge, WMSZ_LEFT | WMSZ_TOPLEFT | WMSZ_BOTTOMLEFT) {
        rect.left = rect.right.saturating_sub(width);
    } else {
        rect.right = rect.left.saturating_add(width);
    }
    if matches!(edge, WMSZ_TOP | WMSZ_TOPLEFT | WMSZ_TOPRIGHT) {
        rect.top = rect.bottom.saturating_sub(height);
    } else {
        rect.bottom = rect.top.saturating_add(height);
    }
    true
}

unsafe extern "system" fn subclass(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: a live installed subclass owns this Box until WM_NCDESTROY below.
    // Copy before forwarding: downstream code may destroy the HWND/reapply state.
    let (constraints, api) = unsafe {
        let state = &*(data as *const State);
        (state.constraints, state.api)
    };
    if message == WM_NCDESTROY {
        // SAFETY: this callback owns exactly one Box for this HWND. Remove before
        // dropping it and forwarding; a temporary NativeWindow never unhooks it.
        unsafe {
            (api.remove)(hwnd, Some(subclass), id);
            drop(Box::from_raw(data as *mut State));
            return (api.default)(hwnd, message, wparam, lparam);
        }
    }
    if message == WM_NCCALCSIZE && wparam != 0 && lparam != 0 {
        // GPUI 只把上边距并入客户区，左右和底部仍保留系统绘制的非客户区，
        // 透明图表窗口会露出白边。这里让客户区等于整个窗口；WS_THICKFRAME
        // 仍在，缩放命中和 GPUI 的边缘检测不变。最大化时系统会外扩窗口，
        // 交给默认处理，避免内容被屏幕边缘裁掉。
        // SAFETY: 查询窗口状态无指针参数，只读当前 HWND。
        if unsafe { IsZoomed(hwnd) } == 0 {
            return 0;
        }
    }
    if message == WM_APP_FRAME_REFRESH {
        // 子类安装后异步触发一次边框重算：WM_NCCALCSIZE 在 GPUI 回调之外执行，
        // 不会重入它持有的窗口借用。
        // SAFETY: 只让系统重算非客户区，不移动、不缩放、不改变层级和激活状态。
        unsafe {
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE
                    | SWP_NOSIZE
                    | SWP_NOZORDER
                    | SWP_NOACTIVATE
                    | SWP_NOOWNERZORDER
                    | SWP_FRAMECHANGED,
            );
        }
    }
    if message == WM_SIZING
        && lparam != 0
        && let Ok(metrics) = metrics(hwnd)
    {
        // SAFETY: WM_SIZING supplies a writable RECT for the duration of dispatch.
        let rect = unsafe { &mut *(lparam as *mut RECT) };
        if constrain_rect(rect, wparam as u32, constraints, metrics) {
            return 1;
        }
    }
    // WM_WINDOWPOSCHANGING is deliberately forwarded unchanged. Forcing a size
    // there also catches GPUI's own synchronous render/resize path. Creation and
    // restore are normalized before open; no SetWindowPos occurs in this module.
    // SAFETY: forward with the original arguments and no outstanding state borrow.
    let result = unsafe { (api.default)(hwnd, message, wparam, lparam) };
    if message == WM_GETMINMAXINFO
        && lparam != 0
        && let Ok(metrics) = metrics(hwnd)
    {
        let (width, height) = constraints.minimum_size();
        // SAFETY: WM_GETMINMAXINFO supplies a live writable MINMAXINFO. Apply
        // after GPUI so its original minimum and other fields are preserved.
        let info = unsafe { &mut *(lparam as *mut MINMAXINFO) };
        info.ptMinTrackSize.x = info
            .ptMinTrackSize
            .x
            .max(((width * metrics.scale).ceil() as i32).saturating_add(metrics.frame_width));
        info.ptMinTrackSize.y = info
            .ptMinTrackSize
            .y
            .max(((height * metrics.scale).ceil() as i32).saturating_add(metrics.frame_height));
    }
    result
}

#[cfg(test)]
thread_local! {
    static DROPPED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
impl Drop for State {
    fn drop(&mut self) {
        DROPPED.with(|count| count.set(count.get() + 1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sizing_edge_preserves_opposite_anchor_and_client_ratio_at_high_dpi() {
        let constraints = SizeConstraints::new(540., 391., 540., 391.).unwrap();
        let metrics = Metrics {
            frame_width: 24,
            frame_height: 58,
            scale: 1.5,
        };
        for edge in WMSZ_LEFT..=WMSZ_BOTTOMRIGHT {
            let mut rect = RECT {
                left: -500,
                top: -200,
                right: 200,
                bottom: 200,
            };
            assert!(constrain_rect(&mut rect, edge, constraints, metrics));
            let width = rect.right - rect.left - metrics.frame_width;
            let height = rect.bottom - rect.top - metrics.frame_height;
            assert_eq!((width, height), (810, 587));
            if matches!(edge, WMSZ_LEFT | WMSZ_TOPLEFT | WMSZ_BOTTOMLEFT) {
                assert_eq!(rect.right, 200);
            } else {
                assert_eq!(rect.left, -500);
            }
            if matches!(edge, WMSZ_TOP | WMSZ_TOPLEFT | WMSZ_TOPRIGHT) {
                assert_eq!(rect.bottom, 200);
            } else {
                assert_eq!(rect.top, -200);
            }
        }
    }

    #[test]
    fn real_hwnd_messages_update_one_allocation_and_destroy_releases_it() {
        struct OwnedWindow(HWND);
        impl Drop for OwnedWindow {
            fn drop(&mut self) {
                // SAFETY: the test owns this hidden HWND on the creating thread.
                unsafe { DestroyWindow(self.0) };
            }
        }
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        // SAFETY: system STATIC class; valid UTF-16; hidden window owned by this test.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                WS_OVERLAPPEDWINDOW,
                10,
                20,
                900,
                700,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        assert!(!hwnd.is_null());
        let owned = OwnedWindow(hwnd);
        let before = DROPPED.with(|count| count.get());
        let api = subclass_api().unwrap();
        let first = {
            // SAFETY: test-created live HWND; Window validates ownership again.
            let window = unsafe { Window::new(hwnd) }.unwrap();
            window
                .set_size_constraints(SizeConstraints::new(540., 391., 540., 391.).unwrap())
                .unwrap();
            let mut first = 0;
            // SAFETY: live owner-thread HWND and valid output pointer.
            let installed = unsafe { (api.get)(hwnd, Some(subclass), SUBCLASS_ID, &mut first) };
            assert_ne!(installed, 0);
            window
                .set_size_constraints(SizeConstraints::new(600., 400., 3., 2.).unwrap())
                .unwrap();
            first
        };
        let mut second = 0;
        // SAFETY: ending the wrapper's scope does not destroy/unhook the owned HWND.
        let installed = unsafe { (api.get)(hwnd, Some(subclass), SUBCLASS_ID, &mut second) };
        assert_ne!(installed, 0);
        assert_eq!(first, second);
        let metrics = metrics(hwnd).unwrap();
        let mut rect = RECT {
            left: -100,
            top: -50,
            right: 0,
            bottom: 0,
        };
        // SAFETY: WM_SIZING synchronously borrows this writable RECT.
        let sizing_result = unsafe {
            SendMessageW(
                hwnd,
                WM_SIZING,
                WMSZ_TOPLEFT as usize,
                (&mut rect as *mut RECT) as isize,
            )
        };
        assert_eq!(sizing_result, 1);
        assert_eq!((rect.right, rect.bottom), (0, 0));
        assert!(
            rect.right - rect.left - metrics.frame_width >= (600. * metrics.scale).ceil() as i32
        );
        assert!(
            rect.bottom - rect.top - metrics.frame_height >= (400. * metrics.scale).ceil() as i32
        );
        let client_width = rect.right - rect.left - metrics.frame_width;
        let client_height = rect.bottom - rect.top - metrics.frame_height;
        assert!((f64::from(client_width) - f64::from(client_height) * 1.5).abs() <= 1.5);
        // SAFETY: all-zero MINMAXINFO is valid output storage for this message.
        let mut minimum: MINMAXINFO = unsafe { std::mem::zeroed() };
        // SAFETY: live HWND and synchronously borrowed MINMAXINFO.
        unsafe {
            SendMessageW(
                hwnd,
                WM_GETMINMAXINFO,
                0,
                (&mut minimum as *mut MINMAXINFO) as isize,
            )
        };
        assert!(
            minimum.ptMinTrackSize.x >= (600. * metrics.scale).ceil() as i32 + metrics.frame_width
        );
        assert!(
            minimum.ptMinTrackSize.y >= (400. * metrics.scale).ceil() as i32 + metrics.frame_height
        );
        let foreign = hwnd as usize;
        assert!(
            std::thread::spawn(move || {
                // SAFETY: HWND remains live until join; validation must reject this thread.
                let result = unsafe { Window::new(foreign as HWND) };
                matches!(result, Err(Error::WrongThread { .. }))
            })
            .join()
            .unwrap()
        );
        assert_eq!(DROPPED.with(|count| count.get()), before);
        drop(owned);
        assert_eq!(DROPPED.with(|count| count.get()), before + 1);
    }
}
