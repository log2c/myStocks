//! Main-thread window coordinator. Polling uses GPUI timers, never a Tokio block.
use crate::{AppView, components::send};
use gpui_kit::{
    component::{Theme, ThemeMode},
    *,
};
use mystocks_application::ui::WindowKind;
use mystocks_application::ui::*;
use mystocks_domain::{
    CHART_WINDOW_DEFAULT_SIZE, CHART_WINDOW_MIN_SIZE, CHART_WINDOW_RATIO, HOVER_CHART_SIZE,
    normalize_chart_window_size,
};
use mystocks_platform::{
    hotkey::{HotkeyAction, HotkeyBinding, HotkeyManager, HotkeyState},
    modifiers::{self, Modifier},
    raw_window_handle::HasWindowHandle,
    threading::MainThread,
    tray::{Tray, TrayAction, TrayEvent, TrayMouseButton, TrayOptions},
    window::{self as native, NativeWindow},
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

mod privacy;
use privacy::PrivacyState;

const SETTINGS_DEFAULT_SIZE: (f32, f32) = (840., 595.);
const SETTINGS_MIN_SIZE: (f32, f32) = (816., 578.);
const SETTINGS_RATIO: (f32, f32) = (24., 17.);
const CONSTITUENTS_DEFAULT_SIZE: (f32, f32) = (608., 560.);
const MARKET_DEFAULT_SIZE: (f32, f32) = (760., 632.);
/// 大盘最小尺寸为默认尺寸的 1.2 倍。
const MARKET_MIN_SIZE: (f32, f32) = (MARKET_DEFAULT_SIZE.0 * 1.2, MARKET_DEFAULT_SIZE.1 * 1.2);
const MARKET_RATIO: (f32, f32) = MARKET_DEFAULT_SIZE;

const KINDS: [WindowKind; 8] = [
    WindowKind::Floating,
    WindowKind::Market,
    WindowKind::Settings,
    WindowKind::Chart,
    WindowKind::HoverChart,
    WindowKind::Constituents,
    WindowKind::Update,
    WindowKind::Terminal,
];

struct RuntimeGlobal {
    _runtime: Entity<UiRuntime>,
    privacy_masked: Rc<Cell<bool>>,
}
impl Global for RuntimeGlobal {}

/// Shared directly rather than borrowing UiRuntime, which may be updating a view.
/// View timers and geometry/input callbacks must pause while natively hidden.
pub(crate) fn privacy_masked(cx: &App) -> bool {
    cx.try_global::<RuntimeGlobal>()
        .is_some_and(|runtime| runtime.privacy_masked.get())
}

struct Slot {
    kind: WindowKind,
    handle: Option<AnyWindowHandle>,
    view: Option<WeakEntity<AppView>>,
    opening: bool,
    opening_cancelled: bool,
    retry_after: Instant,
}

pub(crate) struct UiRuntime {
    bridge: UiBridge,
    snapshot: Arc<AppSnapshot>,
    slots: Vec<Slot>,
    thread: Option<MainThread>,
    tray: Option<Tray>,
    hotkeys: Option<HotkeyManager>,
    bindings_signature: String,
    tray_icon_signature: String,
    regular: bool,
    privacy: PrivacyState,
}

pub(crate) fn launch(bridge: UiBridge, cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    let runtime = cx.new(|cx| UiRuntime::new(bridge, cx));
    let privacy_masked = runtime.read(cx).privacy.effectively_masked.clone();
    cx.set_global(RuntimeGlobal {
        _runtime: runtime,
        privacy_masked,
    });
}

impl UiRuntime {
    fn new(mut bridge: UiBridge, cx: &mut Context<Self>) -> Self {
        let snapshot = bridge.take_snapshot();
        let thread = MainThread::new()
            .map_err(|error| tracing::warn!(%error, "native UI unavailable"))
            .ok();
        let tray = thread.as_ref().and_then(|thread| {
            Tray::new(
                thread,
                TrayOptions {
                    icon: tray_source(""),
                    window_visible: snapshot.visibility.floating,
                    ..Default::default()
                },
            )
            .map_err(|error| tracing::error!(%error, "tray initialization failed"))
            .ok()
        });
        let hotkeys = thread.as_ref().and_then(|thread| {
            HotkeyManager::new(thread)
                .map_err(|error| tracing::warn!(%error, "global hotkeys unavailable"))
                .ok()
        });
        let mut state = Self {
            bridge,
            snapshot,
            thread,
            tray,
            hotkeys,
            bindings_signature: String::new(),
            tray_icon_signature: String::new(),
            regular: false,
            privacy: PrivacyState::default(),
            slots: KINDS
                .into_iter()
                .map(|kind| Slot {
                    kind,
                    handle: None,
                    view: None,
                    opening: false,
                    opening_cancelled: false,
                    retry_after: Instant::now(),
                })
                .collect(),
        };
        state.reconcile(cx);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let running = this.update(cx, |this, cx| this.tick(cx))?;
                if !running {
                    break;
                }
            }
            Ok::<_, anyhow::Error>(())
        })
        .detach_and_log_err(cx);
        state
    }

    // An asynchronous open can finish after a reset reached the bridge.
    fn refresh_snapshot(&mut self, cx: &mut Context<Self>) -> bool {
        if self.bridge.has_changed() {
            let previous_reset = self.snapshot.position_reset_revision;
            let previous_hover_source = self.snapshot.hover_chart_source;
            self.snapshot = self.bridge.take_snapshot();
            if previous_hover_source != self.snapshot.hover_chart_source
                && let Some(slot) = self
                    .slots
                    .iter_mut()
                    .find(|slot| slot.kind == WindowKind::HoverChart)
            {
                if let Some(handle) = slot.handle.take() {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                }
                slot.view = None;
            }
            if self.snapshot.position_reset_revision != previous_reset {
                for slot in &mut self.slots {
                    if matches!(slot.kind, WindowKind::Floating | WindowKind::Market) {
                        if let Some(handle) = slot.handle.take() {
                            let _ = handle.update(cx, |_, window, _| window.remove_window());
                        }
                        slot.view = None;
                    }
                }
            }
            if self.snapshot.quit {
                cx.quit();
                return false;
            }
            self.update_tray();
            self.reconcile(cx);
        }
        true
    }

    fn update_tray(&mut self) {
        if let Some(tray) = self.tray.as_mut() {
            if let Err(error) = tray
                .set_window_visible(!self.privacy.masked.get() && self.snapshot.visibility.floating)
            {
                tracing::warn!(%error, "tray label update failed");
            }
            let tooltip = tray_tooltip(&self.snapshot, self.privacy.masked.get());
            if let Err(error) = tray.set_tooltip(&tooltip) {
                tracing::warn!(%error, "tray tooltip update failed");
            }
        }
    }

    fn set_privacy_masked(&mut self, masked: bool, cx: &mut Context<Self>) {
        let eligible = std::array::from_fn(|index| {
            let slot = &self.slots[index];
            visible(&self.snapshot, slot.kind) && (slot.handle.is_some() || slot.opening)
        });
        if !self.privacy.set_masked(masked, eligible) {
            return;
        }
        self.update_tray();
        for (index, slot) in self.slots.iter().enumerate() {
            let Some(handle) = slot.handle else {
                continue;
            };
            let wanted = visible(&self.snapshot, slot.kind);
            if masked || self.privacy.restores(index, wanted, true) {
                let thread = self.thread.as_ref();
                let _ = handle.update(cx, |_, window, _| {
                    set_native_visibility(window, slot.kind, !masked, false, thread);
                });
            }
        }
        self.reconcile_with_activation(cx, false);
    }

    fn set_peek_held(&mut self, held: bool, cx: &mut Context<Self>) {
        if !self.privacy.set_peek(held) {
            return;
        }
        for (index, slot) in self.slots.iter().enumerate() {
            if !self.privacy.restores_masked(
                index,
                visible(&self.snapshot, slot.kind),
                slot.handle.is_some(),
            ) {
                continue;
            }
            if let Some(handle) = slot.handle {
                let thread = self.thread.as_ref();
                let show = held && self.privacy.peek_reveals(index, true, true);
                let _ = handle.update(cx, |_, window, _| {
                    set_native_visibility(window, slot.kind, show, false, thread);
                });
            }
        }
    }

    fn toggle_privacy(&mut self, cx: &mut Context<Self>) {
        self.set_privacy_masked(!self.privacy.masked.get(), cx);
    }

    fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.refresh_snapshot(cx) {
            return false;
        }
        self.poll_native(cx);
        if self.privacy.peek_held()
            && matches!(
                modifiers::shortcut_modifiers_pressed(peek_shortcut(&self.snapshot)),
                Ok(false)
            )
        {
            self.set_peek_held(false, cx);
        }
        self.apply_passthrough(cx);
        self.close_market_preview_outside(cx);
        // Retrying only failed openings avoids a single transient native error losing a window.
        if !self.privacy.masked.get()
            && self.slots.iter().any(|slot| {
                slot.handle.is_none()
                    && !slot.opening
                    && visible(&self.snapshot, slot.kind)
                    && Instant::now() >= slot.retry_after
            })
        {
            self.reconcile(cx);
        }
        true
    }

    fn poll_native(&mut self, cx: &mut Context<Self>) {
        let events = self.tray.as_mut().map(Tray::drain).unwrap_or_default();
        for event in events {
            let command = match event {
                TrayEvent::Action(action) => Some(match action {
                    TrayAction::TogglePrivacy => {
                        self.toggle_privacy(cx);
                        continue;
                    }
                    TrayAction::ToggleWindow => UiCommand::ToggleWindow(WindowKind::Floating),
                    TrayAction::ToggleMarketBreadth => UiCommand::ToggleWindow(WindowKind::Market),
                    TrayAction::ToggleStyle => toggle_style_command(&self.snapshot),
                    TrayAction::Settings => UiCommand::SetWindowVisible {
                        window: WindowKind::Settings,
                        visible: true,
                    },
                    TrayAction::Reload => UiCommand::Reload,
                    TrayAction::ResetPosition => UiCommand::ResetPosition,
                    TrayAction::OpenDataDirectory => UiCommand::OpenDirectory("data".into()),
                    TrayAction::OpenLogDirectory => UiCommand::OpenDirectory("log".into()),
                    TrayAction::OpenConfigDirectory => UiCommand::OpenDirectory("config".into()),
                    // Quit is user intent with the highest priority. Do not wait
                    // for another snapshot round-trip; the application task still
                    // receives the command for ordered shutdown.
                    TrayAction::Quit => UiCommand::Quit,
                }),
                TrayEvent::Click {
                    button: TrayMouseButton::Left,
                    ..
                } => Some(UiCommand::ToggleWindow(WindowKind::Floating)),
                _ => None,
            };
            if let Some(command) = command {
                let quit = matches!(command, UiCommand::Quit);
                self.send_explicit_command(command, cx);
                if quit {
                    cx.quit();
                    return;
                }
            }
        }
        for event in self
            .hotkeys
            .as_mut()
            .map(HotkeyManager::drain)
            .unwrap_or_default()
        {
            match event.action {
                HotkeyAction::PeekPrivacy => match event.state {
                    HotkeyState::Pressed if self.privacy.masked.get() => {
                        self.set_peek_held(true, cx)
                    }
                    HotkeyState::Released => self.set_peek_held(false, cx),
                    _ => {}
                },
                action => {
                    if event.state != HotkeyState::Pressed {
                        continue;
                    }
                    match action {
                        HotkeyAction::TogglePrivacy => self.toggle_privacy(cx),
                        HotkeyAction::ToggleWindow => self.send_explicit_command(
                            UiCommand::ToggleWindow(WindowKind::Floating),
                            cx,
                        ),
                        HotkeyAction::ToggleMarketBreadth => self
                            .send_explicit_command(UiCommand::ToggleWindow(WindowKind::Market), cx),
                        HotkeyAction::SwitchGroup(index) => {
                            let group = if index == 0 {
                                self.snapshot.groups.iter().find(|g| g.is_all)
                            } else {
                                self.snapshot
                                    .groups
                                    .iter()
                                    .filter(|g| !g.is_all)
                                    .nth(index - 1)
                            };
                            if let Some(group) = group {
                                send(&self.bridge, UiCommand::SelectGroup(group.name.clone()));
                            }
                        }
                        HotkeyAction::PeekPrivacy => unreachable!(),
                    }
                }
            }
        }
    }

    fn send_explicit_command(&mut self, command: UiCommand, cx: &mut Context<Self>) {
        let command = if self.privacy.masked.get() {
            match command {
                UiCommand::ToggleWindow(window) => {
                    self.set_privacy_masked(false, cx);
                    UiCommand::SetWindowVisible {
                        window,
                        visible: true,
                    }
                }
                UiCommand::SetWindowVisible { visible: true, .. } => {
                    self.set_privacy_masked(false, cx);
                    command
                }
                _ => command,
            }
        } else {
            command
        };
        send(&self.bridge, command);
    }

    fn reconcile(&mut self, cx: &mut Context<Self>) {
        self.reconcile_with_activation(cx, true);
    }

    fn reconcile_with_activation(&mut self, cx: &mut Context<Self>, activate_new: bool) {
        self.register_hotkeys();
        let icon = self
            .snapshot
            .committed_settings
            .iter()
            .flat_map(|section| &section.fields)
            .find(|field| field.key == "appearance.tray_icon_path")
            .and_then(|field| field.value.as_str())
            .unwrap_or_default()
            .to_string();
        let icon_signature = tray_icon_signature(&self.snapshot, &icon);
        if icon_signature != self.tray_icon_signature {
            self.tray_icon_signature = icon_signature;
            if let Some(tray) = self.tray.as_mut() {
                let terminal = selected_style(&self.snapshot) == "terminal";
                let source = if terminal {
                    let (pixels, width, height) = mystocks_platform::tray::terminal_icon_rgba();
                    mystocks_platform::tray::TrayIconSource::Rgba {
                        pixels,
                        width,
                        height,
                    }
                } else {
                    tray_source(&icon)
                };
                if let Err(error) = tray.set_icon(
                    source,
                    cfg!(target_os = "macos") && !terminal && icon.is_empty(),
                ) {
                    tracing::warn!(%error, "tray icon update failed");
                }
            }
            #[cfg(target_os = "macos")]
            if let Some(thread) = &self.thread {
                let dock_icon = (selected_style(&self.snapshot) == "terminal")
                    .then(mystocks_platform::tray::terminal_icon_rgba);
                if let Err(error) = native::set_dock_icon_rgba(
                    thread,
                    dock_icon
                        .as_ref()
                        .map(|(pixels, width, height)| (pixels.as_slice(), *width, *height)),
                ) {
                    tracing::warn!(%error, "Dock icon update failed");
                }
            }
        }
        let terminal_style = selected_style(&self.snapshot) == "terminal";
        let regular = terminal_style
            || self.snapshot.visibility.market
            || self.snapshot.visibility.settings
            || self.snapshot.visibility.chart
            || self.snapshot.visibility.constituents
            || self.snapshot.visibility.update;
        if regular != self.regular {
            self.regular = regular;
            #[cfg(target_os = "macos")]
            if let Some(thread) = &self.thread
                && let Err(error) = native::set_activation_policy(
                    thread,
                    if regular {
                        native::ActivationPolicy::Regular
                    } else {
                        native::ActivationPolicy::Accessory
                    },
                )
            {
                tracing::warn!(%error, "application activation policy failed");
            }
        }
        for index in 0..self.slots.len() {
            let kind = self.slots[index].kind;
            let wanted = visible(&self.snapshot, kind);
            if !wanted {
                if self.slots[index].opening {
                    self.slots[index].opening_cancelled = true;
                }
                if let Some(handle) = self.slots[index].handle.take() {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                }
                self.slots[index].view = None;
                self.privacy.forget(index);
                continue;
            }
            if let Some(view) = self.slots[index]
                .view
                .as_ref()
                .and_then(WeakEntity::upgrade)
            {
                let snapshot = self.snapshot.clone();
                let reading = view.update(cx, |view, cx| {
                    view.set_snapshot(snapshot, cx);
                    view.reading
                });
                if !self.privacy.effectively_masked.get()
                    && let Some(handle) = self.slots[index].handle
                {
                    let thread = self.thread.clone();
                    let snapshot = self.snapshot.clone();
                    let _ = handle.update(cx, |_, window, _| {
                        apply_native(window, kind, &snapshot, reading, thread.as_ref())
                    });
                }
            } else if !self.privacy.masked.get()
                && !self.slots[index].opening
                && Instant::now() >= self.slots[index].retry_after
            {
                self.open(index, activate_new, cx);
            }
        }
    }

    fn open(&mut self, index: usize, activate_new: bool, cx: &mut Context<Self>) {
        let kind = self.slots[index].kind;
        self.slots[index].opening = true;
        self.slots[index].opening_cancelled = false;
        let opening_privacy_generation = self.privacy.generation;
        let snapshot = self.snapshot.clone();
        let opening_revision = snapshot.position_reset_revision;
        let opening_hover_source = snapshot.hover_chart_source;
        let bridge = self.bridge.clone();
        let hover_anchor = if kind == WindowKind::HoverChart {
            self.slots
                .iter()
                .find(|slot| {
                    slot.kind == snapshot.hover_chart_source.unwrap_or(WindowKind::Floating)
                })
                .and_then(|slot| slot.handle)
                .and_then(|handle| {
                    handle
                        .update(cx, |_, window, cx| {
                            window
                                .display(cx)
                                .map(|display| (window.bounds(), display.id()))
                        })
                        .ok()
                        .flatten()
                })
        } else {
            None
        };
        let options = options(kind, &snapshot, hover_anchor, cx);
        let initial_bounds = options.window_bounds.map(|bounds| bounds.get_bounds());
        let initial_display = options.display_id;
        let pending = gpui_kit::open_window(options, cx, move |window, cx| {
            // Never show/apply here: GPUI construction can complete after a
            // privacy toggle. AppKit's bottom-level apply can order a window in.
            // The runtime accepts the result and reads the current mask first.
            let view = cx.new(|cx| AppView::new(kind, bridge, snapshot, window, cx));
            bind_window_close(&view, window, cx);
            view
        });
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            this.update(cx, |this, cx| {
                // Keep opening set while refreshing so reconcile cannot launch
                // another opening for this slot before this result is settled.
                let running = this.refresh_snapshot(cx);
                this.slots[index].opening = false;
                match result {
                    Ok((handle, view)) => {
                        let stale_geometry = (matches!(kind, WindowKind::Floating | WindowKind::Market)
                            && opening_revision != this.snapshot.position_reset_revision)
                            || (kind == WindowKind::HoverChart
                                && opening_hover_source != this.snapshot.hover_chart_source);
                        if running && visible(&this.snapshot, kind) && !stale_geometry
                            && !this.slots[index].opening_cancelled
                        {
                            if let Err(error) = handle.update(cx, |_, window, cx| {
                                configure_root_background(kind, window, cx);
                            }) {
                                tracing::warn!(?kind, %error, "window root background setup failed");
                            }
                            view.update(cx, |view, cx| {
                                view.set_snapshot(this.snapshot.clone(), cx)
                            });
                            this.slots[index].handle = Some(handle);
                            this.slots[index].view = Some(view.downgrade());
                            let allowed_during_peek = this.privacy.peek_reveals(index, true, true);
                            if !this.privacy.masked.get() || allowed_during_peek {
                                let activate = this.privacy.can_activate_opening(
                                    opening_privacy_generation,
                                    activate_new && !matches!(kind, WindowKind::Floating | WindowKind::HoverChart),
                                );
                                let thread = this.thread.as_ref();
                                let reading = view.read(cx).reading;
                                let _ = handle.update(cx, |_, window, cx| {
                                    apply_native(window, kind, &this.snapshot, reading, thread);
                                    apply_initial_placement(
                                        window,
                                        initial_display,
                                        initial_bounds,
                                        thread,
                                    );
                                    window.bounds_changed(cx);
                                    set_native_visibility(window, kind, true, activate, thread);
                                });
                            }
                        } else {
                            let _ = handle.update(cx, |_, window, _| window.remove_window());
                            if running && stale_geometry {
                                // GPUI 0.3.16 exposes resize, but no move/bounds
                                // setter. Reopen from latest options; Explicit
                                // quit mode keeps the tray app alive in the gap.
                                this.reconcile(cx);
                            }
                        }
                    }
                    Err(error) => {
                        tracing::error!(?kind, %error, "window could not be opened");
                        this.slots[index].retry_after = Instant::now() + Duration::from_secs(3);
                    }
                }
            })?;
            Ok::<_, anyhow::Error>(())
        })
        .detach_and_log_err(cx);
    }

    fn register_hotkeys(&mut self) {
        let value = |key: &str| {
            self.snapshot
                .committed_settings
                .iter()
                .flat_map(|s| &s.fields)
                .find(|f| f.key == key)
                .and_then(|f| f.value.as_str())
                .unwrap_or_default()
                .to_owned()
        };
        let toggle = value("interaction.hotkey");
        let market = value("interaction.market_breadth_hotkey");
        let prefix = value("interaction.group_switch_hotkey_prefix");
        let privacy = privacy_shortcut(&self.snapshot).to_owned();
        let peek = peek_shortcut(&self.snapshot).to_owned();
        let all_position = self
            .snapshot
            .groups
            .iter()
            .position(|g| g.is_all)
            .unwrap_or(0);
        let signature = format!(
            "{toggle:?}|{market:?}|{prefix:?}|{privacy:?}|{peek:?}|{}|{all_position}",
            self.snapshot.groups.len()
        );
        if signature == self.bindings_signature {
            return;
        }
        self.bindings_signature = signature;
        if let Some(hotkeys) = self.hotkeys.as_mut() {
            for failure in hotkeys.unregister_all() {
                tracing::warn!(?failure, "hotkey removal failed");
            }
            // Privacy wins a conflicting user binding: another toggle must not
            // reveal a surface on the same key press that masks all windows.
            let mut statuses = Vec::new();
            if !privacy.is_empty() {
                statuses.push(
                    hotkeys.register(HotkeyBinding::new(&privacy, HotkeyAction::TogglePrivacy)),
                );
            }
            if !peek.is_empty() {
                statuses
                    .push(hotkeys.register(HotkeyBinding::new(&peek, HotkeyAction::PeekPrivacy)));
            }
            statuses.extend(hotkeys.register_application(&toggle, &market));
            statuses.extend(hotkeys.register_groups(
                &prefix,
                self.snapshot.groups.iter().filter(|g| !g.is_all).count(),
                all_position,
            ));
            for status in statuses {
                if let Some(error) = status.error {
                    tracing::warn!(%error, shortcut = %status.binding.shortcut, "hotkey registration failed");
                }
            }
        }
    }

    fn close_market_preview_outside(&self, cx: &mut Context<Self>) {
        if self.privacy.effectively_masked.get() {
            return;
        }
        let Some(thread) = &self.thread else {
            return;
        };
        let Some(slot) = self
            .slots
            .iter()
            .find(|slot| slot.kind == WindowKind::Market)
        else {
            return;
        };
        let Some(view) = slot.view.as_ref().and_then(WeakEntity::upgrade) else {
            return;
        };
        if view.read(cx).hover_code.is_none() {
            return;
        }
        let Some(handle) = slot.handle else {
            return;
        };
        let inside = handle
            .update(cx, |_, window, _| {
                let raw = HasWindowHandle::window_handle(window).ok()?;
                NativeWindow::from_handle(raw, thread)
                    .ok()?
                    .pointer_inside()
                    .ok()
            })
            .ok()
            .flatten();
        if inside == Some(false) {
            view.update(cx, |view, cx| {
                view.close_preview();
                cx.notify();
            });
        }
    }

    fn apply_passthrough(&self, cx: &mut Context<Self>) {
        if self.privacy.effectively_masked.get() {
            return;
        }
        let Some(thread) = &self.thread else {
            return;
        };
        let Some(handle) = self
            .slots
            .iter()
            .find(|s| s.kind == WindowKind::Floating)
            .and_then(|s| s.handle)
        else {
            return;
        };
        let style = &self.snapshot.floating_style;
        let activation = style
            .activation_key
            .parse::<Modifier>()
            .unwrap_or(Modifier::Control);
        let state = modifiers::physical_state().unwrap_or_default();
        let Some(view) = self
            .slots
            .iter()
            .find(|s| s.kind == WindowKind::Floating)
            .and_then(|s| s.view.as_ref())
            .and_then(WeakEntity::upgrade)
        else {
            return;
        };
        let dragging = view.read(cx).dragging;
        let passthrough =
            modifiers::should_passthrough(style.mouse_passthrough, activation, state, dragging);
        let passthrough = handle
            .update(cx, |_, window, _| {
                let raw = HasWindowHandle::window_handle(window).ok()?;
                let native = NativeWindow::from_handle(raw, thread).ok()?;
                // Cached `window.mouse_position()` stops updating once the
                // pointer leaves, so containment must come from the live OS
                // cursor. Fall back to the cached value only on native errors.
                let inside = native.pointer_inside().unwrap_or_else(|_| {
                    let mouse = window.mouse_position();
                    let size = window.bounds().size;
                    mouse.x >= px(0.)
                        && mouse.y >= px(0.)
                        && mouse.x <= size.width
                        && mouse.y <= size.height
                });
                let enabled = passthrough || (style.mouse_passthrough && !inside && !dragging);
                if let Err(error) = native.set_input_passthrough(enabled) {
                    tracing::debug!(%error, "passthrough unavailable");
                    return None;
                }
                Some((enabled, inside))
            })
            .ok()
            .flatten()
            // On failure keep the window interactive and assume the pointer is
            // inside, so a transient native error never drops reading state.
            .unwrap_or((passthrough, true));
        // Entity updates happen outside the native-window closure: no re-entry
        // through render/native.apply, and no second physical-key poll.
        let reading = view.update(cx, |view, cx| {
            let previous = view.reading;
            view.floating_passthrough = passthrough.0;
            // A fast exit can miss `on_hover(false)` entirely (layered windows,
            // pointer jumps, alt-tab). Poll containment so reading always
            // restores and a hover preview always closes once the pointer leaves.
            let left = crate::floating::floating_pointer_left(
                view.floating_hovered,
                view.snapshot.visibility.floating,
                view.dragging,
                view.press.is_some(),
                passthrough.1,
            );
            // Native `on_hover(true)` can be missed for transparent/layered windows.
            // The 50ms live-cursor poll also repairs enter state so the reading dwell
            // timer starts reliably even without a GPUI hover transition.
            let entered = crate::floating::floating_pointer_entered(
                view.snapshot.visibility.floating,
                view.dragging,
                view.press.is_some(),
                passthrough.0,
                passthrough.1,
            ) && !view.floating_hovered;
            if left {
                view.set_floating_hovered(false);
                view.close_preview();
            } else if entered {
                view.set_floating_hovered(true);
            } else {
                view.reading_tick();
            }
            if previous != view.reading || left || entered {
                cx.notify();
            }
            view.reading
        });
        let _ = handle.update(cx, |_, window, _| {
            sync_floating_opacity(window, style, reading);
        });
    }
}

