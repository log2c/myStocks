//! GPUI 界面适配器：只处理窗口、布局、绘制及用户输入。
//!
//! 后台工作通过 UiBridge 交给应用层，换用其他 UI 时无需修改领域或行情 crate。
#![recursion_limit = "256"]
extern crate gpui_kit as gpui;

#[cfg(feature = "visual-tests")]
mod acceptance;
mod charts;
#[cfg(feature = "visual-tests")]
pub use acceptance::render_acceptance;
mod components;
mod cost_line;
mod floating;
mod market;
mod quote_age;
mod settings;
mod terminal;
pub mod terminal_text;
mod windows;

use gpui_kit::Size;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{input::InputState, slider::SliderState, *},
    *,
};
use mystocks_application::ui::WindowKind;
use mystocks_application::ui::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Instant,
};

/// 必须在平台主线程调用，Tokio runtime 由入口单独持有。
pub fn run(bridge: UiBridge) -> anyhow::Result<()> {
    gpui_kit::application()
        .with_assets(AppAssets)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            gpui_kit::init(cx);
            windows::launch(bridge, cx);
        });
    Ok(())
}

/// 默认组件资产之外只额外内嵌窗口用到的分享、刷新图标。
struct AppAssets;

const WINDOW_ICONS: [(&str, &[u8]); 2] = [
    gpui_kit::assets::__private::Share2,
    gpui_kit::assets::__private::RefreshCw,
];

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = WINDOW_ICONS.iter().find(|(name, _)| *name == path) {
            return Ok(Some(std::borrow::Cow::Borrowed(bytes)));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        for (name, _) in WINDOW_ICONS {
            if name.starts_with(path) && !paths.iter().any(|entry| entry.as_ref() == name) {
                paths.push(name.into());
            }
        }
        Ok(paths)
    }
}

struct AppView {
    kind: WindowKind,
    bridge: UiBridge,
    snapshot: Arc<AppSnapshot>,
    dragging: bool,
    press: Option<Point<Pixels>>,
    hover_code: Option<String>,
    hover_name: String,
    hover_at: Option<Instant>,
    floating_hovered: bool,
    floating_passthrough: bool,
    reading_at: Instant,
    reading: bool,
    hover_control: bool,
    floating_widths: BTreeMap<usize, f32>,
    floating_size: Size<Pixels>,
    flashes: BTreeMap<String, Instant>,
    terminal_focus: FocusHandle,
    selected_section: String,
    settings_nav_scroll: ScrollHandle,
    settings_body_scroll: ScrollHandle,
    settings_group_list_scroll: ScrollHandle,
    settings_group_members_scroll: ScrollHandle,
    selected_settings_group: Option<String>,
    pending_settings_group: Option<String>,
    selected_group_members: BTreeSet<String>,
    group_member_search: Entity<InputState>,
    confirm_group_delete: Option<String>,
    last_settings_notice: Option<u64>,
    /// 点击测速后、应用快照更新前的本地回显，避免按钮看上去了无反应。
    probe_notice: Option<String>,
    confirm_watch_delete: Option<String>,
    alert_settings: settings::AlertSettingsState,
    inputs: BTreeMap<String, Entity<InputState>>,
    settings_input_baselines: BTreeMap<String, String>,
    settings_sliders: BTreeMap<String, Entity<SliderState>>,
    settings_slider_baselines: BTreeMap<String, settings::SettingsSliderBaseline>,
    _subscriptions: Vec<Subscription>,
    search: Entity<InputState>,
    watchlist_filter: Entity<InputState>,
    new_group: Entity<InputState>,
    market_tab: usize,
    /// 点击刷新后开始旋转的时刻；None 表示没有进行中的手动刷新。
    refresh_spin: Option<Instant>,
    refresh_spin_loading_seen: bool,
    /// 趋势图悬停时间（毫秒时间戳）；None 表示未悬停，图表显示最新采样。
    breadth_hover: Option<i64>,
    rank_tab: usize,
    sort_column: usize,
    sort_desc: bool,
    chart_state: charts::ChartState,
    last_quote_age_second: Option<i64>,
    last_bounds: Bounds<Pixels>,
    last_rect: Option<WindowRect>,
    last_display: String,
}

