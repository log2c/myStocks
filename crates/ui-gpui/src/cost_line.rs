//! 细虚线成本线；所有距离均使用逻辑像素。

const MAX_DASH_SEGMENTS: usize = 10_000;

/// Return visible dash intervals, clipped to `length`.
/// Invalid inputs produce no intervals. Oversized inputs stop at 10,000 segments;
/// the unrendered tail is intentional, keeping both allocation and work bounded.
pub(crate) fn dash_segments(length: f32, dash: f32, gap: f32) -> Vec<(f32, f32)> {
    if ![length, dash, gap]
        .into_iter()
        .all(|value| value.is_finite() && value > 0.)
    {
        return Vec::new();
    }

    // f64 avoids overflow of dash + gap and loss of progress from f32 addition.
    let length = f64::from(length);
    let dash = f64::from(dash);
    let period = dash + f64::from(gap);
    let count = (length / period).ceil().min(MAX_DASH_SEGMENTS as f64) as usize;
    let mut segments = Vec::with_capacity(count);
    for index in 0..count {
        let start = index as f64 * period;
        let end = (start + dash).min(length);
        let (start, end) = (start as f32, end as f32);
        if start >= end {
            break;
        }
        segments.push((start, end));
    }
    segments
}

// GPUI painter: uses the application's existing dependency and line API.
use gpui_kit::{Hsla, PathBuilder, Pixels, Point, Window, point, px};

/// Paint one horizontal cost line with a single path and a single paint call.
pub(super) fn paint_cost_line(
    window: &mut Window,
    from: Point<Pixels>,
    to: Point<Pixels>,
    color: Hsla,
) {
    let left: f32 = from.x.into();
    let right: f32 = to.x.into();
    let y: f32 = from.y.into();
    let end_y: f32 = to.y.into();
    if ![left, right, y, end_y].into_iter().all(f32::is_finite) || y != end_y {
        return;
    }
    let segments = dash_segments(right - left, 4., 3.);
    if segments.is_empty() {
        return;
    }

    let mut path = PathBuilder::stroke(px(0.75));
    for (start, end) in segments {
        path.move_to(point(from.x + px(start), from.y));
        path.line_to(point(from.x + px(end), from.y));
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_DASH_SEGMENTS, dash_segments};

    #[test]
    fn valid_intervals_clip_the_last_dash() {
        assert_eq!(
            dash_segments(17., 4., 3.),
            [(0., 4.), (7., 11.), (14., 17.)]
        );
        assert_eq!(dash_segments(7., 4., 3.), [(0., 4.)]);
        assert_eq!(dash_segments(8., 4., 3.), [(0., 4.), (7., 8.)]);
        assert_eq!(dash_segments(0.5, 4., 3.), [(0., 0.5)]);
    }

    #[test]
    fn invalid_inputs_and_extreme_lengths_are_bounded() {
        for invalid in [0., -1., f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(dash_segments(invalid, 4., 3.).is_empty());
            assert!(dash_segments(17., invalid, 3.).is_empty());
            assert!(dash_segments(17., 4., invalid).is_empty());
        }
        let segments = dash_segments(f32::MAX, 4., 3.);
        assert_eq!(segments.len(), MAX_DASH_SEGMENTS);
        assert_eq!(segments.last(), Some(&(69_993., 69_997.)));
        let tiny = f32::from_bits(1);
        let segments = dash_segments(f32::MAX, tiny, tiny);
        assert_eq!(segments.len(), MAX_DASH_SEGMENTS);
        assert!(segments.iter().all(|&(start, end)| {
            start.is_finite() && end.is_finite() && start >= 0. && start < end
        }));
        assert_eq!(
            dash_segments(f32::MAX, f32::MAX, f32::MAX),
            [(0., f32::MAX)]
        );
    }
}