/// Override the existing Base Root after gpui-kit has installed its plugins.
/// Instance styles win over the component plugin's opaque theme background.
pub(crate) fn configure_root_background(kind: WindowKind, window: &mut Window, cx: &mut App) {
    if matches!(
        kind,
        WindowKind::Floating | WindowKind::Chart | WindowKind::HoverChart
    ) {
        gpui_kit::base::Root::update(window, cx, |root, _, cx| {
            root.style().background = Some(transparent_black().into());
            cx.notify();
        });
    }
}

pub(crate) fn bind_window_close(view: &Entity<AppView>, window: &mut Window, cx: &mut App) {
    let view = view.downgrade();
    window.on_window_should_close(cx, move |_, cx| {
        let _ = view.update(cx, |view, cx| view.request_close(cx));
        // Application visibility owns removal after the ordered input/close commands.
        false
    });
}

fn privacy_shortcut(snapshot: &AppSnapshot) -> &str {
    privacy::shortcut(
        snapshot
            .committed_settings
            .iter()
            .flat_map(|section| &section.fields)
            .find(|field| field.key == "interaction.privacy_hotkey")
            .and_then(|field| field.value.as_str()),
    )
}

fn peek_shortcut(snapshot: &AppSnapshot) -> &str {
    privacy::peek_shortcut(
        snapshot
            .committed_settings
            .iter()
            .flat_map(|section| &section.fields)
            .find(|field| field.key == "interaction.peek_hotkey")
            .and_then(|field| field.value.as_str()),
    )
}