#[derive(Clone, PartialEq)]
struct GeometryDisplay {
    uuid: String,
    visible: Bounds<Pixels>,
}

fn current_geometry_display(window: &Window, cx: &App) -> Option<GeometryDisplay> {
    let display = window.display(cx)?;
    let uuid = display.uuid().ok()?.to_string();
    Some(GeometryDisplay {
        uuid,
        visible: display.visible_bounds(),
    })
}

impl AppView {
    fn new(
        kind: WindowKind,
        bridge: UiBridge,
        snapshot: Arc<AppSnapshot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索市场股票代码、名称或拼音"));
        let watchlist_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("筛选已添加自选：代码或名称"));
        let watchlist_filter_subscription = cx.subscribe(&watchlist_filter, |_, _, event, cx| {
            if matches!(event, input::InputEvent::Change) {
                cx.notify();
            }
        });
        let new_group = cx.new(|cx| InputState::new(window, cx).placeholder("新分组名称"));
        let group_member_search =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索当前组代码或名称"));
        let group_search_subscription =
            cx.subscribe(&group_member_search, |this: &mut Self, _, event, cx| {
                if matches!(event, input::InputEvent::Change) {
                    this.settings_group_members_scroll
                        .set_offset(Point::default());
                    cx.notify();
                }
            });
        let subscription = cx.subscribe(&search, |this: &mut Self, input, event, cx| {
            if matches!(event, input::InputEvent::Change) {
                this.settings_body_scroll.set_offset(Point::default());
                components::send(
                    &this.bridge,
                    UiCommand::Search(input.read(cx).value().to_string()),
                );
            }
        });
        let last_settings_notice = snapshot
            .settings
            .notice
            .as_ref()
            .map(|notice| notice.sequence);
        let initial_bounds = window.bounds();
        let display = current_geometry_display(window, cx);
        let geometry = persistent_window_rect(kind, initial_bounds, display.as_ref());
        let last_rect = geometry.as_ref().map(|(rect, _)| *rect);
        let last_display = geometry.map(|(_, display)| display).unwrap_or_default();
        let bounds_subscription = matches!(
            kind,
            WindowKind::Floating | WindowKind::Terminal | WindowKind::Market | WindowKind::Chart
        )
        .then(|| {
            cx.observe_window_bounds(window, |this, window, cx| {
                let display = current_geometry_display(window, cx);
                this.observe_window_bounds(window.bounds(), display, cx);
            })
        });
        let floating_passthrough = snapshot.floating_style.mouse_passthrough;
        let selected_section = "refresh";
        let view = Self {
            kind,
            bridge,
            snapshot,
            dragging: false,
            press: None,
            hover_code: None,
            hover_name: String::new(),
            hover_at: None,
            floating_hovered: false,
            floating_passthrough,
            reading_at: Instant::now(),
            reading: false,
            hover_control: false,
            floating_widths: BTreeMap::new(),
            floating_size: size(px(1.), px(1.)),
            flashes: BTreeMap::new(),
            terminal_focus: cx.focus_handle(),
            selected_section: selected_section.into(),
            settings_nav_scroll: ScrollHandle::new(),
            settings_body_scroll: ScrollHandle::new(),
            settings_group_list_scroll: ScrollHandle::new(),
            settings_group_members_scroll: ScrollHandle::new(),
            selected_settings_group: None,
            pending_settings_group: None,
            selected_group_members: BTreeSet::new(),
            group_member_search,
            confirm_group_delete: None,
            last_settings_notice,
            probe_notice: None,
            confirm_watch_delete: None,
            alert_settings: settings::AlertSettingsState::default(),
            inputs: BTreeMap::new(),
            settings_input_baselines: BTreeMap::new(),
            settings_sliders: BTreeMap::new(),
            settings_slider_baselines: BTreeMap::new(),
            _subscriptions: std::iter::once(subscription)
                .chain(std::iter::once(group_search_subscription))
                .chain(std::iter::once(watchlist_filter_subscription))
                .chain(bounds_subscription)
                .collect(),
            search,
            watchlist_filter,
            new_group,
            market_tab: 0,
            refresh_spin: None,
            refresh_spin_loading_seen: false,
            breadth_hover: None,
            rank_tab: 0,
            // 旧版大盘排行默认按涨跌幅降序。
            sort_column: 1,
            sort_desc: true,
            chart_state: charts::ChartState::default(),
            last_quote_age_second: None,
            last_bounds: initial_bounds,
            last_rect,
            last_display,
        };
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(50))
                    .await;
                this.update(cx, |this, cx| {
                    if windows::privacy_masked(cx) {
                        return;
                    }
                    let previous_reading = this.reading;
                    if matches!(
                        this.kind,
                        WindowKind::Floating | WindowKind::Market | WindowKind::Constituents
                    ) {
                        this.hover_tick();
                    }
                    if this.kind == WindowKind::Floating
                        && (previous_reading != this.reading || !this.flashes.is_empty())
                    {
                        this.flashes
                            .retain(|_, at| at.elapsed() < std::time::Duration::from_millis(800));
                        cx.notify();
                    }
                    if this.kind == WindowKind::HoverChart {
                        let held = mystocks_platform::modifiers::is_pressed(
                            mystocks_platform::modifiers::Modifier::Control,
                        )
                        .unwrap_or(false);
                        if held != this.hover_control {
                            this.hover_control = held;
                            this.command(UiCommand::SetChartPeriod {
                                period: if held {
                                    ChartPeriod::Day
                                } else {
                                    ChartPeriod::Timeline
                                },
                                hover: true,
                            });
                        }
                    }
                    let chart_visible = match this.kind {
                        WindowKind::Chart => this.snapshot.visibility.chart,
                        WindowKind::HoverChart => this.snapshot.visibility.hover_chart,
                        _ => false,
                    };
                    let quote_age_second = if chart_visible {
                        let chart = this.current_chart();
                        if chart.period.is_timeline() {
                            chart
                                .quote_updated_at_ms
                                .filter(|timestamp| *timestamp > 0)
                                .zip(quote_age::now_ms())
                                .and_then(|(timestamp, now)| now.checked_sub(timestamp))
                                .filter(|elapsed| *elapsed >= 0)
                                .map(|elapsed| elapsed / 1000)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if this.last_quote_age_second != quote_age_second {
                        this.last_quote_age_second = quote_age_second;
                        cx.notify();
                    }
                    // 手动刷新：从点击到行情返回（market.loading 落地）期间持续重绘，
                    // 图标按每圈 900ms 匀速旋转；超时后停止，避免请求卡死时永久占用帧。
                    if let Some(started) = this.refresh_spin {
                        if this.snapshot.market.loading {
                            this.refresh_spin_loading_seen = true;
                        }
                        if (this.refresh_spin_loading_seen && !this.snapshot.market.loading)
                            || started.elapsed() >= std::time::Duration::from_secs(20)
                        {
                            this.refresh_spin = None;
                            this.refresh_spin_loading_seen = false;
                        }
                        cx.notify();
                    }
                })?;
            }
            #[allow(unreachable_code)]
            Ok::<_, anyhow::Error>(())
        })
        .detach_and_log_err(cx);
        view
    }

    fn set_snapshot(&mut self, snapshot: Arc<AppSnapshot>, cx: &mut Context<Self>) {
        if !windows::privacy_masked(cx)
            && let Some(code) = self.hover_code.as_deref()
            && ((self.kind == WindowKind::Market
                && (!snapshot.visibility.market
                    || !match self.rank_tab {
                        0 => snapshot.market.sectors.iter().any(|row| row.code == code),
                        1 => snapshot.market.concepts.iter().any(|row| row.code == code),
                        2 => snapshot.market.hot_hour.iter().any(|row| row.code == code),
                        3 => snapshot.market.hot_day.iter().any(|row| row.code == code),
                        _ => false,
                    }))
                || (self.kind == WindowKind::Constituents && !snapshot.visibility.constituents))
        {
            self.close_preview();
        }
        if self.snapshot.visibility.chart != snapshot.visibility.chart {
            // 详情开关后等待新的首列 hover；整窗阅读状态与计时独立保留。
            self.hover_at = None;
        }
        if self.snapshot.active_group != snapshot.active_group
            || self
                .snapshot
                .columns
                .iter()
                .filter(|column| column.visible)
                .map(|column| column.id)
                .ne(snapshot
                    .columns
                    .iter()
                    .filter(|column| column.visible)
                    .map(|column| column.id))
            || self.snapshot.floating_style.font_size != snapshot.floating_style.font_size
            || self.snapshot.floating_style.padding != snapshot.floating_style.padding
            || self.snapshot.floating_style.font_family != snapshot.floating_style.font_family
        {
            self.floating_widths.clear();
        }
        let blink = snapshot
            .committed_settings
            .iter()
            .flat_map(|section| &section.fields)
            .find(|field| field.key == "appearance.blink_reminder_enabled")
            .and_then(|field| field.value.as_bool())
            .unwrap_or(false);
        if blink {
            for row in &snapshot.rows {
                if let Some(previous) = self
                    .snapshot
                    .rows
                    .iter()
                    .find(|previous| previous.code == row.code)
                    && previous.cells.get(5).and_then(|cell| cell.value)
                        != row.cells.get(5).and_then(|cell| cell.value)
                    && previous.cells.get(5).and_then(|cell| cell.value).is_some()
                {
                    self.flashes.insert(row.code.clone(), Instant::now());
                }
            }
        }
        if self.pending_settings_group.as_ref().is_some_and(|name| {
            snapshot
                .settings
                .groups
                .iter()
                .any(|group| &group.name == name)
        }) {
            self.pending_settings_group = None;
        }
        if let Some(selected) = &self.selected_settings_group
            && !snapshot
                .settings
                .groups
                .iter()
                .any(|group| &group.name == selected)
            && let Some(input) = self.inputs.get(&format!("group-name:{selected}"))
        {
            let renamed = input.read(cx).value().trim().to_owned();
            if snapshot
                .settings
                .groups
                .iter()
                .any(|group| group.name == renamed)
            {
                self.selected_settings_group = Some(renamed);
            }
        }
        self.inputs.retain(|key, _| {
            key.strip_prefix("group-name:").is_none_or(|name| {
                snapshot
                    .settings
                    .groups
                    .iter()
                    .any(|group| group.name == name)
            })
        });
        self.settings_input_baselines
            .retain(|key, _| self.inputs.contains_key(key));
        self.snapshot = snapshot;
        if !windows::privacy_masked(cx) {
            self.reading_tick();
        }
        let chart = if self.kind == WindowKind::HoverChart {
            &self.snapshot.hover_chart
        } else {
            &self.snapshot.chart
        };
        self.chart_state.update(chart);
        cx.notify();
    }

    fn current_chart(&self) -> &ChartView {
        if self.kind == WindowKind::HoverChart {
            &self.snapshot.hover_chart
        } else {
            &self.snapshot.chart
        }
    }

    fn command(&self, command: UiCommand) {
        components::send(&self.bridge, command);
    }

    fn observe_window_bounds(
        &mut self,
        bounds: Bounds<Pixels>,
        display: Option<GeometryDisplay>,
        cx: &mut Context<Self>,
    ) {
        self.last_bounds = bounds;
        if windows::privacy_masked(cx) {
            return;
        }
        let Some((rect, display)) = persistent_window_rect(self.kind, bounds, display.as_ref())
        else {
            return;
        };
        if self.last_rect == Some(rect) && self.last_display == display {
            return;
        }
        self.last_rect = Some(rect);
        self.last_display = display.clone();
        self.command(UiCommand::SaveWindowRect {
            window: self.kind,
            rect,
            display,
        });
    }

    fn hover_tick(&mut self) {
        if self.snapshot.visibility.chart {
            self.hover_at = None;
        }
        if !self.snapshot.visibility.chart
            && !self.dragging
            && let Some(code) = &self.hover_code
            && let Some(hover_at) = self.hover_at
            && hover_at.elapsed().as_millis()
                >= u128::from(self.snapshot.floating_style.hover_delay_ms)
            && (!self.snapshot.visibility.hover_chart
                || self.snapshot.hover_chart.code != *code
                || self.snapshot.hover_chart_source != Some(self.kind))
        {
            self.command(UiCommand::OpenHoverChart {
                code: code.clone(),
                name: self.hover_name.clone(),
                source: self.kind,
            });
            self.hover_at = None;
        }
        self.reading_tick();
    }

    // Called only by floating-root enter/exit (and state acceptance cases).
    // Column changes must never restart this clock.
    fn set_floating_hovered(&mut self, hovered: bool) {
        if self.floating_hovered != hovered {
            self.floating_hovered = hovered;
            self.reading_at = Instant::now();
        }
        self.reading_tick();
    }

    fn reading_tick(&mut self) {
        self.reading = self.kind == WindowKind::Floating
            && self.snapshot.visibility.floating
            && floating::floating_reading_active(
                &self.snapshot.floating_style,
                self.floating_hovered,
                self.floating_passthrough,
                self.dragging || self.press.is_some(),
                self.reading_at.elapsed(),
            );
    }

    fn floating_preview_hover(&mut self, code: &str, hovered: bool) {
        let name = self
            .snapshot
            .rows
            .iter()
            .find(|row| row.code == code)
            .map(|row| row.name.clone())
            .unwrap_or_default();
        self.preview_hover(code, &name, hovered);
    }

    fn preview_hover(&mut self, code: &str, name: &str, hovered: bool) {
        if hovered {
            if self.hover_code.as_deref() != Some(code) {
                self.hover_code = Some(code.to_owned());
                self.hover_at = Some(Instant::now());
            }
            self.hover_name = name.to_owned();
        } else if self.hover_code.as_deref() == Some(code) {
            self.close_preview();
        }
    }

    fn close_preview(&mut self) {
        self.hover_code = None;
        self.hover_name.clear();
        self.hover_at = None;
        self.command(UiCommand::CloseHoverChart { source: self.kind });
    }

    fn ensure_input(
        &mut self,
        key: &str,
        value: &str,
        secret: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(input) = self.inputs.get(key) {
            return input.clone();
        }
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(value.to_string())
                .masked(secret)
        });
        self.inputs.insert(key.into(), input.clone());
        input
    }

    fn render_startup(&self, cx: &App) -> Div {
        let (title, detail) = match &self.snapshot.startup {
            StartupState::Preparing => (
                "正在准备 myStocks",
                "读取配置、自选和历史兼容数据".to_string(),
            ),
            StartupState::Connecting { message, .. } => ("正在连接行情", message.clone()),
            StartupState::Failed { message } => ("行情准备失败", message.clone()),
            _ => ("myStocks", self.snapshot.status.clone()),
        };
        components::base()
            .p_4()
            .gap_3()
            .child(components::empty_state(title, detail, cx))
            .child(
                div()
                    .h_flex()
                    .justify_end()
                    .gap_2()
                    .child(components::action_button(
                        "startup-settings",
                        "设置",
                        &self.bridge,
                        UiCommand::SetWindowVisible {
                            window: WindowKind::Settings,
                            visible: true,
                        },
                    ))
                    .child(components::action_button(
                        "startup-offline",
                        "离线进入",
                        &self.bridge,
                        UiCommand::WorkOffline,
                    ))
                    .child(components::action_button(
                        "startup-retry",
                        "重试",
                        &self.bridge,
                        UiCommand::RetryStartup,
                    )),
            )
    }

    fn window_interactions(&self, content: Div, cx: &mut Context<Self>) -> Stateful<Div> {
        content
            .id("registered-window")
            .on_hover(cx.listener(|this, hovered, _, cx| {
                if this.kind == WindowKind::Market && !hovered && this.hover_code.is_some() {
                    this.close_preview();
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _, _| this.press = Some(event.position)),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    if this.kind != WindowKind::Settings
                        && this.snapshot.floating_style.right_click_close
                        && this.press.is_some_and(|press| {
                            (event.position.x - press.x).abs() + (event.position.y - press.y).abs()
                                < px(5.)
                        })
                    {
                        this.request_close(cx);
                    }
                    this.press = None;
                }),
            )
    }

    fn render_update(&self, _: &mut Window, cx: &mut Context<Self>) -> Div {
        let update = &self.snapshot.update;
        let percentage = update
            .total
            .filter(|total| *total > 0)
            .map(|total| update.downloaded as f32 / total as f32)
            .unwrap_or(0.)
            .clamp(0., 1.);
        let busy = update.downloading || update.installing;
        let drag = cx.listener(|_: &mut AppView, _: &MouseDownEvent, window, _| {
            crate::windows::start_window_drag(window)
        });
        let mut body = components::base()
            .child(components::window_header(
                "发现新版本",
                format!("myStocks {}", update.version),
                WindowKind::Update,
                &self.bridge,
                drag,
            ))
            .child(
                div()
                    .id("release-notes")
                    .flex_1()
                    .overflow_y_scroll()
                    .p_5()
                    .child(gpui_kit::base::markdown(update.notes.clone())),
            );
        if busy {
            let status = if update.installing {
                format_update_install_status(update.install_progress)
            } else {
                let downloaded = format_megabytes(update.downloaded);
                let total = update
                    .total
                    .map(format_megabytes)
                    .unwrap_or_else(|| "大小未知".into());
                let percent = format_update_percentage(update.downloaded, update.total);
                format!(
                    "已下载 {downloaded} / {total} · {percent} · 速度 {}",
                    format_speed(update.speed_bytes_per_second)
                )
            };
            body = body.child(div().px_5().py_3().gap_2().v_flex().child(status).when(
                update.downloading
                    || update.install_progress.is_some_and(|progress| {
                        progress.stage == UpdateInstallStage::Extracting
                            && progress.total_bytes.is_some_and(|total| total > 0)
                    }),
                |this| {
                    let percentage = if update.downloading {
                        percentage
                    } else {
                        update
                            .install_progress
                            .and_then(|progress| {
                                progress.total_bytes.map(|total| {
                                    (progress.completed_bytes as f32 / total as f32).clamp(0., 1.)
                                })
                            })
                            .unwrap_or(0.)
                    };
                    this.child(
                        div()
                            .h(px(5.))
                            .w_full()
                            .rounded_full()
                            .bg(rgb(components::BORDER))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(percentage))
                                    .bg(rgb(components::ACCENT)),
                            ),
                    )
                },
            ));
        }
        if let Some(error) = &update.error {
            body = body.child(
                div()
                    .px_5()
                    .text_color(rgb(components::UP))
                    .child(error.clone()),
            );
        }
        let mut actions = div().p_5().h_flex().gap_2().justify_end();
        if update.downloading {
            actions = actions.child(components::action_button(
                "update-cancel",
                "取消下载",
                &self.bridge,
                UiCommand::CancelDownload,
            ));
        } else if update.installing {
            actions = actions.child(div().text_color(rgb(components::MUTED)).child("正在安装…"));
        } else {
            actions = actions.child(components::action_button(
                "update-cancel",
                "跳过",
                &self.bridge,
                UiCommand::SetWindowVisible {
                    window: WindowKind::Update,
                    visible: false,
                },
            ));
            actions = actions.child(components::action_button(
                "update-download",
                "更新并重启",
                &self.bridge,
                UiCommand::DownloadUpdate { accelerated: false },
            ));
            actions = actions.child(components::action_button(
                "update-proxy",
                "更新并重启（国内加速）",
                &self.bridge,
                UiCommand::DownloadUpdate { accelerated: true },
            ));
            if update.path.is_some() {
                actions = actions.child(components::action_button(
                    "update-open",
                    "打开下载包",
                    &self.bridge,
                    UiCommand::OpenDownload,
                ));
            }
        }
        body.child(actions)
    }
}

