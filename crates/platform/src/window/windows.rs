//! Win32 不安全调用集中封装；验证 HWND 所属 UI 线程并保留无关扩展样式。
use super::{SpaceBehavior, WindowLevel, WindowOptions};
use crate::{Error, Result};
use std::{
    ffi::c_void,
    io,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{ERROR_SUCCESS, GetLastError, HWND, POINT, RECT, SetLastError},
    Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
        DwmExtendFrameIntoClientArea, DwmIsCompositionEnabled, DwmSetWindowAttribute,
    },
    Graphics::Gdi::ClientToScreen,
    System::Threading::{GetCurrentProcessId, GetCurrentThreadId},
    UI::Controls::MARGINS,
    UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI},
    UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON},
    UI::WindowsAndMessaging::*,
};

mod sizing;

static WINDOW_DRAGGING: AtomicBool = AtomicBool::new(false);
static BORDER_COLOR_UNAVAILABLE_LOGGED: AtomicBool = AtomicBool::new(false);
static CORNER_PREFERENCE_UNAVAILABLE_LOGGED: AtomicBool = AtomicBool::new(false);

pub(super) struct Window {
    hwnd: HWND,
}

impl Window {
    pub(super) unsafe fn new(hwnd: *mut c_void) -> Result<Self> {
        let result = Self { hwnd };
        result.validate()?;
        Ok(result)
    }

    fn validate(&self) -> Result<()> {
        let mut pid = 0;
        // SAFETY: IsWindow/GetWindowThreadProcessId 接受不透明 HWND，不解引用用户指针；输出 pid 有效。
        let tid = unsafe {
            if IsWindow(self.hwnd) == 0 {
                return Err(Error::InvalidWindow("HWND no longer exists".into()));
            }
            GetWindowThreadProcessId(self.hwnd, &mut pid)
        };
        // SAFETY: 两个查询均无指针参数，仅读取当前进程/线程标识。
        if unsafe { GetCurrentProcessId() } != pid || unsafe { GetCurrentThreadId() } != tid {
            return Err(Error::WrongThread {
                operation: "operate on HWND owned by another process/thread",
            });
        }
        Ok(())
    }

    pub(super) fn apply(&self, options: &WindowOptions) -> Result<()> {
        self.validate()?;
        if options.space_behavior != SpaceBehavior::Default {
            // macOS 的 Space 策略在 Windows 没有对应的已公开虚拟桌面置顶 API。
            return Err(Error::unsupported(
                "macOS Space window behavior on Windows; set SpaceBehavior::Default",
            ));
        }
        let mut ex = self.ex_style()?;
        ex = set_flag(ex, WS_EX_NOACTIVATE, options.no_activate);
        ex = set_flag(ex, WS_EX_TOOLWINDOW, !options.show_in_taskbar);
        ex = set_flag(ex, WS_EX_APPWINDOW, options.show_in_taskbar);
        ex = set_flag(ex, WS_EX_TRANSPARENT, options.input_passthrough);
        let layered = options.opacity < 1.0 || options.input_passthrough;
        ex = set_flag(ex, WS_EX_LAYERED, layered);
        self.set_ex_style(ex)?;
        if layered {
            let alpha = (options.opacity * 255.0).round() as u8;
            // SAFETY: HWND 已验证属于当前线程；标量参数符合 LWA_ALPHA 文档。
            if unsafe { SetLayeredWindowAttributes(self.hwnd, 0, alpha, LWA_ALPHA) } == 0 {
                return Err(last_error("set window opacity"));
            }
        }
        if options.transparent {
            let mut enabled = 0;
            // SAFETY: enabled 是有效 BOOL 输出，Dwm 函数按 HRESULT 报告失败。
            let hr = unsafe { DwmIsCompositionEnabled(&mut enabled) };
            if hr < 0 {
                return Err(Error::native(
                    "query desktop composition",
                    format!("HRESULT {hr:#x}"),
                ));
            }
            if enabled == 0 {
                return Err(Error::unsupported(
                    "transparent GPUI surface without DWM composition",
                ));
            }
        }
        let margin = if options.transparent { -1 } else { 0 };
        let margins = MARGINS {
            cxLeftWidth: margin,
            cxRightWidth: margin,
            cyTopHeight: margin,
            cyBottomHeight: margin,
        };
        // SAFETY: 当前线程有效 HWND 与初始化完成的 MARGINS 仅在调用期间借用。
        let hr = unsafe { DwmExtendFrameIntoClientArea(self.hwnd, &margins) };
        if hr < 0 {
            return Err(Error::native(
                "set transparent window frame",
                format!("HRESULT {hr:#x}"),
            ));
        }
        self.set_level(options.level)
    }