fn tray_tooltip(snapshot: &AppSnapshot, masked: bool) -> String {
    let enabled = snapshot
        .committed_settings
        .iter()
        .flat_map(|section| &section.fields)
        .find(|field| field.key == "appearance.tray_tooltip_enabled")
        .and_then(|field| field.value.as_bool())
        .unwrap_or(false);
    if masked || !enabled {
        return "myStocks".into();
    }
    let tooltip = snapshot
        .rows
        .iter()
        .take(16)
        .map(|row| {
            let cells = row
                .cells
                .iter()
                .skip(2)
                .take(2)
                .map(|cell| cell.text.as_str())
                .collect::<Vec<_>>()
                .join("  ");
            format!("{} {}  {}", row.code, row.name, cells)
        })
        .collect::<Vec<_>>()
        .join("\n");
    if tooltip.is_empty() {
        "myStocks · 等待行情".into()
    } else {
        tooltip
    }
}

fn tray_source(value: &str) -> mystocks_platform::tray::TrayIconSource {
    use mystocks_platform::tray::TrayIconSource;
    let filename = value.rsplit('/').next().unwrap_or_default();
    let executable = std::env::current_exe().ok();
    let bundled = executable
        .as_ref()
        .and_then(|path| path.parent())
        .map(|directory| {
            if cfg!(target_os = "macos") {
                directory.join("../Resources")
            } else {
                directory.to_path_buf()
            }
        });
    if value.is_empty() {
        if let Some(resources) = bundled
            && resources.join("icon-runtime.png").exists()
        {
            return TrayIconSource::File(resources.join("icon-runtime.png"));
        }
        return TrayIconSource::File(
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/icons/icon-runtime.png"),
        );
    }
    if value.starts_with(":/") {
        if let Some(resources) = bundled
            && resources.join("tray").join(filename).exists()
        {
            return TrayIconSource::File(resources.join("tray").join(filename));
        }
        return TrayIconSource::File(
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/tray")
                .join(filename),
        );
    }
    TrayIconSource::File(value.into())
}

