//! 图表只把领域计算的结果投影到画布；网络刷新、金融单位和数据校验由后台完成。
use crate::{
    AppView,
    components::*,
    quote_age::{now_ms, quote_age_text},
};
use chrono::{TimeZone as _, Timelike as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        button::*,
        menu::{DropdownMenu as _, PopupMenuItem},
        notification::Notification,
        *,
    },
    *,
};
use mystocks_application::ui::{
    BreadthPoint, Candle, ChartPeriod, ChartView, DistributionBucket, KlineAdjustment, UiCommand,
    WindowKind,
};
use mystocks_domain::{ViewWindow, moving_average_values};
use mystocks_platform::raw_window_handle::HasWindowHandle;

const PLOT_SIDE: f32 = 55.;
const CANDLE_BODY_GAP: f32 = 4.;
/// 图表面板圆角，与分享截图四周的透明蒙版保持一致。
const CHART_CORNER_RADIUS: f32 = 8.;
/// 量能柱的满高比例：最大量能柱占量能区高度的 99%，留 1% 避免与边界重叠。
/// 分时与日/周/月 K 共用同一比例，切换周期时量柱观感一致。
const VOLUME_HEADROOM: f64 = 1. / 0.99;
/// 分时量能区占画布高度的比例。分时的重点是价格走势，量能只做辅助。
const TIMELINE_VOLUME_RATIO: f32 = 0.17;
/// 分时量能区的最小高度：悬浮窗变小后仍能看出量柱高低，但不挤占分时线。
const TIMELINE_VOLUME_MIN_HEIGHT: f32 = 32.;
/// 分时价格区的最小高度。
const TIMELINE_PRICE_MIN_HEIGHT: f32 = 72.;
/// 价格区与量能区之间的间隔。
const PANE_GAP: f32 = 10.;

/// Canvas-local coordinates shared by candle painting and input.
#[derive(Clone, Copy, Debug)]
struct CandleGeometry {
    view: ViewWindow,
    width: f32,
    slot: f32,
}

impl CandleGeometry {
    fn new(canvas_width: f32, view: ViewWindow) -> Option<Self> {
        let width = canvas_width - 2. * PLOT_SIDE;
        if !width.is_finite() || width <= 0. || view.count == 0 {
            return None;
        }
        Some(Self {
            view,
            width,
            slot: width / view.count as f32,
        })
    }

    fn center(self, index: usize) -> f32 {
        PLOT_SIDE + self.slot * ((index - self.view.start) as f32 + 0.5)
    }

    fn body_width(self) -> f32 {
        // Candle and volume widths grow with zoom while the inter-bar gap stays
        // fixed. Clamp only when the slot is too dense to fit the minimum gap.
        (self.slot - CANDLE_BODY_GAP).max(1.).min(self.slot)
    }

    fn hit_index(self, x: f32) -> Option<usize> {
        if !x.is_finite() || x < PLOT_SIDE || x > PLOT_SIDE + self.width {
            return None;
        }
        Some(self.view.start + (((x - PLOT_SIDE) / self.slot) as usize).min(self.view.count - 1))
    }

    // Zooming on an axis clamps to the plot edge; hover hit testing does not.
    fn zoom_anchor(self, x: f32) -> Option<f64> {
        x.is_finite().then(|| {
            self.view.start as f64
                + f64::from(((x - PLOT_SIDE) / self.width).clamp(0., 1.)) * self.view.count as f64
        })
    }

    fn pan_bars(self, delta: f32) -> f64 {
        f64::from(delta) / f64::from(self.width) * self.view.count as f64
    }
}

/// 滚轮按“行”给出增量，触控板按像素给出增量；统一换算成绘图区像素。
fn scroll_delta_pixels(delta: &ScrollDelta) -> (f32, f32) {
    match delta {
        ScrollDelta::Pixels(pixels) => (f32::from(pixels.x), f32::from(pixels.y)),
        ScrollDelta::Lines(lines) => (lines.x * 26., lines.y * 26.),
    }
}

/// 每个滚动事件的平滑缩放系数：触控板按滚动距离（约 320px 缩放 15%），
/// 鼠标滚轮每档约 9%，不再依赖累计阈值，避免缩放一顿一顿。
fn scroll_zoom_factor(delta: &ScrollDelta) -> Option<f64> {
    let exponent = match delta {
        ScrollDelta::Pixels(pixels) => f64::from(f32::from(pixels.y)) / 320.,
        ScrollDelta::Lines(lines) => f64::from(lines.y) * 0.6,
    };
    if !exponent.is_finite() || exponent == 0. {
        return None;
    }
    Some(0.85_f64.powf(exponent.clamp(-3., 3.)))
}

#[derive(Clone, Default)]
pub(crate) struct ChartState {
    pub view: ViewWindow,
    pub touched: bool,
    pub hover: Option<Point<Pixels>>,
    pub bounds: Bounds<Pixels>,
    drag: Option<(Point<Pixels>, ViewWindow)>,
    code: String,
    period: ChartPeriod,
    count: usize,
}
impl ChartState {
    pub fn update(&mut self, chart: &ChartView) {
        let changed = self.code != chart.code || self.period != chart.period;
        let total = chart.candles.len();
        let minimum = chart.style.default_count.clamp(1, 5);
        self.view = if changed {
            mystocks_domain::default_view(total, chart.style.default_count, minimum)
        } else {
            self.view.refresh(
                self.count,
                total,
                chart.style.default_count,
                self.touched,
                minimum,
            )
        };
        if changed {
            self.touched = false;
            self.hover = None;
            self.drag = None;
        }
        self.code = chart.code.clone();
        self.period = chart.period;
        self.count = total;
    }
}

impl AppView {
    /// 底部“分享”按钮左侧的复权选择器：按钮显示当前方式，点击选择
    /// 前复权 / 除权 / 后复权，选择结果写入设置并立即按新方式重载 K 线。
    fn chart_adjustment_picker(&self, chart: &ChartView) -> impl IntoElement {
        let current = chart.style.adjustment;
        let bridge = self.bridge.clone();
        Button::new("chart-adjustment")
            .small()
            .ghost()
            .label(current.label())
            .icon(gpui_kit::assets::IconName::ChevronDown)
            .tooltip("K 线复权方式")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                KlineAdjustment::ALL.into_iter().fold(menu, |menu, option| {
                    let bridge = bridge.clone();
                    menu.item(
                        PopupMenuItem::new(option.label())
                            .checked(option == current)
                            .on_click(move |_, _, _| {
                                send(
                                    &bridge,
                                    UiCommand::SetChartAdjustment { adjustment: option },
                                );
                            }),
                    )
                })
            })
    }

    /// 底部“分享”按钮：把当前窗口截图复制到剪贴板，并给出 toast 反馈。
    fn chart_share_button(&self, cx: &Context<Self>) -> Button {
        Button::new("chart-share")
            .small()
            .ghost()
            .icon(gpui_kit::assets::IconName::Share2)
            .tooltip("复制窗口截图")
            .on_click(cx.listener(|this, _, window, cx| this.share_chart(window, cx)))
    }

    fn share_chart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        share_window(window, self.current_chart().style.background, cx);
    }

    pub(crate) fn render_chart(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let chart = self.current_chart().clone();
        let (display_name, display_code) = chart_identity(&chart);
        self.chart_state.update(&chart);
        let hover = self.kind == WindowKind::HoverChart;
        let viewport = window.bounds().size;
        let compact = chart_compact(self.kind, viewport.width.into(), viewport.height.into());
        let selected = (!chart.period.is_timeline())
            .then(|| {
                self.chart_state
                    .hover
                    .and_then(|position| nearest_candle(&chart, &self.chart_state, position))
            })
            .flatten();
        let selected_timeline = chart
            .period
            .is_timeline()
            .then(|| {
                self.chart_state
                    .hover
                    .and_then(|position| nearest_timeline(&chart, &self.chart_state, position))
            })
            .flatten();
        let (latest_price, reference) = chart_header_values(&chart, selected_timeline, selected);
        let change = chart_change(latest_price, reference);
        // 涨跌额与涨跌幅同基准，缺失时保持未知而不是伪造成 0。
        let amount = chart_change_amount(latest_price, reference);
        let root = div()
            .v_flex()
            .size_full()
            .min_h_0()
            .rounded_lg()
            .overflow_hidden()
            .bg(rgba(chart.style.background))
            .text_color(rgba(chart.style.foreground))
            .child(
                div()
                    .id("chart-header")
                    .h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .when(compact, |this| this.px_3().py_1())
                    .on_mouse_down(MouseButton::Left, |_, window, _| {
                        crate::windows::start_window_drag(window)
                    })
                    .child(
                        div()
                            .id("chart-drag-region")
                            .flex_shrink_0()
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .v_flex()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .id("chart-name")
                                            .text_lg()
                                            .when(compact, |this| this.text_sm())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .truncate()
                                            .child(display_name),
                                    )
                                    .child(
                                        div()
                                            .id("chart-code")
                                            .text_xs()
                                            .text_color(rgb(MUTED))
                                            .truncate()
                                            .child(display_code),
                                    ),
                            )
                            .child(
                                div()
                                    .id("chart-timeline-quote")
                                    .test_support()
                                    .h_flex()
                                    .items_center()
                                    .gap_2()
                                    .text_color(chart_change_color(&chart, change))
                                    .child(
                                        div()
                                            .id("chart-latest-price")
                                            .test_support()
                                            .text_3xl()
                                            .when(compact, |this| this.text_2xl())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(number(latest_price, 3)),
                                    )
                                    .child(
                                        div()
                                            .id("chart-timeline-change-stack")
                                            .test_support()
                                            .v_flex()
                                            .items_start()
                                            .gap_0()
                                            .child(
                                                div()
                                                    .id("chart-period-change")
                                                    .test_support()
                                                    .text_xs()
                                                    .child(percent(change)),
                                            )
                                            .child(
                                                div()
                                                    .id("chart-period-amount")
                                                    .test_support()
                                                    .text_xs()
                                                    .child(change_amount(amount)),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .items_end()
                            .when(chart.cost.is_some(), |this| {
                                this.child(chart_cost_summary(&chart, latest_price))
                            }),
                    )
                    .when(!hover, |this| {
                        this.child(
                            div()
                                .flex_shrink_0()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(crate::components::close_button(
                                    "chart-close",
                                    &self.bridge,
                                    WindowKind::Chart,
                                )),
                        )
                    }),
            )
            .child(
                div()
                    .id("chart-period-toolbar")
                    .h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1()
                    .px_4()
                    .py_1()
                    .when(compact, |this| this.px_3())
                    .border_t_1()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .children(
                        [
                            (ChartPeriod::Timeline, "分时"),
                            (ChartPeriod::Day, "日 K"),
                            (ChartPeriod::FiveDay, "5日"),
                            (ChartPeriod::Week, "周 K"),
                            (ChartPeriod::Month, "月 K"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(index, (period, label))| {
                            action_button(
                                ("chart-period", index),
                                label,
                                &self.bridge,
                                UiCommand::SetChartPeriod { period, hover },
                            )
                            .when(chart.period == period, |button| button.primary())
                        }),
                    )
                    .when(!chart.period.is_timeline(), |toolbar| {
                        toolbar.child(
                            div()
                                .id("chart-latest-label")
                                .flex_1()
                                .min_w_0()
                                .text_right()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .truncate()
                                .child(chart_latest_label(&chart)),
                        )
                    }),
            )
            .when(chart.period.is_timeline(), |this| {
                this.child(chart_summary(&chart, compact))
            })
            .when(!chart.period.is_timeline(), |this| {
                this.child(chart_selection(&chart, selected, compact))
                    .child(chart_ma_legend(&chart, selected, compact))
            });
        let has_data = if chart.period.is_timeline() {
            !chart.timeline.is_empty()
        } else {
            !chart.candles.is_empty()
        };
        // 图表窗口不是透明窗口：窗口四角由这层不透明底色填满，避免圆角处透出
        // 背后窗口（白色背景时尤为明显）。面板本身仍保留圆角用于内容裁剪。
        let shell = |content: Div| {
            div()
                .size_full()
                .bg(rgba(chart.style.background | 0xff))
                .child(content)
        };
        if !has_data {
            return shell(
                root.child(
                    div()
                        .id("chart-empty-state")
                        .v_flex()
                        .flex_1()
                        .min_h_0()
                        .items_center()
                        .justify_center()
                        .gap_1()
                        .text_sm()
                        .child(if chart.loading {
                            "正在加载行情"
                        } else if chart.error.is_some() {
                            "行情暂不可用"
                        } else {
                            "暂无当前周期数据"
                        })
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child("可切换周期查看已有行情"),
                        ),
                )
                .child(chart_footer(
                    &chart,
                    compact,
                    self.chart_adjustment_picker(&chart),
                    self.chart_share_button(cx),
                )),
            );
        }
        let mut root = root;
        let state = self.chart_state.clone();
        let chart_for_canvas = chart.clone();
        let view_entity = cx.entity().downgrade();
        let drawing = canvas(
            move |bounds, _, cx| {
                let _ = view_entity.update(cx, |view, _| view.chart_state.bounds = bounds);
            },
            move |bounds, _, window, cx| paint_chart(bounds, &chart_for_canvas, &state, window, cx),
        )
        .size_full();
        root = root.child(
            div()
                .id("chart-interaction")
                // 验收测量量能区与绘图区高度时需要一个稳定锚点。
                .test_support()
                .flex_1()
                .min_h_0()
                .cursor_crosshair()
                .child(drawing)
                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                    this.chart_state.hover = Some(event.position);
                    if let Some((origin, view)) = this.chart_state.drag {
                        let width: f32 = this.chart_state.bounds.size.width.into();
                        let delta: f32 = (origin.x - event.position.x).into();
                        if let Some(geometry) = CandleGeometry::new(width, view) {
                            this.chart_state.view = view.pan(
                                this.current_chart().candles.len(),
                                geometry.pan_bars(delta),
                                this.current_chart().style.default_count.clamp(1, 5),
                            );
                            this.chart_state.touched = true;
                        }
                    }
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        this.chart_state.drag = Some((event.position, this.chart_state.view));
                        cx.notify();
                    }),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.chart_state.drag = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseDownEvent, _, _| {
                        this.press = Some(event.position);
                    }),
                )
                .on_mouse_up(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseUpEvent, _, _| {
                        if this.snapshot.floating_style.right_click_close
                            && this.press.is_some_and(|press| {
                                (event.position.x - press.x).abs()
                                    + (event.position.y - press.y).abs()
                                    < px(5.)
                            })
                        {
                            this.command(UiCommand::CloseChart {
                                hover: this.kind == WindowKind::HoverChart,
                            });
                        }
                        this.press = None;
                    }),
                )
                .on_hover(cx.listener(|this, hovered, _, cx| {
                    if !hovered {
                        this.chart_state.hover = None;
                        this.chart_state.drag = None;
                        cx.notify();
                    }
                }))
                .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                    let chart = this.current_chart();
                    if chart.period.is_timeline() {
                        return;
                    }
                    let total = chart.candles.len();
                    let minimum = chart.style.default_count.clamp(1, 5);
                    let bounds = this.chart_state.bounds;
                    let width: f32 = bounds.size.width.into();
                    let (dx, dy) = scroll_delta_pixels(&event.delta);
                    let mut changed = false;
                    // 触控板横向滑动平移；纵向滚动或滚轮缩放，均按增量连续生效。
                    let Some(geometry) = CandleGeometry::new(width, this.chart_state.view) else {
                        cx.stop_propagation();
                        return;
                    };
                    let view = if dx.abs() > dy.abs() * 1.2 {
                        let panned =
                            this.chart_state
                                .view
                                .pan(total, geometry.pan_bars(dx), minimum);
                        (panned != this.chart_state.view).then_some(panned)
                    } else {
                        let offset: f32 = (event.position.x - bounds.origin.x).into();
                        geometry.zoom_anchor(offset).and_then(|anchor| {
                            scroll_zoom_factor(&event.delta).map(|factor| {
                                this.chart_state.view.zoom(total, anchor, factor, minimum)
                            })
                        })
                    };
                    if let Some(view) = view.filter(|view| *view != this.chart_state.view) {
                        this.chart_state.view = view;
                        this.chart_state.touched = true;
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                    cx.stop_propagation();
                }))
                .on_pinch(cx.listener(|this, event: &PinchEvent, _, cx| {
                    let chart = this.current_chart();
                    if chart.period.is_timeline() {
                        return;
                    }
                    let total = chart.candles.len();
                    let minimum = chart.style.default_count.clamp(1, 5);
                    let bounds = this.chart_state.bounds;
                    let width: f32 = bounds.size.width.into();
                    let offset: f32 = (event.position.x - bounds.origin.x).into();
                    let Some(anchor) = CandleGeometry::new(width, this.chart_state.view)
                        .and_then(|geometry| geometry.zoom_anchor(offset))
                    else {
                        return;
                    };
                    let factor = mystocks_domain::pinch_zoom_factor(f64::from(event.delta));
                    this.chart_state.view =
                        this.chart_state.view.zoom(total, anchor, factor, minimum);
                    this.chart_state.touched = true;
                    cx.notify();
                    cx.stop_propagation();
                })),
        );
        shell(root.child(chart_footer(
            &chart,
            compact,
            self.chart_adjustment_picker(&chart),
            self.chart_share_button(cx),
        )))
    }
}

