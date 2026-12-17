//! 所有不安全 AppKit 指针转换集中于本模块。
use super::{ActivationPolicy, SpaceBehavior, WindowLevel, WindowOptions};
use crate::{Error, Result, threading::MainThread};
use objc2::runtime::NSObjectProtocol;
use objc2::{ClassType, rc::Retained};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBitmapImageRep, NSColor, NSDeviceRGBColorSpace,
    NSEvent, NSImage, NSPanel, NSView, NSWindow, NSWindowCollectionBehavior as Behavior,
    NSWindowStyleMask,
};
use objc2_core_graphics::{kCGFloatingWindowLevel, kCGNormalWindowLevel, kCGPopUpMenuWindowLevel};
use objc2_foundation::NSSize;
use std::{cell::RefCell, ffi::c_void, ptr::NonNull};

thread_local! {
    static ORIGINAL_APP_ICON: RefCell<Option<Option<Retained<NSImage>>>> = const { RefCell::new(None) };
}

pub(super) struct Window {
    window: Retained<NSWindow>,
}

impl Window {
    pub(super) unsafe fn from_view(pointer: NonNull<c_void>) -> Result<Self> {
        // SAFETY: 上层 from_handle / unsafe from_raw 保证指针为仍然存活的 NSView，且已经验证主线程。
        let view = unsafe { pointer.cast::<NSView>().as_ref() };
        let window = view.window().ok_or_else(|| {
            Error::InvalidWindow("NSView is not attached to an NSWindow yet".into())
        })?;
        Ok(Self { window })
    }

    pub(super) unsafe fn from_window(pointer: NonNull<c_void>) -> Result<Self> {
        // SAFETY: 上层 unsafe 构造函数的契约保证指针为存活的 NSWindow；retain 在当前主线程执行。
        let window = unsafe { Retained::retain(pointer.cast::<NSWindow>().as_ptr()) }
            .ok_or_else(|| Error::InvalidWindow("could not retain NSWindow".into()))?;
        Ok(Self { window })
    }

    pub(super) fn apply(&self, options: &WindowOptions) -> Result<()> {
        if options.no_activate && !self.window.isKindOfClass(NSPanel::class()) {
            return Err(Error::unsupported(
                "persistent non-activation requires an NSPanel; use show(false) for a GPUI NSWindow",
            ));
        }
        let mut mask = self.window.styleMask();
        mask.set(NSWindowStyleMask::NonactivatingPanel, options.no_activate);
        self.window.setStyleMask(mask);
        self.window.setOpaque(!options.transparent);
        if options.transparent {
            self.window.setBackgroundColor(Some(&NSColor::clearColor()));
        } else {
            self.window
                .setBackgroundColor(Some(&NSColor::windowBackgroundColor()));
        }
        self.window.setAlphaValue(options.opacity as f64);
        self.window
            .setExcludedFromWindowsMenu(!options.show_in_taskbar);
        self.window.setHidesOnDeactivate(false);
        self.set_input_passthrough(options.input_passthrough)?;
        let managed_flags = Behavior::CanJoinAllSpaces
            | Behavior::MoveToActiveSpace
            | Behavior::Managed
            | Behavior::Transient
            | Behavior::Stationary
            | Behavior::ParticipatesInCycle
            | Behavior::IgnoresCycle
            | Behavior::FullScreenPrimary
            | Behavior::FullScreenAuxiliary
            | Behavior::FullScreenNone;
        let mut behavior = self.window.collectionBehavior();
        behavior.remove(managed_flags);
        behavior |= match options.space_behavior {
            SpaceBehavior::Default => Behavior::empty(),
            SpaceBehavior::Managed => {
                Behavior::Managed | Behavior::MoveToActiveSpace | Behavior::ParticipatesInCycle
            }
            SpaceBehavior::AllSpaces => {
                Behavior::CanJoinAllSpaces
                    | Behavior::Stationary
                    | Behavior::IgnoresCycle
                    | Behavior::FullScreenAuxiliary
            }
        };
        self.window.setCollectionBehavior(behavior);
        self.set_level(options.level)
    }

    pub(super) fn set_resizable(&self, resizable: bool) -> Result<()> {
        let mut mask = self.window.styleMask();
        mask.set(NSWindowStyleMask::Resizable, resizable);
        self.window.setStyleMask(mask);
        Ok(())
    }

    pub(super) fn set_size_constraints(&self, constraints: super::SizeConstraints) -> Result<()> {
        // Also enforce the main-thread contract at this native entry point.
        MainThread::new()?.check("set NSWindow content size constraints")?;
        let (width, height) = constraints.aspect_size();
        let aspect = NSSize::new(width, height);
        let (width, height) = constraints.minimum_size();
        let minimum = NSSize::new(width, height);
        // Avoid repeatedly changing AppKit state during snapshot reconciliation.
        if self.window.contentAspectRatio() != aspect {
            self.window.setContentAspectRatio(aspect);
        }
        if self.window.contentMinSize() != minimum {
            self.window.setContentMinSize(minimum);
        }
        Ok(())
    }

    pub(super) fn pointer_inside(&self) -> Result<bool> {
        let frame = self.window.frame();
        // `mouseLocation` is a class method without arguments that only reads
        // the current cursor location in screen coordinates. Screen points and
        // NSWindow.frame use the same bottom-left-origin space.
        let mouse = NSEvent::mouseLocation();
        Ok(mouse.x >= frame.origin.x
            && mouse.x < frame.origin.x + frame.size.width
            && mouse.y >= frame.origin.y
            && mouse.y < frame.origin.y + frame.size.height)
    }