fn toggle_style_command(snapshot: &AppSnapshot) -> UiCommand {
    UiCommand::SetSetting {
        key: "appearance.floating_style".into(),
        value: serde_json::json!(if selected_style(snapshot) == "terminal" {
            "floating"
        } else {
            "terminal"
        }),
    }
}

fn tray_icon_signature(snapshot: &AppSnapshot, configured_icon: &str) -> String {
    format!("{}|{configured_icon}", selected_style(snapshot))
}

fn selected_style(snapshot: &AppSnapshot) -> &str {
    snapshot
        .committed_settings
        .iter()
        .flat_map(|section| &section.fields)
        .find(|field| field.key == "appearance.floating_style")
        .and_then(|field| field.value.as_str())
        .unwrap_or("floating")
}

fn visible(snapshot: &AppSnapshot, kind: WindowKind) -> bool {
    let v = &snapshot.visibility;
    let startup_visible = matches!(
        snapshot.startup,
        StartupState::Preparing | StartupState::Connecting { .. } | StartupState::Failed { .. }
    );
    match kind {
        // Keep startup failures actionable even before application data is ready.
        WindowKind::Floating => {
            selected_style(snapshot) == "floating" && (v.floating || startup_visible)
        }
        WindowKind::Terminal => v.floating && selected_style(snapshot) == "terminal",
        WindowKind::Market => v.market,
        WindowKind::Settings => v.settings,
        WindowKind::Chart => v.chart,
        WindowKind::HoverChart => v.hover_chart,
        WindowKind::Constituents => v.constituents,
        WindowKind::Update => v.update,
    }
}

fn options(
    kind: WindowKind,
    snapshot: &AppSnapshot,
    hover_anchor: Option<(Bounds<Pixels>, DisplayId)>,
    cx: &App,
) -> WindowOptions {
    let starting = matches!(
        snapshot.startup,
        StartupState::Preparing | StartupState::Connecting { .. } | StartupState::Failed { .. }
    );
    let (width, height) = match kind {
        WindowKind::Floating if starting => (420., 210.),
        WindowKind::Floating => (760., 280.),
        WindowKind::Terminal => (920., 480.),
        // 大盘保持 760×632 的固定比例，比旧版的 860×715 更紧凑。
        WindowKind::Market => MARKET_DEFAULT_SIZE,
        WindowKind::Settings => SETTINGS_DEFAULT_SIZE,
        WindowKind::Chart => CHART_WINDOW_DEFAULT_SIZE,
        WindowKind::HoverChart => HOVER_CHART_SIZE,
        WindowKind::Constituents => CONSTITUENTS_DEFAULT_SIZE,
        WindowKind::Update => (620., 520.),
    };
    let (saved_rect, saved_display) = match kind {
        // The startup splash is intentionally compact; the floating window
        // resizes to its saved/content bounds once startup finishes.
        WindowKind::Floating | WindowKind::Terminal => {
            (snapshot.floating_rect, snapshot.floating_display.as_str())
        }
        WindowKind::Market => (snapshot.market_rect, snapshot.market_display.as_str()),
        WindowKind::Chart => (snapshot.chart_rect, snapshot.chart_display.as_str()),
        _ => (None, ""),
    };
    let primary = cx.primary_display();
    let mut displays = cx
        .displays()
        .into_iter()
        .map(display_geometry)
        .collect::<Vec<_>>();
    if displays.is_empty()
        && let Some(display) = primary.as_ref()
    {
        displays.push(display_geometry(display.clone()));
    }
    let active_id = cx.active_display().map(|display| display.id());
    let primary_id = primary.as_ref().map(|display| display.id());
    let display_rects = displays
        .iter()
        .map(|display| (display.id, display.bounds))
        .collect::<Vec<_>>();
    let mut known_display = hover_anchor.map(|(_, id)| id);
    let saved = saved_rect.filter(valid_rect).map(|rect| {
        let (bounds, resolved_display) =
            saved_window_bounds(kind, rect, saved_display, &displays, active_id, primary_id);
        if known_display.is_none() {
            known_display = resolved_display;
        }
        bounds
    });
    let mut bounds = if kind == WindowKind::Floating && starting {
        // Keep the user's saved origin for the compact splash so finishing
        // startup does not overwrite the floating window position.
        let compact = size(px(width), px(height));
        match saved {
            Some(saved) => Bounds::new(saved.origin, compact),
            None => Bounds::centered(None, compact, cx),
        }
    } else {
        saved.unwrap_or_else(|| Bounds::centered(None, size(px(width), px(height)), cx))
    };
    if kind == WindowKind::Terminal {
        bounds.size = size(px(width), px(height));
    }
    // Read the live anchor/display together. Snapshot geometry is only a fallback
    // when the floating handle or its display could not be read.
    let hover_anchor = hover_anchor.filter(|_| kind == WindowKind::HoverChart);
    let anchor = if kind == WindowKind::HoverChart {
        if let Some((bounds, _)) = hover_anchor {
            Some(bounds)
        } else {
            let (rect, display_uuid, source_kind) = match snapshot.hover_chart_source {
                Some(WindowKind::Market) => (
                    snapshot.market_rect,
                    snapshot.market_display.as_str(),
                    WindowKind::Market,
                ),
                _ => (
                    snapshot.floating_rect,
                    snapshot.floating_display.as_str(),
                    WindowKind::Floating,
                ),
            };
            rect.filter(valid_rect).map(|rect| {
                let (anchor, resolved_display) = saved_window_bounds(
                    source_kind,
                    rect,
                    display_uuid,
                    &displays,
                    active_id,
                    primary_id,
                );
                if known_display.is_none() {
                    known_display = resolved_display;
                }
                anchor
            })
        }
    } else {
        None
    };
    let display_id = select_display_rect(
        anchor.unwrap_or(bounds),
        &display_rects,
        known_display,
        active_id,
        primary_id,
    );
    if let Some(display) = displays
        .iter()
        .find(|display| Some(display.id) == display_id)
    {
        let available = display.visible;
        if matches!(kind, WindowKind::Chart | WindowKind::HoverChart) {
            bounds.size = chart_size_for_display(kind, bounds.size, available.size);
            bounds = match anchor {
                Some(anchor) => hover_bounds(anchor, bounds.size, available),
                None => clamp_origin(bounds, available),
            };
        } else if kind == WindowKind::Market {
            bounds.size = market_size_for_display(bounds.size, available.size);
            bounds = clamp_origin(bounds, available);
        } else if kind == WindowKind::Settings {
            bounds.size = settings_size_for_display(bounds.size, available.size);
            bounds = clamp_origin(bounds, available);
        } else {
            bounds = clamp_bounds(bounds, available);
        }
    }
    let floating = matches!(kind, WindowKind::Floating | WindowKind::HoverChart);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        // GPUI must open on the same display used for geometry and clamping,
        // including ordinary saved-window restores.
        display_id,
        window_min_size: if kind == WindowKind::Market {
            Some(size(px(MARKET_MIN_SIZE.0), px(MARKET_MIN_SIZE.1)))
        } else if kind == WindowKind::Settings {
            Some(size(px(SETTINGS_MIN_SIZE.0), px(SETTINGS_MIN_SIZE.1)))
        } else if kind == WindowKind::HoverChart {
            Some(size(
                px(HOVER_CHART_MIN_WIDTH),
                px(HOVER_CHART_MIN_WIDTH * HOVER_CHART_RATIO.1 / HOVER_CHART_RATIO.0),
            ))
        } else {
            (kind == WindowKind::Chart)
                .then(|| size(px(CHART_WINDOW_MIN_SIZE.0), px(CHART_WINDOW_MIN_SIZE.1)))
        },
        // Every myStocks window draws its own header. Hide native controls on
        // macOS/Windows, including the floating window's unwanted close button.
        titlebar: None,
        is_minimizable: false,
        // Rounded app content must reveal the desktop, not an opaque surface.
        window_background: if floating || kind == WindowKind::Chart {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Opaque
        },
        focus: false,
        kind: if kind == WindowKind::HoverChart {
            gpui_kit::WindowKind::PopUp
        } else {
            gpui_kit::WindowKind::Normal
        },
        // An opening may finish after masking. Show only from its accepted
        // completion, using the current shared mask and activation generation.
        show: false,
        app_owns_titlebar_drag: true,
        is_resizable: !matches!(kind, WindowKind::Floating | WindowKind::HoverChart),
        ..Default::default()
    }
}