    pub(super) fn begin_drag(&self) -> Result<()> {
        self.validate()?;
        if WINDOW_DRAGGING.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let mut cursor = POINT { x: 0, y: 0 };
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: HWND was validated above; both calls only write the supplied
        // structs and do not retain pointers.
        let cursor_ok = unsafe { GetCursorPos(&mut cursor) } != 0;
        // SAFETY: HWND was validated above; rect is writable for this call.
        let rect_ok = unsafe { GetWindowRect(self.hwnd, &mut rect) } != 0;
        if !cursor_ok || !rect_ok {
            WINDOW_DRAGGING.store(false, Ordering::Release);
            return Err(last_error("read drag origin"));
        }
        let offset_x = cursor.x - rect.left;
        let offset_y = cursor.y - rect.top;
        let hwnd = self.hwnd as usize;
        // Do not run the native modal move loop from inside GPUI's input
        // callback. Move the window on a small polling thread instead; this
        // avoids re-entrant window-procedure calls and keeps the UI responsive.
        std::thread::spawn(move || {
            loop {
                // SAFETY: GetAsyncKeyState has no pointer arguments. The high
                // bit (negative i16) means the left button is still down.
                if unsafe { GetAsyncKeyState(VK_LBUTTON as i32) } >= 0 {
                    break;
                }
                let mut point = POINT { x: 0, y: 0 };
                // SAFETY: point is a valid output struct; HWND validity is
                // checked below before every window mutation.
                if unsafe { GetCursorPos(&mut point) } == 0 {
                    break;
                }
                let hwnd = hwnd as HWND;
                // SAFETY: read-only window existence check on the opaque handle.
                if unsafe { IsWindow(hwnd) } == 0 {
                    break;
                }
                // SAFETY: HWND is still alive; SetWindowPos only moves the
                // window and all other flags preserve size, z-order and focus.
                unsafe {
                    SetWindowPos(
                        hwnd,
                        std::ptr::null_mut(),
                        point.x - offset_x,
                        point.y - offset_y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                    );
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            WINDOW_DRAGGING.store(false, Ordering::Release);
        });
        Ok(())
    }

    pub(super) fn configure_decoration(&self, resizable: bool) -> Result<()> {
        self.validate()?;
        // SAFETY: HWND belongs to this UI thread. Clear last error to distinguish
        // a valid zero style from a failed read.
        let previous = unsafe {
            SetLastError(ERROR_SUCCESS);
            GetWindowLongPtrW(self.hwnd, GWL_STYLE)
        };
        // SAFETY: only reads this thread's last error.
        if previous == 0 && unsafe { GetLastError() } != ERROR_SUCCESS {
            return Err(last_error("read HWND decoration style"));
        }
        let (style, ex_style) = decoration_styles(previous as u32, self.ex_style()?, resizable);
        if style != previous as u32 {
            // SAFETY: only changes decoration flags on the validated HWND.
            let previous = unsafe {
                SetLastError(ERROR_SUCCESS);
                SetWindowLongPtrW(self.hwnd, GWL_STYLE, style as isize)
            };
            // SAFETY: only reads this thread's last error.
            if previous == 0 && unsafe { GetLastError() } != ERROR_SUCCESS {
                return Err(last_error("set HWND decoration style"));
            }
        }
        self.set_ex_style(ex_style)?;
        // These Windows 11 attributes are cosmetic. Older Windows falls back to
        // the undecorated styles above, retaining WS_THICKFRAME for resizing.
        // Never force SWP_FRAMECHANGED here: GPUI may hold a window borrow while
        // invoking us, and synchronous frame messages would re-enter that borrow.
        self.set_optional_decoration_attribute(
            DWMWA_BORDER_COLOR as u32,
            DWMWA_COLOR_NONE,
            "border color",
            &BORDER_COLOR_UNAVAILABLE_LOGGED,
        );
        self.set_optional_decoration_attribute(
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            DWMWCP_DONOTROUND as u32,
            "corner preference",
            &CORNER_PREFERENCE_UNAVAILABLE_LOGGED,
        );
        Ok(())
    }

    fn set_optional_decoration_attribute(
        &self,
        attribute: u32,
        value: u32,
        name: &'static str,
        unavailable_logged: &AtomicBool,
    ) {
        // SAFETY: HWND has been validated, and DWM copies the four-byte value
        // during this call without retaining its pointer.
        let hr = unsafe {
            DwmSetWindowAttribute(
                self.hwnd,
                attribute,
                (&value as *const u32).cast(),
                std::mem::size_of_val(&value) as u32,
            )
        };
        if hr < 0 && !unavailable_logged.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                attribute = name,
                hresult = hr,
                "DWM decoration attribute unavailable; using undecorated window styles"
            );
        }
    }

