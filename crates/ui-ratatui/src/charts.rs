//! Chart rendering and indicator preparation for the terminal adapter.

use super::CandleViewport;
#[cfg(test)]
use super::theme::ThemeEnvironment;
use super::theme::{ChartPalette, Theme};
use mystocks_application::ui::{AppSnapshot, Candle, ChartPeriod, ChartTradePeriod, ChartView};
use mystocks_domain::chart::{
    VolumeDirection, candle_body_filled, moving_average_color, moving_average_values,
};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Style},
    symbols,
    text::{Line, Span},
    widgets::{
        Axis, Block, Borders, Chart, Dataset, GraphType, Paragraph, Wrap,
        canvas::{Canvas, Context, Line as CanvasLine, Rectangle},
    },
};
use std::ops::Range;

type Samples = Vec<(f64, f64)>;
type Segments = Vec<Samples>;

#[cfg(test)]
pub(super) fn draw_chart(
    frame: &mut Frame<'_>,
    area: Rect,
    snapshot: &AppSnapshot,
    candle_view: CandleViewport,
) {
    draw_chart_with_theme(
        frame,
        area,
        snapshot,
        candle_view,
        super::resolve_theme(ThemeEnvironment::default(), snapshot),
    );
}

pub(super) fn draw_chart_with_theme(
    frame: &mut Frame<'_>,
    area: Rect,
    snapshot: &AppSnapshot,
    candle_view: CandleViewport,
    theme: Theme,
) {
    let chart = &snapshot.chart;
    let palette = theme.chart(&chart.style);
    frame.render_widget(Paragraph::new("").style(palette.style()), area);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(8),
            Constraint::Length(1),
        ])
        .split(area);
    let change = snapshot
        .rows
        .iter()
        .find(|row| row.code == chart.code)
        .and_then(|row| row.cells.get(3))
        .map(|cell| cell.text.as_str())
        .unwrap_or("--");
    let last_price = if chart.period.is_timeline() {
        chart.timeline.last().map(|point| point.price)
    } else {
        chart.candles.last().map(|candle| candle.close)
    };
    let show_cost = chart.period.is_timeline() && chart.cost.is_some();
    let header = Layout::horizontal([
        Constraint::Min(20),
        Constraint::Length(if show_cost { 24 } else { 0 }),
    ])
    .split(chunks[0]);
    let left = if show_cost {
        vec![
            Line::styled(
                format!(
                    "{} ({})  {}",
                    chart.name,
                    chart.code,
                    period_name(chart.period),
                ),
                theme.heading(),
            ),
            Line::styled(
                format!("最新 {}  涨跌 {}", price_text(last_price), change),
                theme.heading(),
            ),
        ]
    } else {
        vec![Line::styled(
            format!(
                "{} ({})  {}  最新 {}  涨跌 {}",
                chart.name,
                chart.code,
                period_name(chart.period),
                price_text(last_price),
                change,
            ),
            theme.heading(),
        )]
    };
    frame.render_widget(Paragraph::new(left), header[0]);
    if show_cost
        && let Some(cost) = header[1]
            .width
            .checked_sub(3)
            .filter(|width| *width > 0)
            .map(|_| header[1])
    {
        let summary = cost_summary_lines(chart, last_price, palette);
        frame.render_widget(
            Paragraph::new(summary)
                .alignment(Alignment::Right)
                .style(palette.style()),
            cost,
        );
    }
    if chart.loading {
        frame.render_widget(Paragraph::new("正在加载图表数据…"), chunks[1]);
    } else if let Some(error) = &chart.error {
        frame.render_widget(Paragraph::new(error.as_str()), chunks[1]);
    } else if chart.period.is_timeline() {
        if chart.timeline.is_empty() {
            frame.render_widget(Paragraph::new("暂无分时数据"), chunks[1]);
        } else {
            draw_timeline(frame, chunks[1], chart, palette);
        }
    } else if chart.candles.is_empty() {
        frame.render_widget(Paragraph::new("暂无 K 线数据"), chunks[1]);
    } else {
        draw_candles(frame, chunks[1], chart, candle_view, palette);
    }
    let ma_hint = if chart.period.is_timeline() {
        ""
    } else if candle_view.show_mas {
        "a 均线:开  "
    } else {
        "a 均线:关  "
    };
    frame.render_widget(
        Paragraph::new(format!(
            "t 分时 5 五日 d 日K w 周K m 月K  {ma_hint}+ 放大 - 缩小 ←/→ 平移 Esc 返回"
        ))
        .style(palette.style()),
        chunks[2],
    );
    // Wide glyph continuation cells and canvas internals can reset inherited
    // colors. Restore only defaults inside this chart; Auto stays terminal-native.
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            let cell = &mut frame.buffer_mut()[(x, y)];
            if cell.bg == Color::Reset {
                cell.set_bg(palette.background);
            }
            if cell.fg == Color::Reset {
                cell.set_fg(palette.foreground);
            }
            if !palette.enabled {
                cell.set_fg(Color::Reset);
            }
        }
    }
}

fn cost_summary_lines(
    chart: &ChartView,
    last_price: Option<f64>,
    palette: ChartPalette,
) -> Vec<Line<'static>> {
    let cost = chart.cost.filter(|cost| cost.is_finite() && *cost > 0.0);
    let profit = mystocks_domain::cost_return_pct(last_price, cost);
    let breakeven = mystocks_domain::breakeven_gain_pct(last_price, cost);
    let (label, value, tone) = match (cost, profit, breakeven) {
        (None, _, _) => return vec![Line::from(""), Line::from("")],
        (Some(_), Some(profit), _) if profit >= 0.0 => {
            ("收益率", format!("{profit:+.2}%"), palette.up)
        }
        (Some(_), _, Some(breakeven)) => ("回本涨幅", format!("{breakeven:.2}%"), palette.down),
        _ => ("收益率", "--".into(), palette.reference),
    };
    vec![
        Line::styled(
            format!(
                "持仓成本 {}",
                cost.map_or("--".into(), |value| format!("{value:.3}"))
            ),
            palette.style(),
        ),
        Line::styled(
            format!("{label} {value}"),
            palette.style().fg(palette.indicator(tone)),
        ),
    ]
}