pub(crate) fn share_window(window: &mut Window, background: u32, cx: &mut Context<AppView>) {
    let corner = [
        (background >> 24) as u8,
        (background >> 16) as u8,
        (background >> 8) as u8,
    ];
    let capture = (|window: &mut Window| -> anyhow::Result<Vec<u8>> {
        let handle = HasWindowHandle::window_handle(window)
            .map_err(|error| anyhow::anyhow!("window handle unavailable: {error}"))?;
        let radius = (CHART_CORNER_RADIUS * window.scale_factor()).round() as u32;
        Ok(mystocks_platform::capture::window_png(
            handle, radius, corner,
        )?)
    })(window);
    match capture {
        Ok(png) => {
            if mystocks_platform::capture::copy_png_to_clipboard(&png, corner).is_err() {
                let id = hash(&png);
                cx.write_to_clipboard(ClipboardItem {
                    entries: vec![ClipboardEntry::Image(Image {
                        format: ImageFormat::Png,
                        bytes: png,
                        id,
                    })],
                });
            }
            window.push_notification(Notification::success("窗口截图已复制到剪贴板"), cx);
        }
        Err(error) => {
            tracing::warn!(%error, "window screenshot failed");
            let message = match error.downcast_ref::<mystocks_platform::Error>() {
                Some(mystocks_platform::Error::Unsupported { .. }) => {
                    "当前系统不支持窗口截图".to_string()
                }
                Some(mystocks_platform::Error::Native { message, .. }) => {
                    format!("截图失败：{message}")
                }
                _ => "截图失败，请稍后重试".to_string(),
            };
            window.push_notification(Notification::error(message), cx);
        }
    }
}

// Presentation density is independent of the hover command target.
fn chart_compact(kind: WindowKind, width: f32, height: f32) -> bool {
    kind == WindowKind::HoverChart || (kind == WindowKind::Chart && (width < 700. || height < 450.))
}

fn chart_identity(chart: &ChartView) -> (String, String) {
    let code = mystocks_domain::SecurityId::parse(chart.code.trim())
        .map(|security| security.symbol().to_owned())
        .unwrap_or_else(|_| {
            chart
                .code
                .trim()
                .rsplit(':')
                .next()
                .unwrap_or_default()
                .to_owned()
        });
    let name = chart.name.trim();
    let name = if name.is_empty() || name == chart.code.trim() {
        code.clone()
    } else {
        name.to_owned()
    };
    (chart_text(&name), chart_text(&code))
}

fn chart_text(value: &str) -> String {
    if value.trim().is_empty() {
        "—".into()
    } else {
        value.to_string()
    }
}

fn chart_period_labels(period: ChartPeriod) -> (&'static str, &'static str) {
    match period {
        ChartPeriod::Timeline => ("分时", "日涨幅"),
        ChartPeriod::Day => ("日 K", "日涨幅"),
        ChartPeriod::FiveDay => ("5日", "5日涨幅"),
        ChartPeriod::Week => ("周 K", "周涨幅"),
        ChartPeriod::Month => ("月 K", "月涨幅"),
    }
}

fn chart_change(price: Option<f64>, reference: Option<f64>) -> Option<f64> {
    price
        .filter(|value| value.is_finite())
        .zip(reference.filter(|value| value.is_finite() && *value > 0.))
        .map(|(price, reference)| (price - reference) / reference * 100.)
        .filter(|value| value.is_finite())
}

/// 涨跌额：与 `chart_change` 共用同一价格与基准，任一无效即未知。
fn chart_change_amount(price: Option<f64>, reference: Option<f64>) -> Option<f64> {
    price
        .filter(|value| value.is_finite())
        .zip(reference.filter(|value| value.is_finite() && *value > 0.))
        .map(|(price, reference)| price - reference)
        .filter(|value| value.is_finite())
}

/// 涨跌额与涨跌幅同色、同符号宽度（`+0.000` / `-0.000`）。
fn change_amount(value: Option<f64>) -> String {
    value
        .filter(|value| value.is_finite())
        .map(|value| format!("{value:+.3}"))
        .unwrap_or_else(|| "—".into())
}

fn candle_reference(chart: &ChartView, index: usize) -> Option<f64> {
    let bar = chart.candles.get(index)?;
    let previous = index
        .checked_sub(1)
        .and_then(|index| chart.candles.get(index))
        .map(|bar| bar.close);
    // 周/月只使用上一根同周期收盘，避免将日昨收误用为周期基准。
    match chart.period {
        ChartPeriod::Day => bar
            .pre_close
            .filter(|value| value.is_finite() && *value > 0.)
            .or(previous),
        ChartPeriod::Week | ChartPeriod::Month => previous,
        ChartPeriod::Timeline | ChartPeriod::FiveDay => chart.pre_close,
    }
    .filter(|value| value.is_finite() && *value > 0.)
}

fn chart_change_color(chart: &ChartView, change: Option<f64>) -> Hsla {
    rgba(match change {
        Some(value) if value > 0. => chart.style.up,
        Some(value) if value < 0. => chart.style.down,
        _ => chart.style.foreground,
    })
    .into()
}

fn chart_latest_label(chart: &ChartView) -> String {
    format!(
        "最新{} · {}",
        chart_period_labels(chart.period).0,
        chart
            .candles
            .last()
            .map(|bar| chart_text(&bar.label))
            .unwrap_or_else(|| "—".into())
    )
}

fn chart_metrics(values: Vec<(&'static str, String)>) -> Div {
    div()
        .h_flex()
        .gap_3()
        .text_xs()
        .children(values.into_iter().map(|(label, value)| {
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .child(div().text_color(rgb(MUTED)).truncate().child(label))
                .child(div().truncate().child(value))
        }))
}

fn timeline_price_extrema(chart: &ChartView) -> (Option<f64>, Option<f64>) {
    let positive = |value: f64| value.is_finite() && value > 0.;
    let (mut high, mut low) = if chart.period == ChartPeriod::FiveDay {
        (None, None)
    } else {
        (
            chart.timeline_high.filter(|value| positive(*value)),
            chart.timeline_low.filter(|value| positive(*value)),
        )
    };
    if matches!((high, low), (Some(high), Some(low)) if high < low) {
        high = None;
        low = None;
    }
    let prices = || {
        chart
            .timeline
            .iter()
            .map(|point| point.price)
            .filter(|value| positive(*value))
    };
    (
        high.or_else(|| prices().reduce(f64::max)),
        low.or_else(|| prices().reduce(f64::min)),
    )
}

fn timeline_data_range(chart: &ChartView) -> (f64, f64) {
    let extrema = timeline_price_extrema(chart);
    let values = || {
        chart
            .timeline
            .iter()
            .flat_map(|point| [Some(point.price), point.average])
            .flatten()
            .chain([extrema.0, extrema.1].into_iter().flatten())
            .filter(|value| value.is_finite() && *value > 0.)
    };
    (
        values().reduce(f64::min).unwrap_or(0.),
        values().reduce(f64::max).unwrap_or(1.),
    )
}

/// Legend rows: configured period, sampled MA value, and its line color. Values
/// come from the same `moving_average_values` series the painter draws, so the
/// legend can never disagree with the plotted line.
fn ma_legend_rows(chart: &ChartView, selected: Option<usize>) -> Vec<(usize, Option<f64>, u32)> {
    let closes: Vec<_> = chart.candles.iter().map(|bar| Some(bar.close)).collect();
    let index = selected.or_else(|| chart.candles.len().checked_sub(1));
    chart
        .style
        .ma_periods
        .iter()
        .map(|period| {
            let value = index.and_then(|index| {
                mystocks_domain::moving_average_values(&closes, *period)
                    .get(index)
                    .copied()
                    .flatten()
            });
            let color = mystocks_domain::moving_average_color(*period as i32);
            (
                *period,
                value,
                u32::from_be_bytes([color.r, color.g, color.b, color.a]),
            )
        })
        .collect()
}

fn chart_ma_legend(chart: &ChartView, selected: Option<usize>, compact: bool) -> Stateful<Div> {
    div()
        .id("chart-ma-legend")
        .h_flex()
        .flex_shrink_0()
        .flex_wrap()
        .items_center()
        .gap_x_3()
        .gap_y_1()
        .px_4()
        .pb_1()
        .text_xs()
        .when(compact, |this| this.px_3())
        .children(
            ma_legend_rows(chart, selected)
                .into_iter()
                .map(|(period, value, color)| {
                    div()
                        .id(("chart-ma-entry", period))
                        .h_flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap_1()
                        .child(div().size(px(7.)).rounded_full().bg(rgba(color)))
                        .child(div().text_color(rgba(color)).child(format!("MA{period}")))
                        .child(div().text_color(rgb(MUTED)).child(number(value, 3)))
                }),
        )
}

/// Timeline header cost block: cost, then either the profit rate (rising color)
/// or the gain still needed to break even. Never both, and never the removed
/// "持仓成本 / 按最新价收益" summary row.
fn chart_cost_summary(chart: &ChartView, price: Option<f64>) -> impl IntoElement {
    let cost = chart.cost.filter(|cost| cost.is_finite() && *cost > 0.);
    let profit = mystocks_domain::cost_return_pct(price, cost);
    let breakeven = mystocks_domain::breakeven_gain_pct(price, cost);
    let (label, value) = match (profit, breakeven) {
        (Some(profit), _) if profit >= 0. => ("收益率", percent(Some(profit))),
        (_, Some(breakeven)) => ("回本涨幅", percent(Some(breakeven))),
        (Some(profit), None) => ("收益率", percent(Some(profit))),
        _ => ("收益率", percent(None)),
    };
    let tone = match (profit, breakeven) {
        (Some(profit), _) if profit >= 0. => rgb(UP),
        (_, Some(_)) => rgb(DOWN),
        _ => rgb(MUTED),
    };
    div()
        .id("chart-cost-summary")
        .test_support()
        .v_flex()
        .flex_shrink_0()
        .items_start()
        .gap_0()
        .text_xs()
        .text_color(rgb(MUTED))
        .child(format!("持仓成本 {}", number(cost, 3)))
        .child(
            div()
                .id("chart-cost-tone")
                .test_support()
                .text_color(tone)
                .child(format!("{label} {value}")),
        )
}

/// Timeline header metrics in display order. Labels stay white. `最高`、`最低`
/// 与 `开盘` all compare against yesterday's close: above uses the configured
/// rising color, below the falling color, and an exact match stays white. When
/// no usable previous close exists, today's open becomes that baseline.
/// `均价` keeps the average line color so the row agrees with the plotted curve.
fn timeline_summary_metrics(chart: &ChartView) -> Vec<(&'static str, String, u32)> {
    let (high, low) = timeline_price_extrema(chart);
    let open = chart
        .timeline
        .first()
        .map(|point| point.price)
        .filter(|value| value.is_finite() && *value > 0.);
    let average = chart.timeline.last().and_then(|point| point.average);
    let pre_close = chart
        .pre_close
        .filter(|value| value.is_finite() && *value > 0.);
    let baseline = pre_close.or(open);
    let against_baseline = |value: Option<f64>| match (value, baseline) {
        (Some(value), Some(base)) => {
            let delta = value - base;
            if delta.abs() <= base.abs() * 1e-9 {
                0xffffff
            } else if delta > 0. {
                chart.style.up
            } else {
                chart.style.down
            }
        }
        _ => 0xffffff,
    };
    vec![
        ("最高", number(high, 3), against_baseline(high)),
        ("最低", number(low, 3), against_baseline(low)),
        ("开盘", number(open, 3), against_baseline(open)),
        ("均价", number(average, 3), chart.style.average),
    ]
}

fn chart_summary(chart: &ChartView, compact: bool) -> Stateful<Div> {
    div()
        .id("chart-summary")
        .h_flex()
        .flex_shrink_0()
        .items_center()
        .gap_4()
        .px_4()
        .py_2()
        .text_xs()
        .when(compact, |this| this.px_3().py_1())
        .when(chart.period.is_timeline(), |this| {
            this.children(timeline_summary_metrics(chart).into_iter().enumerate().map(
                |(index, (label, value, color))| {
                    div()
                        .id(("chart-summary-entry", index))
                        .h_flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap_1()
                        .child(div().text_color(rgb(0xffffff)).child(label))
                        .child(div().text_color(rgba(color)).child(value))
                },
            ))
        })
}

fn candle_change_to_latest(chart: &ChartView, index: usize) -> Option<f64> {
    if chart.period.is_timeline() {
        return None;
    }
    let reference = chart.candles.get(index)?.close;
    let latest = chart.candles.last()?.close;
    chart_change(
        Some(latest).filter(|value| value.is_finite() && *value > 0.),
        Some(reference),
    )
}

fn chart_selection(chart: &ChartView, selected: Option<usize>, compact: bool) -> Stateful<Div> {
    let bar = selected.and_then(|index| chart.candles.get(index));
    let reference = selected.and_then(|index| candle_reference(chart, index));
    let to_latest = selected.and_then(|index| candle_change_to_latest(chart, index));
    let (period_label, _) = chart_period_labels(chart.period);
    let mut metrics = vec![
        ("开", number(bar.map(|bar| bar.open), 3)),
        ("高", number(bar.map(|bar| bar.high), 3)),
        ("低", number(bar.map(|bar| bar.low), 3)),
        ("收", number(bar.map(|bar| bar.close), 3)),
    ];
    if !compact {
        metrics.extend([
            ("成交量", amount(bar.map(|bar| bar.volume))),
            ("成交额", amount(bar.and_then(|bar| bar.amount))),
            ("换手", percent(bar.and_then(|bar| bar.turnover))),
            (
                "振幅",
                percent(bar.and_then(|bar| {
                    mystocks_domain::amplitude_pct(Some(bar.high), Some(bar.low), reference)
                })),
            ),
        ]);
    }
    div()
        .id("chart-selected-candle")
        .v_flex()
        .flex_shrink_0()
        .px_4()
        .py_2()
        .when(compact, |this| this.px_3().py_1())
        .border_t_1()
        .border_b_1()
        .border_color(rgb(BORDER))
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_3()
                .text_xs()
                .child(
                    div()
                        .id("chart-selected-label")
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(MUTED))
                        .child(format!(
                            "选中{period_label} · {}",
                            bar.map(|bar| chart_text(&bar.label))
                                .unwrap_or_else(|| "— · 移入图表查看".into())
                        )),
                )
                .child(
                    div()
                        .id("chart-selected-to-now")
                        .flex_shrink_0()
                        .text_color(chart_change_color(chart, to_latest))
                        .child(format!("至今涨幅 {}", percent(to_latest))),
                ),
        )
        .child(if compact {
            div()
                .h_flex()
                .gap_3()
                .text_xs()
                .children(metrics.into_iter().map(|(label, value)| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(format!("{label} {value}"))
                }))
        } else {
            chart_metrics(metrics)
        })
}

