use super::Bar;
use crate::{Color, PlotRect, Point, finite, positive};

/// 完整周期的简单收盘均线；窗口内有一个缺失值即返回 None。
pub fn moving_average(bars: &[Bar], period: usize) -> Vec<Option<f64>> {
    moving_average_values(
        &bars.iter().map(|bar| bar.close).collect::<Vec<_>>(),
        period,
    )
}
pub fn moving_average_values(closes: &[Option<f64>], period: usize) -> Vec<Option<f64>> {
    let mut values = vec![None; closes.len()];
    if period == 0 {
        return values;
    }
    let mut sum = 0.0;
    let mut invalid = 0usize;
    for (index, close) in closes.iter().copied().enumerate() {
        if let Some(close) = finite(close) {
            sum += close;
        } else {
            invalid += 1;
        }
        if index >= period {
            if let Some(close) = finite(closes[index - period]) {
                sum -= close;
            } else {
                invalid -= 1;
            }
        }
        if index + 1 >= period && invalid == 0 {
            values[index] = finite(Some(sum / period as f64));
        }
    }
    values
}

pub fn moving_average_color(period: i32) -> Color {
    match period {
        5 => Color::rgb(240, 240, 240),
        10 => Color::rgb(255, 223, 0),
        20 => Color::rgb(233, 112, 220),
        30 => Color::rgb(101, 197, 102),
        60 => Color::rgb(57, 197, 207),
        120 => Color::rgb(89, 148, 255),
        250 => Color::rgb(255, 157, 63),
        _ => Color::rgb(255, 255, 255),
    }
}
/// 振幅分母为昨收，不能使用开盘或最低价替代。
pub fn amplitude_pct(high: Option<f64>, low: Option<f64>, pre_close: Option<f64>) -> Option<f64> {
    let high = finite(high)?;
    let low = finite(low)?;
    let pre_close = positive(pre_close)?;
    if high < low {
        None
    } else {
        finite(Some((high - low) / pre_close * 100.0))
    }
}
/// shares_in_wan 单位为万股，返回元。
pub fn market_value(close: Option<f64>, shares_in_wan: Option<f64>) -> Option<f64> {
    finite(Some(finite(close)? * positive(shares_in_wan)? * 10000.0))
}

/// 金额单位与旧客户端保持一致；缺失或非正值显示占位。
pub fn format_amount(value: Option<f64>) -> String {
    let Some(value) = positive(value) else {
        return "--".into();
    };
    if value >= 1e12 {
        format!("{:.2}万亿", value / 1e12)
    } else if value >= 1e8 {
        let yi = value / 1e8;
        if yi >= 100.0 {
            format!("{yi:.0}亿")
        } else {
            format!("{yi:.2}亿")
        }
    } else if value >= 10000.0 {
        format!("{:.2}万", value / 10000.0)
    } else {
        format!("{value:.0}")
    }
}
pub fn format_signed(value: Option<f64>, precision: usize, percent: bool) -> String {
    let Some(value) = finite(value) else {
        return "--".into();
    };
    let mut text = if value > 0.0 {
        format!("+{value:.precision$}")
    } else {
        format!("{value:.precision$}")
    };
    if percent {
        text.push('%');
    }
    text
}
pub fn format_net_inflow_yi(value: Option<f64>) -> String {
    let Some(value) = finite(value) else {
        return "--".into();
    };
    format!("{}亿", format_signed(Some(value / 1e8), 2, false))
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Extrema {
    pub high_index: Option<usize>,
    pub low_index: Option<usize>,
    pub high: Option<f64>,
    pub low: Option<f64>,
}
pub fn visible_extrema(bars: &[Bar], visible_start: usize, visible_end: Option<usize>) -> Extrema {
    let end = visible_end.unwrap_or(bars.len()).min(bars.len());
    let mut result = Extrema::default();
    for (index, bar) in bars.iter().enumerate().take(end).skip(visible_start) {
        if let Some(high) = finite(bar.high)
            && result.high.is_none_or(|previous| high > previous)
        {
            result.high = Some(high);
            result.high_index = Some(index);
        }
        if let Some(low) = finite(bar.low)
            && result.low.is_none_or(|previous| low < previous)
        {
            result.low = Some(low);
            result.low_index = Some(index);
        }
    }
    result
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gap {
    pub start_index: usize,
    pub lower: f64,
    pub upper: f64,
    pub upward: bool,
}
/// 只由可见区间内两根相邻 K 线产生缺口；后续影线逐步收窄，触及远端即填满。
pub fn unfilled_gaps(bars: &[Bar], visible_start: usize, visible_end: Option<usize>) -> Vec<Gap> {
    let end = visible_end.unwrap_or(bars.len()).min(bars.len());
    let mut gaps: Vec<Gap> = Vec::new();
    for index in visible_start.saturating_add(1).max(1)..end {
        let bar = &bars[index];
        let previous = &bars[index - 1];
        let Some((high, low)) = valid_range(bar) else {
            continue;
        };
        for gap in &mut gaps {
            if gap.upward {
                gap.upper = gap.upper.min(low);
            } else {
                gap.lower = gap.lower.max(high);
            }
        }
        gaps.retain(|gap| gap.lower < gap.upper);
        let Some((previous_high, previous_low)) = valid_range(previous) else {
            continue;
        };
        if low > previous_high {
            gaps.push(Gap {
                start_index: index,
                lower: previous_high,
                upper: low,
                upward: true,
            });
        } else if high < previous_low {
            gaps.push(Gap {
                start_index: index,
                lower: high,
                upper: previous_low,
                upward: false,
            });
        }
    }
    gaps
}
fn valid_range(bar: &Bar) -> Option<(f64, f64)> {
    let high = finite(bar.high)?;
    let low = finite(bar.low)?;
    (low <= high).then_some((high, low))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PriceMarkerLayout {
    pub tip: Point,
    pub label: PlotRect,
    pub label_on_right: bool,
}
/// 文本宽度由渲染层测量；箭头尖始终保留蜡烛的精确浮点中心。
pub fn price_marker_layout(
    plot: PlotRect,
    anchor: Point,
    text_width: f64,
    height: f64,
) -> PriceMarkerLayout {
    let right_room = plot.right() - anchor.x;
    let left_room = anchor.x - plot.x;
    let on_right = right_room >= left_room;
    let width = text_width
        .max(0.0)
        .min(((if on_right { right_room } else { left_room }) - 9.0).max(0.0));
    PriceMarkerLayout {
        tip: anchor,
        label: PlotRect::new(
            if on_right {
                anchor.x + 9.0
            } else {
                anchor.x - 9.0 - width
            },
            anchor.y - height / 2.0,
            width,
            height,
        ),
        label_on_right: on_right,
    }
}
