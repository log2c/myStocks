use super::TimelinePoint;
use crate::{PlotRect, finite};

/// 量柱颜色的语义，由界面映射到上涨/下跌/中性颜色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VolumeDirection {
    Up,
    Down,
    Flat,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VolumeBar {
    pub point_index: usize,
    pub rect: PlotRect,
    pub direction: VolumeDirection,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimelineVolumeLayout {
    pub maximum: Option<f64>,
    pub width: f64,
    pub bars: Vec<VolumeBar>,
}

/// 价格图提供各分钟 x 坐标，量柱共用同一交易时段映射，不扩展到尚未经过的时间。
/// 平价分钟继承上一方向；即使某分钟无量，价格方向仍推进。
pub fn timeline_volume_bars(
    points: &[TimelinePoint],
    x_positions: &[f64],
    plot: PlotRect,
    pre_close: Option<f64>,
) -> TimelineVolumeLayout {
    if plot.is_empty() || plot.height <= 1.0 || points.len() != x_positions.len() {
        return TimelineVolumeLayout::default();
    }
    let maximum = points
        .iter()
        .filter_map(|point| finite(point.volume))
        .filter(|volume| *volume > 0.0)
        .max_by(f64::total_cmp);
    let spacing = x_positions
        .windows(2)
        .filter_map(|pair| {
            let distance = pair[1] - pair[0];
            (distance.is_finite() && distance > 0.0).then_some(distance)
        })
        .min_by(f64::total_cmp);
    let width = spacing
        .map_or(1.0, |spacing| (spacing * 0.7).floor().clamp(1.0, 4.0))
        .min(plot.width);
    let mut result = TimelineVolumeLayout {
        maximum,
        width,
        bars: Vec::new(),
    };
    let mut previous_price = finite(pre_close);
    let mut direction = VolumeDirection::Flat;
    for (index, point) in points.iter().enumerate() {
        if let Some(price) = finite(point.price) {
            if let Some(previous) = previous_price {
                if price > previous {
                    direction = VolumeDirection::Up;
                } else if price < previous {
                    direction = VolumeDirection::Down;
                }
            }
            previous_price = Some(price);
        }
        let Some(volume) = finite(point.volume).filter(|volume| *volume > 0.0) else {
            continue;
        };
        let Some(maximum) = maximum else {
            continue;
        };
        let x = x_positions[index];
        if !x.is_finite() {
            continue;
        }
        let height = (volume / maximum * (plot.height - 1.0))
            .round()
            .max(1.0)
            .min(plot.height - 1.0);
        let center = x.clamp(plot.x + width / 2.0, plot.right() - width / 2.0);
        result.bars.push(VolumeBar {
            point_index: index,
            rect: PlotRect::new(center - width / 2.0, plot.bottom() - height, width, height),
            direction,
        });
    }
    result
}