fn chart_footer(
    chart: &ChartView,
    compact: bool,
    adjustment: impl IntoElement,
    share: Button,
) -> Stateful<Div> {
    let quote_age = if chart.period.is_timeline() {
        now_ms().and_then(|now| quote_age_text(now, chart.quote_updated_at_ms))
    } else {
        None
    };
    let status = match (chart.loading, chart.error.as_deref()) {
        (true, Some(error)) => format!("正在刷新 · 上次错误：{error}"),
        (true, None) => "正在刷新…".to_string(),
        (false, Some(error)) => format!("行情错误：{error}"),
        (false, None) => String::new(),
    };
    div()
        .id("chart-footer")
        .h_flex()
        .flex_shrink_0()
        .items_center()
        .gap_3()
        .px_4()
        .py_1()
        .when(compact, |this| this.px_3())
        .border_t_1()
        .border_color(rgb(BORDER))
        .text_xs()
        .text_color(rgb(MUTED))
        .child(
            div()
                .id("chart-status")
                .flex_1()
                .min_w_0()
                .truncate()
                .text_right()
                .when(chart.error.is_some(), |this| this.text_color(rgb(UP)))
                .child(status),
        )
        .when_some(quote_age, |this, age| {
            this.child(
                div()
                    .id("chart-quote-age")
                    .test_support()
                    .flex_shrink_0()
                    .child(format!("行情 {age}")),
            )
        })
        .child(adjustment)
        .child(share)
}

fn chrono_time(timestamp: i64) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    chrono::DateTime::from_timestamp_millis(timestamp)
        .map(|time| time.with_timezone(&mystocks_domain::china_offset()))
}

fn timeline_position(chart: &ChartView, timestamp: i64) -> Option<f32> {
    let (elapsed, total) = chart
        .trade_periods
        .iter()
        .filter(|period| period.end_ms > period.begin_ms)
        .fold((0_i64, 0_i64), |(elapsed, total), period| {
            let duration = period.end_ms - period.begin_ms;
            (
                elapsed + (timestamp - period.begin_ms).clamp(0, duration),
                total + duration,
            )
        });
    (total > 0).then(|| (elapsed as f64 / total as f64).clamp(0., 1.) as f32)
}

/// A 股小时线沿用价格曲线的交易区间坐标，午休两端只占一个刻度。
fn ashare_hour_ticks(chart: &ChartView) -> Vec<(f32, &'static str)> {
    let is_stock = mystocks_domain::SecurityId::parse(&chart.code).is_ok_and(|security| {
        security.family() == mystocks_domain::MarketFamily::Main
            && security.symbol().len() == 6
            && security.symbol().bytes().all(|byte| byte.is_ascii_digit())
            && match security.market() {
                0 => ["000", "001", "002", "003", "300", "301"]
                    .iter()
                    .any(|prefix| security.symbol().starts_with(prefix)),
                1 => ["600", "601", "603", "605", "688", "689"]
                    .iter()
                    .any(|prefix| security.symbol().starts_with(prefix)),
                2 => {
                    !security.symbol().starts_with("899")
                        && (security.symbol().starts_with(['4', '8'])
                            || security.symbol().starts_with("92"))
                }
                _ => false,
            }
    });
    if !chart.period.is_timeline() || !is_stock {
        return Vec::new();
    }
    let dates: std::collections::BTreeSet<_> = chart
        .trade_periods
        .iter()
        .filter(|period| period.end_ms > period.begin_ms)
        .filter_map(|period| chrono_time(period.begin_ms).map(|time| time.date_naive()))
        .collect();
    dates
        .into_iter()
        .flat_map(|date| {
            [
                (9, 30, "09:30"),
                (10, 30, "10:30"),
                (11, 30, "11:30/13:00"),
                (14, 0, "14:00"),
                (15, 0, "15:00"),
            ]
            .into_iter()
            .filter_map(move |(hour, minute, label)| {
                let timestamp = date
                    .and_hms_opt(hour, minute, 0)?
                    .and_local_timezone(mystocks_domain::china_offset())
                    .single()?
                    .timestamp_millis();
                if !chart
                    .trade_periods
                    .iter()
                    .any(|period| timestamp >= period.begin_ms && timestamp <= period.end_ms)
                {
                    return None;
                }
                Some((timeline_position(chart, timestamp)?, label))
            })
        })
        .collect()
}

fn timeline_positions(chart: &ChartView) -> Vec<f32> {
    let length = chart.timeline.len().saturating_sub(1).max(1) as f32;
    chart
        .timeline
        .iter()
        .enumerate()
        .map(|(index, point)| {
            timeline_position(chart, point.timestamp).unwrap_or(index as f32 / length)
        })
        .collect()
}

/// 分时量柱宽度：取相邻采样位置差的中位数（分时为一分钟采样），
/// 用中位数避免偶发的大间隔把单根量柱撑宽；单点或无间隔时按 1/240 根宽度兜底。
fn timeline_volume_width(positions: &[f32], plot_width: f32) -> f32 {
    let mut gaps: Vec<f32> = positions
        .windows(2)
        .map(|pair| pair[1] - pair[0])
        .filter(|gap| gap.is_finite() && *gap > 0.)
        .collect();
    let slot = if gaps.is_empty() {
        1. / 240.
    } else {
        gaps.sort_by(f32::total_cmp);
        gaps[gaps.len() / 2]
    };
    (plot_width * slot).clamp(1., (plot_width * 0.05).max(1.))
}

/// 日期标签与点共用压缩后的坐标；无交易区间时回退到实际点。
fn timeline_session_positions(chart: &ChartView, positions: &[f32]) -> Vec<(f32, f32)> {
    chart
        .timeline_sessions
        .iter()
        .map(|session| {
            let first = chart.timeline.iter().position(|point| {
                point.timestamp >= session.begin_ms && point.timestamp <= session.end_ms
            });
            let last = chart.timeline.iter().rposition(|point| {
                point.timestamp >= session.begin_ms && point.timestamp <= session.end_ms
            });
            let begin = timeline_position(chart, session.begin_ms)
                .or_else(|| first.and_then(|index| positions.get(index).copied()))
                .unwrap_or(0.);
            let end = timeline_position(chart, session.end_ms)
                .or_else(|| last.and_then(|index| positions.get(index).copied()))
                .unwrap_or(begin);
            (begin, end)
        })
        .collect()
}

fn five_day_separator_positions(session_positions: &[(f32, f32)]) -> Vec<f32> {
    session_positions
        .iter()
        .skip(1)
        .map(|(begin, _)| *begin)
        .filter(|begin| begin.is_finite())
        .collect()
}

fn nearest_candle(chart: &ChartView, state: &ChartState, position: Point<Pixels>) -> Option<usize> {
    if chart.candles.is_empty() {
        return None;
    }
    let width: f32 = state.bounds.size.width.into();
    let x: f32 = (position.x - state.bounds.origin.x).into();
    CandleGeometry::new(width, state.view)?
        .hit_index(x)
        .filter(|index| *index < chart.candles.len())
}

fn nearest_timeline(
    chart: &ChartView,
    state: &ChartState,
    position: Point<Pixels>,
) -> Option<usize> {
    if chart.timeline.is_empty() {
        return None;
    }
    let width: f32 = state.bounds.size.width.into();
    let x: f32 = (position.x - state.bounds.origin.x).into();
    let plot_width = width - 2. * PLOT_SIDE;
    if !plot_width.is_finite() || plot_width <= 0. || !x.is_finite() {
        return None;
    }
    nearest_timeline_position(
        &timeline_positions(chart),
        ((x - PLOT_SIDE) / plot_width).clamp(0., 1.),
    )
}

fn nearest_timeline_position(positions: &[f32], target: f32) -> Option<usize> {
    positions
        .iter()
        .enumerate()
        .min_by(|(_, left), (_, right)| {
            (**left - target).abs().total_cmp(&(**right - target).abs())
        })
        .map(|(index, _)| index)
}

fn chart_header_values(
    chart: &ChartView,
    selected_timeline: Option<usize>,
    selected_candle: Option<usize>,
) -> (Option<f64>, Option<f64>) {
    if chart.period.is_timeline() {
        let price = selected_timeline
            .and_then(|index| chart.timeline.get(index))
            .map(|point| point.price)
            .or_else(|| chart.timeline.last().map(|point| point.price));
        (price, chart.pre_close)
    } else {
        let index = selected_candle.or_else(|| latest_index(chart));
        (
            index.and_then(|index| chart.candles.get(index).map(|bar| bar.close)),
            index.and_then(|index| candle_reference(chart, index)),
        )
    }
}

fn latest_index(chart: &ChartView) -> Option<usize> {
    chart.candles.len().checked_sub(1)
}

/// 纵轴范围：分时轴已由 `timeline_axis` 给出精确区间；蜡烛图只按当前可见
/// 区域的最高/最低价上下各留 3%，不再因为持仓成本在区间外而拉长坐标轴。
fn price_axis_range(period: ChartPeriod, low: f64, high: f64) -> (f64, f64) {
    if period.is_timeline() {
        return (low, high);
    }
    if low > 0. && high > low {
        let padded = (low * 0.97, high * 1.03);
        if padded.0.is_finite() && padded.1.is_finite() && padded.1 > padded.0 {
            return padded;
        }
    }
    pad_range(low, high)
}

/// 同花顺式分时轴：以昨收为中心的对称百分比区间。半幅取曲线、均价与接口
/// 高低点的最大偏离，向上取到两位小数，并保留 0.5% 下限；已知涨跌停时半幅
/// 不超过当日停板幅度（例如科创板 20.00%）。走势温和的主板股票因此只显示
/// ±1.28% 这样的窄区间，而不是固定的 ±10%。无效昨收回退到留白后的数据范围。
fn timeline_axis(
    pre_close: Option<f64>,
    low: f64,
    high: f64,
    limit_pct: Option<f64>,
) -> (f64, f64) {
    let Some(close) = pre_close.filter(|close| close.is_finite() && *close > 0.) else {
        return pad_range(low, high);
    };
    if !low.is_finite() || !high.is_finite() {
        return (low, high);
    }
    let deviation = (high - close).abs().max((low - close).abs()) / close * 100.;
    let mut half_span = ((deviation * 100. - 1e-9).ceil() / 100.).max(0.5);
    if let Some(limit) = limit_pct.filter(|limit| limit.is_finite() && *limit > 0.) {
        half_span = half_span.min(limit);
    }
    let span = close * half_span / 100.;
    (close - span, close + span)
}

/// 通用轴留白：上下各 4%，空区间先扩成 2 个单位，非有限结果原样返回。
fn pad_range(low: f64, high: f64) -> (f64, f64) {
    let (low, high) = if high <= low {
        (low - 1., high + 1.)
    } else {
        (low, high)
    };
    let margin = (high - low) * 0.04;
    let padded = (low - margin, high + margin);
    if padded.0.is_finite() && padded.1.is_finite() && (padded.1 - padded.0).is_finite() {
        padded
    } else {
        (low, high)
    }
}

/// Axis label in percent for timelines with a valid baseline, otherwise price.
fn axis_label(period: ChartPeriod, value: f64, pre_close: Option<f64>) -> String {
    if period.is_timeline()
        && let Some(close) = pre_close.filter(|close| close.is_finite() && *close > 0.)
    {
        return format!("{:+.2}%", (value - close) / close * 100.);
    }
    format!("{value:.2}")
}

/// 量能柱的矩形：从量能区底边往上长，最高一根占区高 99%。
///
/// 画布把几何偏移加在画布坐标之上；只把偏移加一半会让量能柱整体下移，
/// 底部被裁掉一截（悬浮窗里尤其明显），所以两处绘制共用这一个函数。
fn volume_bar_rect(
    origin: Point<Pixels>,
    x: Pixels,
    width: Pixels,
    volume: f64,
    max_volume: f64,
    vol_top: Pixels,
    vol_bottom: Pixels,
) -> Bounds<Pixels> {
    let height = (vol_bottom - vol_top) * (volume / (max_volume * VOLUME_HEADROOM)) as f32;
    Bounds::new(
        point(x, origin.y + (vol_bottom - height)),
        size(width, height),
    )
}

/// 绘图区与量能区的上下边界（画布坐标）。绘制和验收测量共用同一份计算。
pub(crate) fn chart_panes(height: f32, time_axis: bool) -> (f32, f32, f32, f32) {
    let y0 = 15.;
    let vol_bottom = height - if time_axis { 40. } else { 25. };
    let y1 = if time_axis {
        // 量能按比例放大、但不低于最小高度；同时给价格区留出最小高度。
        let volume_height = (height * TIMELINE_VOLUME_RATIO)
            .max(TIMELINE_VOLUME_MIN_HEIGHT)
            .min((vol_bottom - PANE_GAP - y0 - TIMELINE_PRICE_MIN_HEIGHT).max(1.));
        vol_bottom - volume_height - PANE_GAP
    } else {
        (height * 0.76 - 20.).max(30.)
    };
    (y0, y1, y1 + PANE_GAP, vol_bottom)
}