#[derive(Clone)]
struct DisplayGeometry {
    id: DisplayId,
    uuid: String,
    bounds: Bounds<Pixels>,
    visible: Bounds<Pixels>,
}

fn display_geometry(display: std::rc::Rc<dyn PlatformDisplay>) -> DisplayGeometry {
    DisplayGeometry {
        id: display.id(),
        uuid: display
            .uuid()
            .ok()
            .map(|uuid| uuid.to_string())
            .unwrap_or_default(),
        bounds: display.bounds(),
        visible: display.visible_bounds(),
    }
}

fn saved_window_bounds(
    kind: WindowKind,
    rect: WindowRect,
    display_uuid: &str,
    displays: &[DisplayGeometry],
    active: Option<DisplayId>,
    primary: Option<DisplayId>,
) -> (Bounds<Pixels>, Option<DisplayId>) {
    let rect = if kind == WindowKind::Chart {
        normalize_chart_rect(rect)
    } else if kind == WindowKind::Market {
        normalize_market_rect(rect)
    } else {
        rect
    };
    let uuid = display_uuid.trim();
    if !uuid.is_empty() {
        let display = displays
            .iter()
            .find(|display| display.uuid == uuid)
            .or_else(|| displays.iter().find(|display| Some(display.id) == active))
            .or_else(|| displays.iter().find(|display| Some(display.id) == primary))
            .or_else(|| displays.first());
        if let Some(display) = display {
            let origin = point(
                display.visible.origin.x + px(rect.x),
                display.visible.origin.y + px(rect.y),
            );
            return (
                Bounds::new(origin, size(px(rect.width), px(rect.height))),
                Some(display.id),
            );
        }
    }
    (
        Bounds::new(
            point(px(rect.x), px(rect.y)),
            size(px(rect.width), px(rect.height)),
        ),
        None,
    )
}

pub(crate) fn normalize_chart_rect(mut rect: WindowRect) -> WindowRect {
    let (width, height) =
        normalize_chart_window_size(f64::from(rect.width), f64::from(rect.height));
    rect.width = width as f32;
    rect.height = height as f32;
    rect
}

fn market_constraints() -> native::SizeConstraints {
    native::SizeConstraints::new(
        MARKET_MIN_SIZE.0,
        MARKET_MIN_SIZE.1,
        MARKET_RATIO.0,
        MARKET_RATIO.1,
    )
    .expect("built-in market size constraints are valid")
}

fn normalize_market_rect(mut rect: WindowRect) -> WindowRect {
    // 旧版本保存过更大的大盘窗口；上限取默认尺寸与最小尺寸的较大者，
    // 保证恢复出来的窗口不会小于新设的最小尺寸。
    let ceiling = f64::from(MARKET_DEFAULT_SIZE.0.max(MARKET_MIN_SIZE.0));
    let width = f64::from(rect.width).min(ceiling);
    let (width, height) = market_constraints().normalize(width, f64::from(rect.height));
    rect.width = width as f32;
    rect.height = height as f32;
    rect
}

fn market_size_for_display(requested: Size<Pixels>, available: Size<Pixels>) -> Size<Pixels> {
    let available_width: f32 = available.width.into();
    let available_height: f32 = available.height.into();
    let width: f32 = requested.width.into();
    let fitting_width = (available_width.min(available_height * MARKET_RATIO.0 / MARKET_RATIO.1)
        - 0.5)
        .max(MARKET_MIN_SIZE.0);
    let (width, height) = market_constraints().from_width(f64::from(width.min(fitting_width)));
    size(px(width as f32), px(height as f32))
}

fn settings_size_for_display(requested: Size<Pixels>, available: Size<Pixels>) -> Size<Pixels> {
    let constraints = native::SizeConstraints::new(
        SETTINGS_MIN_SIZE.0,
        SETTINGS_MIN_SIZE.1,
        SETTINGS_RATIO.0,
        SETTINGS_RATIO.1,
    )
    .expect("built-in settings size constraints are valid");
    let available_width: f32 = available.width.into();
    let available_height: f32 = available.height.into();
    let width: f32 = requested.width.into();
    let fitting_width = available_width.min(available_height * SETTINGS_RATIO.0 / SETTINGS_RATIO.1);
    let (width, height) = constraints.from_width(f64::from(width.min(fitting_width)));
    size(px(width as f32), px(height as f32))
}

const HOVER_CHART_RATIO: (f32, f32) = (27., 20.4);
const HOVER_CHART_MIN_WIDTH: f32 = 360.;
const HOVER_WINDOW_MARGIN: f32 = 16.;

fn hover_size_for_display(available: Size<Pixels>) -> Size<Pixels> {
    let available_width: f32 = available.width.into();
    let available_height: f32 = available.height.into();
    let minimum_height = HOVER_CHART_MIN_WIDTH * HOVER_CHART_RATIO.1 / HOVER_CHART_RATIO.0;
    let maximum_width = (available_width - HOVER_WINDOW_MARGIN).max(HOVER_CHART_MIN_WIDTH);
    let maximum_height = (available_height - HOVER_WINDOW_MARGIN).max(minimum_height);
    let fitting_width =
        maximum_width.min(maximum_height * HOVER_CHART_RATIO.0 / HOVER_CHART_RATIO.1);
    let width = HOVER_CHART_SIZE
        .0
        .min(fitting_width)
        .max(HOVER_CHART_MIN_WIDTH);
    let height = width * HOVER_CHART_RATIO.1 / HOVER_CHART_RATIO.0;
    size(px(width), px(height))
}

fn chart_size_for_display(
    kind: WindowKind,
    requested: Size<Pixels>,
    available: Size<Pixels>,
) -> Size<Pixels> {
    if kind == WindowKind::HoverChart {
        return hover_size_for_display(available);
    }
    let available_width: f32 = available.width.into();
    let available_height: f32 = available.height.into();
    let requested_width: f32 = requested.width.into();
    // Fit proportionally when possible. A display smaller than the native
    // minimum cannot satisfy both requirements; keep the minimum and place the
    // top-left on screen rather than breaking the ratio or shrinking Hover.
    let fitting_width =
        available_width.min(available_height * CHART_WINDOW_RATIO.0 / CHART_WINDOW_RATIO.1);
    let (width, height) = normalize_chart_window_size(
        f64::from(requested_width.min(fitting_width)),
        f64::from(CHART_WINDOW_MIN_SIZE.1),
    );
    size(px(width as f32), px(height as f32))
}

fn clamp_origin(mut bounds: Bounds<Pixels>, available: Bounds<Pixels>) -> Bounds<Pixels> {
    bounds.origin.x = bounds.origin.x.clamp(
        available.origin.x,
        available.origin.x + (available.size.width - bounds.size.width).max(px(0.)),
    );
    bounds.origin.y = bounds.origin.y.clamp(
        available.origin.y,
        available.origin.y + (available.size.height - bounds.size.height).max(px(0.)),
    );
    bounds
}

fn valid_rect(rect: &WindowRect) -> bool {
    rect.x.is_finite()
        && rect.y.is_finite()
        && rect.width.is_finite()
        && rect.height.is_finite()
        && rect.width > 100.
        && rect.height > 50.
}

/// Use GPUI logical rectangles unchanged, including negative origins. A known
/// window display wins even when mixed-DPI display rectangles overlap.
fn select_display_rect(
    anchor: Bounds<Pixels>,
    displays: &[(DisplayId, Bounds<Pixels>)],
    known: Option<DisplayId>,
    active: Option<DisplayId>,
    primary: Option<DisplayId>,
) -> Option<DisplayId> {
    if let Some(id) = known
        && displays.iter().any(|(candidate, _)| *candidate == id)
    {
        return Some(id);
    }
    let center = anchor.center();
    let score = |(id, rect): &(DisplayId, Bounds<Pixels>)| {
        // Half-open edges assign a center on a seam to exactly one display.
        let contains_center = center.x >= rect.left()
            && center.x < rect.right()
            && center.y >= rect.top()
            && center.y < rect.bottom();
        let width = (anchor.right().min(rect.right()) - anchor.left().max(rect.left()))
            .max(px(0.))
            .as_f32();
        let height = (anchor.bottom().min(rect.bottom()) - anchor.top().max(rect.top()))
            .max(px(0.))
            .as_f32();
        (contains_center, width * height, *id)
    };
    displays
        .iter()
        .max_by(|a, b| {
            let (a_center, a_area, a_id) = score(a);
            let (b_center, b_area, b_id) = score(b);
            // Center, then overlap. Equal geometry (including no overlap) uses
            // active, then primary, then the lower ID, never enumeration order.
            a_center
                .cmp(&b_center)
                .then_with(|| a_area.total_cmp(&b_area))
                .then_with(|| (Some(a_id) == active).cmp(&(Some(b_id) == active)))
                .then_with(|| (Some(a_id) == primary).cmp(&(Some(b_id) == primary)))
                .then_with(|| u64::from(b_id).cmp(&u64::from(a_id)))
        })
        .map(|(id, _)| *id)
}

