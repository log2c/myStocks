//! 图表只把领域计算的结果投影到画布；网络刷新、金融单位和数据校验由后台完成。
use crate::{AppView, components::*};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{button::*, *},
    *,
};
use mystocks_application::ui::{
    BreadthPoint, Candle, ChartPeriod, ChartView, UiCommand, WindowKind,
};
use mystocks_domain::{ViewWindow, moving_average_values};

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
    wheel: f32,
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
    pub(crate) fn render_chart(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Div {
        let chart = self.current_chart().clone();
        self.chart_state.update(&chart);
        let hover = self.kind == WindowKind::HoverChart;
        let mut root = div()
            .v_flex()
            .size_full()
            .rounded_lg()
            .overflow_hidden()
            .bg(rgba(chart.style.background))
            .text_color(rgba(chart.style.foreground));
        if !hover {
            root = root.child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(
                        div()
                            .id("chart-drag-region")
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                crate::windows::start_window_drag(window)
                            })
                            .v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(chart.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(chart.code.clone()),
                            ),
                    )
                    .child(
                        div()
                            .h_flex()
                            .gap_1()
                            .children(
                                [
                                    (ChartPeriod::Timeline, "分时"),
                                    (ChartPeriod::Day, "日 K"),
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
                                        UiCommand::SetChartPeriod {
                                            period,
                                            hover: false,
                                        },
                                    )
                                    .when(chart.period == period, |button| button.primary())
                                }),
                            )
                            .child(
                                action_button(
                                    "chart-close",
                                    "关闭",
                                    &self.bridge,
                                    UiCommand::CloseChart { hover: false },
                                )
                                .ghost(),
                            ),
                    ),
            );
        }
        let selected = self
            .chart_state
            .hover
            .and_then(|position| nearest_candle(&chart, &self.chart_state, position));
        let last = selected
            .or_else(|| self.chart_state.view.end().checked_sub(1))
            .and_then(|index| chart.candles.get(index));
        if chart.period != ChartPeriod::Timeline {
            root = root.child(
                div()
                    .h_flex()
                    .px_4()
                    .py_2()
                    .gap_4()
                    .text_xs()
                    .child(format!(
                        "成交额 {}",
                        amount(last.and_then(|bar| bar.amount))
                    ))
                    .child(format!(
                        "换手 {}",
                        percent(last.and_then(|bar| bar.turnover))
                    ))
                    .child(format!(
                        "振幅 {}",
                        percent(last.and_then(|bar| mystocks_domain::amplitude_pct(
                            Some(bar.high),
                            Some(bar.low),
                            bar.pre_close
                        )))
                    ))
                    .child(format!(
                        "市值 {}",
                        amount(last.and_then(|bar| mystocks_domain::market_value(
                            Some(bar.close),
                            chart.total_shares
                        )))
                    )),
            );
            if let Some(bar) = last {
                root = root.child(
                    div()
                        .h_flex()
                        .px_4()
                        .pb_2()
                        .gap_4()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(format!(
                            "{}  开 {:.3}  高 {:.3}  低 {:.3}  收 {:.3}",
                            bar.label, bar.open, bar.high, bar.low, bar.close
                        ))
                        .child(format!(
                            "涨幅 {}",
                            percent(
                                bar.pre_close
                                    .filter(|close| *close > 0.)
                                    .map(|close| (bar.close - close) / close * 100.)
                            )
                        )),
                );
            }
        } else {
            let latest = chart.timeline.last();
            let high = chart
                .timeline
                .iter()
                .map(|point| point.price)
                .reduce(f64::max);
            let low = chart
                .timeline
                .iter()
                .map(|point| point.price)
                .reduce(f64::min);
            root = root.child(
                div()
                    .h_flex()
                    .px_4()
                    .py_2()
                    .gap_4()
                    .text_xs()
                    .child(format!(
                        "最新 {}",
                        number(latest.map(|point| point.price), 3)
                    ))
                    .child(format!(
                        "涨幅 {}",
                        percent(
                            latest
                                .map(|point| point.price)
                                .zip(chart.pre_close.filter(|close| *close > 0.))
                                .map(|(price, close)| (price - close) / close * 100.)
                        )
                    ))
                    .child(format!("高 {}  低 {}", number(high, 3), number(low, 3)))
                    .when(chart.cost.is_some(), |this| {
                        this.child(format!(
                            "成本 {}  收益 {}",
                            number(chart.cost, 3),
                            percent(mystocks_domain::cost_return_pct(
                                latest.map(|point| point.price),
                                chart.cost
                            ))
                        ))
                    }),
            );
        }
        if chart.timeline.is_empty() && chart.candles.is_empty() {
            return root.child(empty_state(
                if chart.loading {
                    "正在加载行情"
                } else {
                    "暂无图表数据"
                },
                chart
                    .error
                    .clone()
                    .unwrap_or_else(|| "等待服务端返回交易日数据".into()),
                cx,
            ));
        }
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
                .flex_1()
                .min_h_0()
                .cursor_crosshair()
                .child(drawing)
                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                    this.chart_state.hover = Some(event.position);
                    if let Some((origin, view)) = this.chart_state.drag {
                        let width: f32 = this.chart_state.bounds.size.width.into();
                        let delta: f32 = (origin.x - event.position.x).into();
                        if width > 0. {
                            this.chart_state.view = view.pan(
                                this.current_chart().candles.len(),
                                f64::from(delta / width) * view.count as f64,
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
                    if this.current_chart().period == ChartPeriod::Timeline {
                        return;
                    }
                    let delta = event.delta.pixel_delta(px(26.));
                    let dy: f32 = delta.y.into();
                    this.chart_state.wheel += dy / 26.;
                    if this.chart_state.wheel.abs() >= 0.25 {
                        let bounds = this.chart_state.bounds;
                        let width: f32 = bounds.size.width.into();
                        let offset: f32 = (event.position.x - bounds.origin.x).into();
                        let anchor = this.chart_state.view.start as f64
                            + f64::from((offset / width.max(1.)).clamp(0., 1.))
                                * this.chart_state.view.count as f64;
                        let factor = 0.85_f64.powf(f64::from(this.chart_state.wheel));
                        this.chart_state.wheel = 0.;
                        this.chart_state.view = this.chart_state.view.zoom(
                            this.current_chart().candles.len(),
                            anchor,
                            factor,
                            this.current_chart().style.default_count.clamp(1, 5),
                        );
                        this.chart_state.touched = true;
                        cx.notify();
                    }
                    cx.stop_propagation();
                }))
                .on_pinch(cx.listener(|this, event: &PinchEvent, _, cx| {
                    let chart = this.current_chart();
                    if chart.period == ChartPeriod::Timeline {
                        return;
                    }
                    let total = chart.candles.len();
                    let minimum = chart.style.default_count.clamp(1, 5);
                    let bounds = this.chart_state.bounds;
                    let width: f32 = bounds.size.width.into();
                    let offset: f32 = (event.position.x - bounds.origin.x).into();
                    let anchor = this.chart_state.view.start as f64
                        + f64::from(((offset - 55.) / (width - 110.).max(1.)).clamp(0., 1.))
                            * this.chart_state.view.count as f64;
                    let factor = mystocks_domain::pinch_zoom_factor(f64::from(event.delta));
                    this.chart_state.view =
                        this.chart_state.view.zoom(total, anchor, factor, minimum);
                    this.chart_state.touched = true;
                    cx.notify();
                    cx.stop_propagation();
                })),
        );
        root.child(
            div()
                .h_flex()
                .px_4()
                .py_2()
                .justify_between()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(if chart.period == ChartPeriod::Timeline {
                    "价格线 · 均价线 · 分钟量".to_string()
                } else {
                    format!(
                        "显示 {} 根 / {} 根历史 · 拖动平移，滚轮缩放",
                        self.chart_state.view.count,
                        chart.candles.len()
                    )
                })
                .child(if chart.loading {
                    "正在刷新…".to_string()
                } else {
                    chart.error.unwrap_or_default()
                }),
        )
    }
}