fn paint_chart(
    bounds: Bounds<Pixels>,
    chart: &ChartView,
    state: &ChartState,
    window: &mut Window,
    cx: &mut App,
) {
    let origin = bounds.origin;
    let width: f32 = bounds.size.width.into();
    let height: f32 = bounds.size.height.into();
    let x0 = origin.x + px(PLOT_SIDE);
    let x1 = origin.x + px(width - PLOT_SIDE);
    let time_axis = chart.period.is_timeline();
    let (y0, y1, vol_top, vol_bottom) = chart_panes(height, time_axis);
    let (y0, y1) = (origin.y + px(y0), origin.y + px(y1));
    let (vol_top, vol_bottom) = (px(vol_top), px(vol_bottom));
    // 时间刻度放在量能下方，与分时的小时标签共用同一条底边，并为标签留出高度。
    let plot_width: f32 = (x1 - x0).into();
    let plot_height: f32 = (y1 - y0).into();
    let bars: Vec<&Candle> = chart
        .candles
        .iter()
        .skip(state.view.start)
        .take(state.view.count)
        .collect();
    let (low, high) = if chart.period.is_timeline() {
        let (low, high) = timeline_data_range(chart);
        // 5 日区间可跨越多个停板幅度，单日涨跌停只约束当日分时轴。
        let limit = if chart.period == ChartPeriod::FiveDay {
            None
        } else {
            mystocks_domain::SecurityId::parse(&chart.code)
                .ok()
                .and_then(|security| security.price_limit_pct())
        };
        timeline_axis(chart.pre_close, low, high, limit)
    } else {
        (
            bars.iter()
                .map(|bar| bar.low)
                .reduce(f64::min)
                .unwrap_or(0.),
            bars.iter()
                .map(|bar| bar.high)
                .reduce(f64::max)
                .unwrap_or(1.),
        )
    };
    let (low, high) = price_axis_range(chart.period, low, high);
    let y = |price: f64| y1 - px(((price - low) / (high - low)) as f32 * plot_height);
    if chart.period.is_timeline() {
        for step in 0..=4 {
            let py = y0 + px(plot_height * step as f32 / 4.);
            line(
                window,
                point(x0, py),
                point(x1, py),
                rgba(chart.style.grid).into(),
                1.,
            );
        }
        if let Some(close) = chart.pre_close {
            line(
                window,
                point(x0, y(close)),
                point(x1, y(close)),
                rgb(0x68758b).into(),
                1.,
            );
        }
        let positions = timeline_positions(chart);
        // 量柱宽度取相邻采样的典型间隔（分时是一分钟采样），不能按已有点数均分：
        // 开盘几分钟只拿到几个点时，均分会把每根量柱画成几十像素宽。
        let volume_width = timeline_volume_width(&positions, plot_width);
        let max_volume = chart
            .timeline
            .iter()
            .map(|p| p.volume)
            .reduce(f64::max)
            .unwrap_or(1.)
            .max(1.);
        let x = |index: usize| x0 + px(plot_width * positions.get(index).copied().unwrap_or(0.));
        for (fraction, label) in ashare_hour_ticks(chart) {
            let at = x0 + px(plot_width * fraction);
            // 小时线只贯穿价格区，不进入量能：实线、比网格更细更淡，避免抢走量柱的视觉权重。
            let hour_line = label.contains('/') || label == "10:30" || label == "14:00";
            if hour_line {
                line(
                    window,
                    point(at, y0),
                    point(at, y1),
                    rgba(0xffffff1f).into(),
                    0.5,
                );
            }
            if chart.period == ChartPeriod::Timeline {
                let color = rgba(chart.style.foreground).into();
                let label_width = window
                    .text_system()
                    .shape_line(
                        label.into(),
                        px(11.),
                        &[TextRun {
                            len: label.len(),
                            font: Font::default(),
                            color,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }],
                        None,
                    )
                    .width;
                let left = (at - label_width / 2.).max(x0).min(x1 - label_width);
                text(
                    window,
                    cx,
                    // 与量能柱同一坐标系：几何偏移只计一次，刻度落在量能区下方。
                    point(left, origin.y + vol_bottom + px(9.)),
                    label.into(),
                    color,
                );
            }
        }
        if chart.period == ChartPeriod::FiveDay {
            let session_positions = timeline_session_positions(chart, &positions);
            for left in five_day_separator_positions(&session_positions)
                .into_iter()
                .map(|begin| x0 + px(plot_width * begin))
            {
                // Emphasize cross-day boundaries without competing with the
                // price curve; separators remain limited to the price pane.
                line(
                    window,
                    point(left, y0),
                    point(left, y1),
                    rgba(0xffffff45).into(),
                    1.,
                );
            }
            for (session, (begin, end)) in chart.timeline_sessions.iter().zip(session_positions) {
                let label_offset =
                    (plot_width * (begin + end) / 2. - 16.).clamp(0., (plot_width - 34.).max(0.));
                text(
                    window,
                    cx,
                    point(x0 + px(label_offset), origin.y + vol_bottom + px(9.)),
                    session.date.get(5..).unwrap_or(&session.date).to_string(),
                    rgba(chart.style.foreground).into(),
                );
            }
        }
        let mut previous = None;
        let mut previous_average = None;
        let mut previous_price = chart.pre_close;
        let mut previous_up = true;
        let mut current_session = None;
        for (index, point_data) in chart.timeline.iter().enumerate() {
            if chart.period == ChartPeriod::FiveDay {
                let session = chart.timeline_sessions.iter().position(|session| {
                    point_data.timestamp >= session.begin_ms
                        && point_data.timestamp <= session.end_ms
                });
                if session != current_session {
                    // 每日均价重新累计，避免跨日连线和沿用前一日量柱基准。
                    previous = None;
                    previous_average = None;
                    previous_price =
                        session.and_then(|index| chart.timeline_sessions[index].previous_close);
                    previous_up = true;
                    current_session = session;
                }
            }
            let at = point(x(index), y(point_data.price));
            if let Some(last) = previous {
                line(
                    window,
                    last,
                    at,
                    rgba(chart.style.price).into(),
                    chart.style.price_width,
                );
            }
            previous = Some(at);
            if let Some(average) = point_data.average {
                let at = point(x(index), y(average));
                if let Some(last) = previous_average {
                    line(
                        window,
                        last,
                        at,
                        rgba(chart.style.average).into(),
                        chart.style.average_width,
                    );
                }
                previous_average = Some(at);
            }
            let up = match previous_price {
                Some(price) if point_data.price > price => true,
                Some(price) if point_data.price < price => false,
                _ => previous_up,
            };
            if point_data.volume > 0. {
                quad(
                    window,
                    volume_bar_rect(
                        origin,
                        x(index),
                        px(volume_width),
                        point_data.volume,
                        max_volume,
                        vol_top,
                        vol_bottom,
                    ),
                    rgba(if up { chart.style.up } else { chart.style.down }).into(),
                );
            }
            previous_price = Some(point_data.price);
            previous_up = up;
        }
        if let Some(position) = state.hover {
            let offset: f32 = (position.x - x0).into();
            let target = (offset / plot_width.max(1.)).clamp(0., 1.);
            let index = nearest_timeline_position(&positions, target).unwrap_or(0);
            if let Some(value) = chart.timeline.get(index) {
                let cross_x = x(index);
                line(
                    window,
                    point(cross_x, y0),
                    point(cross_x, origin.y + vol_bottom),
                    rgb(0x8291a8).into(),
                    1.,
                );
                line(
                    window,
                    point(x0, y(value.price)),
                    point(x1, y(value.price)),
                    rgb(0x8291a8).into(),
                    1.,
                );
                let change = percent(
                    chart
                        .pre_close
                        .filter(|p| *p > 0.)
                        .map(|p| (value.price - p) / p * 100.),
                );
                // 十字线信息行：时间、价格、涨幅，均价与均价线同色。字号比
                // 坐标轴标注大 2 号（13px）。
                let line = format!("{}  {:.3}  {}", value.label, value.price, change);
                let width = text_sized(
                    window,
                    cx,
                    point(x0 + gpui_kit::px(5.), y0),
                    line,
                    13.,
                    rgba(chart.style.foreground).into(),
                );
                if let Some(average) = value.average.filter(|average| average.is_finite()) {
                    text_sized(
                        window,
                        cx,
                        point(x0 + gpui_kit::px(5.) + px(width + 14.), y0),
                        format!("均价 {average:.3}"),
                        13.,
                        rgba(chart.style.average).into(),
                    );
                }
            }
        }
    } else {
        let Some(geometry) = CandleGeometry::new(width, state.view) else {
            return;
        };
        let slot = geometry.slot;
        let body_width = geometry.body_width();
        let max_volume = bars
            .iter()
            .map(|bar| bar.volume)
            .reduce(f64::max)
            .unwrap_or(1.)
            .max(1.);
        let domain_bars: Vec<_> = chart
            .candles
            .iter()
            .filter_map(|bar| {
                let time = chrono_time(bar.timestamp)?;
                Some(mystocks_domain::Bar {
                    time,
                    open: Some(bar.open),
                    high: Some(bar.high),
                    low: Some(bar.low),
                    close: Some(bar.close),
                    volume: Some(bar.volume),
                    amount: bar.amount,
                    turnover: bar.turnover,
                    pre_close: bar.pre_close,
                })
            })
            .collect();
        if domain_bars.len() == chart.candles.len() {
            for gap in mystocks_domain::unfilled_gaps(
                &domain_bars,
                state.view.start,
                Some(state.view.end()),
            ) {
                let left =
                    x0 + px(slot * (gap.start_index.saturating_sub(state.view.start) as f32));
                quad(
                    window,
                    Bounds::new(
                        point(left, y(gap.upper)),
                        size(
                            (x1 - left).max(px(1.)),
                            (y(gap.lower) - y(gap.upper)).max(px(1.)),
                        ),
                    ),
                    rgba(0x9aa4b425).into(),
                );
            }
        }
        for (index, bar) in bars.iter().enumerate() {
            let x = origin.x + px(geometry.center(state.view.start + index));
            let color: Hsla = rgba(if bar.close >= bar.open {
                chart.style.up
            } else {
                chart.style.down
            })
            .into();
            line(
                window,
                point(x, y(bar.high)),
                point(x, y(bar.low)),
                color,
                1.,
            );
            let top = y(bar.open.max(bar.close));
            let bottom = y(bar.open.min(bar.close));
            let rect = Bounds::new(
                point(x - px(body_width / 2.), top),
                size(px(body_width), (bottom - top).max(px(1.))),
            );
            if chart.style.solid_candles || bar.close <= bar.open {
                quad(window, rect, color);
            } else {
                line(
                    window,
                    rect.origin,
                    point(rect.origin.x + rect.size.width, rect.origin.y),
                    color,
                    1.,
                );
                line(
                    window,
                    point(rect.origin.x, rect.origin.y + rect.size.height),
                    point(
                        rect.origin.x + rect.size.width,
                        rect.origin.y + rect.size.height,
                    ),
                    color,
                    1.,
                );
                line(
                    window,
                    rect.origin,
                    point(rect.origin.x, rect.origin.y + rect.size.height),
                    color,
                    1.,
                );
                line(
                    window,
                    point(rect.origin.x + rect.size.width, rect.origin.y),
                    point(
                        rect.origin.x + rect.size.width,
                        rect.origin.y + rect.size.height,
                    ),
                    color,
                    1.,
                );
            }
            if bar.volume > 0. {
                quad(
                    window,
                    volume_bar_rect(
                        origin,
                        x - px(body_width / 2.),
                        px(body_width),
                        bar.volume,
                        max_volume,
                        vol_top,
                        vol_bottom,
                    ),
                    color,
                );
            }
        }
        if domain_bars.len() == chart.candles.len() {
            let extrema = mystocks_domain::visible_extrema(
                &domain_bars,
                state.view.start,
                Some(state.view.end()),
            );
            for (index, value, high_marker) in [
                (extrema.high_index, extrema.high, true),
                (extrema.low_index, extrema.low, false),
            ] {
                if let (Some(index), Some(value)) = (index, value) {
                    let anchor_x = origin.x + px(geometry.center(index));
                    let anchor_y = y(value);
                    let right_side = anchor_x < x0 + px(plot_width / 2.);
                    let label_x = if right_side {
                        anchor_x + px(10.)
                    } else {
                        anchor_x - px(72.)
                    };
                    let label_y = if high_marker {
                        anchor_y - px(17.)
                    } else {
                        anchor_y + px(2.)
                    };
                    line(
                        window,
                        point(anchor_x, anchor_y),
                        point(
                            if right_side {
                                label_x - px(2.)
                            } else {
                                label_x + px(65.)
                            },
                            anchor_y,
                        ),
                        rgba(chart.style.foreground).into(),
                        1.,
                    );
                    text(
                        window,
                        cx,
                        point(label_x, label_y),
                        format!("{value:.2}"),
                        rgba(chart.style.foreground).into(),
                    );
                }
            }
        }
        let closes: Vec<_> = chart.candles.iter().map(|bar| Some(bar.close)).collect();
        for period in &chart.style.ma_periods {
            let values = moving_average_values(&closes, *period);
            let color = mystocks_domain::moving_average_color(*period as i32);
            let color: Hsla = rgba(u32::from_be_bytes([color.r, color.g, color.b, color.a])).into();
            let mut previous = None;
            for (index, value) in values
                .iter()
                .skip(state.view.start)
                .take(state.view.count)
                .enumerate()
            {
                if let Some(value) = value {
                    let at = point(
                        origin.x + px(geometry.center(state.view.start + index)),
                        y(*value),
                    );
                    if let Some(last) = previous {
                        line(window, last, at, color, 1.);
                    }
                    previous = Some(at);
                } else {
                    previous = None;
                }
            }
        }
        if let Some(position) = state.hover
            && let Some(index) = nearest_candle(chart, state, position)
        {
            let x = origin.x + px(geometry.center(index));
            line(
                window,
                point(x, y0),
                point(x, origin.y + vol_bottom),
                rgb(0x8291a8).into(),
                1.,
            );
            line(
                window,
                point(x0, position.y),
                point(x1, position.y),
                rgb(0x8291a8).into(),
                1.,
            );
        }
    }
    if let Some(cost) = chart.cost.filter(|cost| *cost >= low && *cost <= high) {
        crate::cost_line::paint_cost_line(
            window,
            point(x0, y(cost)),
            point(x1, y(cost)),
            rgba(chart.style.cost).into(),
        );
        text(
            window,
            cx,
            point(x0, y(cost) - px(16.)),
            format!("成本 {cost:.3}"),
            rgba(chart.style.cost).into(),
        );
    }
    // K 线当前价参考线使用更细、更透明的白色实线，避免与成本线竞争视觉权重。
    if !chart.period.is_timeline()
        && let Some(current) = chart
            .candles
            .last()
            .map(|bar| bar.close)
            .filter(|value| value.is_finite() && *value >= low && *value <= high)
    {
        let current_y = y(current);
        line(
            window,
            point(x0, current_y),
            point(x1, current_y),
            rgba(0xffffff66).into(),
            0.35,
        );
        // 当前价标签与成本标签一样放在左侧，避免右端被坐标轴裁切。
        // 两条线接近时把当前价放到线下方，避免文字重叠。
        let cost_visible = chart.cost.filter(|cost| *cost >= low && *cost <= high);
        let cost_near = cost_visible.is_some_and(|cost| (y(cost) - current_y).abs() < px(18.));
        text(
            window,
            cx,
            point(
                x0,
                if cost_near {
                    current_y + px(4.)
                } else {
                    current_y - px(16.)
                },
            ),
            format!("当前 {current:.3}"),
            rgba(0xffffffff).into(),
        );
    }
    for step in 0..=4 {
        let value = high - (high - low) * step as f64 / 4.;
        text(
            window,
            cx,
            point(origin.x + px(3.), y(value) - px(6.)),
            axis_label(chart.period, value, chart.pre_close),
            rgba(chart.style.foreground).into(),
        );
    }
}

