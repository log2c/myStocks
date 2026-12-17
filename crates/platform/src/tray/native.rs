use super::*;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu},
};

static TRAY_EXISTS: AtomicBool = AtomicBool::new(false);
struct Lease;
impl Lease {
    fn acquire() -> Result<Self> {
        TRAY_EXISTS
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| {
                Error::native(
                    "create system tray",
                    "one process-wide tray is already active",
                )
            })?;
        Ok(Self)
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        TRAY_EXISTS.store(false, Ordering::Release);
    }
}

pub(super) struct Tray {
    icon: TrayIcon,
    actions: HashMap<MenuId, TrayAction>,
    events: mpsc::Receiver<MenuEvent>,
    toggle: MenuItem,
    labels: TrayLabels,
    warnings: Vec<String>,
    // lease 必须在原生托盘销毁后释放。
    _lease: Lease,
}

impl Tray {
    pub(super) fn new(options: TrayOptions) -> Result<Self> {
        let lease = Lease::acquire()?;
        let (icon, warnings) = load_icon(options.icon)?;
        let menu = Menu::new();
        let mut actions = HashMap::new();
        let mut item = |label: &str, action: TrayAction| {
            let result = MenuItem::new(label, true, None);
            actions.insert(result.id().clone(), action);
            result
        };
        let toggle = item(
            if options.window_visible {
                &options.labels.hide_window
            } else {
                &options.labels.show_window
            },
            TrayAction::ToggleWindow,
        );
        let privacy = item(&options.labels.toggle_privacy, TrayAction::TogglePrivacy);
        let breadth = item(
            &options.labels.market_breadth,
            TrayAction::ToggleMarketBreadth,
        );
        let settings = item(&options.labels.settings, TrayAction::Settings);
        let toggle_style = item(&options.labels.toggle_style, TrayAction::ToggleStyle);
        let reset = item(&options.labels.reset_position, TrayAction::ResetPosition);
        let reload = item(&options.labels.reload, TrayAction::Reload);
        let data = item(
            &options.labels.data_directory,
            TrayAction::OpenDataDirectory,
        );
        let logs = item(&options.labels.log_directory, TrayAction::OpenLogDirectory);
        let config = item(
            &options.labels.config_directory,
            TrayAction::OpenConfigDirectory,
        );
        let quit = item(&options.labels.quit, TrayAction::Quit);
        let quit_id = quit.id().clone();
        let (event_tx, event_rx) = mpsc::channel();
        let event_tx = Arc::new(Mutex::new(event_tx));
        MenuEvent::set_event_handler(Some(Arc::new({
            let event_tx = event_tx.clone();
            move |event| {
                let is_quit = event.id == quit_id;
                if let Ok(sender) = event_tx.lock() {
                    let _ = sender.send(event);
                }
                if is_quit {
                    // The tray can be the only live UI surface. If the GPUI
                    // poll loop is parked or blocked, still honor the highest
                    // priority quit request instead of leaving a stuck process.
                    std::thread::spawn(|| {
                        std::thread::sleep(Duration::from_secs(2));
                        std::process::exit(0);
                    });
                }
            }
        })));
        let settings_menu = Submenu::new(&options.labels.settings_group, true);
        settings_menu
            .append_items(&[&settings, &toggle_style, &reset, &reload])
            .map_err(|e| Error::native("build tray settings menu", e))?;
        let other = Submenu::new(&options.labels.other, true);
        other
            .append_items(&[&data, &logs, &config])
            .map_err(|e| Error::native("build tray directories menu", e))?;
        menu.append_items(&[
            &toggle,
            &privacy,
            &breadth,
            &PredefinedMenuItem::separator(),
            &settings_menu,
            &other,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .map_err(|e| Error::native("build tray menu", e))?;
        let mut builder = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip(&options.tooltip)
            .with_menu_on_left_click(true)
            .with_menu_on_right_click(true);
        #[cfg(windows)]
        {
            builder = builder.with_guid(crate::system::windows::TRAY_GUID);
        }
        #[cfg(target_os = "macos")]
        {
            builder = if options.icon_as_template {
                builder.with_icon_templated(icon)
            } else {
                builder.with_icon(icon)
            };
        }
        #[cfg(windows)]
        {
            builder = builder.with_icon(icon);
        }
        let icon = builder
            .build()
            .map_err(|e| Error::native("create system tray", e))?;
        Ok(Self {
            icon,
            actions,
            events: event_rx,
            toggle,
            labels: options.labels,
            warnings,
            _lease: lease,
        })
    }

    pub(super) fn try_recv(&mut self) -> Option<TrayEvent> {
        while let Ok(event) = self.events.try_recv() {
            if let Some(action) = self.actions.get(&event.id) {
                return Some(TrayEvent::Action(*action));
            }
        }
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            if event.id() != self.icon.id() {
                continue;
            }
            match event {
                TrayIconEvent::Click {
                    button,
                    position,
                    button_state: MouseButtonState::Up,
                    ..
                } => {
                    return Some(TrayEvent::Click {
                        button: mouse_button(button),
                        position: (position.x, position.y),
                    });
                }
                TrayIconEvent::DoubleClick {
                    button, position, ..
                } => {
                    return Some(TrayEvent::DoubleClick {
                        button: mouse_button(button),
                        position: (position.x, position.y),
                    });
                }
                _ => {}
            }
        }
        None
    }

    pub(super) fn set_window_visible(&mut self, visible: bool) {
        self.toggle.set_text(if visible {
            &self.labels.hide_window
        } else {
            &self.labels.show_window
        });
    }
    pub(super) fn set_tooltip(&self, tooltip: &str) -> Result<()> {
        self.icon
            .set_tooltip(if tooltip.is_empty() {
                None
            } else {
                Some(tooltip)
            })
            .map_err(|e| Error::native("set tray tooltip", e))
    }
    pub(super) fn set_icon(&mut self, source: TrayIconSource, as_template: bool) -> Result<()> {
        let (icon, warnings) = load_icon(source)?;
        #[cfg(target_os = "macos")]
        let result = if as_template {
            self.icon.set_icon_templated(Some(icon))
        } else {
            self.icon.set_icon(Some(icon))
        };
        #[cfg(windows)]
        let result = {
            let _ = as_template; // 模板图标是 macOS 专属呈现选项，Windows 使用原始 RGBA 图标。
            self.icon.set_icon(Some(icon))
        };
        result.map_err(|e| Error::native("set tray icon", e))?;
        self.warnings.extend(warnings);
        Ok(())
    }
    pub(super) fn set_visible(&self, visible: bool) -> Result<()> {
        self.icon
            .set_visible(visible)
            .map_err(|e| Error::native("set tray visibility", e))
    }
    pub(super) fn warnings(&self) -> &[String] {
        &self.warnings
    }
    #[cfg(windows)]
    pub(super) fn notify(
        &self,
        notification: &crate::system::Notification,
    ) -> Result<crate::system::NotificationTicket> {
        crate::system::windows::notify_tray(self.icon.window_handle(), notification)
    }
}

fn mouse_button(button: MouseButton) -> TrayMouseButton {
    match button {
        MouseButton::Left => TrayMouseButton::Left,
        MouseButton::Right => TrayMouseButton::Right,
        MouseButton::Middle => TrayMouseButton::Middle,
    }
}
fn load_icon(source: TrayIconSource) -> Result<(Icon, Vec<String>)> {
    let mut warnings = Vec::new();
    let (pixels, width, height) = match source {
        TrayIconSource::Default => default_icon_rgba(),
        TrayIconSource::Rgba {
            pixels,
            width,
            height,
        } => {
            let expected = (width as usize)
                .checked_mul(height as usize)
                .and_then(|n| n.checked_mul(4));
            if width == 0
                || height == 0
                || expected != Some(pixels.len())
                || width > 4096
                || height > 4096
            {
                return Err(Error::invalid(
                    "tray icon",
                    "invalid RGBA dimensions or pixel count",
                ));
            }
            (pixels, width, height)
        }
        TrayIconSource::File(path) => decode_icon(&path)?,
        TrayIconSource::Resources(path) => {
            let selected = ["tray.png", "icon.png", "icon.ico"]
                .into_iter()
                .map(|name| path.join(name))
                .find(|p| p.is_file());
            if let Some(selected) = selected {
                decode_icon(&selected)?
            } else {
                warnings.push(format!(
                    "no tray.png, icon.png or icon.ico in {}; using embedded icon",
                    path.display()
                ));
                default_icon_rgba()
            }
        }
    };
    let icon = Icon::from_rgba(pixels, width, height)
        .map_err(|e| Error::native("create native tray icon", e))?;
    Ok((icon, warnings))
}
fn decode_icon(path: &std::path::Path) -> Result<(Vec<u8>, u32, u32)> {
    let mut reader = image::ImageReader::open(path)
        .map_err(|e| Error::io("open tray icon", e))?
        .with_guessed_format()
        .map_err(|e| Error::io("detect tray icon format", e))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|e| Error::native("decode tray icon", e))?
        .to_rgba8();
    let (width, height) = image.dimensions();
    Ok((image.into_raw(), width, height))
}