/// Keep a preview on its anchor's display: right, left, then clamp its origin
/// on that same display. Preserve the chart minimum/ratio even on a tiny screen.
fn hover_bounds(
    anchor: Bounds<Pixels>,
    requested: Size<Pixels>,
    available: Bounds<Pixels>,
) -> Bounds<Pixels> {
    let right = anchor.right() + px(8.);
    let left = anchor.left() - requested.width - px(8.);
    let fits = |x| x >= available.left() && x + requested.width <= available.right();
    let x = if fits(right) {
        right
    } else if fits(left) {
        left
    } else {
        right
    };
    clamp_origin(Bounds::new(point(x, anchor.top()), requested), available)
}

fn clamp_bounds(mut bounds: Bounds<Pixels>, available: Bounds<Pixels>) -> Bounds<Pixels> {
    bounds.size.width = bounds.size.width.min(available.size.width);
    bounds.size.height = bounds.size.height.min(available.size.height);
    bounds.origin.x = bounds.origin.x.clamp(
        available.origin.x,
        available.origin.x + available.size.width - bounds.size.width,
    );
    bounds.origin.y = bounds.origin.y.clamp(
        available.origin.y,
        available.origin.y + available.size.height - bounds.size.height,
    );
    bounds
}

/// Narrow alpha synchronization used by input callbacks and the runtime tick.
/// Never applies decorations, constraints, sizing or GPUI root background.
pub(crate) fn sync_floating_opacity(window: &mut Window, style: &FloatingStyle, reading: bool) {
    if let Ok(thread) = MainThread::new()
        && let Ok(raw) = HasWindowHandle::window_handle(window)
        && let Ok(native) = NativeWindow::from_handle(raw, &thread)
        && let Err(error) =
            native.set_opacity(crate::floating::effective_floating_opacity(style, reading))
    {
        tracing::debug!(%error, "floating opacity unavailable");
    }
}

fn apply_native(
    window: &mut Window,
    kind: WindowKind,
    snapshot: &AppSnapshot,
    reading: bool,
    thread: Option<&MainThread>,
) {
    apply_native_settings(window, kind, snapshot, reading, thread);
    // titlebar: None still creates a titled NSWindow; hide its native controls
    // after style updates, including when native handle setup returned early.
    #[cfg(target_os = "macos")]
    window.set_native_titlebar_visibility(false);
}

fn native_window_options(kind: WindowKind, snapshot: &AppSnapshot) -> native::WindowOptions {
    match kind {
        WindowKind::Floating => {
            native::WindowOptions::floating(snapshot.floating_style.always_on_top)
        }
        WindowKind::Terminal => native::WindowOptions {
            space_behavior: if cfg!(target_os = "macos") {
                native::SpaceBehavior::Managed
            } else {
                native::SpaceBehavior::Default
            },
            ..Default::default()
        },
        WindowKind::HoverChart => native::WindowOptions {
            transparent: true,
            no_activate: cfg!(target_os = "macos"),
            show_in_taskbar: false,
            level: native::WindowLevel::Popup,
            space_behavior: if cfg!(target_os = "macos") {
                native::SpaceBehavior::AllSpaces
            } else {
                native::SpaceBehavior::Default
            },
            ..Default::default()
        },
        WindowKind::Market => native::WindowOptions {
            show_in_taskbar: false,
            space_behavior: if cfg!(target_os = "macos") {
                native::SpaceBehavior::Managed
            } else {
                native::SpaceBehavior::Default
            },
            ..Default::default()
        },
        _ => native::WindowOptions {
            transparent: kind == WindowKind::Chart,
            space_behavior: if cfg!(target_os = "macos") {
                native::SpaceBehavior::Managed
            } else {
                native::SpaceBehavior::Default
            },
            ..Default::default()
        },
    }
}

fn apply_native_settings(
    window: &mut Window,
    kind: WindowKind,
    snapshot: &AppSnapshot,
    reading: bool,
    thread: Option<&MainThread>,
) {
    let Some(thread) = thread else {
        return;
    };
    let Ok(raw) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let Ok(native_window) = NativeWindow::from_handle(raw, thread) else {
        return;
    };
    let mut options = native_window_options(kind, snapshot);
    if kind == WindowKind::Floating {
        options.opacity =
            crate::floating::effective_floating_opacity(&snapshot.floating_style, reading);
    }
    if let Err(error) = native_window.apply(&options) {
        tracing::warn!(%error, ?kind, "native window settings failed");
    }
    let resizable = !matches!(kind, WindowKind::Floating | WindowKind::HoverChart);
    if let Err(error) = native_window.configure_decoration(resizable) {
        tracing::warn!(%error, ?kind, "native window decoration setup failed");
    }
    if kind == WindowKind::Market
        && let Err(error) = native_window.set_size_constraints(
            MARKET_MIN_SIZE.0,
            MARKET_MIN_SIZE.1,
            MARKET_RATIO.0,
            MARKET_RATIO.1,
        )
    {
        tracing::warn!(%error, ?kind, "native market size constraints failed");
    }
    if kind == WindowKind::Settings
        && let Err(error) = native_window.set_size_constraints(
            SETTINGS_MIN_SIZE.0,
            SETTINGS_MIN_SIZE.1,
            SETTINGS_RATIO.0,
            SETTINGS_RATIO.1,
        )
    {
        tracing::warn!(%error, ?kind, "native settings size constraints failed");
    }
    if kind == WindowKind::Chart
        && let Err(error) = native_window.set_size_constraints(
            CHART_WINDOW_MIN_SIZE.0,
            CHART_WINDOW_MIN_SIZE.1,
            CHART_WINDOW_RATIO.0,
            CHART_WINDOW_RATIO.1,
        )
    {
        tracing::warn!(%error, ?kind, "native chart size constraints failed");
    }
    // Keep the custom frame subclass/aspect policy for the transparent hover
    // window, but allow it to shrink on small logical work areas.
    if kind == WindowKind::HoverChart
        && let Err(error) = native_window.set_size_constraints(
            HOVER_CHART_MIN_WIDTH,
            HOVER_CHART_MIN_WIDTH * HOVER_CHART_RATIO.1 / HOVER_CHART_RATIO.0,
            HOVER_CHART_RATIO.0,
            HOVER_CHART_RATIO.1,
        )
    {
        tracing::warn!(%error, ?kind, "native hover chart size constraints failed");
    }
}

/// A newly created window has to be ordered front explicitly. `orderFront`
/// alone can leave an accessory app's startup window behind the active app.
/// Starts a window move on the platform that owns it. Windows needs the native
/// `WM_NCLBUTTONDOWN` path; GPUI's `start_window_move` is a no-op there.
pub(crate) fn start_window_drag(window: &mut Window) {
    #[cfg(windows)]
    {
        if let Ok(thread) = MainThread::new()
            && let Ok(raw) = HasWindowHandle::window_handle(window)
            && let Ok(native_window) = NativeWindow::from_handle(raw, &thread)
            && native_window.begin_drag().is_ok()
        {
            return;
        }
    }
    window.start_window_move();
}