fn format_update_install_status(progress: Option<UpdateInstallProgress>) -> String {
    let Some(progress) = progress else {
        return "下载完成，正在准备安装…".into();
    };
    match progress.stage {
        UpdateInstallStage::Preparing => "正在准备安装目录…".into(),
        UpdateInstallStage::Extracting => {
            let Some(total) = progress.total_bytes.filter(|total| *total > 0) else {
                return "正在解压更新包…".into();
            };
            let percent = (progress.completed_bytes as f64 * 100. / total as f64).clamp(0., 100.);
            format!("正在解压更新包… {:.0}%", percent)
        }
        UpdateInstallStage::PreparingRestart => "正在准备替换应用…".into(),
        UpdateInstallStage::StartingHelper => "正在启动安装并重启…".into(),
    }
}

fn format_megabytes(bytes: u64) -> String {
    format!("{:.2} MB", bytes as f64 / (1024. * 1024.))
}

fn format_update_percentage(downloaded: u64, total: Option<u64>) -> String {
    total
        .filter(|total| *total > 0)
        .map(|total| {
            let percent = (downloaded as f64 * 100. / total as f64).clamp(0., 100.);
            format!("{percent:.1}%")
        })
        .unwrap_or_else(|| "--".into())
}

fn format_speed(bytes_per_second: u64) -> String {
    format!("{}/s", format_megabytes(bytes_per_second))
}