fn period_name(period: ChartPeriod) -> &'static str {
    match period {
        ChartPeriod::Timeline => "分时",
        ChartPeriod::FiveDay => "五日分时",
        ChartPeriod::Day => "日K",
        ChartPeriod::Week => "周K",
        ChartPeriod::Month => "月K",
    }
}

fn price_text(price: Option<f64>) -> String {
    price
        .filter(|price| price.is_finite())
        .map(|price| format!("{price:.2}"))
        .unwrap_or_else(|| "--".into())
}

pub(super) fn trade_axis_length(periods: &[ChartTradePeriod]) -> f64 {
    let total = periods
        .iter()
        .map(|period| period.end_ms.saturating_sub(period.begin_ms).max(0) as f64 / 60_000.0)
        .sum::<f64>();
    if total > 0.0 { total } else { 240.0 }
}

pub(super) fn timeline_x(timestamp: i64, periods: &[ChartTradePeriod]) -> f64 {
    let mut offset = 0.0;
    for period in periods {
        let duration = period.end_ms.saturating_sub(period.begin_ms).max(0) as f64 / 60_000.0;
        if timestamp <= period.end_ms {
            let elapsed = timestamp.saturating_sub(period.begin_ms).max(0) as f64 / 60_000.0;
            return offset + elapsed.min(duration);
        }
        offset += duration;
    }
    offset
}

fn sample_x(chart: &ChartView, timestamp: i64) -> f64 {
    if chart.trade_periods.is_empty() {
        timestamp.saturating_sub(chart.timeline[0].timestamp).max(0) as f64 / 60_000.0
    } else {
        timeline_x(timestamp, &chart.trade_periods)
    }
}

pub(super) fn dense_line(points: &[(f64, f64)], subdivisions: usize) -> Samples {
    if points.len() < 2 || subdivisions <= 1 {
        return points.to_vec();
    }
    let mut dense = Vec::with_capacity((points.len() - 1) * subdivisions + 1);
    dense.push(points[0]);
    for pair in points.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        for step in 1..subdivisions {
            let ratio = step as f64 / subdivisions as f64;
            dense.push((x0 + (x1 - x0) * ratio, y0 + (y1 - y0) * ratio));
        }
        dense.push((x1, y1));
    }
    dense
}

// Keep absent slots as breaks. Filtering them out would join unrelated samples.
fn line_segments(samples: impl IntoIterator<Item = Option<(f64, f64)>>) -> Segments {
    let mut segments = Vec::new();
    let mut segment: Samples = Vec::new();
    for sample in samples {
        let sample = sample.filter(|(x, y)| x.is_finite() && y.is_finite());
        if !segment.is_empty()
            && (sample.is_none()
                || sample.is_some_and(|(x, _)| segment.last().is_some_and(|last| x <= last.0)))
        {
            segments.push(std::mem::take(&mut segment));
        }
        if let Some(sample) = sample {
            segment.push(sample);
        }
    }
    if !segment.is_empty() {
        segments.push(segment);
    }
    segments
}

pub(super) fn timeline_axis_labels() -> Vec<Span<'static>> {
    ["09:30", "10:30", "11:30 / 13:00", "14:00", "15:00"]
        .into_iter()
        .map(Span::from)
        .collect()
}

fn clock_label(timestamp: i64) -> String {
    let minutes = (timestamp / 60_000 + 8 * 60).rem_euclid(24 * 60);
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

fn time_labels(chart: &ChartView) -> Vec<Span<'static>> {
    if chart.period == ChartPeriod::FiveDay && !chart.timeline_sessions.is_empty() {
        // Axis places labels evenly; choose evenly spaced session dates as well.
        let sessions = &chart.timeline_sessions;
        let count = sessions.len().min(5);
        return (0..count)
            .map(|index| {
                let session = &sessions[index * (sessions.len() - 1) / (count - 1).max(1)];
                Span::raw(session.date.clone())
            })
            .collect();
    }
    if chart.trade_periods.is_empty() {
        return timeline_axis_labels();
    }
    let length = trade_axis_length(&chart.trade_periods);
    (0..=4)
        .map(|index| {
            let target = length * index as f64 / 4.0;
            let mut offset = 0.0;
            for (position, period) in chart.trade_periods.iter().enumerate() {
                let duration =
                    period.end_ms.saturating_sub(period.begin_ms).max(0) as f64 / 60_000.0;
                if target <= offset + duration {
                    let timestamp = period.begin_ms + ((target - offset) * 60_000.0) as i64;
                    let mut label = clock_label(timestamp);
                    if (target - offset - duration).abs() < 1e-6
                        && let Some(next) = chart.trade_periods.get(position + 1)
                    {
                        label.push_str(" / ");
                        label.push_str(&clock_label(next.begin_ms));
                    }
                    return Span::raw(label);
                }
                offset += duration;
            }
            Span::raw(clock_label(chart.trade_periods.last().unwrap().end_ms))
        })
        .collect()
}

fn finite_bounds(values: impl IntoIterator<Item = f64>) -> (f64, f64) {
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    for value in values.into_iter().filter(|value| value.is_finite()) {
        low = low.min(value);
        high = high.max(value);
    }
    padded_range(low, high)
}