fn apply_initial_placement(
    window: &mut Window,
    display: Option<DisplayId>,
    bounds: Option<Bounds<Pixels>>,
    thread: Option<&MainThread>,
) {
    #[cfg(windows)]
    {
        let (Some(thread), Some(display), Some(bounds)) = (thread, display, bounds) else {
            return;
        };
        let Ok(raw) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let Ok(native_window) = NativeWindow::from_handle(raw, thread) else {
            return;
        };
        let rect = [
            bounds.origin.x.into(),
            bounds.origin.y.into(),
            bounds.size.width.into(),
            bounds.size.height.into(),
        ];
        if let Err(error) = native_window.apply_initial_client_bounds(u64::from(display), rect) {
            tracing::warn!(%error, "initial window placement failed");
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (window, display, bounds, thread);
    }
}

fn set_native_visibility(
    window: &mut Window,
    kind: WindowKind,
    visible: bool,
    activate: bool,
    thread: Option<&MainThread>,
) {
    let Some(thread) = thread else {
        return;
    };
    let Ok(raw) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let Ok(native_window) = NativeWindow::from_handle(raw, thread) else {
        return;
    };
    let result = if visible {
        native_window.show(activate)
    } else {
        native_window.hide()
    };
    if let Err(error) = result {
        tracing::warn!(%error, ?kind, visible, "native window visibility failed");
    }
}

#[cfg(test)]
mod privacy_tests {
    use super::{
        WindowKind, native_window_options, privacy_shortcut, toggle_style_command,
        tray_icon_signature, tray_tooltip, visible,
    };
    use mystocks_application::ui::{
        AppSnapshot, FieldKind, QuoteRow, SettingField, SettingsSection, UiCommand,
    };

    fn section(key: &str, value: serde_json::Value) -> SettingsSection {
        SettingsSection {
            fields: vec![SettingField {
                key: key.into(),
                label: String::new(),
                help: String::new(),
                value,
                kind: FieldKind::Text,
                enabled: true,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn terminal_style_always_changes_the_tray_icon_signature() {
        let snapshot = AppSnapshot {
            committed_settings: vec![section("appearance.floating_style", "floating".into())],
            ..Default::default()
        };
        let floating = tray_icon_signature(&snapshot, "custom.png");
        let mut terminal = snapshot;
        terminal.committed_settings[0].fields[0].value = "terminal".into();
        assert_ne!(floating, tray_icon_signature(&terminal, "custom.png"));
        assert_eq!(
            tray_icon_signature(&terminal, "custom.png"),
            "terminal|custom.png"
        );
    }

    #[test]
    fn floating_and_terminal_are_mutually_exclusive_and_tray_switches_style() {
        let mut snapshot = AppSnapshot {
            visibility: mystocks_application::ui::Visibility {
                floating: true,
                ..Default::default()
            },
            startup: mystocks_application::ui::StartupState::Ready,
            committed_settings: vec![section("appearance.floating_style", "floating".into())],
            ..Default::default()
        };
        assert!(visible(&snapshot, WindowKind::Floating));
        assert!(!visible(&snapshot, WindowKind::Terminal));
        assert!(matches!(
            toggle_style_command(&snapshot),
            UiCommand::SetSetting { value, .. } if value == "terminal"
        ));
        snapshot.committed_settings[0].fields[0].value = "terminal".into();
        assert!(!visible(&snapshot, WindowKind::Floating));
        assert!(visible(&snapshot, WindowKind::Terminal));
        assert!(matches!(
            toggle_style_command(&snapshot),
            UiCommand::SetSetting { value, .. } if value == "floating"
        ));
    }

    #[test]
    fn market_window_is_excluded_from_taskbar_without_changing_window_kind_options() {
        let snapshot = AppSnapshot::default();
        assert!(!native_window_options(WindowKind::Market, &snapshot).show_in_taskbar);
        assert!(native_window_options(WindowKind::Constituents, &snapshot).show_in_taskbar);
        assert!(!native_window_options(WindowKind::HoverChart, &snapshot).show_in_taskbar);
    }

    #[test]
    fn privacy_binding_uses_only_committed_settings_including_explicit_disable() {
        let mut snapshot = AppSnapshot::default();
        snapshot.settings.sections = vec![section("interaction.privacy_hotkey", "Alt+P".into())];
        assert_eq!(privacy_shortcut(&snapshot), "Ctrl+Shift+H");
        snapshot.committed_settings =
            vec![section("interaction.privacy_hotkey", "Ctrl+Alt+H".into())];
        assert_eq!(privacy_shortcut(&snapshot), "Ctrl+Alt+H");
        snapshot.committed_settings[0].fields[0].value = "".into();
        assert!(privacy_shortcut(&snapshot).is_empty());
    }

    #[test]
    fn masking_scrubs_enabled_quote_tooltips_and_restore_uses_latest_rows() {
        let mut snapshot = AppSnapshot {
            committed_settings: vec![section("appearance.tray_tooltip_enabled", true.into())],
            rows: vec![QuoteRow {
                code: "600000".into(),
                name: "private holding".into(),
                cells: ["600000", "private holding", "12.34", "+5.00%"]
                    .into_iter()
                    .map(|text| mystocks_application::ui::Cell {
                        text: text.into(),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(tray_tooltip(&snapshot, false).contains("12.34"));
        assert_eq!(tray_tooltip(&snapshot, true), "myStocks");
        snapshot.rows[0].cells[2].text = "15.67".into();
        assert_eq!(tray_tooltip(&snapshot, true), "myStocks");
        let restored = tray_tooltip(&snapshot, false);
        assert!(restored.contains("15.67"));
        assert!(!restored.contains("12.34"));
        snapshot.committed_settings[0].fields[0].value = false.into();
        assert_eq!(tray_tooltip(&snapshot, false), "myStocks");
    }
}

#[cfg(test)]
mod display_geometry_tests {
    use super::{
        DisplayGeometry, WindowKind, WindowRect, clamp_bounds, hover_bounds,
        hover_size_for_display, saved_window_bounds, select_display_rect,
    };
    use gpui_kit::{Bounds, DisplayId, Pixels, point, px, size};

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    #[test]
    fn preview_stays_on_anchor_display_with_fixed_requested_size() {
        let cases = [
            (
                "right first",
                rect(0., 0., 1920., 1040.),
                rect(120., 120., 300., 140.),
                rect(428., 120., 540., 340.),
            ),
            (
                "left display seam flips left",
                rect(-1280., 0., 1280., 984.),
                rect(-280., 120., 260., 140.),
                rect(-828., 120., 540., 340.),
            ),
            (
                "left display bottom corner",
                rect(-1280., 0., 1280., 984.),
                rect(-1280., 900., 200., 120.),
                rect(-1072., 644., 540., 340.),
            ),
            (
                "negative y stays in logical pixels",
                rect(-1600., -1080., 1600., 1040.),
                rect(-1500., -1020., 200., 100.),
                rect(-1292., -1020., 540., 340.),
            ),
            (
                "neither side fits clamps right on same display",
                rect(0., 0., 800., 600.),
                rect(280., 120., 240., 100.),
                rect(260., 120., 540., 340.),
            ),
            (
                "small work area keeps minimum and overflows from visible origin",
                rect(-400., -300., 400., 260.),
                rect(-390., -290., 300., 120.),
                rect(-400., -300., 540., 340.),
            ),
            (
                "right side fits exactly at seam",
                rect(-1280., 0., 1280., 984.),
                rect(-748., 50., 200., 100.),
                rect(-540., 50., 540., 340.),
            ),
        ];
        for (case, available, anchor, expected) in cases {
            assert_eq!(
                hover_bounds(anchor, size(px(540.), px(340.)), available),
                expected,
                "{case}",
            );
        }
    }

    #[test]
    fn snapshot_anchor_selects_left_display_before_preview_positioning() {
        let left = DisplayId::new(1);
        let main = DisplayId::new(2);
        let displays = [
            (main, rect(0., 0., 1920., 1080.)),
            (left, rect(-1280., 0., 1280., 1024.)),
        ];
        let anchor = rect(-260., 100., 240., 100.);
        let selected = select_display_rect(anchor, &displays, None, Some(main), Some(main));
        assert_eq!(selected, Some(left));
        let available = displays
            .iter()
            .find(|(id, _)| Some(*id) == selected)
            .unwrap()
            .1;
        assert_eq!(
            hover_bounds(anchor, size(px(540.), px(340.)), available),
            rect(-808., 100., 540., 340.),
        );
        // A center exactly on the seam belongs to the display starting there.
        assert_eq!(
            select_display_rect(
                rect(-100., 100., 200., 100.),
                &displays,
                None,
                Some(left),
                Some(left)
            ),
            Some(main),
        );
    }

    #[test]
    fn snapshot_without_center_containment_uses_largest_overlap() {
        let left = DisplayId::new(1);
        let right = DisplayId::new(2);
        let displays = [
            (right, rect(200., 0., 1280., 1024.)),
            (left, rect(-1280., 0., 1280., 1024.)),
        ];
        // The center lies in the gap; overlap is 200 px left versus 100 px right.
        assert_eq!(
            select_display_rect(
                rect(-200., 100., 500., 100.),
                &displays,
                None,
                Some(right),
                Some(right)
            ),
            Some(left),
        );
    }

    #[test]
    fn equal_geometry_and_offscreen_fallback_are_stable() {
        let id = DisplayId::new;
        let displays = [9, 3, 7].map(|value| (id(value), rect(0., 0., 1280., 1024.)));
        let reversed = [displays[2], displays[1], displays[0]];
        for anchor in [
            rect(100., 100., 200., 100.),
            rect(-5000., -5000., 200., 100.),
        ] {
            for displays in [&displays, &reversed] {
                for (active, primary, expected) in [
                    (Some(id(9)), Some(id(7)), id(9)),
                    (Some(id(99)), Some(id(7)), id(7)),
                    (None, Some(id(99)), id(3)),
                    (None, None, id(3)),
                ] {
                    assert_eq!(
                        select_display_rect(anchor, displays, None, active, primary),
                        Some(expected),
                    );
                }
            }
        }
    }

    #[test]
    fn known_display_beats_mixed_dpi_logical_overlap() {
        let main = DisplayId::new(1);
        let known = DisplayId::new(2);
        // GPUI can report overlapping logical rectangles at different DPIs.
        // These values are already logical: no application scale conversion.
        let displays = [
            (main, rect(0., 0., 1920., 1080.)),
            (known, rect(1280., 0., 1706.6666, 960.)),
        ];
        let anchor = rect(1400., 100., 200., 120.);
        assert_eq!(
            select_display_rect(anchor, &displays, Some(known), Some(main), Some(main)),
            Some(known),
        );
        assert_eq!(
            hover_bounds(anchor, size(px(540.), px(340.)), displays[1].1),
            rect(1608., 100., 540., 340.),
        );
        // A disconnected known display falls back to geometry and tie policy.
        for known in [None, Some(DisplayId::new(99))] {
            assert_eq!(
                select_display_rect(anchor, &displays, known, Some(main), Some(main)),
                Some(main),
            );
        }
    }

    #[test]
    fn saved_window_uses_matching_display_before_clamp() {
        let left = DisplayId::new(1);
        let main = DisplayId::new(2);
        let displays = [
            (main, rect(0., 0., 1920., 1080.)),
            (left, rect(-1280., 0., 1280., 1024.)),
        ];
        let saved = rect(-1250., 900., 1240., 820.);
        let selected = select_display_rect(saved, &displays, None, Some(main), Some(main));
        assert_eq!(selected, Some(left));
        let available = displays
            .iter()
            .find(|(id, _)| Some(*id) == selected)
            .unwrap()
            .1;
        assert_eq!(
            clamp_bounds(saved, available),
            rect(-1250., 204., 1240., 820.)
        );
    }

    #[test]
    fn saved_display_uuid_resolves_relative_bounds_even_with_overlapping_logical_rects() {
        let main = DisplayId::new(1);
        let right = DisplayId::new(2);
        let displays = [
            DisplayGeometry {
                id: main,
                uuid: "display-main".into(),
                bounds: rect(0., 0., 1920., 1080.),
                visible: rect(0., 0., 1920., 1040.),
            },
            DisplayGeometry {
                id: right,
                uuid: "display-right".into(),
                bounds: rect(1280., 0., 1706.6666, 960.),
                visible: rect(1280., 0., 1706.6666, 920.),
            },
        ];
        let saved = WindowRect {
            x: 120.,
            y: 40.,
            width: 810.,
            height: 586.5,
        };
        let (bounds, known) = saved_window_bounds(
            WindowKind::Chart,
            saved,
            "display-right",
            &displays,
            Some(main),
            Some(main),
        );
        assert_eq!(known, Some(right));
        assert_eq!(bounds.origin, point(px(1400.), px(40.)));
        assert_eq!(bounds.size, size(px(810.), px(586.5)));
        let rects = displays
            .iter()
            .map(|display| (display.id, display.bounds))
            .collect::<Vec<_>>();
        assert_eq!(
            select_display_rect(bounds, &rects, known, Some(main), Some(main)),
            Some(right)
        );
    }

    #[test]
    fn disconnected_saved_display_falls_back_to_active_display_with_relative_offset() {
        let main = DisplayId::new(1);
        let displays = [DisplayGeometry {
            id: main,
            uuid: "display-main".into(),
            bounds: rect(0., 0., 1920., 1080.),
            visible: rect(40., 20., 1880., 1020.),
        }];
        let saved = WindowRect {
            x: 120.,
            y: 40.,
            width: 760.,
            height: 280.,
        };
        let (bounds, known) = saved_window_bounds(
            WindowKind::Floating,
            saved,
            "missing-display",
            &displays,
            Some(main),
            None,
        );
        assert_eq!(known, Some(main));
        assert_eq!(bounds.origin, point(px(160.), px(60.)));
    }

    #[test]
    fn hover_size_fits_small_work_areas_while_preserving_ratio() {
        assert_eq!(
            hover_size_for_display(size(px(1920.), px(1040.))),
            size(px(540.), px(408.))
        );
        let fitted = hover_size_for_display(size(px(480.), px(300.)));
        let width: f32 = fitted.width.into();
        let height: f32 = fitted.height.into();
        assert!(width <= 464. && height <= 284.);
        assert!((width / height - 27. / 20.4).abs() < 0.001);
        assert!(width < 540.);
        let minimum = hover_size_for_display(size(px(320.), px(200.)));
        let width: f32 = minimum.width.into();
        let height: f32 = minimum.height.into();
        assert!((width - 360.).abs() < 0.001);
        assert!((height - 360. * 20.4 / 27.).abs() < 0.001);
    }

    #[test]
    fn no_displays_is_the_only_selection_without_an_id() {
        assert_eq!(
            select_display_rect(
                rect(0., 0., 540., 340.),
                &[],
                Some(DisplayId::new(1)),
                None,
                None
            ),
            None,
        );
    }
}

#[cfg(test)]
mod reset_geometry_tests {
    use super::{
        CONSTITUENTS_DEFAULT_SIZE, WindowKind, WindowRect, chart_size_for_display, clamp_bounds,
        clamp_origin, hover_size_for_display, normalize_chart_rect, settings_size_for_display,
        valid_rect,
    };
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn constituents_window_uses_narrower_default_width() {
        assert_eq!(CONSTITUENTS_DEFAULT_SIZE, (608., 560.));
    }

    #[test]
    fn settings_default_and_display_fit_keep_content_ratio_and_minimum() {
        let default = size(px(840.), px(595.));
        assert_eq!(
            settings_size_for_display(default, size(px(1920.), px(1080.))),
            default
        );
        let minimum = size(px(816.), px(578.));
        assert_eq!(settings_size_for_display(default, minimum), minimum);
        assert_eq!(
            settings_size_for_display(default, size(px(640.), px(480.))),
            minimum
        );
        let enlarged =
            settings_size_for_display(size(px(1200.), px(850.)), size(px(1024.), px(768.)));
        let width: f32 = enlarged.width.into();
        let height: f32 = enlarged.height.into();
        assert!((width / height - 24. / 17.).abs() < 0.001);
        assert!(width <= 1024. && height <= 768.);
    }

    #[test]
    fn chart_restore_save_and_display_fit_keep_ratio_and_minimum() {
        let saved = WindowRect {
            x: -900.,
            y: -400.,
            width: 920.,
            height: 640.,
        };
        let normalized = normalize_chart_rect(saved);
        assert_eq!(
            (normalized.x, normalized.y, normalized.width),
            (-900., -400., 920.)
        );
        assert!((normalized.height - 920. * 391. / 540.).abs() < 0.001);
        assert_eq!(normalize_chart_rect(normalized), normalized);
        let minimum = normalize_chart_rect(WindowRect {
            width: 100.,
            height: 20.,
            ..saved
        });
        assert_eq!((minimum.width, minimum.height), (540., 391.));
        let requested = size(px(810.), px(586.5));
        let available = size(px(640.), px(480.));
        let fitted = chart_size_for_display(WindowKind::Chart, requested, available);
        assert_eq!(fitted.width, px(640.));
        let height: f32 = fitted.height.into();
        assert!((height - 640. * 391. / 540.).abs() < 0.001);
        let tiny = Bounds::new(point(px(-300.), px(40.)), size(px(320.), px(200.)));
        // 主图保持新比例的最小尺寸；悬浮预览在小工作区按旧比例缩小。
        for (kind, expected) in [
            (WindowKind::Chart, gpui_kit::size(px(540.), px(391.))),
            (WindowKind::HoverChart, hover_size_for_display(tiny.size)),
        ] {
            let size = chart_size_for_display(kind, requested, tiny.size);
            assert_eq!(size, expected);
            let placed = clamp_origin(Bounds::new(point(px(100.), px(100.)), size), tiny);
            assert_eq!(placed.origin, tiny.origin);
            assert_eq!(placed.size, size);
        }
    }

    #[test]
    fn market_restore_and_display_fit_keep_default_minimum_and_ratio() {
        let saved = WindowRect {
            x: -900.,
            y: -400.,
            width: 1032.,
            height: 900.,
        };
        let (default_width, default_height) = super::MARKET_DEFAULT_SIZE;
        let (minimum_width, minimum_height) = super::MARKET_MIN_SIZE;
        // 最小尺寸是默认尺寸的 1.2 倍，比例不变。
        assert!((minimum_width - default_width * 1.2).abs() < 0.01);
        assert!((minimum_height - default_height * 1.2).abs() < 0.01);
        assert!((minimum_width / minimum_height - default_width / default_height).abs() < 0.001);
        let restored = super::normalize_market_rect(saved);
        // 保存的旧尺寸按宽度还原比例；超过 1.4 倍默认尺寸时收敛到最小尺寸。
        assert_eq!(
            (restored.x, restored.y, restored.width, restored.height),
            (-900., -400., minimum_width, minimum_height)
        );
        let small = super::normalize_market_rect(WindowRect {
            x: 0.,
            y: 0.,
            width: 800.,
            height: 400.,
        });
        // 小于新最小尺寸的旧保存值在恢复时提升到最小尺寸，避免绕过 native min-size。
        assert_eq!((small.width, small.height), (minimum_width, minimum_height));
        assert_eq!(super::normalize_market_rect(restored), restored);
        let minimum = size(px(minimum_width), px(minimum_height));
        let default = size(px(default_width), px(default_height));
        // 默认尺寸小于最小尺寸时，显示适配会把它抬到最小尺寸。
        let opened = super::market_size_for_display(default, size(px(1920.), px(1080.)));
        let (expected_width, expected_height) = super::market_constraints().minimum_size();
        assert!((f32::from(opened.width) - expected_width as f32).abs() < 0.5);
        assert!((f32::from(opened.height) - expected_height as f32).abs() < 0.5);
        // 屏幕较小时同样退回最小尺寸。
        let fitted = super::market_size_for_display(default, size(px(640.), px(480.)));
        assert!((f32::from(fitted.width) - expected_width as f32).abs() < 0.5);
        assert!((f32::from(fitted.height) - expected_height as f32).abs() < 0.5);
        let fitted =
            super::market_size_for_display(size(px(1720.), px(1430.)), size(px(1280.), px(1000.)));
        let width: f32 = fitted.width.into();
        let height: f32 = fitted.height.into();
        assert!((width / height - default_width / default_height).abs() < 0.001);
        assert!(width <= 1280. && height <= 1000.);
        let tiny = Bounds::new(point(px(-640.), px(40.)), size(px(640.), px(480.)));
        let placed = clamp_origin(Bounds::new(point(px(120.), px(120.)), minimum), tiny);
        assert_eq!(placed.origin, tiny.origin);
        assert_eq!(placed.size, minimum);
    }

    #[test]
    fn empty_market_and_nonfinite_saved_rects_fall_back() {
        assert!(!valid_rect(&WindowRect::default()));
        for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            for field in 0..4 {
                let mut values = [120., 120., 760., 280.];
                values[field] = invalid;
                assert!(!valid_rect(&WindowRect {
                    x: values[0],
                    y: values[1],
                    width: values[2],
                    height: values[3],
                }));
            }
        }
        assert!(valid_rect(&WindowRect {
            x: 120.,
            y: 120.,
            width: 760.,
            height: 280.,
        }));
    }

    #[test]
    fn bounds_fit_negative_origin_display_and_small_work_area() {
        let available = Bounds::new(point(px(-1280.), px(40.)), size(px(1280.), px(680.)));
        let market = Bounds::new(point(px(120.), px(120.)), size(px(1240.), px(820.)));
        assert_eq!(
            clamp_bounds(market, available),
            Bounds::new(point(px(-1240.), px(40.)), size(px(1240.), px(680.)))
        );
        let small = Bounds::new(point(px(0.), px(0.)), size(px(640.), px(480.)));
        assert_eq!(clamp_bounds(market, small), small);
    }
}