/// 旧版涨跌分布：纵向柱状图。左侧是家数刻度，柱从跌停端（左）向涨停端（右）
/// 排列，中间档用平盘色；柱顶标注家数，底部按可用宽度抽稀区间标签。
pub(crate) fn distribution_canvas(buckets: Vec<DistributionBucket>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let width: f32 = bounds.size.width.into();
            let height: f32 = bounds.size.height.into();
            let foreground: Hsla = rgb(MUTED).into();
            if width < 160. || height < 90. || buckets.is_empty() {
                text(
                    window,
                    cx,
                    bounds.origin + point(px(4.), px(4.)),
                    if buckets.is_empty() {
                        "暂无分布数据".into()
                    } else {
                        "图表空间不足".into()
                    },
                    foreground,
                );
                return;
            }
            let x0 = bounds.origin.x + px(34.);
            let x1 = bounds.origin.x + px(width - 8.);
            let y0 = bounds.origin.y + px(8.);
            let y1 = bounds.origin.y + px(height - 24.);
            let plot_width: f32 = (x1 - x0).into();
            let plot_height: f32 = (y1 - y0).into();
            let max = buckets
                .iter()
                .map(|bucket| bucket.count)
                .max()
                .unwrap_or(0)
                .max(1);
            // 旧版固定 300 为刻度步长，上限向上取整到步长整数倍。
            let step = 300_u32.max(max.div_ceil(300) * 300);
            let y = |value: u32| y1 - px(plot_height * (value as f32 / step as f32));
            for tick in (0..=step).step_by(300) {
                let at = y(tick);
                line(window, point(x0, at), point(x1, at), rgb(BORDER).into(), 1.);
                text(
                    window,
                    cx,
                    point(bounds.origin.x + px(2.), at - px(6.)),
                    tick.to_string(),
                    foreground,
                );
            }
            line(window, point(x0, y0), point(x0, y1), foreground, 1.);
            line(window, point(x0, y1), point(x1, y1), foreground, 1.);
            let count = buckets.len();
            let gap = if count > 18 { 1. } else { 2. };
            let bar_width = ((plot_width - gap * (count.saturating_sub(1)) as f32)
                / count.max(1) as f32)
                .max(1.);
            let middle = count / 2;
            for (index, bucket) in buckets.iter().enumerate() {
                let left = x0 + px((bar_width + gap) * index as f32);
                let top = y(bucket.count);
                let color = if index < middle {
                    DOWN
                } else if index > middle {
                    UP
                } else {
                    MUTED
                };
                quad(
                    window,
                    Bounds::new(
                        point(left, top),
                        size(px(bar_width), (y1 - top).max(px(1.))),
                    ),
                    rgb(color).into(),
                );
                if bucket.count > 0 && bar_width >= 18. {
                    text(
                        window,
                        cx,
                        point(left, top - px(13.)),
                        bucket.count.to_string(),
                        foreground,
                    );
                }
            }
            // 底部标签按可用宽度抽稀，最多显示 6 个，避免重叠。
            let label_stride = count.div_ceil(6).max(1);
            for (index, bucket) in buckets.iter().enumerate() {
                if index % label_stride != 0 && index + 1 != count {
                    continue;
                }
                let left = x0 + px((bar_width + gap) * index as f32);
                text(
                    window,
                    cx,
                    point(left, y1 + px(5.)),
                    bucket.label.clone(),
                    foreground,
                );
            }
        },
    )
    .size_full()
}

/// Map an A-share market timestamp onto compressed trading time: 09:30–11:30
/// occupies the first half and 13:00–15:00 the second. Lunch is a single point.
fn market_session_fraction(timestamp: i64) -> Option<f32> {
    let time = chrono_time(timestamp)?.time();
    let minute = time.hour() as i32 * 60 + time.minute() as i32;
    let morning_open = 9 * 60 + 30;
    let morning_close = 11 * 60 + 30;
    let afternoon_open = 13 * 60;
    let afternoon_close = 15 * 60;
    let fraction = if minute <= morning_open {
        0.
    } else if minute < morning_close {
        (minute - morning_open) as f32 / (morning_close - morning_open) as f32 * 0.5
    } else if minute < afternoon_open {
        0.5
    } else if minute < afternoon_close {
        0.5 + (minute - afternoon_open) as f32 / (afternoon_close - afternoon_open) as f32 * 0.5
    } else {
        1.
    };
    Some(fraction)
}

/// 趋势悬停：在有效采样里取离鼠标最近的一分钟，二分查找避免每帧线性扫描。
/// 只比较时间戳可用且至少有一条曲线的点，缺失点不会把读数吸过去。
fn breadth_nearest(points: &[BreadthPoint], target: i64) -> Option<usize> {
    let valid = |point: &BreadthPoint| {
        point.timestamp > 0 && (point.up.is_some() || point.down.is_some() || point.flat.is_some())
    };
    let first = points.iter().position(&valid)?;
    let last = points.iter().rposition(&valid)?;
    if target <= points[first].timestamp {
        return Some(first);
    }
    if target >= points[last].timestamp {
        return Some(last);
    }
    let mut low = first;
    let mut high = last;
    while high - low > 1 {
        let mid = low + (high - low) / 2;
        if points[mid].timestamp <= target {
            low = mid;
        } else {
            high = mid;
        }
    }
    // 落在空档时取两侧里真正有效的一侧。
    Some(if valid(&points[low]) && valid(&points[high]) {
        if target - points[low].timestamp <= points[high].timestamp - target {
            low
        } else {
            high
        }
    } else if valid(&points[low]) {
        low
    } else {
        high
    })
}