fn persistent_window_rect(
    kind: WindowKind,
    bounds: Bounds<Pixels>,
    display: Option<&GeometryDisplay>,
) -> Option<(WindowRect, String)> {
    if !matches!(
        kind,
        WindowKind::Floating | WindowKind::Terminal | WindowKind::Market | WindowKind::Chart
    ) {
        return None;
    }
    let (x, y, display_uuid) = match display {
        Some(display) if !display.uuid.is_empty() => (
            bounds.origin.x - display.visible.origin.x,
            bounds.origin.y - display.visible.origin.y,
            display.uuid.clone(),
        ),
        _ => (bounds.origin.x, bounds.origin.y, String::new()),
    };
    let mut rect = WindowRect {
        x: x.into(),
        y: y.into(),
        width: bounds.size.width.into(),
        height: bounds.size.height.into(),
    };
    if kind == WindowKind::Chart {
        rect = windows::normalize_chart_rect(rect);
    }
    Some((rect, display_uuid))
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bounds = window.bounds();
        if bounds != self.last_bounds {
            let display = current_geometry_display(window, cx);
            self.observe_window_bounds(bounds, display, cx);
        }
        if self.kind == WindowKind::Floating
            && matches!(
                self.snapshot.startup,
                StartupState::Preparing
                    | StartupState::Connecting { .. }
                    | StartupState::Failed { .. }
            )
        {
            return self.render_startup(cx).into_any_element();
        }
        match self.kind {
            WindowKind::Floating => self.render_floating(window, cx).into_any_element(),
            WindowKind::Terminal => self.render_terminal(window, cx).into_any_element(),
            WindowKind::Market => {
                let content = self.render_market(window, cx);
                self.window_interactions(content, cx).into_any_element()
            }
            WindowKind::Settings => {
                let content = self.render_settings(window, cx);
                self.window_interactions(content, cx).into_any_element()
            }
            WindowKind::Chart | WindowKind::HoverChart => {
                self.render_chart(window, cx).into_any_element()
            }
            WindowKind::Constituents => {
                let content = self.render_constituents(window, cx);
                self.window_interactions(content, cx).into_any_element()
            }
            WindowKind::Update => self.render_update(window, cx).into_any_element(),
        }
    }
}