    pub(super) fn set_resizable(&self, resizable: bool) -> Result<()> {
        self.validate()?;
        // GPUI creates a borderless window for `titlebar: None`; restore the
        // standard resize frame without bringing back the caption.
        // SAFETY: HWND was validated above; these calls access thread-local
        // last-error state and read the window's style without retaining pointers.
        let previous = unsafe {
            SetLastError(ERROR_SUCCESS);
            GetWindowLongPtrW(self.hwnd, GWL_STYLE)
        };
        // SAFETY: GetLastError reads only this thread's last-error value.
        if previous == 0 && unsafe { GetLastError() } != ERROR_SUCCESS {
            return Err(last_error("read HWND style"));
        }
        let style = set_flag(previous as u32, WS_THICKFRAME, resizable);
        if style != previous as u32 {
            // SAFETY: HWND was validated above; style contains only window-style flags.
            let result = unsafe { SetWindowLongPtrW(self.hwnd, GWL_STYLE, style as isize) };
            // SAFETY: GetLastError reads only this thread's last-error value.
            if result == 0 && unsafe { GetLastError() } != ERROR_SUCCESS {
                return Err(last_error("set HWND style"));
            }
            // SAFETY: HWND is valid; the flags preserve bounds, focus and Z order,
            // and the null insertion handle is ignored with SWP_NOZORDER.
            if unsafe {
                SetWindowPos(
                    self.hwnd,
                    std::ptr::null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED,
                )
            } == 0
            {
                return Err(last_error("apply HWND style"));
            }
        }
        Ok(())
    }

    /// Live cursor containment in physical screen coordinates. Unlike a cached
    /// UI-thread mouse position, this stays correct after the pointer leaves the
    /// window without generating further input events.
    pub(super) fn pointer_inside(&self) -> Result<bool> {
        self.validate()?;
        let mut cursor = POINT { x: 0, y: 0 };
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: HWND was validated above; both calls only write the supplied
        // structs. GetCursorPos is read-only for the desktop state.
        let cursor_ok = unsafe { GetCursorPos(&mut cursor) } != 0;
        // SAFETY: HWND was validated above; rect is writable for this call.
        let rect_ok = unsafe { GetWindowRect(self.hwnd, &mut rect) } != 0;
        if !cursor_ok || !rect_ok {
            return Err(last_error("read pointer containment"));
        }
        Ok(cursor.x >= rect.left
            && cursor.x < rect.right
            && cursor.y >= rect.top
            && cursor.y < rect.bottom)
    }