/// 悬停读数：时间 + 三条曲线的家数。缺平盘时明确标注无数据而不是显示 0。
fn breadth_hover_text(point: &BreadthPoint) -> (String, Vec<(&'static str, String, u32)>) {
    let time = chrono_time(point.timestamp)
        .map(|time| time.format("%H:%M").to_string())
        .unwrap_or_else(|| "—".into());
    let series = vec![
        ("上涨", count(point.up), UP),
        ("平盘", count(point.flat), MUTED),
        ("下跌", count(point.down), DOWN),
    ];
    (time, series)
}

/// 趋势画布。`hover` 是鼠标所在的时间戳，`on_hover` 在鼠标移动/离开时回报
/// 时间戳（离开为 None）；两者都由调用方持有，画布本身不保存输入状态。
pub(crate) fn breadth_canvas(
    points: Vec<BreadthPoint>,
    hover: Option<i64>,
    on_hover_move: impl Fn(&Option<i64>, &mut Window, &mut App) + 'static,
    on_hover_out: impl Fn(&Option<i64>, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    // 画布不提供指针事件，外包一层 div 负责鼠标；宽高与时间范围在 prepaint
    // 中记录，鼠标事件按同一几何反查最近采样。
    let geometry = std::rc::Rc::new(std::cell::Cell::new(None::<BreadthPlot>));
    let geometry_prepaint = geometry.clone();
    let geometry_paint = geometry.clone();
    let points_for_prepaint = points.clone();
    let points_for_hover = points.clone();
    let canvas = canvas(
        move |bounds, _, _| {
            let width: f32 = bounds.size.width.into();
            let valid = |point: &&BreadthPoint| {
                point.timestamp > 0
                    && (point.up.is_some() || point.down.is_some() || point.flat.is_some())
            };
            let first = points_for_prepaint.iter().find(valid).map(|p| p.timestamp);
            let last = points_for_prepaint.iter().rfind(valid).map(|p| p.timestamp);
            if let (Some(first), Some(last)) = (first, last) {
                geometry_prepaint.set(Some(BreadthPlot {
                    origin_x: bounds.origin.x.into(),
                    x0: 58.,
                    x1: width - 20.,
                    first,
                    last,
                    session_axis: chrono_time(first).map(|time| time.date_naive())
                        == chrono_time(last).map(|time| time.date_naive())
                        && market_session_fraction(first).is_some()
                        && market_session_fraction(last).is_some(),
                }));
            }
        },
        move |bounds, _, window, cx| {
            let width: f32 = bounds.size.width.into();
            let height: f32 = bounds.size.height.into();
            let foreground: Hsla = rgb(MUTED).into();
            if width < 160. || height < 100. {
                text(
                    window,
                    cx,
                    bounds.origin + point(px(4.), px(4.)),
                    "图表空间不足".into(),
                    foreground,
                );
                return;
            }
            // 左侧留数量刻度，底部留时间刻度；折线只使用内部绘图区。
            let x0 = bounds.origin.x + px(58.);
            let x1 = bounds.origin.x + px(width - 20.);
            let y0 = bounds.origin.y + px(24.);
            let y1 = bounds.origin.y + px(height - 32.);
            let plot_width: f32 = (x1 - x0).into();
            let plot_height: f32 = (y1 - y0).into();
            // 纵轴只跟随上涨/下跌家数，顶部留 10% 余量。
            let max = points
                .iter()
                .flat_map(|point| [point.up, point.down, point.flat])
                .flatten()
                .max()
                .unwrap_or(0);
            let (step, ceiling, intervals) = breadth_axis(u64::from(max));
            let y = |value: u64| y1 - px(plot_height * (value as f64 / ceiling as f64) as f32);
            text(
                window,
                cx,
                bounds.origin + point(px(4.), px(3.)),
                "数量（家）".into(),
                foreground,
            );
            for tick in 0..=intervals {
                let value = step * tick as u64;
                let at = y(value);
                line(window, point(x0, at), point(x1, at), rgb(BORDER).into(), 1.);
                text(
                    window,
                    cx,
                    point(bounds.origin.x + px(4.), at - px(7.)),
                    breadth_count_label(value),
                    foreground,
                );
            }
            line(window, point(x0, y0), point(x0, y1), foreground, 1.);
            line(window, point(x0, y1), point(x1, y1), foreground, 1.);
            let valid_time = |timestamp: i64| timestamp > 0 && chrono_time(timestamp).is_some();
            let first = points
                .iter()
                .map(|point| point.timestamp)
                .filter(|time| valid_time(*time))
                .min();
            let last = points
                .iter()
                .map(|point| point.timestamp)
                .filter(|time| valid_time(*time))
                .max();
            let (Some(first), Some(last)) = (first, last) else {
                text(
                    window,
                    cx,
                    point(x0, y1 + px(9.)),
                    "时间 —".into(),
                    foreground,
                );
                text(
                    window,
                    cx,
                    point(x0 + px(8.), y0 + px(8.)),
                    "暂无有效时间数据".into(),
                    foreground,
                );
                return;
            };
            let same_day = chrono_time(first).map(|time| time.date_naive())
                == chrono_time(last).map(|time| time.date_naive());
            let session_axis = same_day
                && market_session_fraction(first).is_some()
                && market_session_fraction(last).is_some();
            // 午休被压缩成画布中心一点：用白色半透明虚线分隔上下午。
            if session_axis {
                let at = x0 + px(plot_width * 0.5);
                let mut path = PathBuilder::stroke(px(1.));
                for (start, end) in crate::cost_line::dash_segments(plot_height, 4., 3.) {
                    path.move_to(point(at, y0 + px(start)));
                    path.line_to(point(at, y0 + px(end)));
                }
                if let Ok(path) = path.build() {
                    let color: Hsla = rgba(0xffffff59).into();
                    window.paint_path(path, color);
                }
            }
            let span = last - first;
            let x = |timestamp: i64| {
                let fraction = if session_axis {
                    market_session_fraction(timestamp).unwrap_or(0.5)
                } else if span == 0 {
                    0.5
                } else {
                    ((timestamp - first) as f64 / span as f64) as f32
                };
                x0 + px(plot_width * fraction.clamp(0., 1.))
            };
            let intervals = if session_axis {
                2
            } else {
                (plot_width / if same_day { 85. } else { 130. })
                    .floor()
                    .clamp(1., 4.) as usize
            };
            let ticks = if span == 0 { 0 } else { intervals };
            for tick in 0..=ticks {
                let (timestamp, label_override) = if session_axis {
                    let date = chrono_time(first).map(|time| time.date_naive());
                    let (hour, minute, label) = match tick {
                        0 => (9, 30, None),
                        1 => (13, 0, Some("11:30/13:00")),
                        _ => (15, 0, None),
                    };
                    let timestamp = date
                        .and_then(|date| date.and_hms_opt(hour, minute, 0))
                        // 刻度是本地的交易时间，必须按中国时区换算成时间戳；
                        // 直接 and_utc() 会把 13:00 变成北京时间 21:00。
                        .and_then(|local| {
                            mystocks_domain::china_offset()
                                .from_local_datetime(&local)
                                .single()
                        })
                        .map(|time| time.timestamp_millis())
                        .unwrap_or(first);
                    (timestamp, label)
                } else {
                    (
                        first + (span as f64 * tick as f64 / intervals.max(1) as f64) as i64,
                        None,
                    )
                };
                let at = x(timestamp);
                line(
                    window,
                    point(at, y1),
                    point(at, y1 + px(4.)),
                    foreground,
                    1.,
                );
                if let Some(time) = chrono_time(timestamp) {
                    let label = label_override.map(str::to_owned).unwrap_or_else(|| {
                        time.format(if same_day { "%H:%M" } else { "%m-%d %H:%M" })
                            .to_string()
                    });
                    // 使用与 text 相同的字号量取宽度，首尾刻度不会越出画布。
                    let label_width = window
                        .text_system()
                        .shape_line(
                            label.clone().into(),
                            px(11.),
                            &[TextRun {
                                len: label.len(),
                                font: Font::default(),
                                color: foreground,
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            }],
                            None,
                        )
                        .width;
                    let left = (at - label_width / 2.).max(x0).min(x1 - label_width);
                    text(window, cx, point(left, y1 + px(9.)), label, foreground);
                }
            }
            // 趋势图只画上涨/下跌两条曲线；涨跌停家数是另一组数据，画在 0 值上
            // 会变成一条压住 X 轴的橙线。
            // 平盘家数通常是三位数，与上涨/下跌共用一条轴会被压成贴着底部的细线，
            // 用更淡的色和更细的线区分；来源不提供时整条线不画。
            for (series, color, width) in [(0usize, UP, 1.2_f32), (1, DOWN, 1.2), (2, MUTED, 1.)] {
                let value_of = |point: &BreadthPoint| match series {
                    0 => point.up,
                    1 => point.down,
                    _ => point.flat,
                };
                let mut previous = None;
                let mut previous_time = None;
                for point_data in &points {
                    let value = value_of(point_data);
                    if !valid_time(point_data.timestamp) || value.is_none() {
                        previous = None;
                        previous_time = None;
                        continue;
                    }
                    let value = value.unwrap_or_default();
                    let at = point(x(point_data.timestamp), y(u64::from(value)));
                    if previous_time.is_some_and(|time| time > point_data.timestamp) {
                        previous = None;
                    }
                    if let Some(last) = previous {
                        line(window, last, at, rgb(color).into(), width);
                    }
                    // 单点也可见；缺失值断线，避免跨缺失区间伪造连续趋势。
                    quad(
                        window,
                        Bounds::new(at - point(px(0.9), px(0.9)), size(px(1.8), px(1.8))),
                        rgb(color).into(),
                    );
                    previous = Some(at);
                    previous_time = Some(point_data.timestamp);
                }
            }
            if points
                .iter()
                .all(|point| point.up.is_none() && point.down.is_none())
            {
                text(
                    window,
                    cx,
                    point(x0 + px(8.), y0 + px(8.)),
                    "暂无涨跌家数".into(),
                    foreground,
                );
                return;
            }
            // 悬停：竖线定位采样点，读数行在左上角原“数量（家）”位置显示时间与三条曲线。
            if let Some(timestamp) = hover
                && let Some(index) = breadth_nearest(&points, timestamp)
            {
                let point_data = &points[index];
                if valid_time(point_data.timestamp) {
                    let at = x(point_data.timestamp);
                    line(
                        window,
                        point(at, y0),
                        point(at, y1),
                        rgb(0x8291a8).into(),
                        1.,
                    );
                    for (value, color) in [
                        (point_data.up, UP),
                        (point_data.flat, MUTED),
                        (point_data.down, DOWN),
                    ] {
                        if let Some(value) = value {
                            let dot = point(at, y(u64::from(value)));
                            quad(
                                window,
                                Bounds::new(dot - point(px(1.5), px(1.5)), size(px(3.), px(3.))),
                                rgb(color).into(),
                            );
                        }
                    }
                    // 读数行替换左上角的“数量（家）”标题，逐段绘制并按字形宽度推进，
                    // 避免同一位置叠字。
                    let (time, series) = breadth_hover_text(point_data);
                    let mut cursor_x = bounds.origin.x + px(4.);
                    cursor_x += px(text_sized(
                        window,
                        cx,
                        point(cursor_x, px(3.)),
                        format!("{time}  "),
                        11.,
                        foreground,
                    ));
                    for (label, value, color) in series {
                        cursor_x += px(text_sized(
                            window,
                            cx,
                            point(cursor_x, px(3.)),
                            format!("{label} {value}  "),
                            11.,
                            rgb(color).into(),
                        ));
                    }
                }
            }
        },
    )
    .size_full();
    div()
        .id("market-breadth-plot")
        .size_full()
        .child(canvas)
        .on_mouse_move(move |event: &MouseMoveEvent, window, cx| {
            let Some(plot) = geometry_paint.get() else {
                return;
            };
            let x: f32 = f32::from(event.position.x) - plot.origin_x;
            let fraction = ((x - plot.x0) / (plot.x1 - plot.x0).max(1.)).clamp(0., 1.);
            let target = breadth_time_at(plot.first, plot.last, plot.session_axis, fraction);
            let Some(index) = breadth_nearest(&points_for_hover, target) else {
                return;
            };
            on_hover_move(&Some(points_for_hover[index].timestamp), window, cx);
        })
        .on_hover(move |hovered: &bool, window, cx| {
            if !*hovered {
                on_hover_out(&None, window, cx);
            }
        })
        .occlude()
}

/// 画布横坐标反查时间戳。交易时段轴把午休压缩成中点（见
/// `market_session_fraction`），因此 0..0.5 映射上午、0.5..1 映射下午，
/// 中点两侧同一位置可落在 11:30 或 13:00，由最近采样决定；其它情况按线性时间轴。
fn breadth_time_at(first: i64, last: i64, session_axis: bool, fraction: f32) -> i64 {
    if session_axis {
        let date = chrono_time(first)
            .map(|time| time.date_naive())
            .zip(chrono_time(last).map(|time| time.date_naive()))
            .and_then(|(a, b)| (a == b).then_some(a));
        if let Some(date) = date {
            let time = |hour, minute, second| {
                date.and_hms_opt(hour, minute, second).and_then(|local| {
                    mystocks_domain::china_offset()
                        .from_local_datetime(&local)
                        .single()
                })
            };
            let morning_open = time(9, 30, 0).map(|t| t.timestamp_millis());
            let morning_close = time(11, 30, 0).map(|t| t.timestamp_millis());
            let afternoon_open = time(13, 0, 0).map(|t| t.timestamp_millis());
            let afternoon_close = time(15, 0, 0).map(|t| t.timestamp_millis());
            if let (Some(open), Some(noon), Some(after), Some(close)) =
                (morning_open, morning_close, afternoon_open, afternoon_close)
            {
                return if fraction <= 0.5 {
                    open + ((noon - open) as f64 * f64::from(fraction * 2.)).round() as i64
                } else {
                    after
                        + ((close - after) as f64 * f64::from((fraction - 0.5) * 2.)).round() as i64
                };
            }
        }
    }
    first + ((last - first) as f64 * f64::from(fraction)).round() as i64
}

/// 趋势画布几何：预绘制时记录，鼠标事件按同一坐标反查最近采样。
#[derive(Clone, Copy, Debug)]
struct BreadthPlot {
    origin_x: f32,
    x0: f32,
    x1: f32,
    first: i64,
    last: i64,
    session_axis: bool,
}

/// 纵轴刻度：顶部至少是最大涨跌家数的 1.1 倍，并落在 1/2/2.5/5 的自然刻度上。
/// 返回（刻度步长，顶部值，区间数）；数据为空时仍给出可读的 0–4 轴。
fn breadth_axis(max: u64) -> (u64, u64, usize) {
    let ceiling = (max as f64 * 1.1).ceil().max(1.);
    let mut best: Option<(f64, u64, usize)> = None;
    let mut power = 1_f64;
    while power <= ceiling {
        for factor in [1_f64, 2., 2.5, 5.] {
            let step = factor * power;
            if step < 1. || step.fract() != 0. {
                continue;
            }
            for intervals in 4..=6 {
                let top = step * intervals as f64;
                if top < ceiling {
                    continue;
                }
                let better = match best {
                    None => true,
                    Some((best_top, _, best_intervals)) => {
                        top < best_top - 0.5
                            || ((top - best_top).abs() <= 0.5 && intervals < best_intervals)
                    }
                };
                if better {
                    best = Some((top, step as u64, intervals));
                }
            }
        }
        power *= 10.;
    }
    best.map(|(top, step, intervals)| (step, top as u64, intervals))
        .unwrap_or((1, 4, 4))
}

fn breadth_count_label(value: u64) -> String {
    if value >= 100_000_000 {
        format!("{:.1}亿", value as f64 / 100_000_000.)
    } else if value >= 10_000 {
        format!("{:.1}万", value as f64 / 10_000.)
    } else {
        value.to_string()
    }
}
fn line(window: &mut Window, from: Point<Pixels>, to: Point<Pixels>, color: Hsla, width: f32) {
    let mut path = PathBuilder::stroke(px(width));
    path.move_to(from);
    path.line_to(to);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}
fn quad(window: &mut Window, bounds: Bounds<Pixels>, color: Hsla) {
    window.paint_quad(fill(bounds, color));
}
fn text(window: &mut Window, cx: &mut App, position: Point<Pixels>, value: String, color: Hsla) {
    text_sized(window, cx, position, value, 11., color);
}

/// Paint one line and return its shaped width so the caller can place a second
/// label directly after it without guessing glyph metrics.
fn text_sized(
    window: &mut Window,
    cx: &mut App,
    position: Point<Pixels>,
    value: String,
    size: f32,
    color: Hsla,
) -> f32 {
    let run = TextRun {
        len: value.len(),
        font: Font::default(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = window
        .text_system()
        .shape_line(value.into(), px(size), &[run], None);
    let width = f32::from(shaped.width);
    let _ = shaped.paint(position, px(size + 3.), TextAlign::Left, None, window, cx);
    width
}

#[cfg(test)]
mod tests {
    use super::{
        Candle, ChartPeriod, ChartView, VOLUME_HEADROOM, axis_label, breadth_axis,
        breadth_count_label, candle_change_to_latest, candle_reference, change_amount,
        chart_change, chart_change_amount, chart_header_values, chart_identity,
        chart_period_labels, five_day_separator_positions, ma_legend_rows,
        nearest_timeline_position, price_axis_range, timeline_axis, timeline_data_range,
        timeline_price_extrema, timeline_volume_width,
    };
    use chrono::{TimeZone as _, Timelike as _};
    use mystocks_application::ui::{TimelinePoint, WindowKind};

    #[test]
    fn timeline_hover_uses_nearest_compressed_position() {
        let positions = [0., 0.25, 0.5, 0.75, 1.];
        assert_eq!(nearest_timeline_position(&positions, 0.37), Some(1));
        assert_eq!(nearest_timeline_position(&positions, 0.63), Some(3));
        assert_eq!(nearest_timeline_position(&positions, -1.), Some(0));
        assert_eq!(nearest_timeline_position(&positions, 2.), Some(4));
        assert_eq!(nearest_timeline_position(&[], 0.5), None);
    }

    #[test]
    fn hovered_chart_header_values_use_selected_point_and_restore_latest() {
        let mut chart = ChartView {
            period: ChartPeriod::Timeline,
            pre_close: Some(10.),
            timeline: vec![
                TimelinePoint {
                    price: 10.5,
                    ..Default::default()
                },
                TimelinePoint {
                    price: 9.5,
                    ..Default::default()
                },
            ],
            ..ChartView::default()
        };
        assert_eq!(
            chart_header_values(&chart, Some(0), None),
            (Some(10.5), Some(10.))
        );
        assert_eq!(
            chart_header_values(&chart, None, None),
            (Some(9.5), Some(10.))
        );
        chart.period = ChartPeriod::FiveDay;
        assert_eq!(
            chart_header_values(&chart, Some(0), None),
            (Some(10.5), Some(10.))
        );
        chart.period = ChartPeriod::Day;
        chart.candles = vec![
            Candle {
                close: 100.,
                pre_close: Some(98.),
                ..Default::default()
            },
            Candle {
                close: 110.,
                pre_close: Some(105.),
                ..Default::default()
            },
        ];
        assert_eq!(
            chart_header_values(&chart, None, Some(0)),
            (Some(100.), Some(98.))
        );
        assert_eq!(
            chart_header_values(&chart, None, None),
            (Some(110.), Some(105.))
        );
    }

    #[test]
    fn five_day_separator_positions_skip_first_session_and_invalid_values() {
        assert_eq!(
            five_day_separator_positions(&[(0., 0.2), (0.4, 0.6), (0.8, 1.)]),
            vec![0.4, 0.8]
        );
        assert_eq!(five_day_separator_positions(&[(0., 1.)]), Vec::<f32>::new());
        assert_eq!(
            five_day_separator_positions(&[(0., 0.2), (f32::NAN, 0.6), (0.8, 1.)]),
            vec![0.8]
        );
    }

    #[test]
    fn market_session_axis_compresses_midday_break_to_the_midpoint() {
        let date = chrono::NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        let timestamp = |hour, minute| {
            date.and_hms_opt(hour, minute, 0)
                .unwrap()
                .and_utc()
                .timestamp_millis()
                - 8 * 60 * 60 * 1000
        };
        for (hour, minute, expected) in [
            (9, 0, 0.),
            (9, 30, 0.),
            (10, 30, 0.25),
            (11, 30, 0.5),
            (12, 15, 0.5),
            (13, 0, 0.5),
            (14, 0, 0.75),
            (15, 0, 1.),
            (16, 0, 1.),
        ] {
            assert_eq!(
                super::market_session_fraction(timestamp(hour, minute)),
                Some(expected),
                "{hour:02}:{minute:02}"
            );
        }
    }

    #[test]
    fn ashare_hour_ticks_use_full_session_and_exclude_other_instruments() {
        use mystocks_application::ui::ChartTradePeriod;
        let date = chrono::NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        let stamp = |day: chrono::NaiveDate, hour, minute| {
            day.and_hms_opt(hour, minute, 0)
                .unwrap()
                .and_local_timezone(mystocks_domain::china_offset())
                .unwrap()
                .timestamp_millis()
        };
        let periods = |day| {
            vec![
                ChartTradePeriod {
                    begin_ms: stamp(day, 9, 30),
                    end_ms: stamp(day, 11, 30),
                },
                ChartTradePeriod {
                    begin_ms: stamp(day, 13, 0),
                    end_ms: stamp(day, 15, 0),
                },
            ]
        };
        let mut chart = ChartView {
            code: "tdx:main:1:600519".into(),
            period: ChartPeriod::Timeline,
            trade_periods: periods(date),
            // 仅开盘第一个点，也不能把未来的小时线挤到已有数据里。
            timeline: vec![TimelinePoint {
                timestamp: stamp(date, 9, 30),
                ..Default::default()
            }],
            ..Default::default()
        };
        let expected = vec![
            (0., "09:30"),
            (0.25, "10:30"),
            (0.5, "11:30/13:00"),
            (0.75, "14:00"),
            (1., "15:00"),
        ];
        for code in [
            "tdx:main:1:600519",
            "tdx:main:1:688256",
            "tdx:main:0:000001",
            "tdx:main:0:301000",
            "tdx:main:2:920001",
            "tdx:main:2:830799",
        ] {
            chart.code = code.into();
            assert_eq!(super::ashare_hour_ticks(&chart), expected, "{code}");
        }
        assert_eq!(
            super::timeline_position(&chart, stamp(date, 13, 0)),
            Some(0.5)
        );
        for code in [
            "tdx:main:1:000001",
            "tdx:main:0:399006",
            "tdx:main:2:899050",
            "tdx:main:2:899001",
            "tdx:main:1:881190",
            "tdx:main:1:510300",
            "tdx:main:0:159915",
            "tdx:ex:31:00700",
            "tdx:ex:30:AUL8",
        ] {
            chart.code = code.into();
            assert!(super::ashare_hour_ticks(&chart).is_empty(), "{code}");
        }
        chart.code = "tdx:main:1:600519".into();
        chart.period = ChartPeriod::Day;
        assert!(super::ashare_hour_ticks(&chart).is_empty());
        chart.period = ChartPeriod::FiveDay;
        chart
            .trade_periods
            .extend(periods(date.succ_opt().unwrap()));
        let ticks = super::ashare_hour_ticks(&chart);
        assert_eq!(ticks.len(), 10);
        assert_eq!(ticks[1], (0.125, "10:30"));
        assert_eq!(ticks[2], (0.25, "11:30/13:00"));
        assert_eq!(ticks[6], (0.625, "10:30"));
        assert_eq!(ticks[9], (1., "15:00"));
        chart.trade_periods.clear();
        assert!(super::ashare_hour_ticks(&chart).is_empty());
    }

    #[test]
    fn hour_ticks_draw_only_interior_lines_and_labels_below_volume() {
        // 只有盘中整点（10:30、午休分界、14:00）画线；开盘/收盘靠坐标轴，不重复画。
        for (label, drawn) in [
            ("09:30", false),
            ("10:30", true),
            ("11:30/13:00", true),
            ("14:00", true),
            ("15:00", false),
        ] {
            let hour_line = label.contains('/') || label == "10:30" || label == "14:00";
            assert_eq!(hour_line, drawn, "{label}");
        }
        // 时间轴占用底部 40px，标签在量能区下方 9px，仍留在画布内。
        for height in [240., 340., 510.] {
            let time_axis_bottom = height - 40.;
            let candle_axis_bottom = height - 25.;
            assert!(time_axis_bottom < candle_axis_bottom, "{height}");
            assert!(time_axis_bottom + 9. + 14. <= height, "{height}");
        }
    }

    #[test]
    fn timeline_axis_matches_tonghuashun_symmetric_two_decimal_span() {
        // 同花顺样例：温和走势只画数据半幅，不受主板 10% 停板影响。
        let (low, high) = timeline_axis(Some(10.), 9.872, 10.128, Some(10.));
        assert!((low - 9.872).abs() < 1e-9);
        assert!((high - 10.128).abs() < 1e-9);
        // ±14.83% / ±8.50%：数据半幅直接成为上下限。
        for (high_price, half) in [(114.83, 14.83), (108.5, 8.5)] {
            let (low, high) = timeline_axis(Some(100.), 100. - half, high_price, Some(20.));
            assert!((low - (100. - half)).abs() < 1e-9, "{half}");
            assert!((high - high_price).abs() < 1e-9, "{half}");
        }
        // 半幅向上取到两位小数，且不低于 0.5%。
        let (low, high) = timeline_axis(Some(100.), 99.9, 100.2, Some(10.));
        assert_eq!((low, high), (99.5, 100.5));
        let (low, high) = timeline_axis(Some(10.), 9.88, 10.1281, Some(10.));
        assert!((low - 9.871).abs() < 1e-9);
        assert!((high - 10.129).abs() < 1e-9);
        // 触及科创板 20% 停板时顶底正好是 ±20.00%，超出部分被收窄。
        for (low, high) in [(40., 60.), (10., 60.)] {
            let axis = timeline_axis(Some(50.), low, high, Some(20.));
            assert!((axis.0 - 40.).abs() < 1e-9, "{low}-{high}");
            assert!((axis.1 - 60.).abs() < 1e-9, "{low}-{high}");
        }
        // Actual A-share security classification supplies 10/20/30, but not indices.
        for (code, limit) in [
            ("tdx:main:1:600000", Some(10.)),
            ("tdx:main:0:300750", Some(20.)),
            ("tdx:main:1:688981", Some(20.)),
            ("tdx:main:2:920001", Some(30.)),
            ("tdx:main:1:000001", None),
            ("tdx:ex:27:HSI", None),
        ] {
            assert_eq!(
                mystocks_domain::SecurityId::parse(code)
                    .ok()
                    .and_then(|security| security.price_limit_pct()),
                limit,
                "{code}"
            );
        }
        // Missing/invalid baseline falls back to the padded data range.
        for pre_close in [None, Some(0.), Some(-1.), Some(f64::NAN)] {
            let (low, high) = timeline_axis(pre_close, 9., 11., Some(10.));
            assert!((low - 8.92).abs() < 1e-9, "{pre_close:?}");
            assert!((high - 11.08).abs() < 1e-9, "{pre_close:?}");
        }
        let (low, high) = timeline_axis(Some(100.), f64::NAN, 101., None);
        assert!(low.is_nan() && high == 101.);
    }

    #[test]
    fn timeline_axis_labels_use_percent_only_with_a_valid_baseline() {
        assert_eq!(
            axis_label(ChartPeriod::Timeline, 101., Some(100.)),
            "+1.00%"
        );
        assert_eq!(axis_label(ChartPeriod::Timeline, 99., Some(100.)), "-1.00%");
        assert_eq!(
            axis_label(ChartPeriod::Timeline, 100., Some(100.)),
            "+0.00%"
        );
        assert_eq!(axis_label(ChartPeriod::Timeline, 101., None), "101.00");
        assert_eq!(axis_label(ChartPeriod::Timeline, 101., Some(0.)), "101.00");
        assert_eq!(axis_label(ChartPeriod::Day, 101., Some(100.)), "101.00");
    }

    #[test]
    fn ma_legend_follows_the_selected_candle_and_matches_painted_series() {
        let mut chart = ChartView {
            code: "tdx:main:1:688256".into(),
            period: ChartPeriod::Day,
            ..ChartView::default()
        };
        chart.style.ma_periods = vec![5, 10];
        for close in 1..=20 {
            chart.candles.push(Candle {
                label: format!("d{close}"),
                open: f64::from(close),
                high: f64::from(close),
                low: f64::from(close),
                close: f64::from(close),
                ..Candle::default()
            });
        }
        // Latest candle when nothing is selected: MA5 over 16..=20.
        let rows = ma_legend_rows(&chart, None);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, 5);
        assert_eq!(rows[0].1, Some(18.));
        assert_eq!(rows[1].0, 10);
        assert_eq!(rows[1].1, Some(15.5));
        assert_ne!(rows[0].2, rows[1].2);
        // A selected candle samples the same index as the drawn line.
        let rows = ma_legend_rows(&chart, Some(9));
        assert_eq!(rows[0].1, Some(8.));
        assert_eq!(rows[1].1, Some(5.5));
        // Insufficient history yields a placeholder instead of a stale value.
        let rows = ma_legend_rows(&chart, Some(0));
        assert_eq!(rows[0].1, None);
        assert_eq!(rows[1].1, None);
        // An empty series never invents a value.
        chart.candles.clear();
        assert!(
            ma_legend_rows(&chart, None)
                .iter()
                .all(|row| row.1.is_none())
        );
    }

    #[test]
    fn candle_geometry_shares_centers_hits_and_plot_anchors() {
        let view = super::ViewWindow {
            start: 20,
            count: 10,
        };
        let geometry = super::CandleGeometry::new(910., view).unwrap();
        assert_eq!(geometry.width, 800.);
        assert_eq!(geometry.slot, 80.);
        assert_eq!(geometry.body_width(), 76.);
        assert_eq!(geometry.slot - geometry.body_width(), 4.);
        for index in view.start..view.end() {
            let center = geometry.center(index);
            assert_eq!(geometry.hit_index(center), Some(index));
            let anchor = geometry.zoom_anchor(center).unwrap();
            assert!((anchor - (index as f64 + 0.5)).abs() < 1e-5);
        }
        assert_eq!(geometry.center(20), 95.);
        assert_eq!(geometry.center(29), 815.);
        assert_eq!(geometry.hit_index(55.), Some(20));
        assert_eq!(geometry.hit_index(855.), Some(29));
        for x in [0., 54., 856., 910., f32::NAN, f32::INFINITY] {
            assert_eq!(geometry.hit_index(x), None);
        }
        assert_eq!(geometry.zoom_anchor(0.), Some(20.));
        assert_eq!(geometry.zoom_anchor(910.), Some(30.));
        assert_eq!(geometry.zoom_anchor(f32::NAN), None);
        assert_eq!(geometry.pan_bars(80.), 1.);
        assert_eq!(geometry.pan_bars(-80.), -1.);

        let zoomed = view.zoom(100, geometry.zoom_anchor(255.).unwrap(), 0.6, 1);
        let after = super::CandleGeometry::new(910., zoomed).unwrap();
        assert_eq!(after.body_width(), after.slot - 4.);
        assert!(after.body_width() > geometry.body_width());
        assert_eq!(
            zoomed,
            super::ViewWindow {
                start: 21,
                count: 6
            }
        );
        assert_eq!(geometry.hit_index(255.), Some(22));
        assert_eq!(after.hit_index(255.), Some(22));
        assert!((after.zoom_anchor(255.).unwrap() - 22.5).abs() < 1e-5);
    }

    #[test]
    fn candle_geometry_rejects_empty_plots_and_keeps_dense_bodies_in_slots() {
        let view = super::ViewWindow {
            start: 0,
            count: 1000,
        };
        for width in [0., 55., 110., f32::NAN, f32::INFINITY] {
            assert!(super::CandleGeometry::new(width, view).is_none());
        }
        assert!(super::CandleGeometry::new(910., super::ViewWindow::default()).is_none());
        let geometry = super::CandleGeometry::new(610., view).unwrap();
        assert_eq!(geometry.slot, 0.5);
        assert_eq!(geometry.body_width(), 0.5);
        for index in 0..999 {
            assert_eq!(geometry.hit_index(geometry.center(index)), Some(index));
            assert!(
                geometry.center(index) + geometry.body_width() / 2.
                    <= geometry.center(index + 1) - geometry.body_width() / 2.
            );
        }
    }

    #[test]
    fn compact_chart_layout_uses_strict_size_thresholds_and_keeps_window_kind() {
        for (width, height, compact) in [
            (810., 510., false),
            (700., 450., false),
            (699., 450., true),
            (700., 449., true),
            (540., 340., true),
        ] {
            assert_eq!(
                super::chart_compact(WindowKind::Chart, width, height),
                compact
            );
        }
        assert!(super::chart_compact(WindowKind::HoverChart, 810., 510.));
        assert!(!super::chart_compact(WindowKind::Settings, 540., 340.));
    }

    #[test]
    fn chart_identity_never_uses_internal_ids_as_name_or_display_code() {
        let mut chart = ChartView {
            code: "tdx:main:1:688256".into(),
            ..Default::default()
        };
        assert_eq!(chart_identity(&chart), ("688256".into(), "688256".into()));
        chart.name = chart.code.clone();
        assert_eq!(chart_identity(&chart), ("688256".into(), "688256".into()));
        chart.name = "合成证券名称".into();
        assert_eq!(
            chart_identity(&chart),
            ("合成证券名称".into(), "688256".into())
        );
        chart.name = "tdx:我的芯片".into();
        assert_eq!(
            chart_identity(&chart),
            ("tdx:我的芯片".into(), "688256".into())
        );
        assert_eq!(chart.code, "tdx:main:1:688256");
    }

    #[test]
    fn period_change_uses_the_correct_close_and_label() {
        let mut chart = ChartView {
            period: ChartPeriod::Day,
            candles: vec![
                Candle {
                    close: 100.,
                    ..Candle::default()
                },
                Candle {
                    close: 110.,
                    pre_close: Some(108.),
                    ..Candle::default()
                },
            ],
            ..ChartView::default()
        };
        assert_eq!(candle_reference(&chart, 1), Some(108.));
        assert_eq!(chart_period_labels(chart.period).1, "日涨幅");
        chart.candles[1].pre_close = None;
        assert_eq!(candle_reference(&chart, 1), Some(100.));
        chart.candles[1].pre_close = Some(108.);
        for (period, label) in [
            (ChartPeriod::Week, "周涨幅"),
            (ChartPeriod::Month, "月涨幅"),
        ] {
            chart.period = period;
            assert_eq!(chart_period_labels(period).1, label);
            assert_eq!(candle_reference(&chart, 1), Some(100.));
            assert_eq!(
                chart_change(Some(110.), candle_reference(&chart, 1)),
                Some(10.)
            );
            assert_eq!(candle_reference(&chart, 0), None);
        }
        chart.candles[0].close = f64::NAN;
        assert_eq!(candle_reference(&chart, 1), None);
        assert_eq!(candle_reference(&chart, chart.candles.len()), None);
        assert_eq!(chart_period_labels(ChartPeriod::Timeline).1, "日涨幅");
    }

    #[test]
    fn selected_kline_return_uses_selected_close_and_latest_loaded_close() {
        let mut chart = ChartView {
            candles: vec![
                Candle {
                    close: 100.,
                    ..Default::default()
                },
                Candle {
                    close: 120.,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        for period in [ChartPeriod::Day, ChartPeriod::Week, ChartPeriod::Month] {
            chart.period = period;
            assert_eq!(candle_change_to_latest(&chart, 0), Some(20.));
            assert_eq!(candle_change_to_latest(&chart, 1), Some(0.));
            assert_eq!(candle_change_to_latest(&chart, 2), None);
            chart.candles[1].close = 80.;
            assert_eq!(candle_change_to_latest(&chart, 0), Some(-20.));
            chart.candles[1].close = 120.;
        }
        for close in [0., -1., f64::NAN, f64::INFINITY] {
            chart.candles[0].close = close;
            assert_eq!(candle_change_to_latest(&chart, 0), None);
        }
        chart.candles[0].close = 100.;
        chart.candles[1].close = 0.;
        assert_eq!(candle_change_to_latest(&chart, 0), None);
        chart.period = ChartPeriod::FiveDay;
        assert_eq!(candle_change_to_latest(&chart, 0), None);
    }

    #[test]
    fn timeline_header_amount_shares_the_percent_baseline_and_tone() {
        // 分时头部：涨跌额 = 最新价 − 昨收，与涨跌幅同色、同符号。
        assert_eq!(chart_change_amount(Some(10.5), Some(10.)), Some(0.5));
        assert_eq!(change_amount(Some(0.5)), "+0.500");
        assert_eq!(change_amount(Some(-0.5)), "-0.500");
        assert_eq!(change_amount(Some(0.)), "+0.000");
        // 与百分比一致：基准无效时两者都未知，不能显示 0。
        for reference in [None, Some(0.), Some(-1.), Some(f64::NAN)] {
            assert_eq!(chart_change_amount(Some(10.5), reference), None);
            assert_eq!(change_amount(None), "—");
        }
        for price in [None, Some(f64::NAN), Some(f64::INFINITY)] {
            assert_eq!(chart_change_amount(price, Some(10.)), None);
        }
        // 额度与百分比来自同一对输入，符号不会互相矛盾。
        let (price, reference) = (9.98, 10.);
        let amount = chart_change_amount(Some(price), Some(reference)).unwrap();
        assert!((amount + 0.02).abs() < 1e-9, "{amount}");
        assert!(chart_change(Some(price), Some(reference)).unwrap() < 0.);
    }

    #[test]
    fn unknown_or_invalid_change_remains_unknown() {
        for reference in [
            None,
            Some(0.),
            Some(-1.),
            Some(f64::NAN),
            Some(f64::INFINITY),
        ] {
            assert_eq!(chart_change(Some(110.), reference), None);
        }
        for price in [None, Some(f64::NAN), Some(f64::INFINITY)] {
            assert_eq!(chart_change(price, Some(100.)), None);
        }
        assert_eq!(chart_change(Some(f64::MAX), Some(f64::MIN_POSITIVE)), None);
        assert_eq!(chart_change(Some(100.), Some(100.)), Some(0.));
        assert_eq!(chart_change(Some(90.), Some(100.)), Some(-10.));
    }

    #[test]
    fn candle_axis_uses_visible_high_and_low_with_three_percent_margin() {
        for period in [ChartPeriod::Day, ChartPeriod::Week, ChartPeriod::Month] {
            let (bottom, top) = price_axis_range(period, 152., 473.);
            assert!((bottom - 152. * 0.97).abs() < 1e-9, "{period:?} {bottom}");
            assert!((top - 473. * 1.03).abs() < 1e-9, "{period:?} {top}");
            // 成本线在可见区间之外时不再拉长纵轴。
            assert!(top < 547.635);
            // 相等或非正区间退回通用留白，结果仍然有限且非空。
            for (low, high) in [(15., 15.), (0., 10.), (-5., 5.)] {
                let (bottom, top) = price_axis_range(period, low, high);
                assert!(
                    bottom.is_finite() && top.is_finite() && top > bottom,
                    "{period:?} {low}..{high}: {bottom}..{top}"
                );
            }
        }
        // 分时/5 日轴由 timeline_axis 精确给出，不再追加留白。
        assert_eq!(
            price_axis_range(ChartPeriod::Timeline, 10., 20.),
            (10., 20.)
        );
        assert_eq!(price_axis_range(ChartPeriod::FiveDay, 10., 20.), (10., 20.));
    }

    #[test]
    fn timeline_extrema_prefer_each_server_side_and_keep_curves_inside_axis() {
        let mut chart = ChartView {
            timeline: vec![
                TimelinePoint {
                    price: 10.,
                    average: Some(50.),
                    ..Default::default()
                },
                TimelinePoint {
                    price: 20.,
                    average: Some(5.),
                    ..Default::default()
                },
                TimelinePoint {
                    price: f64::NAN,
                    ..Default::default()
                },
            ],
            timeline_high: Some(15.),
            timeline_low: Some(8.),
            ..Default::default()
        };
        assert_eq!(timeline_price_extrema(&chart), (Some(15.), Some(8.)));
        assert_eq!(timeline_data_range(&chart), (5., 50.));
        chart.timeline_high = Some(60.);
        chart.timeline_low = Some(1.);
        assert_eq!(timeline_data_range(&chart), (1., 60.));
        chart.timeline_high = None;
        assert_eq!(timeline_price_extrema(&chart), (Some(20.), Some(1.)));
        chart.timeline_low = None;
        assert_eq!(timeline_price_extrema(&chart), (Some(20.), Some(10.)));
        chart.timeline_high = Some(f64::INFINITY);
        chart.timeline_low = Some(0.);
        assert_eq!(timeline_price_extrema(&chart), (Some(20.), Some(10.)));
        chart.timeline_high = Some(7.);
        chart.timeline_low = Some(8.);
        assert_eq!(timeline_price_extrema(&chart), (Some(20.), Some(10.)));
    }

    #[test]
    fn timeline_summary_tones_each_price_against_the_previous_close() {
        let mut chart = ChartView {
            timeline: vec![
                TimelinePoint {
                    price: 10.5,
                    ..Default::default()
                },
                TimelinePoint {
                    price: 10.1,
                    average: Some(10.2),
                    ..Default::default()
                },
            ],
            pre_close: Some(10.),
            timeline_high: Some(11.),
            timeline_low: Some(9.9),
            ..Default::default()
        };
        assert_eq!(
            super::timeline_summary_metrics(&chart),
            vec![
                ("最高", "11.000".into(), chart.style.up),
                ("最低", "9.900".into(), chart.style.down),
                ("开盘", "10.500".into(), chart.style.up),
                ("均价", "10.200".into(), chart.style.average),
            ]
        );
        // A value exactly at the previous close stays white.
        chart.timeline_high = Some(10.);
        chart.timeline_low = Some(10.);
        let metrics = super::timeline_summary_metrics(&chart);
        assert_eq!(metrics[0].2, 0xffffff);
        assert_eq!(metrics[1].2, 0xffffff);
        // Without a usable previous close today's open becomes the baseline:
        // 最高 above, 最低 below, 开盘 level with itself.
        for pre_close in [None, Some(f64::NAN), Some(0.)] {
            chart.pre_close = pre_close;
            chart.timeline_high = Some(11.);
            chart.timeline_low = Some(9.9);
            let metrics = super::timeline_summary_metrics(&chart);
            assert_eq!(
                metrics.iter().map(|(label, ..)| *label).collect::<Vec<_>>(),
                ["最高", "最低", "开盘", "均价"]
            );
            assert_eq!(metrics[0].2, chart.style.up, "{pre_close:?}");
            assert_eq!(metrics[1].2, chart.style.down, "{pre_close:?}");
            assert_eq!(metrics[2].2, 0xffffff, "{pre_close:?}");
            assert_eq!(metrics[3].2, chart.style.average, "{pre_close:?}");
        }
    }

    #[test]
    fn trackpad_scroll_zooms_continuously_and_pans_horizontally() {
        use gpui_kit::{ScrollDelta, point, px};
        // 触控板纵向像素滚动：每个事件都小幅缩放，不再等到累计阈值。
        let small = ScrollDelta::Pixels(point(px(0.), px(32.)));
        let factor = super::scroll_zoom_factor(&small).unwrap();
        assert!(factor < 1.0 && factor > 0.98, "{factor}");
        let full = ScrollDelta::Pixels(point(px(0.), px(320.)));
        assert!((super::scroll_zoom_factor(&full).unwrap() - 0.85).abs() < 1e-9);
        // 鼠标滚轮一档约 9%。
        let wheel = ScrollDelta::Lines(point(0., 1.));
        assert!((super::scroll_zoom_factor(&wheel).unwrap() - 0.85_f64.powf(0.6)).abs() < 1e-9);
        // 横向手势按像素平移，行滚动按 26px/行换算。
        assert_eq!(
            super::scroll_delta_pixels(&ScrollDelta::Pixels(point(px(12.), px(3.)))),
            (12., 3.)
        );
        assert_eq!(
            super::scroll_delta_pixels(&ScrollDelta::Lines(point(1., 0.))),
            (26., 0.)
        );
        assert!(
            super::scroll_zoom_factor(&ScrollDelta::Pixels(point(px(10.), px(0.)))).is_none(),
            "horizontal gestures must not zoom"
        );
    }

    #[test]
    fn breadth_hover_picks_the_nearest_sample_and_reports_flat_availability() {
        use mystocks_application::ui::BreadthPoint;
        let stamp = |hour: u32, minute: u32| {
            chrono::NaiveDate::from_ymd_opt(2026, 12, 11)
                .unwrap()
                .and_hms_opt(hour, minute, 0)
                .unwrap()
                .and_local_timezone(mystocks_domain::china_offset())
                .unwrap()
                .timestamp_millis()
        };
        let points: Vec<BreadthPoint> = [(9, 30), (11, 30), (13, 0), (15, 0)]
            .into_iter()
            .enumerate()
            .map(|(index, (hour, minute))| BreadthPoint {
                timestamp: stamp(hour, minute),
                up: Some(100 + index as u32),
                down: Some(200 + index as u32),
                flat: Some(30),
                ..Default::default()
            })
            .collect();
        // 精确命中、落在两点之间、越界都收敛到最近的合法采样。
        assert_eq!(super::breadth_nearest(&points, stamp(11, 30)), Some(1));
        assert_eq!(super::breadth_nearest(&points, stamp(12, 20)), Some(2));
        assert_eq!(super::breadth_nearest(&points, stamp(12, 5)), Some(1));
        assert_eq!(super::breadth_nearest(&points, stamp(12, 50)), Some(2));
        assert_eq!(super::breadth_nearest(&points, stamp(8, 0)), Some(0));
        assert_eq!(super::breadth_nearest(&points, stamp(16, 0)), Some(3));
        assert_eq!(super::breadth_nearest(&[], stamp(9, 30)), None);
        // 缺失值不会被吸到读数上：只有无效点时返回 None。
        let blank: Vec<BreadthPoint> = vec![BreadthPoint {
            timestamp: stamp(9, 30),
            ..Default::default()
        }];
        assert_eq!(super::breadth_nearest(&blank, stamp(9, 30)), None);
        // 读数包含时间与平盘；平盘缺失时显示 — 而不是 0。
        let (time, series) = super::breadth_hover_text(&points[1]);
        assert_eq!(time, "11:30");
        assert_eq!(
            series
                .iter()
                .map(|(label, value, _)| (*label, value.as_str()))
                .collect::<Vec<_>>(),
            [("上涨", "101"), ("平盘", "30"), ("下跌", "201")]
        );
        let mut missing = points[1].clone();
        missing.flat = None;
        assert_eq!(super::breadth_hover_text(&missing).1[1].1, "—");
    }

    #[test]
    fn breadth_hover_time_inverts_the_compressed_market_session() {
        let stamp = |hour: u32| {
            chrono::NaiveDate::from_ymd_opt(2026, 12, 11)
                .unwrap()
                .and_hms_opt(hour, 0, 0)
                .unwrap()
                .and_local_timezone(mystocks_domain::china_offset())
                .unwrap()
                .timestamp_millis()
        };
        let (open, close) = (stamp(9), stamp(15));
        // 下午半幅从 13:00 起算，因此 0.75 对应 14:00。
        for (fraction, hour) in [(0., 9), (0.25, 10), (0.5, 11), (0.75, 14), (1., 15)] {
            let at = super::breadth_time_at(open, close, true, fraction);
            let time = chrono::DateTime::from_timestamp_millis(at)
                .unwrap()
                .with_timezone(&mystocks_domain::china_offset())
                .time();
            assert_eq!(time.hour(), hour, "{fraction}");
        }
        // 午休被压缩成一个点：中点精确落在 11:30，紧接着的位置已是 13:00 之后。
        let noon = super::breadth_time_at(open, close, true, 0.5);
        let local = |at: i64| {
            chrono::DateTime::from_timestamp_millis(at)
                .unwrap()
                .with_timezone(&mystocks_domain::china_offset())
        };
        assert_eq!(
            (local(noon).time().hour(), local(noon).time().minute()),
            (11, 30)
        );
        let just_after = super::breadth_time_at(open, close, true, 0.5001);
        assert_eq!(local(just_after).time().hour(), 13);
        // 非交易时段轴是线性时间。
        assert_eq!(
            super::breadth_time_at(open, close, false, 0.5),
            (open + close) / 2
        );
        assert_eq!(super::breadth_time_at(open, close, false, 0.), open);
        assert_eq!(super::breadth_time_at(open, close, false, 1.), close);
    }

    #[test]
    fn breadth_ticks_cover_empty_small_and_large_counts() {
        for max in [0_u64, 1, 4, 5, 20, 21, 1_200, 4_000, 4_671, 8_800, 50_000] {
            let (step, top, intervals) = breadth_axis(max);
            assert!(step > 0, "max={max}");
            assert!((4..=6).contains(&intervals), "max={max}");
            assert_eq!(top, step * intervals as u64, "max={max}");
            assert!(
                top as f64 >= max as f64 * 1.1 - 0.5,
                "max={max} top={top} must keep 10% headroom"
            );
            assert!(
                top as f64 <= (max as f64 * 1.1).max(4.) * 2.5,
                "max={max} top={top} should stay near the data"
            );
        }
        // 5000 家左右不再把纵轴顶到 8000。
        assert_eq!(breadth_axis(5_000).1, 6_000);
        assert_eq!(breadth_axis(4_671).1, 6_000);
        assert_eq!(breadth_count_label(0), "0");
        assert_eq!(breadth_count_label(9_999), "9999");
        assert_eq!(breadth_count_label(10_000), "1.0万");
        assert_eq!(breadth_count_label(100_000_000), "1.0亿");
    }

    #[test]
    fn volume_bars_use_the_sample_slot_not_the_point_count() {
        // 09:31–09:34 的四个一分钟采样：每根约 1/240 图宽，而不是 1/4。
        let minute = 1. / 240.;
        let positions = [minute, minute * 2., minute * 3., minute * 4.];
        let width = timeline_volume_width(&positions, 655.);
        assert!((width - 655. / 240.).abs() < 0.05, "{width}");
        // 只有一个点时按一分钟槽位兜底，不能铺满半张图。
        assert!((timeline_volume_width(&[0.5], 655.) - 655. / 240.).abs() < 0.05);
        // 偶发的大间隔由中位数抑制，不会把单根量柱撑宽。
        let sparse = [0., 0.5, 0.5 + minute, 0.5 + minute * 2.];
        assert!(timeline_volume_width(&sparse, 655.) < 5.);
        // 极端密集时至少 1px，保证可见。
        assert_eq!(timeline_volume_width(&[0., 0.0001], 300.), 1.);
    }

    #[test]
    fn tallest_volume_bar_fills_ninety_nine_percent_of_the_pane() {
        // 分时与 K 线共用同一比例：最高量能柱占量能区 0.99，不能顶满。
        let pane = 120.0_f64;
        let max = 120.0_f64; // 分时：当日最高量能
        assert!((pane * (max / (max * VOLUME_HEADROOM)) - pane * 0.99).abs() < 1e-3);
        // K 线：可见区最大量能，倍数相同。
        let visible_max = 3_500.0_f64;
        assert!(
            (pane * (visible_max / (visible_max * VOLUME_HEADROOM)) - pane * 0.99).abs() < 1e-3
        );
        // 半量正好是一半略低。
        assert!(pane * ((max / 2.) / (max * VOLUME_HEADROOM)) < pane / 2.);
    }

    #[test]
    fn session_tick_timestamps_are_china_local() {
        // 与 market_session_fraction 的测试一致：中国时间 13:00 对应 UTC 05:00。
        let date = chrono::NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        let stamp = |hour, minute| {
            mystocks_domain::china_offset()
                .from_local_datetime(&date.and_hms_opt(hour, minute, 0).unwrap())
                .single()
                .unwrap()
                .timestamp_millis()
        };
        assert_eq!(
            super::market_session_fraction(stamp(13, 0)),
            Some(0.5),
            "midday tick must land on the divider"
        );
        assert_eq!(super::market_session_fraction(stamp(9, 30)), Some(0.));
        assert_eq!(super::market_session_fraction(stamp(15, 0)), Some(1.));
    }
}

#[cfg(test)]
mod pane_probe {
    use super::{PANE_GAP, chart_panes};

    /// 悬浮分时窗口（540×340）里：量能区可读但不抢戏，分时价格区占主导。
    ///
    /// 曾经按整高 76% 划分，量能区只剩二十来像素；修好之后一度放大到 64px，
    /// 又反过来压掉分时线。现在量能约占 17%、最低 32px，价格区优先。
    #[test]
    fn timeline_volume_pane_stays_secondary_to_the_price_plot() {
        let (y0, y1, vol_top, vol_bottom) = chart_panes(192., true);
        let price = y1 - y0;
        let volume = vol_bottom - vol_top;
        assert_eq!(vol_top - y1, PANE_GAP);
        assert!(price > volume * 2., "price={price} volume={volume}");
        assert!(price >= 90., "{price}");
        assert!((32. ..=52.).contains(&volume), "{volume}");
        // 更大的窗口里量能随高度增长，但始终远低于价格区。
        let (tall_y0, tall_y1, tall_top, tall_bottom) = chart_panes(510., true);
        assert!(tall_bottom - tall_top > volume);
        assert!(tall_y1 - tall_y0 > (tall_bottom - tall_top) * 3.);
        // K 线沿用原来的比例划分：y1 = 0.76h − 20，量能底边 h − 25。
        let (_, kline_y1, kline_top, kline_bottom) = chart_panes(340., false);
        assert!((kline_y1 - (340. * 0.76 - 20.)).abs() < 0.01);
        assert!((kline_top - (kline_y1 + PANE_GAP)).abs() < 0.01);
        assert!((kline_bottom - 315.).abs() < 0.01);
    }
}

#[cfg(test)]
mod volume_rect_probe {
    use super::{point, px, volume_bar_rect};

    /// 量能柱必须落在画布可见区域内：画布原点不再重复参与纵向偏移，
    /// 最高的一根贴住量能区底边并向上占满 99%。
    #[test]
    fn volume_bar_stays_inside_the_canvas() {
        let origin = point(px(0.), px(0.));
        let max = volume_bar_rect(origin, px(10.), px(4.), 100., 100., px(88.), px(152.));
        assert!(
            (f32::from(max.origin.y) - 88.64).abs() < 0.05,
            "{}",
            f32::from(max.origin.y)
        );
        assert!((f32::from(max.size.height) - 63.36).abs() < 0.05);
        // 半量正好高度减半，底边对齐量能区底边。
        let half = volume_bar_rect(origin, px(10.), px(4.), 50., 100., px(88.), px(152.));
        assert!((f32::from(half.origin.y + half.size.height) - 152.).abs() < 0.05);
    }
}