#[cfg(test)]
mod geometry_tests {
    use super::{
        UpdateInstallProgress, UpdateInstallStage, WindowKind, format_megabytes, format_speed,
        format_update_install_status, format_update_percentage, persistent_window_rect,
    };
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn update_progress_uses_megabytes_and_speed_units() {
        assert_eq!(format_megabytes(0), "0.00 MB");
        assert_eq!(format_megabytes(1024 * 1024), "1.00 MB");
        assert_eq!(format_speed(2 * 1024 * 1024), "2.00 MB/s");
        assert_eq!(format_update_percentage(1, Some(4)), "25.0%");
        assert_eq!(format_update_percentage(5, Some(4)), "100.0%");
        assert_eq!(format_update_percentage(1, None), "--");
        assert_eq!(format_update_percentage(1, Some(0)), "--");
        assert_eq!(
            format_update_install_status(Some(UpdateInstallProgress {
                stage: UpdateInstallStage::Extracting,
                completed_bytes: 1,
                total_bytes: Some(4),
            })),
            "正在解压更新包… 25%"
        );
        assert_eq!(
            format_update_install_status(Some(UpdateInstallProgress {
                stage: UpdateInstallStage::StartingHelper,
                ..Default::default()
            })),
            "正在启动安装并重启…"
        );
    }