    pub(super) fn set_opacity(&self, opacity: f32) -> Result<()> {
        self.validate()?;
        let previous = self.ex_style()?;
        let alpha = (opacity * 255.0).round() as u8;
        if previous & WS_EX_LAYERED == 0 && alpha == 255 {
            return Ok(());
        }
        // Keep WS_EX_TRANSPARENT and every existing style, including LAYERED
        // when restoring alpha to 255. Do not refresh the frame or resize.
        self.set_ex_style(previous | WS_EX_LAYERED)?;
        let mut color_key = 0;
        let mut old_alpha = 0;
        let mut flags = 0;
        // SAFETY: HWND is validated; all outputs are local scalar values.
        let known = unsafe {
            GetLayeredWindowAttributes(self.hwnd, &mut color_key, &mut old_alpha, &mut flags)
        } != 0;
        if known && flags & LWA_ALPHA != 0 && old_alpha == alpha {
            return Ok(());
        }
        if !known {
            color_key = 0;
            flags = 0;
        }
        // Preserve any existing color-key attribute as well as the input flags.
        // SAFETY: validated HWND, scalar color/alpha and documented LWA flags.
        if unsafe { SetLayeredWindowAttributes(self.hwnd, color_key, alpha, flags | LWA_ALPHA) }
            == 0
        {
            return Err(last_error("set window opacity"));
        }
        Ok(())
    }

    pub(super) fn set_input_passthrough(&self, enabled: bool) -> Result<()> {
        self.validate()?;
        let previous = self.ex_style()?;
        let mut style = set_flag(previous, WS_EX_TRANSPARENT, enabled);
        if enabled {
            style |= WS_EX_LAYERED;
        }
        self.set_ex_style(style)?;
        if enabled && previous & WS_EX_LAYERED == 0 {
            // SAFETY: HWND 已验证，仅首次启用 layered 时设全不透明，保留既有 opacity。
            if unsafe { SetLayeredWindowAttributes(self.hwnd, 0, 255, LWA_ALPHA) } == 0 {
                return Err(last_error("enable layered input passthrough"));
            }
        }
        Ok(())
    }

    pub(super) fn set_level(&self, level: WindowLevel) -> Result<()> {
        self.validate()?;
        if level == WindowLevel::Bottom {
            self.position(HWND_NOTOPMOST)?;
        }
        self.position(match level {
            WindowLevel::Normal => HWND_NOTOPMOST,
            WindowLevel::Topmost | WindowLevel::Popup => HWND_TOPMOST,
            WindowLevel::Bottom => HWND_BOTTOM,
        })
    }

    fn position(&self, after: HWND) -> Result<()> {
        // SAFETY: 当前线程有效 HWND，NOACTIVATE/NOMOVE/NOSIZE 不改变焦点、位置和尺寸。
        // SAFETY: hwnd is a live owner-thread window; null insert-after keeps Z-order.
        if unsafe {
            SetWindowPos(
                self.hwnd,
                after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOSENDCHANGING,
            )
        } == 0
        {
            return Err(last_error("set HWND level"));
        }
        Ok(())
    }

    pub(super) fn apply_initial_client_bounds(
        &self,
        display_id: u64,
        bounds: [f32; 4],
    ) -> Result<()> {
        self.validate()?;
        // SAFETY: hwnd was validated as live on this UI thread by self.validate().
        let initial_dpi = unsafe { GetDpiForWindow(self.hwnd) };
        if initial_dpi == 0 {
            return Err(last_error("query initial window DPI"));
        }
        let target_scale = monitor_scale_factor(display_id, initial_dpi)?;
        let client = physical_client_rect(bounds, target_scale)?;
        let insets = client_frame_insets(self.hwnd)?;
        let outer = outer_rect_for_client(client, insets);
        // Move first without resizing so Windows/GPUI settle on the target
        // monitor DPI, then send the final physical rect using that DPI.
        // SAFETY: hwnd is a live owner-thread window; null insert-after keeps Z-order.
        if unsafe {
            SetWindowPos(
                self.hwnd,
                std::ptr::null_mut(),
                outer.left.saturating_add(1),
                outer.top.saturating_add(1),
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            )
        } == 0
        {
            return Err(last_error("move initial window to target display"));
        }
        // SAFETY: hwnd remains live on this UI thread after the synchronous move.
        let actual_dpi = unsafe { GetDpiForWindow(self.hwnd) };
        if actual_dpi == 0 {
            return Err(last_error("query target window DPI"));
        }
        let actual_scale = f64::from(actual_dpi) / 96.;
        let client = physical_client_rect(bounds, actual_scale)?;
        let insets = client_frame_insets(self.hwnd)?;
        let mut outer = outer_rect_for_client(client, insets);
        let dpi = (actual_dpi & 0xffff) as usize;
        let wparam = dpi | (dpi << 16);
        // SAFETY: hwnd is live on this UI thread; outer is a valid RECT for the
        // duration of the synchronous WM_DPICHANGED dispatch.
        unsafe {
            SendMessageW(
                self.hwnd,
                WM_DPICHANGED,
                wparam,
                &mut outer as *mut RECT as isize,
            );
        }
        let width = outer.right - outer.left;
        let height = outer.bottom - outer.top;
        // SAFETY: hwnd is live; the final RECT is fully initialized and remains valid.
        if unsafe {
            SetWindowPos(
                self.hwnd,
                std::ptr::null_mut(),
                outer.left,
                outer.top,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            )
        } == 0
        {
            return Err(last_error("place initial window bounds"));
        }
        Ok(())
    }

