use serde::{Deserialize, Serialize};

pub const MIN_VIEW_COUNT: usize = 5;
pub const MAX_HISTORY_COUNT: usize = 1049;

/// 当前可见蜡烛范围 `[start, start + count)`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewWindow {
    pub start: usize,
    pub count: usize,
}
impl ViewWindow {
    pub fn end(self) -> usize {
        self.start.saturating_add(self.count)
    }
    pub fn default_for(total: usize, preferred: usize) -> Self {
        default_view(total, preferred, MIN_VIEW_COUNT)
    }
    pub fn clamp(self, total: usize, minimum: usize) -> Self {
        clamp_view(self, total, minimum)
    }
    pub fn zoom(self, total: usize, anchor_bar: f64, factor: f64, minimum: usize) -> Self {
        zoom_view(self, total, anchor_bar, factor, minimum)
    }
    pub fn pan(self, total: usize, delta_bars: f64, minimum: usize) -> Self {
        pan_view(self, total, delta_bars, minimum)
    }
    pub fn refresh(
        self,
        old_total: usize,
        new_total: usize,
        preferred: usize,
        touched: bool,
        minimum: usize,
    ) -> Self {
        refresh_view(self, old_total, new_total, preferred, touched, minimum)
    }
}

/// 首次显示靠右对齐；稀疏历史或配置仅 1 根时由调用者传入较小 minimum。
pub fn default_view(total: usize, preferred: usize, minimum: usize) -> ViewWindow {
    if total == 0 {
        return ViewWindow::default();
    }
    let count = preferred.clamp(minimum.max(1).min(total), total);
    ViewWindow {
        start: total - count,
        count,
    }
}
pub fn clamp_view(view: ViewWindow, total: usize, minimum: usize) -> ViewWindow {
    if total == 0 {
        return ViewWindow::default();
    }
    let count = view.count.clamp(minimum.max(1).min(total), total);
    ViewWindow {
        start: view.start.min(total - count),
        count,
    }
}
/// 锚点处的蜡烛保持位置；factor < 1 放大，factor > 1 缩小。
pub fn zoom_view(
    view: ViewWindow,
    total: usize,
    anchor_bar: f64,
    factor: f64,
    minimum: usize,
) -> ViewWindow {
    let view = clamp_view(view, total, minimum);
    if total == 0 || !factor.is_finite() || factor <= 0.0 || !anchor_bar.is_finite() {
        return view;
    }
    let count =
        ((view.count as f64 * factor).round() as usize).clamp(minimum.max(1).min(total), total);
    let fraction = (anchor_bar - view.start as f64) / view.count as f64;
    let start = (anchor_bar - fraction * count as f64).round().max(0.0) as usize;
    clamp_view(ViewWindow { start, count }, total, minimum)
}
pub fn pan_view(view: ViewWindow, total: usize, delta_bars: f64, minimum: usize) -> ViewWindow {
    let view = clamp_view(view, total, minimum);
    if !delta_bars.is_finite() {
        return view;
    }
    let start = (view.start as f64 + delta_bars).round().max(0.0) as usize;
    clamp_view(ViewWindow { start, ..view }, total, minimum)
}
/// 刷新保留距右端的间隔与缩放；未交互视窗继续跟随最新数据。
pub fn refresh_view(
    previous: ViewWindow,
    old_total: usize,
    new_total: usize,
    preferred: usize,
    touched: bool,
    minimum: usize,
) -> ViewWindow {
    if !touched || old_total == 0 || previous.count == 0 {
        return default_view(new_total, preferred, minimum);
    }
    let previous = clamp_view(previous, old_total, minimum);
    let right_gap = old_total.saturating_sub(previous.end());
    let start = new_total.saturating_sub(previous.count.saturating_add(right_gap));
    clamp_view(
        ViewWindow {
            start,
            count: previous.count,
        },
        new_total,
        minimum,
    )
}
pub fn pinch_zoom_factor(magnification: f64) -> f64 {
    if !magnification.is_finite() || magnification == 0.0 {
        1.0
    } else {
        0.9_f64.powf((magnification * 10.0).clamp(-1.0, 1.0))
    }
}
pub fn candle_width(slot: f64) -> f64 {
    if slot.is_finite() && slot > 0.0 {
        (slot * 0.7).max(1.0).min(slot)
    } else {
        0.0
    }
}
pub fn candle_body_filled(style: &str, open: Option<f64>, close: Option<f64>) -> bool {
    crate::normalize_timeline_candle_style(style) == "solid"
        || !matches!((crate::finite(open), crate::finite(close)), (Some(open), Some(close)) if close > open)
}