    #[test]
    fn persistent_window_geometry_tracks_supported_windows_only() {
        let bounds = Bounds::new(point(px(-120.), px(75.)), size(px(945.), px(595.)));
        assert_eq!(
            persistent_window_rect(WindowKind::Floating, bounds, None),
            Some((
                super::WindowRect {
                    x: -120.,
                    y: 75.,
                    width: 945.,
                    height: 595.,
                },
                String::new(),
            ))
        );
        assert_eq!(
            persistent_window_rect(WindowKind::Chart, bounds, None),
            Some((
                super::WindowRect {
                    x: -120.,
                    y: 75.,
                    width: 945.,
                    height: 684.25,
                },
                String::new(),
            ))
        );
        assert_eq!(
            persistent_window_rect(WindowKind::Terminal, bounds, None),
            persistent_window_rect(WindowKind::Floating, bounds, None)
        );
        assert_eq!(
            persistent_window_rect(WindowKind::HoverChart, bounds, None),
            None
        );
        assert_eq!(
            persistent_window_rect(WindowKind::Settings, bounds, None),
            None
        );
    }

    #[test]
    fn persistent_window_geometry_is_relative_to_display_work_area() {
        let display = super::GeometryDisplay {
            uuid: "display-a".into(),
            visible: Bounds::new(point(px(100.), px(50.)), size(px(1920.), px(1040.))),
        };
        let bounds = Bounds::new(point(px(220.), px(125.)), size(px(945.), px(595.)));
        for kind in [WindowKind::Floating, WindowKind::Chart] {
            let expected_height = if kind == WindowKind::Chart {
                684.25
            } else {
                595.
            };
            assert_eq!(
                persistent_window_rect(kind, bounds, Some(&display)),
                Some((
                    super::WindowRect {
                        x: 120.,
                        y: 75.,
                        width: 945.,
                        height: expected_height,
                    },
                    "display-a".into(),
                ))
            );
        }
        assert_eq!(
            persistent_window_rect(WindowKind::Market, bounds, Some(&display)),
            Some((
                super::WindowRect {
                    x: 120.,
                    y: 75.,
                    width: 945.,
                    height: 595.,
                },
                "display-a".into(),
            ))
        );
    }
}