    pub(super) fn show(&self, activate: bool) -> Result<()> {
        self.validate()?;
        if activate && self.ex_style()? & WS_EX_NOACTIVATE != 0 {
            return Err(Error::invalid(
                "activation",
                "window has no_activate enabled",
            ));
        }
        // SAFETY: 当前线程有效 HWND，ShowWindow 的返回值为之前可见状态而非错误码。
        unsafe {
            ShowWindow(
                self.hwnd,
                if activate { SW_SHOW } else { SW_SHOWNOACTIVATE },
            );
        }
        // SAFETY: IsWindowVisible 对有效 HWND 只读。
        if unsafe { IsWindowVisible(self.hwnd) } == 0 {
            return Err(Error::native("show HWND", "window is still hidden"));
        }
        // SAFETY: 显式请求激活时才尝试前台切换，返回 false 必须上报。
        if activate && unsafe { SetForegroundWindow(self.hwnd) } == 0 {
            return Err(Error::native(
                "activate HWND",
                "Windows denied foreground activation",
            ));
        }
        Ok(())
    }

    pub(super) fn hide(&self) -> Result<()> {
        self.validate()?;
        // SAFETY: 当前线程有效 HWND，ShowWindow 返回原状态，隐藏结果单独验证。
        unsafe {
            ShowWindow(self.hwnd, SW_HIDE);
        }
        // SAFETY: 只读检查有效 HWND。
        if unsafe { IsWindowVisible(self.hwnd) } != 0 {
            return Err(Error::native("hide HWND", "window is still visible"));
        }
        Ok(())
    }