fn timeline_bounds(chart: &ChartView) -> (f64, f64) {
    finite_bounds(
        chart
            .timeline
            .iter()
            .flat_map(|point| [Some(point.price), point.average])
            .chain([chart.pre_close, chart.timeline_low, chart.timeline_high])
            .flatten(),
    )
}

fn timeline_segments(chart: &ChartView, average: bool) -> Segments {
    let mut samples = Vec::new();
    let mut previous: Option<(i64, f64, Option<usize>)> = None;
    for point in &chart.timeline {
        let x = sample_x(chart, point.timestamp);
        let session = chart.trade_periods.iter().position(|period| {
            point.timestamp >= period.begin_ms && point.timestamp <= period.end_ms
        });
        // Compressed trading time still exposes missing minutes and period boundaries.
        if previous.is_some_and(|(timestamp, previous_x, previous_session)| {
            point.timestamp <= timestamp
                || x - previous_x > 1.5
                || (!chart.trade_periods.is_empty() && session != previous_session)
        }) {
            samples.push(None);
        }
        samples.push(
            (if average {
                point.average
            } else {
                Some(point.price)
            })
            .map(|value| (x, value)),
        );
        previous = Some((point.timestamp, x, session));
    }
    line_segments(samples)
        .into_iter()
        .map(|segment| dense_line(&segment, 4))
        .collect()
}

fn legend_layout(frame: &mut Frame<'_>, area: Rect, spans: Vec<Span<'static>>) -> Rect {
    let line = Line::from(spans);
    let height = line
        .width()
        .div_ceil(usize::from(area.width).max(1))
        .clamp(1, 3) as u16;
    let chunks = Layout::vertical([Constraint::Length(height), Constraint::Min(0)]).split(area);
    frame.render_widget(Paragraph::new(line).wrap(Wrap { trim: false }), chunks[0]);
    chunks[1]
}

fn draw_timeline(frame: &mut Frame<'_>, area: Rect, chart: &ChartView, palette: ChartPalette) {
    let prices = timeline_segments(chart, false);
    let averages = timeline_segments(chart, true);
    let end_x = trade_axis_length(&chart.trade_periods).max(
        chart
            .timeline
            .iter()
            .map(|point| sample_x(chart, point.timestamp))
            .fold(0.0, f64::max),
    );
    let (min_y, max_y) = timeline_bounds(chart);
    let reference = chart
        .pre_close
        .filter(|value| value.is_finite())
        .map(|close| vec![(0.0, close), (end_x, close)])
        .unwrap_or_default();
    let last = chart.timeline.last();
    let area = legend_layout(
        frame,
        area,
        vec![
            Span::styled(
                format!("价格 {}  ", price_text(last.map(|point| point.price))),
                palette.price,
            ),
            Span::styled(
                format!(
                    "均价 {}  ",
                    price_text(last.and_then(|point| point.average))
                ),
                palette.average,
            ),
            Span::styled(
                format!("昨收 {}", price_text(chart.pre_close)),
                palette.reference,
            ),
        ],
    );
    let mut datasets = Vec::new();
    for (segments, color) in [(&prices, palette.price), (&averages, palette.average)] {
        for segment in segments {
            datasets.push(
                Dataset::default()
                    .marker(symbols::Marker::Braille)
                    .graph_type(GraphType::Line)
                    .style(Style::default().fg(color))
                    .data(segment),
            );
        }
    }
    datasets.push(
        Dataset::default()
            .marker(symbols::Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(palette.reference))
            .data(&reference),
    );
    let areas =
        Layout::vertical([Constraint::Percentage(72), Constraint::Percentage(28)]).split(area);
    let y_labels = (0..=4)
        .map(|index| {
            Span::raw(format!(
                "{:.2}",
                min_y + (max_y - min_y) * index as f64 / 4.0
            ))
        })
        .collect::<Vec<_>>();
    frame.render_widget(
        Chart::new(datasets)
            .style(palette.style())
            .block(
                Block::default()
                    .title("价格 / 均价 / 昨收")
                    .borders(Borders::ALL),
            )
            .x_axis(
                Axis::default()
                    .bounds([0.0, end_x])
                    .labels(time_labels(chart)),
            )
            .y_axis(Axis::default().bounds([min_y, max_y]).labels(y_labels)),
        areas[0],
    );
    let max_volume = chart
        .timeline
        .iter()
        .map(|point| point.volume)
        .filter(|volume| volume.is_finite() && *volume >= 0.0)
        .fold(1.0_f64, f64::max);
    let plot = canvas_axes(
        frame,
        areas[1],
        "成交量",
        (0.0, max_volume),
        &time_labels(chart),
        false,
        palette,
    );
    frame.render_widget(
        Canvas::default()
            .background_color(palette.background)
            .x_bounds([0.0, end_x])
            .y_bounds([0.0, max_volume])
            .paint(|context| {
                draw_grid(context, (0.0, end_x), (0.0, max_volume), palette.grid);
                for (index, color) in timeline_volume_colors(chart, palette) {
                    let point = &chart.timeline[index];
                    let x = sample_x(chart, point.timestamp);
                    context.draw(&CanvasLine {
                        x1: x,
                        y1: 0.0,
                        x2: x,
                        y2: point.volume,
                        color,
                    });
                }
            }),
        plot,
    );
}

fn timeline_volume_colors(chart: &ChartView, palette: ChartPalette) -> Vec<(usize, Color)> {
    let mut previous_price = chart.pre_close.filter(|value| value.is_finite());
    let mut direction = VolumeDirection::Flat;
    let mut bars = Vec::new();
    for (index, point) in chart.timeline.iter().enumerate() {
        if point.price.is_finite() {
            if let Some(previous) = previous_price {
                if point.price > previous {
                    direction = VolumeDirection::Up;
                } else if point.price < previous {
                    direction = VolumeDirection::Down;
                }
            }
            previous_price = Some(point.price);
        }
        if point.volume.is_finite() && point.volume > 0.0 {
            let color = match direction {
                VolumeDirection::Up => palette.up,
                VolumeDirection::Down => palette.down,
                VolumeDirection::Flat => palette.reference,
            };
            bars.push((index, color));
        }
    }
    bars
}

