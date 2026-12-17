//! 接受 raw-window-handle 0.6 或显式 NSWindow/HWND，借用期间不拥有窗口。
use crate::{Error, Result, threading::MainThread};
use raw_window_handle::{RawWindowHandle, WindowHandle};
use std::{ffi::c_void, marker::PhantomData};

mod sizing;
pub use sizing::SizeConstraints;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowLevel {
    #[default]
    Normal,
    Topmost,
    Bottom,
    /// 对齐旧版 timeline popup 的 kCGPopUpMenuWindowLevel；Windows 为 Topmost。
    Popup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpaceBehavior {
    /// 保留默认桌面行为，移除本模块设置的 Space flags。
    #[default]
    Default,
    /// 系统管理、移动到当前 Space、参与窗口循环；大盘独立窗口使用。
    Managed,
    /// 浮窗跨 Space 且可显示于其他应用的全屏 Space。
    AllSpaces,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WindowOptions {
    pub transparent: bool,
    pub opacity: f32,
    pub input_passthrough: bool,
    pub level: WindowLevel,
    /// 显示及层级调整不抢焦点。macOS 持续禁止点击激活需在创建时使用 NSPanel；
    /// 对普通 NSWindow 本模块拒绝该组合并返回明确错误，不修改 GPUI 的对象类型。
    pub no_activate: bool,
    pub show_in_taskbar: bool,
    pub space_behavior: SpaceBehavior,
}

impl Default for WindowOptions {
    fn default() -> Self {
        Self {
            transparent: false,
            opacity: 1.0,
            input_passthrough: false,
            level: WindowLevel::Normal,
            no_activate: false,
            show_in_taskbar: true,
            space_behavior: SpaceBehavior::Default,
        }
    }
}

impl WindowOptions {
    /// 旧版浮窗布局策略。显示时应调用 show(false)；无须变更 GPUI NSWindow 的 ObjC 类。
    pub fn floating(always_on_top: bool) -> Self {
        Self {
            transparent: true,
            show_in_taskbar: false,
            level: if always_on_top {
                WindowLevel::Topmost
            } else {
                WindowLevel::Bottom
            },
            space_behavior: if cfg!(target_os = "macos") {
                SpaceBehavior::AllSpaces
            } else {
                SpaceBehavior::Default
            },
            ..Self::default()
        }
    }

    pub fn validate(&self) -> Result<()> {
        if !self.opacity.is_finite() || !(0.0..=1.0).contains(&self.opacity) {
            return Err(Error::invalid(
                "opacity",
                "must be finite and between 0 and 1",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivationPolicy {
    Regular,
    Accessory,
    Prohibited,
}

/// macOS 进程级 Dock/应用切换器策略。Windows 请用每窗口 show_in_taskbar。
/// Regular 只改变策略；若需激活另调用 activate_application。
pub fn set_activation_policy(thread: &MainThread, policy: ActivationPolicy) -> Result<()> {
    thread.check("set application activation policy")?;
    #[cfg(target_os = "macos")]
    {
        macos::set_activation_policy(thread, policy)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = policy;
        Err(Error::unsupported("application Dock activation policy"))
    }
}

/// Changes the macOS Dock image at runtime; `None` restores the bundle's original icon.
pub fn set_dock_icon_rgba(thread: &MainThread, icon: Option<(&[u8], u32, u32)>) -> Result<()> {
    thread.check("set Dock icon")?;
    #[cfg(target_os = "macos")]
    {
        macos::set_dock_icon_rgba(thread, icon)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = icon;
        Err(Error::unsupported("macOS Dock icon"))
    }
}

pub fn activate_application(thread: &MainThread) -> Result<()> {
    thread.check("activate application")?;
    #[cfg(target_os = "macos")]
    {
        macos::activate_application(thread)
    }
    #[cfg(not(target_os = "macos"))]
    Err(Error::unsupported(
        "application-wide activation; use NativeWindow::show(true)",
    ))
}

/// 不可跨线程移动的窗口借用。此对象不关闭窗口；应由 UI runtime 管理生命周期。
pub struct NativeWindow<'a> {
    #[cfg(target_os = "macos")]
    inner: macos::Window,
    #[cfg(windows)]
    inner: windows::Window,
    thread: MainThread,
    _borrow: PhantomData<WindowHandle<'a>>,
}

impl<'a> NativeWindow<'a> {
    pub fn from_handle(handle: WindowHandle<'a>, thread: &'a MainThread) -> Result<Self> {
        // SAFETY: WindowHandle 的借用保证原生窗口有效；返回值保留同一生命周期且不可跨线程。
        unsafe { Self::from_raw(handle.as_raw(), thread) }
    }

    /// # Safety
    /// raw 必须指向本进程 UI 线程上的有效窗口，其 NSView/HWND 在 `'a` 内一直存活。
    /// 不得伪造指针或在窗口关闭后继续使用返回对象。
    pub unsafe fn from_raw(raw: RawWindowHandle, thread: &'a MainThread) -> Result<Self> {
        thread.check("borrow native window")?;
        #[cfg(target_os = "macos")]
        {
            let RawWindowHandle::AppKit(raw) = raw else {
                return Err(Error::InvalidWindow("expected an AppKit NSView".into()));
            };
            // SAFETY: 调用者保证 NSView 指针真实有效；已验证当前为主线程。
            let inner = unsafe { macos::Window::from_view(raw.ns_view) }?;
            Ok(Self {
                inner,
                thread: thread.clone(),
                _borrow: PhantomData,
            })
        }
        #[cfg(windows)]
        {
            let RawWindowHandle::Win32(raw) = raw else {
                return Err(Error::InvalidWindow("expected a Win32 HWND".into()));
            };
            // SAFETY: 调用者保证 HWND 借用有效；实现额外验证 HWND 所属进程和线程。
            let inner = unsafe { windows::Window::new(raw.hwnd.get() as *mut c_void) }?;
            Ok(Self {
                inner,
                thread: thread.clone(),
                _borrow: PhantomData,
            })
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = raw;
            Err(Error::unsupported("native window adaptation"))
        }
    }

    /// # Safety
    /// pointer 必须是有效 NSWindow*（并非 NSView*），存活至 `'a`，仅在主线程使用。
    pub unsafe fn from_ns_window(
        pointer: std::ptr::NonNull<c_void>,
        thread: &'a MainThread,
    ) -> Result<Self> {
        thread.check("borrow NSWindow")?;
        #[cfg(target_os = "macos")]
        {
            // SAFETY: 调用者保证 NSWindow 对象及生命周期，主线程约束已验证。
            let inner = unsafe { macos::Window::from_window(pointer) }?;
            Ok(Self {
                inner,
                thread: thread.clone(),
                _borrow: PhantomData,
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = pointer;
            Err(Error::unsupported("NSWindow adaptation"))
        }
    }

    /// # Safety
    /// hwnd 必须是本进程 UI 线程所拥有、在 `'a` 内有效的 HWND。
    pub unsafe fn from_hwnd(
        hwnd: std::ptr::NonNull<c_void>,
        thread: &'a MainThread,
    ) -> Result<Self> {
        thread.check("borrow HWND")?;
        #[cfg(windows)]
        {
            // SAFETY: 调用者保证借用生命周期，实现还会检查 Win32 线程归属。
            let inner = unsafe { windows::Window::new(hwnd.as_ptr()) }?;
            Ok(Self {
                inner,
                thread: thread.clone(),
                _borrow: PhantomData,
            })
        }
        #[cfg(not(windows))]
        {
            let _ = hwnd;
            Err(Error::unsupported("HWND adaptation"))
        }
    }

    /// 验证参数后按顺序应用选项，若系统调用中途失败会返回错误；不是原子事务。
    pub fn apply(&self, options: &WindowOptions) -> Result<()> {
        self.thread.check("apply native window options")?;
        options.validate()?;
        #[cfg(any(target_os = "macos", windows))]
        {
            self.inner.apply(options)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        Err(Error::unsupported("native window options"))
    }

    /// Starts a native window move (Windows borderless windows cannot use GPUI's
    /// fallback, which is a no-op on that platform).
    pub fn begin_drag(&self) -> Result<()> {
        self.thread.check("start native window drag")?;
        #[cfg(windows)]
        {
            self.inner.begin_drag()
        }
        #[cfg(not(windows))]
        {
            Err(Error::unsupported("native window drag"))
        }
    }

    /// Configures a window whose titlebar is drawn by the application, preserving
    /// its requested resize behavior. Windows only mutates styles and optional
    /// DWM decoration attributes; it never moves the window or refreshes its frame
    /// synchronously. On macOS, GPUI owns native titlebar visibility.
    pub fn configure_decoration(&self, resizable: bool) -> Result<()> {
        self.thread.check("configure native window decoration")?;
        #[cfg(windows)]
        {
            self.inner.configure_decoration(resizable)
        }
        #[cfg(target_os = "macos")]
        {
            self.inner.set_resizable(resizable)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = resizable;
            Err(Error::unsupported("native window decoration"))
        }
    }

    /// Enables or disables user resizing for windows created without a system titlebar.
    pub fn set_resizable(&self, resizable: bool) -> Result<()> {
        self.thread.check("set native window resizable")?;
        #[cfg(any(target_os = "macos", windows))]
        {
            self.inner.set_resizable(resizable)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = resizable;
            Err(Error::unsupported("native window resizing"))
        }
    }

    /// Constrain the content/client area in logical pixels, excluding decorations.
    /// Call after decoration setup. This does not resize an existing window;
    /// normalize creation/restoration bounds separately before handing them to GPUI.
    /// On Windows the subclass belongs to the HWND until WM_NCDESTROY, not this
    /// temporary borrow. Reapplying updates the existing state. Interactive resize
    /// uses WM_SIZING; programmatic resize, snap and maximize are not intercepted.
    pub fn set_size_constraints(
        &self,
        min_width: f32,
        min_height: f32,
        ratio_width: f32,
        ratio_height: f32,
    ) -> Result<()> {
        self.thread.check("set native window size constraints")?;
        let constraints = SizeConstraints::new(min_width, min_height, ratio_width, ratio_height)?;
        #[cfg(any(target_os = "macos", windows))]
        {
            self.inner.set_size_constraints(constraints)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = constraints;
            Err(Error::unsupported("native window size constraints"))
        }
    }

    /// Change only native alpha; preserve input flags, existing layered state,
    /// decorations, sizing, level and the transparent GPUI root surface.
    /// Whether the OS cursor is inside the window rect right now. Polled UI
    /// state must use this instead of a cached mouse position: after the pointer
    /// leaves, no further input events update the cache, which would keep hover
    /// state (reading enhancement, previews) stuck.
    pub fn pointer_inside(&self) -> Result<bool> {
        self.thread.check("query pointer containment")?;
        #[cfg(any(target_os = "macos", windows))]
        {
            self.inner.pointer_inside()
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        Err(Error::unsupported("pointer containment query"))
    }

    pub fn set_opacity(&self, opacity: f32) -> Result<()> {
        self.thread.check("set window opacity")?;
        if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
            return Err(Error::invalid(
                "opacity",
                "must be finite and between 0 and 1",
            ));
        }
        #[cfg(any(target_os = "macos", windows))]
        {
            self.inner.set_opacity(opacity)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        Err(Error::unsupported("window opacity"))
    }

    pub fn set_input_passthrough(&self, enabled: bool) -> Result<()> {
        self.thread.check("set window input passthrough")?;
        #[cfg(any(target_os = "macos", windows))]
        {
            self.inner.set_input_passthrough(enabled)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = enabled;
            Err(Error::unsupported("window input passthrough"))
        }
    }

    pub fn set_level(&self, level: WindowLevel) -> Result<()> {
        self.thread.check("set window level")?;
        #[cfg(any(target_os = "macos", windows))]
        {
            self.inner.set_level(level)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = level;
            Err(Error::unsupported("window levels"))
        }
    }

    /// activate=false 保证这次显示不主动激活应用或抢占焦点。
    /// Apply logical client bounds on the target display before the first native
    /// show. On Windows this works around GPUI deferred/show:false placement and
    /// mixed-DPI WM_DPICHANGED scaling; other platforms keep their native path.
    pub fn apply_initial_client_bounds(&self, display_id: u64, bounds: [f32; 4]) -> Result<()> {
        self.thread.check("apply initial window bounds")?;
        #[cfg(windows)]
        {
            self.inner.apply_initial_client_bounds(display_id, bounds)
        }
        #[cfg(not(windows))]
        {
            let _ = (display_id, bounds);
            Ok(())
        }
    }

    pub fn show(&self, activate: bool) -> Result<()> {
        self.thread.check("show native window")?;
        #[cfg(any(target_os = "macos", windows))]
        {
            self.inner.show(activate)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = activate;
            Err(Error::unsupported("native window visibility"))
        }
    }

    pub fn hide(&self) -> Result<()> {
        self.thread.check("hide native window")?;
        #[cfg(any(target_os = "macos", windows))]
        {
            self.inner.hide()
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        Err(Error::unsupported("native window visibility"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_opacity_is_rejected_before_native_calls() {
        for opacity in [f32::NAN, f32::INFINITY, -0.1, 1.01] {
            assert!(
                WindowOptions {
                    opacity,
                    ..Default::default()
                }
                .validate()
                .is_err()
            );
        }
        assert!(WindowOptions::floating(true).validate().is_ok());
        assert_eq!(WindowOptions::floating(false).level, WindowLevel::Bottom);
    }
}