    fn ex_style(&self) -> Result<u32> {
        // SAFETY: 当前线程 HWND 已在公开操作入口验证；先清除错误以区分合法的 0 返回值。
        let style = unsafe {
            SetLastError(ERROR_SUCCESS);
            GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE)
        };
        // SAFETY: 读取当前线程最近错误。
        if style == 0 && unsafe { GetLastError() } != ERROR_SUCCESS {
            return Err(last_error("read HWND extended style"));
        }
        Ok(style as u32)
    }

    fn set_ex_style(&self, style: u32) -> Result<()> {
        if self.ex_style()? == style {
            return Ok(());
        }
        // SAFETY: 只修改当前线程 HWND 扩展样式，保留无关 flags，正确处理 0 旧样式值。
        let previous = unsafe {
            SetLastError(ERROR_SUCCESS);
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, style as isize)
        };
        // SAFETY: 读取当前线程最近错误。
        if previous == 0 && unsafe { GetLastError() } != ERROR_SUCCESS {
            return Err(last_error("set HWND extended style"));
        }
        // Do not synchronously send frame/size messages from a GPUI callback.
        // In particular, passthrough updates can arrive every polling tick.
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FrameInsets {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

fn physical_client_rect(bounds: [f32; 4], scale: f64) -> Result<RECT> {
    let [x, y, width, height] = bounds;
    if ![x, y, width, height].into_iter().all(f32::is_finite) || width <= 0. || height <= 0. {
        return Err(Error::invalid(
            "initial window bounds",
            "bounds must be finite with positive size",
        ));
    }
    let convert = |value: f32| -> Result<i32> {
        let scaled = f64::from(value) * scale;
        if !scaled.is_finite() || scaled < i32::MIN as f64 || scaled > i32::MAX as f64 {
            return Err(Error::invalid(
                "initial window bounds",
                "bounds out of range",
            ));
        }
        Ok(scaled.round() as i32)
    };
    let left = convert(x)?;
    let top = convert(y)?;
    let width = convert(width)?;
    let height = convert(height)?;
    Ok(RECT {
        left,
        top,
        right: left.saturating_add(width),
        bottom: top.saturating_add(height),
    })
}

fn client_frame_insets(hwnd: HWND) -> Result<FrameInsets> {
    // SAFETY: zero is valid for every RECT field; native calls only write outputs.
    let mut outer: RECT = unsafe { std::mem::zeroed() };
    // SAFETY: zero is valid for every RECT field; native calls only write outputs.
    let mut client: RECT = unsafe { std::mem::zeroed() };
    // SAFETY: hwnd is a live window owned by this UI thread; outer is valid storage.
    if unsafe { GetWindowRect(hwnd, &mut outer) } == 0 {
        return Err(last_error("measure window frame insets"));
    }
    // SAFETY: hwnd is a live window owned by this UI thread; client is valid storage.
    if unsafe { GetClientRect(hwnd, &mut client) } == 0 {
        return Err(last_error("measure window frame insets"));
    }
    let mut origin = POINT { x: 0, y: 0 };
    // SAFETY: hwnd is live; origin is valid output storage for the client origin.
    if unsafe { ClientToScreen(hwnd, &mut origin) } == 0 {
        return Err(last_error("measure client origin"));
    }
    let client_width = client.right - client.left;
    let client_height = client.bottom - client.top;
    Ok(FrameInsets {
        left: origin.x - outer.left,
        top: origin.y - outer.top,
        right: outer.right - (origin.x + client_width),
        bottom: outer.bottom - (origin.y + client_height),
    })
}

fn outer_rect_for_client(client: RECT, insets: FrameInsets) -> RECT {
    RECT {
        left: client.left.saturating_sub(insets.left),
        top: client.top.saturating_sub(insets.top),
        right: client.right.saturating_add(insets.right),
        bottom: client.bottom.saturating_add(insets.bottom),
    }
}

fn monitor_scale_factor(display_id: u64, fallback_dpi: u32) -> Result<f64> {
    let mut dpi_x = 0u32;
    let mut dpi_y = 0u32;
    let monitor = display_id as *mut c_void;
    // SAFETY: monitor id comes from GPUI WindowsDisplay (HMONITOR); output
    // pointers are valid storage. Invalid/disconnected monitors fall back.
    let hr = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    let dpi = if hr >= 0 && dpi_x > 0 {
        dpi_x
    } else {
        fallback_dpi
    };
    if dpi == 0 {
        return Err(Error::native("query monitor DPI", "DPI is zero"));
    }
    Ok(f64::from(dpi) / 96.)
}

fn decoration_styles(style: u32, ex_style: u32, resizable: bool) -> (u32, u32) {
    let decorations =
        WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_BORDER | WS_DLGFRAME;
    (
        set_flag(style & !decorations, WS_THICKFRAME, resizable),
        ex_style & !(WS_EX_CLIENTEDGE | WS_EX_WINDOWEDGE | WS_EX_DLGMODALFRAME | WS_EX_STATICEDGE),
    )
}

fn set_flag(style: u32, flag: u32, enabled: bool) -> u32 {
    if enabled { style | flag } else { style & !flag }
}
fn last_error(operation: &'static str) -> Error {
    Error::io(operation, io::Error::last_os_error())
}

#[cfg(test)]
mod decoration_tests {
    use super::*;

    #[test]
    fn custom_titlebar_removes_controls_and_edges_but_keeps_resize_and_unrelated_flags() {
        let preserved_style = WS_VISIBLE | WS_CLIPCHILDREN | WS_CLIPSIBLINGS;
        let preserved_ex_style =
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        let (style, ex_style) = decoration_styles(
            WS_OVERLAPPEDWINDOW | preserved_style,
            preserved_ex_style
                | WS_EX_CLIENTEDGE
                | WS_EX_WINDOWEDGE
                | WS_EX_DLGMODALFRAME
                | WS_EX_STATICEDGE,
            true,
        );
        assert_eq!(style, preserved_style | WS_THICKFRAME);
        assert_eq!(ex_style, preserved_ex_style);
        assert_eq!(decoration_styles(style, ex_style, true), (style, ex_style));
    }

    #[test]
    fn fixed_floating_window_has_no_caption_controls_or_resize_frame() {
        let (style, ex_style) = decoration_styles(
            WS_POPUP | WS_OVERLAPPEDWINDOW,
            WS_EX_APPWINDOW | WS_EX_WINDOWEDGE,
            false,
        );
        assert_eq!(style, WS_POPUP);
        assert_eq!(ex_style, WS_EX_APPWINDOW);
        // A later request can restore resizing without restoring a system caption.
        assert_eq!(
            decoration_styles(style, ex_style, true),
            (WS_POPUP | WS_THICKFRAME, WS_EX_APPWINDOW)
        );
    }
}

#[cfg(test)]
mod placement_tests {
    use super::*;
    use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};

    #[test]
    fn initial_placement_scales_client_bounds_and_expands_frame_insets() {
        let client = physical_client_rect([120., 100.5, 760., 280.], 1.5).unwrap();
        assert_eq!(
            (client.left, client.top, client.right, client.bottom),
            (180, 151, 1320, 571)
        );
        let outer = outer_rect_for_client(
            client,
            FrameInsets {
                left: 8,
                top: 32,
                right: 8,
                bottom: 8,
            },
        );
        assert_eq!(
            (outer.left, outer.top, outer.right, outer.bottom),
            (172, 119, 1328, 579)
        );
        assert!(physical_client_rect([0., 0., 0., 100.], 1.0).is_err());
        assert!(physical_client_rect([f32::NAN, 0., 100., 100.], 1.0).is_err());
    }

    #[test]
    fn initial_placement_sets_client_bounds_on_real_hidden_hwnd() {
        struct OwnedWindow(HWND);
        impl Drop for OwnedWindow {
            fn drop(&mut self) {
                // SAFETY: test owns this hidden window on the creating thread.
                unsafe { DestroyWindow(self.0) };
            }
        }
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        // SAFETY: system STATIC class; valid UTF-16; hidden window owned by test.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                WS_OVERLAPPEDWINDOW,
                10,
                20,
                300,
                200,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        assert!(!hwnd.is_null());
        let _owned = OwnedWindow(hwnd);
        // SAFETY: test-created hidden HWND is live and owned by this UI thread.
        let window = unsafe { Window::new(hwnd) }.unwrap();
        // SAFETY: hwnd is live on this thread; DPI query has no pointer arguments.
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        assert!(dpi > 0);
        let scale = f64::from(dpi) / 96.;
        // SAFETY: hwnd is live; monitor handle is used only as a numeric id.
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) } as usize as u64;
        let requested = [40., 50., 400., 300.];
        window
            .apply_initial_client_bounds(monitor, requested)
            .unwrap();
        let mut origin = POINT { x: 0, y: 0 };
        // SAFETY: live owner-thread HWND and valid POINT output.
        assert_ne!(unsafe { ClientToScreen(hwnd, &mut origin) }, 0);
        // SAFETY: zero is valid for every RECT field and is immediately overwritten.
        let mut client: RECT = unsafe { std::mem::zeroed() };
        // SAFETY: live owner-thread HWND and valid RECT output.
        assert_ne!(unsafe { GetClientRect(hwnd, &mut client) }, 0);
        let expected_x = (f64::from(requested[0]) * scale).round() as i32;
        let expected_y = (f64::from(requested[1]) * scale).round() as i32;
        let expected_width = (f64::from(requested[2]) * scale).round() as i32;
        let expected_height = (f64::from(requested[3]) * scale).round() as i32;
        assert!((origin.x - expected_x).abs() <= 1);
        assert!((origin.y - expected_y).abs() <= 1);
        assert!(((client.right - client.left) - expected_width).abs() <= 1);
        assert!(((client.bottom - client.top) - expected_height).abs() <= 1);
    }
}