fn chrono_time(timestamp: i64) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    chrono::DateTime::from_timestamp_millis(timestamp)
        .map(|time| time.with_timezone(&mystocks_domain::china_offset()))
}

fn timeline_positions(chart: &ChartView) -> Vec<f32> {
    let valid: Vec<_> = chart
        .trade_periods
        .iter()
        .filter(|period| period.end_ms > period.begin_ms)
        .collect();
    let total = valid
        .iter()
        .map(|period| period.end_ms - period.begin_ms)
        .sum::<i64>();
    if total <= 0 {
        let length = chart.timeline.len().saturating_sub(1).max(1) as f32;
        return chart
            .timeline
            .iter()
            .enumerate()
            .map(|(index, _)| index as f32 / length)
            .collect();
    }
    chart
        .timeline
        .iter()
        .map(|point| {
            let elapsed = valid
                .iter()
                .map(|period| {
                    (point.timestamp - period.begin_ms).clamp(0, period.end_ms - period.begin_ms)
                })
                .sum::<i64>();
            (elapsed as f64 / total as f64).clamp(0., 1.) as f32
        })
        .collect()
}

fn nearest_candle(chart: &ChartView, state: &ChartState, position: Point<Pixels>) -> Option<usize> {
    if chart.candles.is_empty() {
        return None;
    }
    let width: f32 = state.bounds.size.width.into();
    let x: f32 = (position.x - state.bounds.origin.x).into();
    let fraction = ((x - 55.) / (width - 110.).max(1.)).clamp(0., 0.9999);
    Some(
        (state.view.start + (fraction * state.view.count as f32) as usize)
            .min(chart.candles.len() - 1),
    )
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
    let x0 = origin.x + px(55.);
    let x1 = origin.x + px(width - 55.);
    let y0 = origin.y + px(15.);
    let y1 = origin.y + px((height * 0.76 - 20.).max(30.));
    let vol_top = y1 + px(20.);
    let vol_bottom = origin.y + px(height - 25.);
    let plot_width: f32 = (x1 - x0).into();
    let plot_height: f32 = (y1 - y0).into();
    let bars: Vec<&Candle> = chart
        .candles
        .iter()
        .skip(state.view.start)
        .take(state.view.count)
        .collect();
    let (mut low, mut high) = if chart.period == ChartPeriod::Timeline {
        let low = chart
            .timeline
            .iter()
            .flat_map(|p| [Some(p.price), p.average])
            .flatten()
            .reduce(f64::min)
            .unwrap_or(0.);
        let high = chart
            .timeline
            .iter()
            .flat_map(|p| [Some(p.price), p.average])
            .flatten()
            .reduce(f64::max)
            .unwrap_or(1.);
        if let Some(close) = chart.pre_close.filter(|close| *close > 0.) {
            let mut range = (high - close)
                .abs()
                .max((low - close).abs())
                .max(close * 0.002);
            if chart.style.fixed_range {
                let limit = mystocks_domain::SecurityId::parse(&chart.code)
                    .ok()
                    .and_then(|security| security.price_limit_pct())
                    .unwrap_or(10.);
                range = range.max(close * limit / 100.);
            }
            (close - range, close + range)
        } else {
            (low, high)
        }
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
    if high <= low {
        high += 1.;
        low -= 1.;
    }
    let margin = (high - low) * 0.04;
    high += margin;
    low -= margin;
    let y = |price: f64| y1 - px(((price - low) / (high - low)) as f32 * plot_height);
    if chart.period == ChartPeriod::Timeline {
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
        let len = chart.timeline.len().max(2);
        let positions = timeline_positions(chart);
        let max_volume = chart
            .timeline
            .iter()
            .map(|p| p.volume)
            .reduce(f64::max)
            .unwrap_or(1.)
            .max(1.);
        let x = |index: usize| x0 + px(plot_width * positions.get(index).copied().unwrap_or(0.));
        let mut previous = None;
        let mut previous_average = None;
        let mut previous_price = chart.pre_close;
        let mut previous_up = true;
        for (index, point_data) in chart.timeline.iter().enumerate() {
            let at = point(x(index), y(point_data.price));
            if let Some(last) = previous {
                line(window, last, at, rgba(chart.style.price).into(), 1.6);
            }
            previous = Some(at);
            if let Some(average) = point_data.average {
                let at = point(x(index), y(average));
                if let Some(last) = previous_average {
                    line(window, last, at, rgba(chart.style.average).into(), 1.2);
                }
                previous_average = Some(at);
            }
            let up = match previous_price {
                Some(price) if point_data.price > price => true,
                Some(price) if point_data.price < price => false,
                _ => previous_up,
            };
            if point_data.volume > 0. {
                let bar_height = (vol_bottom - vol_top) * ((point_data.volume / max_volume) as f32);
                quad(
                    window,
                    Bounds::new(
                        point(x(index) - px(1.), vol_bottom - bar_height),
                        size(px((plot_width / len as f32 * 0.7).max(1.)), bar_height),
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
            let index = positions
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| (**a - target).abs().total_cmp(&(**b - target).abs()))
                .map(|(index, _)| index)
                .unwrap_or(0);
            if let Some(value) = chart.timeline.get(index) {
                let px = x(index);
                line(
                    window,
                    point(px, y0),
                    point(px, vol_bottom),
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
                text(
                    window,
                    cx,
                    point(x0 + gpui_kit::px(5.), y0),
                    format!(
                        "{}  {:.3}  {}",
                        value.label,
                        value.price,
                        percent(
                            chart
                                .pre_close
                                .filter(|p| *p > 0.)
                                .map(|p| (value.price - p) / p * 100.)
                        )
                    ),
                    rgba(chart.style.foreground).into(),
                );
            }
        }
    } else {
        let count = bars.len().max(1);
        let slot = plot_width / count as f32;
        let body_width = (slot * 0.7).clamp(1., 24.);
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
            let x = x0 + px(slot * (index as f32 + 0.5));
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
                let h = (vol_bottom - vol_top) * (bar.volume / max_volume) as f32;
                quad(
                    window,
                    Bounds::new(
                        point(x - px(body_width / 2.), vol_bottom - h),
                        size(px(body_width), h),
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
                    let anchor_x = x0 + px(slot * ((index - state.view.start) as f32 + 0.5));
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
                    let at = point(x0 + px(slot * (index as f32 + 0.5)), y(*value));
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
            let x = x0 + px(slot * ((index - state.view.start) as f32 + 0.5));
            line(
                window,
                point(x, y0),
                point(x, vol_bottom),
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
        line(
            window,
            point(x0, y(cost)),
            point(x1, y(cost)),
            rgba(chart.style.cost).into(),
            1.,
        );
        text(
            window,
            cx,
            point(x0, y(cost) - px(16.)),
            format!("成本 {cost:.3}"),
            rgba(chart.style.cost).into(),
        );
    }
    for step in 0..=4 {
        let value = high - (high - low) * step as f64 / 4.;
        text(
            window,
            cx,
            point(origin.x + px(3.), y(value) - px(6.)),
            format!("{value:.2}"),
            rgba(chart.style.foreground).into(),
        );
    }
}

pub(crate) fn breadth_canvas(points: Vec<BreadthPoint>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let width: f32 = bounds.size.width.into();
            let height: f32 = bounds.size.height.into();
            let max = points
                .iter()
                .flat_map(|p| [p.up, p.down])
                .flatten()
                .max()
                .unwrap_or(1)
                .max(1) as f32;
            let n = points.len().max(2);
            for (up, color) in [(true, UP), (false, DOWN)] {
                let mut previous = None;
                for (index, p) in points.iter().enumerate() {
                    if let Some(value) = if up { p.up } else { p.down } {
                        let at = bounds.origin
                            + point(
                                px(25. + (width - 50.) * index as f32 / (n - 1) as f32),
                                px(height - 30. - (height - 60.) * value as f32 / max),
                            );
                        if let Some(last) = previous {
                            line(window, last, at, rgb(color).into(), 2.);
                        }
                        previous = Some(at);
                    }
                }
            }
        },
    )
    .size_full()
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
        .shape_line(value.into(), px(11.), &[run], None);
    let _ = shaped.paint(position, px(14.), TextAlign::Left, None, window, cx);
}