struct MovingAverage {
    period: usize,
    color: Color,
    values: Vec<Option<f64>>,
}

fn candle_averages(chart: &ChartView) -> Vec<MovingAverage> {
    // Preserve original slots and hidden warmup. Missing closes invalidate only their windows.
    let closes: Vec<_> = chart
        .candles
        .iter()
        .map(|candle| valid_candle(candle).then_some(candle.close))
        .collect();
    let mut averages: Vec<MovingAverage> = Vec::new();
    for &period in &chart.style.ma_periods {
        if period == 0 || averages.iter().any(|average| average.period == period) {
            continue;
        }
        let color = moving_average_color(i32::try_from(period).unwrap_or(i32::MAX));
        averages.push(MovingAverage {
            period,
            color: Color::Rgb(color.r, color.g, color.b),
            values: moving_average_values(&closes, period),
        });
    }
    averages
}

fn valid_candle(candle: &Candle) -> bool {
    [candle.open, candle.high, candle.low, candle.close]
        .into_iter()
        .all(f64::is_finite)
        && candle.low <= candle.high
        && (candle.low..=candle.high).contains(&candle.open)
        && (candle.low..=candle.high).contains(&candle.close)
}

fn candle_bounds(chart: &ChartView, range: Range<usize>, averages: &[MovingAverage]) -> (f64, f64) {
    finite_bounds(
        chart.candles[range.clone()]
            .iter()
            .filter(|candle| valid_candle(candle))
            .flat_map(|candle| [candle.low, candle.high])
            .chain(
                averages
                    .iter()
                    .flat_map(|average| average.values[range.clone()].iter().flatten().copied()),
            )
            .chain(chart.cost.filter(|value| value.is_finite())),
    )
}

fn visible_average(average: &MovingAverage, range: Range<usize>) -> Segments {
    line_segments(
        average.values[range]
            .iter()
            .enumerate()
            .map(|(index, value)| value.map(|value| (index as f64, value))),
    )
}

fn candle_legend(
    averages: &[MovingAverage],
    last_index: usize,
    cost: Option<f64>,
    palette: ChartPalette,
) -> Vec<Span<'static>> {
    let mut legend: Vec<_> = averages
        .iter()
        .map(|average| {
            Span::styled(
                format!(
                    "MA{} {}  ",
                    average.period,
                    price_text(average.values[last_index])
                ),
                palette.indicator(average.color),
            )
        })
        .collect();
    if let Some(cost) = cost.filter(|value| value.is_finite()) {
        legend.push(Span::styled(
            format!("成本 {}  ", price_text(Some(cost))),
            palette.cost,
        ));
    }
    legend
}

fn draw_dashed_hline(
    context: &mut Context<'_>,
    plot: Rect,
    x_bounds: (f64, f64),
    bounds: (f64, f64),
    price: f64,
    color: Color,
) {
    let span = bounds.1 - bounds.0;
    if span <= 0.0 || !span.is_finite() || !price.is_finite() {
        return;
    }
    let y_ratio = (price - bounds.0) / span;
    if !(0.0..=1.0).contains(&y_ratio) {
        return;
    }
    let y = bounds.0 + span * y_ratio;
    // Terminal cells are slightly wider than tall; short dots/dashes keep the
    // reference subdued at this scale, matching the old 4px dash / 3px gap.
    let cells = plot.width.clamp(1, 200) as usize;
    let mut index = 0usize;
    while index + 2 <= cells {
        let start = index as f64 / cells as f64;
        let end = (index + 2) as f64 / cells as f64;
        context.draw(&CanvasLine {
            x1: x_bounds.0 + (x_bounds.1 - x_bounds.0) * start,
            y1: y,
            x2: x_bounds.0 + (x_bounds.1 - x_bounds.0) * end,
            y2: y,
            color,
        });
        index += 4;
    }
}

fn draw_cost_labels(
    context: &mut Context<'_>,
    plot: Rect,
    x_bounds: (f64, f64),
    bounds: (f64, f64),
    cost: f64,
    current: Option<f64>,
    palette: ChartPalette,
) {
    let span = bounds.1 - bounds.0;
    if span <= 0.0 || !span.is_finite() {
        return;
    }
    let y_ratio = |price: f64| (price - bounds.0) / span;
    let cost_ratio = y_ratio(cost);
    if !(0.0..=1.0).contains(&cost_ratio) || plot.width < 8 {
        return;
    }
    let text_x = x_bounds.0 + (x_bounds.1 - x_bounds.0) * 0.03;
    let near =
        current.is_some_and(|price| (price - cost).abs() / span * f64::from(plot.height) < 1.0);
    let mut cost_y = bounds.0 + span * cost_ratio;
    if cost_ratio < 0.08 {
        cost_y = bounds.0 + span * (cost_ratio + 0.10).min(1.0);
    }
    context.print(
        text_x,
        cost_y,
        Span::styled(format!("成本 {cost:.3}"), palette.style().fg(palette.cost)),
    );
    if let Some(current) = current.filter(|value| value.is_finite()) {
        let ratio = y_ratio(current);
        if (0.0..=1.0).contains(&ratio) {
            let mut y = bounds.0 + span * ratio;
            if near {
                y = bounds.0 + span * (ratio - 0.10).max(0.0);
            }
            context.print(
                text_x,
                y,
                Span::styled(
                    format!("当前 {current:.3}"),
                    palette.style().fg(palette.reference),
                ),
            );
        }
    }
}