    pub(super) fn set_opacity(&self, opacity: f32) -> Result<()> {
        let alpha = f64::from(opacity);
        if self.window.alphaValue() != alpha {
            self.window.setAlphaValue(alpha);
        }
        Ok(())
    }

    pub(super) fn set_input_passthrough(&self, enabled: bool) -> Result<()> {
        self.window.setIgnoresMouseEvents(enabled);
        if self.window.ignoresMouseEvents() != enabled {
            return Err(Error::native(
                "set NSWindow input passthrough",
                "AppKit did not retain the requested state",
            ));
        }
        Ok(())
    }

    pub(super) fn set_level(&self, level: WindowLevel) -> Result<()> {
        let native_level = match level {
            WindowLevel::Normal => kCGNormalWindowLevel,
            WindowLevel::Topmost => kCGFloatingWindowLevel,
            WindowLevel::Bottom => kCGNormalWindowLevel - 1,
            WindowLevel::Popup => kCGPopUpMenuWindowLevel,
        } as isize;
        self.window.setLevel(native_level);
        if level == WindowLevel::Bottom {
            self.window.orderBack(None);
        }
        if self.window.level() != native_level {
            return Err(Error::native(
                "set NSWindow level",
                "AppKit did not retain the requested level",
            ));
        }
        Ok(())
    }

    pub(super) fn show(&self, activate: bool) -> Result<()> {
        if activate {
            let thread = MainThread::new()?;
            activate_application(&thread)?;
            self.window.makeKeyAndOrderFront(None);
        } else {
            self.window.orderFrontRegardless();
        }
        if !self.window.isVisible() {
            return Err(Error::native("show NSWindow", "window is still hidden"));
        }
        Ok(())
    }

    pub(super) fn hide(&self) -> Result<()> {
        self.window.orderOut(None);
        if self.window.isVisible() {
            return Err(Error::native("hide NSWindow", "window is still visible"));
        }
        Ok(())
    }
}

pub(super) fn set_dock_icon_rgba(
    thread: &MainThread,
    icon: Option<(&[u8], u32, u32)>,
) -> Result<()> {
    let app = NSApplication::sharedApplication(thread.marker()?);
    ORIGINAL_APP_ICON.with(|original| {
        if original.borrow().is_none() {
            *original.borrow_mut() = Some(app.applicationIconImage());
        }
        let image = if let Some((pixels, width, height)) = icon {
            let expected = usize::try_from(width)
                .ok()
                .and_then(|width| usize::try_from(height).ok().and_then(|height| width.checked_mul(height)))
                .and_then(|pixels| pixels.checked_mul(4))
                .ok_or_else(|| Error::invalid("Dock icon", "dimensions overflow"))?;
            if pixels.len() != expected || width == 0 || height == 0 {
                return Err(Error::invalid("Dock icon", "RGBA pixel length does not match dimensions"));
            }
            let bitmap = unsafe {
                NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                    NSBitmapImageRep::alloc(),
                    std::ptr::null_mut(),
                    width as isize,
                    height as isize,
                    8,
                    4,
                    true,
                    false,
                    NSDeviceRGBColorSpace,
                    (width * 4) as isize,
                    32,
                )
            }
            .ok_or_else(|| Error::native("create Dock icon bitmap", "AppKit rejected bitmap"))?;
            let bitmap_data = bitmap.bitmapData();
            if bitmap_data.is_null() {
                return Err(Error::native("create Dock icon bitmap", "bitmap storage is null"));
            }
            // SAFETY: AppKit returned writable bitmap storage for width*height 4-byte pixels.
            unsafe { std::ptr::copy_nonoverlapping(pixels.as_ptr(), bitmap_data, expected) };
            let image = NSImage::initWithSize(
                NSImage::alloc(),
                NSSize::new(f64::from(width), f64::from(height)),
            );
            image.addRepresentation(&bitmap);
            image
        } else {
            original
                .borrow()
                .as_ref()
                .and_then(|image| image.clone())
                .ok_or_else(|| Error::native("restore Dock icon", "original app icon unavailable"))?
        };
        // SAFETY: The retained NSImage lives across the synchronous AppKit setter call on the main thread.
        unsafe { app.setApplicationIconImage(Some(&image)) };
        Ok(())
    })
}

pub(super) fn set_activation_policy(thread: &MainThread, policy: ActivationPolicy) -> Result<()> {
    let app = NSApplication::sharedApplication(thread.marker()?);
    let policy = match policy {
        ActivationPolicy::Regular => NSApplicationActivationPolicy::Regular,
        ActivationPolicy::Accessory => NSApplicationActivationPolicy::Accessory,
        ActivationPolicy::Prohibited => NSApplicationActivationPolicy::Prohibited,
    };
    if app.activationPolicy() == policy {
        return Ok(());
    }
    if !app.setActivationPolicy(policy) && app.activationPolicy() != policy {
        return Err(Error::native(
            "set application activation policy",
            "AppKit rejected activation policy",
        ));
    }
    Ok(())
}

#[allow(deprecated)]
pub(super) fn activate_application(thread: &MainThread) -> Result<()> {
    NSApplication::sharedApplication(thread.marker()?).activateIgnoringOtherApps(true);
    Ok(())
}