// Canvas has no axes. Reserve an aligned price column when requested and a
// date/time row explicitly.
fn canvas_axes(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    bounds: (f64, f64),
    labels: &[Span<'_>],
    show_y_labels: bool,
    palette: ChartPalette,
) -> Rect {
    let style = palette.style();
    let block = Block::default()
        .title(title.to_owned())
        .borders(Borders::ALL)
        .style(style);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let rows = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let plot = if show_y_labels {
        let columns =
            Layout::horizontal([Constraint::Length(10), Constraint::Min(0)]).split(rows[0]);
        let steps = usize::from(columns[1].height.saturating_sub(1)).min(4);
        for index in 0..=steps {
            let ratio = index as f64 / steps.max(1) as f64;
            let y = columns[0].y
                + (ratio * f64::from(columns[1].height.saturating_sub(1))).round() as u16;
            let label = format!("{:.2} ", bounds.1 - (bounds.1 - bounds.0) * ratio);
            frame.render_widget(
                Paragraph::new(label)
                    .alignment(Alignment::Right)
                    .style(style),
                Rect::new(
                    columns[0].x,
                    y,
                    columns[0].width,
                    u16::from(columns[1].height > 0),
                ),
            );
        }
        columns[1]
    } else {
        rows[0]
    };
    if !labels.is_empty() && plot.width > 0 {
        let count = labels.len();
        let label_area = Rect::new(plot.x, rows[1].y, plot.width, rows[1].height);
        let columns =
            Layout::horizontal(vec![Constraint::Ratio(1, count as u32); count]).split(label_area);
        for (index, label) in labels.iter().enumerate() {
            let alignment = if index == 0 {
                Alignment::Left
            } else if index + 1 == count {
                Alignment::Right
            } else {
                Alignment::Center
            };
            frame.render_widget(
                Paragraph::new(Line::from(label.clone()))
                    .alignment(alignment)
                    .style(style),
                columns[index],
            );
        }
    }
    plot
}

fn draw_grid(context: &mut Context<'_>, x: (f64, f64), y: (f64, f64), color: Color) {
    for index in 0..=4 {
        let value = y.0 + (y.1 - y.0) * index as f64 / 4.0;
        context.draw(&CanvasLine {
            x1: x.0,
            y1: value,
            x2: x.1,
            y2: value,
            color,
        });
    }
}

fn draw_candles(
    frame: &mut Frame<'_>,
    area: Rect,
    chart: &ChartView,
    candle_view: CandleViewport,
    palette: ChartPalette,
) {
    let range = candle_view.range(chart.candles.len());
    let visible = &chart.candles[range.clone()];
    if visible.is_empty() {
        return;
    }
    if !visible.iter().any(valid_candle) {
        frame.render_widget(Paragraph::new("暂无有效 OHLC 数据"), area);
        return;
    }
    let averages = if candle_view.show_mas {
        candle_averages(chart)
    } else {
        Vec::new()
    };
    let bounds = candle_bounds(chart, range.clone(), &averages);
    let volume_max = visible
        .iter()
        .filter(|candle| valid_candle(candle))
        .map(|candle| candle.volume)
        .filter(|value| value.is_finite() && *value >= 0.0)
        .fold(1.0_f64, f64::max);
    let legend = candle_legend(&averages, range.end - 1, chart.cost, palette);
    let area = if legend.is_empty() {
        area
    } else {
        legend_layout(frame, area, legend)
    };
    let areas =
        Layout::vertical([Constraint::Percentage(72), Constraint::Percentage(28)]).split(area);
    let labels = vec![
        Span::raw(visible[0].label.clone()),
        Span::raw(visible[visible.len() / 2].label.clone()),
        Span::raw(visible[visible.len() - 1].label.clone()),
    ];
    let title = format!(
        "OHLC  {} — {}  ({}/{})",
        visible[0].label,
        visible[visible.len() - 1].label,
        visible.len(),
        chart.candles.len()
    );
    let plot = canvas_axes(frame, areas[0], &title, bounds, &labels, true, palette);
    let x_bounds = (-0.5, visible.len() as f64 - 0.5);
    let segments: Vec<_> = averages
        .iter()
        .map(|average| {
            (
                palette.indicator(average.color),
                visible_average(average, range.clone()),
            )
        })
        .collect();
    frame.render_widget(
        Canvas::default()
            .background_color(palette.background)
            .x_bounds([x_bounds.0, x_bounds.1])
            .y_bounds([bounds.0, bounds.1])
            .paint(|context| {
                draw_grid(context, x_bounds, bounds, palette.grid);
                for (index, candle) in visible
                    .iter()
                    .enumerate()
                    .filter(|(_, candle)| valid_candle(candle))
                {
                    let x = index as f64;
                    let color = if candle.close >= candle.open {
                        palette.up
                    } else {
                        palette.down
                    };
                    let bottom = candle.open.min(candle.close);
                    let top = candle.open.max(candle.close);
                    // Split the wick so hollow rising bodies stay empty.
                    context.draw(&CanvasLine {
                        x1: x,
                        y1: candle.low,
                        x2: x,
                        y2: bottom,
                        color,
                    });
                    context.draw(&CanvasLine {
                        x1: x,
                        y1: top,
                        x2: x,
                        y2: candle.high,
                        color,
                    });
                    let body = Rectangle {
                        x: x - 0.3,
                        y: bottom,
                        width: 0.6,
                        height: top - bottom,
                        color,
                    };
                    context.draw(&body);
                    if candle_body_filled(
                        if chart.style.solid_candles {
                            "solid"
                        } else {
                            "hollow"
                        },
                        Some(candle.open),
                        Some(candle.close),
                    ) {
                        let steps =
                            ((top - bottom) / (bounds.1 - bounds.0) * f64::from(plot.height) * 4.0)
                                .ceil()
                                .max(1.0) as usize;
                        for step in 0..=steps {
                            let y = bottom + (top - bottom) * step as f64 / steps as f64;
                            context.draw(&CanvasLine {
                                x1: x - 0.3,
                                y1: y,
                                x2: x + 0.3,
                                y2: y,
                                color,
                            });
                        }
                    }
                }
                let mut cost_label = None;
                if let Some(cost) = chart.cost.filter(|value| value.is_finite() && *value > 0.0) {
                    draw_dashed_hline(context, plot, x_bounds, bounds, cost, palette.cost);
                    cost_label = Some(cost);
                }
                let current = visible
                    .last()
                    .filter(|candle| valid_candle(candle))
                    .map(|candle| candle.close);
                if let Some(current) = current.filter(|value| value.is_finite()) {
                    context.draw(&CanvasLine {
                        x1: x_bounds.0,
                        y1: current,
                        x2: x_bounds.1,
                        y2: current,
                        color: palette.reference,
                    });
                }
                if let Some(cost) = cost_label {
                    draw_cost_labels(context, plot, x_bounds, bounds, cost, current, palette);
                }
                context.layer();
                for (color, segments) in &segments {
                    for segment in segments {
                        if segment.len() == 1 {
                            context.draw(&CanvasLine {
                                x1: segment[0].0,
                                y1: segment[0].1,
                                x2: segment[0].0,
                                y2: segment[0].1,
                                color: *color,
                            });
                        }
                        for pair in segment.windows(2) {
                            context.draw(&CanvasLine {
                                x1: pair[0].0,
                                y1: pair[0].1,
                                x2: pair[1].0,
                                y2: pair[1].1,
                                color: *color,
                            });
                        }
                    }
                }
            }),
        plot,
    );
    let volume_plot = canvas_axes(
        frame,
        areas[1],
        "成交量",
        (0.0, volume_max),
        &labels,
        true,
        palette,
    );
    frame.render_widget(
        Canvas::default()
            .background_color(palette.background)
            .x_bounds([x_bounds.0, x_bounds.1])
            .y_bounds([0.0, volume_max])
            .paint(|context| {
                draw_grid(context, x_bounds, (0.0, volume_max), palette.grid);
                for (index, candle) in visible.iter().enumerate() {
                    if valid_candle(candle) && candle.volume.is_finite() && candle.volume > 0.0 {
                        let color = if candle.close >= candle.open {
                            palette.up
                        } else {
                            palette.down
                        };
                        context.draw(&CanvasLine {
                            x1: index as f64,
                            y1: 0.0,
                            x2: index as f64,
                            y2: candle.volume,
                            color,
                        });
                    }
                }
            }),
        volume_plot,
    );
}

pub(super) fn padded_range(low: f64, high: f64) -> (f64, f64) {
    if !low.is_finite() || !high.is_finite() {
        return (0.0, 1.0);
    }
    let (low, high) = (low.min(high), low.max(high));
    let span = high - low;
    let padding = if span == 0.0 {
        low.abs().max(1.0) * 0.01
    } else {
        span * 0.05
    };
    (low - padding, high + padding)
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;
    use mystocks_application::ui::TimelinePoint;
    use ratatui::{Terminal, backend::TestBackend};

    fn test_palette(chart: &ChartView) -> ChartPalette {
        super::super::resolve_theme(ThemeEnvironment::default(), &AppSnapshot::default())
            .chart(&chart.style)
    }

    fn candle(close: f64) -> Candle {
        Candle {
            open: close - 0.5,
            high: close + 1.0,
            low: close - 1.0,
            close,
            volume: 100.0,
            ..Default::default()
        }
    }

    #[test]
    fn chart_axes_canvas_and_legends_share_the_resolved_surface() {
        use super::super::theme::ThemePreference;
        let mut snapshot = AppSnapshot::default();
        snapshot.chart.timeline = vec![TimelinePoint {
            price: 10.0,
            average: Some(9.5),
            volume: 100.0,
            ..Default::default()
        }];
        snapshot.chart.candles = vec![candle(10.0); 10];
        snapshot.floating_style.background = 0x102030ff;
        snapshot.chart.style.background = 0x00000080;
        for period in [ChartPeriod::Timeline, ChartPeriod::Day] {
            snapshot.chart.period = period;
            for (preference, background) in [
                (ThemePreference::Auto, Color::Reset),
                (ThemePreference::Light, Color::Rgb(250, 250, 250)),
                (ThemePreference::Dark, Color::Rgb(18, 18, 18)),
                (ThemePreference::Custom, Color::Rgb(8, 16, 24)),
            ] {
                let theme = ThemeEnvironment::default().resolve(
                    preference,
                    true,
                    false,
                    &snapshot.floating_style,
                );
                let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
                let rendered = terminal
                    .draw(|frame| {
                        draw_chart_with_theme(
                            frame,
                            frame.area(),
                            &snapshot,
                            CandleViewport::default(),
                            theme,
                        )
                    })
                    .unwrap();
                // Inspect the completed frame: backend diffs intentionally skip the
                // hidden second cells of wide Chinese glyphs.
                for y in 2..29 {
                    for x in 0..100 {
                        assert_eq!(
                            rendered.buffer[(x, y)].bg,
                            background,
                            "{period:?} {preference:?} at {x},{y}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn timeline_bounds_include_average_previous_close_and_server_extrema() {
        let mut chart = ChartView::default();
        chart.timeline = vec![TimelinePoint {
            price: 10.0,
            average: Some(20.0),
            ..Default::default()
        }];
        chart.pre_close = Some(3.0);
        chart.timeline_low = Some(9.0);
        chart.timeline_high = Some(11.0);
        let (low, high) = timeline_bounds(&chart);
        assert!(low < 3.0 && high > 20.0);
        chart.timeline_high = Some(30.0);
        assert!(timeline_bounds(&chart).1 > 30.0);
        chart.timeline[0].price = f64::NAN;
        chart.timeline[0].average = Some(f64::INFINITY);
        assert!(timeline_bounds(&chart).0.is_finite());
    }

    #[test]
    fn timeline_lines_break_at_missing_average_nonfinite_price_and_missing_minutes() {
        let mut chart = ChartView::default();
        chart.timeline = (0..5)
            .map(|index| TimelinePoint {
                timestamp: index * 60_000,
                price: 10.0 + index as f64,
                average: Some(9.0),
                ..Default::default()
            })
            .collect();
        chart.timeline[1].average = None;
        chart.timeline[2].price = f64::NAN;
        chart.timeline[4].timestamp = 10 * 60_000;
        let prices = timeline_segments(&chart, false);
        assert_eq!(prices.len(), 3);
        assert_eq!(prices[0].last(), Some(&(1.0, 11.0)));
        assert_eq!(prices[1], vec![(3.0, 13.0)]);
        let averages = timeline_segments(&chart, true);
        assert_eq!(averages.len(), 3);
        assert_eq!(averages[0], vec![(0.0, 9.0)]);
    }

    #[test]
    fn timeline_lines_do_not_bridge_separate_trade_periods() {
        let mut chart = ChartView::default();
        chart.trade_periods = vec![
            ChartTradePeriod {
                begin_ms: 0,
                end_ms: 60_000,
            },
            ChartTradePeriod {
                begin_ms: 600_000,
                end_ms: 660_000,
            },
        ];
        chart.timeline = [0, 60_000, 600_000, 660_000]
            .into_iter()
            .map(|timestamp| TimelinePoint {
                timestamp,
                price: 10.0,
                average: Some(9.0),
                ..Default::default()
            })
            .collect();
        let segments = timeline_segments(&chart, false);
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].last().unwrap().0, 1.0);
        assert_eq!(segments[1][0].0, 1.0);
    }

    #[test]
    fn sma_uses_hidden_full_history_and_selected_periods() {
        let mut chart = ChartView::default();
        chart.candles = (1..=300).map(|value| candle(value as f64)).collect();
        chart.style.ma_periods = vec![250, 5, 250, 0];
        let averages = candle_averages(&chart);
        assert_eq!(averages.len(), 2);
        assert_eq!(averages[0].values[248], None);
        assert_eq!(averages[0].values[249], Some(125.5));
        let visible = visible_average(&averages[0], 280..300);
        assert_eq!(visible[0][0], (0.0, 156.5));
        let legend = candle_legend(&averages, 299, chart.cost, test_palette(&chart));
        assert_eq!(legend[0].content, "MA250 175.50  ");
        assert_eq!(legend[1].content, "MA5 298.00  ");
    }

    #[test]
    fn sma_bounds_include_hidden_history_values_outside_visible_ohlc() {
        let mut chart = ChartView::default();
        chart.candles = (0..20)
            .map(|index| candle(if index < 15 { 100.0 } else { 10.0 }))
            .collect();
        chart.style.ma_periods = vec![20];
        chart.cost = Some(90.0);
        let averages = candle_averages(&chart);
        let (low, high) = candle_bounds(&chart, 19..20, &averages);
        assert!(low < 9.0 && high > 90.0);
        assert_eq!(
            candle_legend(&averages, 19, chart.cost, test_palette(&chart))
                .last()
                .unwrap()
                .content,
            "成本 90.00  "
        );
    }

    #[test]
    fn missing_close_keeps_its_slot_invalidates_windows_and_recovers() {
        let mut chart = ChartView::default();
        chart.candles = vec![candle(10.0); 10];
        chart.candles[4].close = f64::NAN;
        chart.style.ma_periods = vec![3];
        let averages = candle_averages(&chart);
        assert_eq!(averages[0].values[3], Some(10.0));
        assert_eq!(&averages[0].values[4..7], &[None, None, None]);
        assert_eq!(averages[0].values[7], Some(10.0));
        let segments = visible_average(&averages[0], 2..10);
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].last().unwrap().0, 1.0);
        assert_eq!(segments[1][0].0, 5.0);
        assert_eq!(
            candle_legend(&averages, 4, chart.cost, test_palette(&chart))[0].content,
            "MA3 --  "
        );
    }

    #[test]
    fn invalid_ohlc_and_volume_do_not_poison_ranges_or_rendering() {
        let mut snapshot = AppSnapshot::default();
        snapshot.chart.period = ChartPeriod::Day;
        snapshot.chart.candles = vec![candle(10.0), candle(12.0), candle(11.0)];
        snapshot.chart.candles[1].high = f64::INFINITY;
        snapshot.chart.candles[2].volume = f64::NAN;
        snapshot.chart.style.ma_periods = vec![1];
        assert!(!valid_candle(&snapshot.chart.candles[1]));
        let averages = candle_averages(&snapshot.chart);
        assert_eq!(averages[0].values[1], None);
        assert!(
            candle_bounds(&snapshot.chart, 0..3, &averages)
                .1
                .is_finite()
        );
        for (width, height) in [(100, 30), (20, 8), (1, 1)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| draw_chart(frame, frame.area(), &snapshot, CandleViewport::default()))
                .unwrap();
        }
    }

    #[test]
    fn timeline_volume_uses_price_direction_colors_and_hides_volume_y_labels() {
        let mut chart = ChartView::default();
        chart.pre_close = Some(10.0);
        let prices = [10.5, 10.2, 10.2, 9.9, f64::NAN, 10.0, 10.0];
        chart.timeline = prices
            .into_iter()
            .enumerate()
            .map(|(index, price)| TimelinePoint {
                timestamp: index as i64 * 60_000,
                label: format!("09:3{index}"),
                price,
                average: Some(10.0),
                volume: 100.0 * (index + 1) as f64,
            })
            .collect();
        let palette = test_palette(&chart);
        let bars = timeline_volume_colors(&chart, palette);
        assert_eq!(
            bars,
            vec![
                (0, palette.up),
                (1, palette.down),
                (2, palette.down),
                (3, palette.down),
                (4, palette.down),
                (5, palette.up),
                (6, palette.up),
            ]
        );

        let mut snapshot = AppSnapshot::default();
        snapshot.chart.pre_close = Some(10.0);
        snapshot.chart.timeline = vec![TimelinePoint {
            timestamp: 0,
            label: "09:30".into(),
            price: 10.5,
            average: Some(10.0),
            volume: 123_456.0,
        }];
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal
            .draw(|frame| draw_chart(frame, frame.area(), &snapshot, CandleViewport::default()))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(compact.contains("成交量"));
        assert!(!compact.contains("123456.00"));
    }

    #[test]
    fn timeline_cost_summary_uses_profit_or_breakeven_never_both_and_renders_top_right() {
        let mut snapshot = AppSnapshot::default();
        snapshot.chart.timeline = vec![TimelinePoint {
            price: 120.0,
            average: Some(118.0),
            ..Default::default()
        }];
        snapshot.chart.cost = Some(100.0);
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal
            .draw(|frame| draw_chart(frame, frame.area(), &snapshot, CandleViewport::default()))
            .unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .filter(|s| !s.chars().all(char::is_whitespace))
            .collect::<String>();
        for expected in ["持仓成本100.000", "收益率+20.00%"] {
            assert!(text.contains(expected), "missing {expected}: {text}");
        }
        assert!(!text.contains("回本涨幅"));
        snapshot.chart.timeline[0].price = 80.0;
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal
            .draw(|frame| draw_chart(frame, frame.area(), &snapshot, CandleViewport::default()))
            .unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .filter(|s| !s.chars().all(char::is_whitespace))
            .collect::<String>();
        for expected in ["持仓成本100.000", "回本涨幅25.00%"] {
            assert!(text.contains(expected), "missing {expected}: {text}");
        }
        assert!(!text.contains("收益率"));
        snapshot.chart.cost = None;
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal
            .draw(|frame| draw_chart(frame, frame.area(), &snapshot, CandleViewport::default()))
            .unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect::<String>();
        assert!(!text.contains("持仓成本"));
    }

    #[test]
    fn candle_chart_draws_cost_line_label_and_current_reference() {
        let mut snapshot = AppSnapshot::default();
        snapshot.chart.period = ChartPeriod::Day;
        snapshot.chart.cost = Some(10.0);
        snapshot.chart.candles = vec![candle(10.0), candle(10.5), candle(11.0), candle(12.0)];
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal
            .draw(|frame| draw_chart(frame, frame.area(), &snapshot, CandleViewport::default()))
            .unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .filter(|s| !s.chars().all(char::is_whitespace))
            .collect::<String>();
        assert!(text.contains("成本10.000"), "{text}");
        assert!(text.contains("当前12.000"), "{text}");
    }

    fn render_candle(solid: bool, close: f64) -> ratatui::buffer::Buffer {
        let mut snapshot = AppSnapshot::default();
        snapshot.chart.period = ChartPeriod::Day;
        snapshot.chart.style.solid_candles = solid;
        snapshot.chart.style.ma_periods.clear();
        snapshot.chart.candles = vec![Candle {
            open: 10.0,
            close,
            low: 8.0,
            high: 14.0,
            ..Default::default()
        }];
        let mut terminal = Terminal::new(TestBackend::new(80, 30)).unwrap();
        terminal
            .draw(|frame| draw_chart(frame, frame.area(), &snapshot, CandleViewport::default()))
            .unwrap();
        terminal.backend().buffer().clone()
    }

    #[test]
    fn solid_style_fills_rising_bodies_and_hollow_style_still_fills_falling_bodies() {
        assert_ne!(render_candle(false, 13.0), render_candle(true, 13.0));
        assert_eq!(render_candle(false, 9.0), render_candle(true, 9.0));
    }

    #[test]
    fn render_shows_timeline_values_and_all_selected_ma_legends() {
        let mut snapshot = AppSnapshot::default();
        snapshot.chart.timeline = vec![TimelinePoint {
            price: 10.0,
            average: Some(9.5),
            ..Default::default()
        }];
        snapshot.chart.pre_close = Some(9.0);
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal
            .draw(|frame| draw_chart(frame, frame.area(), &snapshot, CandleViewport::default()))
            .unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .filter(|symbol| !symbol.chars().all(char::is_whitespace))
            .collect::<String>();
        for value in ["价格10.00", "均价9.50", "昨收9.00", "09:30", "15:00"] {
            assert!(text.contains(value), "missing {value}\n{text}");
        }
        snapshot.chart.period = ChartPeriod::Day;
        snapshot.chart.candles = vec![candle(10.0); 260];
        snapshot.chart.style.ma_periods = vec![5, 60, 250];
        terminal
            .draw(|frame| draw_chart(frame, frame.area(), &snapshot, CandleViewport::default()))
            .unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .filter(|symbol| !symbol.chars().all(char::is_whitespace))
            .collect::<String>();
        for value in ["MA510.00", "MA6010.00", "MA25010.00"] {
            assert!(text.contains(value), "missing {value}\n{text}");
        }
    }
}
