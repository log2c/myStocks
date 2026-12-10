use chrono::DateTime;
use mystocks_domain::*;
fn at(raw: &str) -> chrono::DateTime<chrono::FixedOffset> {
    DateTime::parse_from_rfc3339(raw).unwrap()
}
fn bar(high: f64, low: f64) -> Bar {
    let mut bar = Bar::new(at("2026-10-14T00:00:00+08:00"));
    bar.high = Some(high);
    bar.low = Some(low);
    bar
}
fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-8, "{a} != {b}");
}

#[test]
fn moving_averages_include_hidden_warmup_and_only_invalidate_affected_windows() {
    let mut bars: Vec<_> = (1..=309)
        .map(|n| {
            let mut b = bar(f64::from(n + 1), f64::from(n) - 0.5);
            b.close = Some(f64::from(n));
            b
        })
        .collect();
    let ma = moving_average(&bars, 250);
    assert_eq!(ma[248], None);
    near(ma[249].unwrap(), 125.5);
    near(ma[308].unwrap(), 184.5);
    bars[0].high = Some(10000.0);
    bars[0].low = Some(0.01);
    let extrema = visible_extrema(&bars, 249, None);
    assert_eq!(extrema.high, Some(310.0));
    assert_eq!(extrema.low, Some(249.5));
    assert_eq!(extrema.high_index, Some(308));
    assert_eq!(extrema.low_index, Some(249));
    bars[1].close = None;
    let missing = moving_average(&bars, 5);
    assert_eq!(missing[4], None);
    assert!(missing[6].is_some());
    assert_eq!(moving_average(&bars, 0), vec![None; bars.len()]);
    let ties = visible_extrema(&[bar(4.3, 4.1), bar(4.3, 4.1)], 0, None);
    assert_eq!(ties.high_index, Some(0));
    assert_eq!(ties.low_index, Some(0));
}

#[test]
fn view_pan_zoom_and_refresh_preserve_loaded_history_and_anchor() {
    assert_eq!(
        default_view(309, 60, 5),
        ViewWindow {
            start: 249,
            count: 60
        }
    );
    assert_eq!(
        default_view(10, 800, 5),
        ViewWindow {
            start: 0,
            count: 10
        }
    );
    assert_eq!(default_view(309, 0, 5).count, 5);
    assert_eq!(
        pan_view(
            ViewWindow {
                start: 249,
                count: 60
            },
            309,
            -30.0,
            5
        ),
        ViewWindow {
            start: 219,
            count: 60
        }
    );
    assert_eq!(
        pan_view(
            ViewWindow {
                start: 249,
                count: 60
            },
            309,
            500.0,
            5
        )
        .start,
        249
    );
    assert_eq!(
        zoom_view(
            ViewWindow {
                start: 249,
                count: 60
            },
            309,
            279.0,
            0.5,
            5
        ),
        ViewWindow {
            start: 264,
            count: 30
        }
    );
    assert_eq!(
        zoom_view(
            ViewWindow {
                start: 0,
                count: 60
            },
            309,
            0.0,
            0.5,
            5
        )
        .start,
        0
    );
    assert_eq!(
        zoom_view(
            ViewWindow {
                start: 249,
                count: 60
            },
            309,
            279.0,
            0.01,
            5
        )
        .count,
        5
    );
    assert_eq!(
        zoom_view(ViewWindow { start: 0, count: 3 }, 10, 1.0, 0.1, 3).count,
        3
    );
    assert_eq!(
        zoom_view(ViewWindow::default(), 0, 0.0, 0.5, 5),
        ViewWindow::default()
    );
    assert_eq!(
        zoom_view(
            ViewWindow {
                start: 249,
                count: 60
            },
            309,
            279.0,
            100.0,
            5
        )
        .count,
        309
    );
    assert_eq!(
        refresh_view(
            ViewWindow {
                start: 219,
                count: 30
            },
            309,
            310,
            60,
            true,
            5
        ),
        ViewWindow {
            start: 220,
            count: 30
        }
    );
    assert_eq!(
        refresh_view(
            ViewWindow {
                start: 219,
                count: 30
            },
            309,
            310,
            60,
            false,
            5
        )
        .start,
        250
    );
    assert_eq!(
        refresh_view(
            ViewWindow {
                start: 219,
                count: 30
            },
            309,
            10,
            60,
            true,
            5
        ),
        ViewWindow {
            start: 0,
            count: 10
        }
    );
    assert_eq!(pinch_zoom_factor(0.0), 1.0);
    assert!(pinch_zoom_factor(0.1) < 1.0);
    assert!(pinch_zoom_factor(-0.1) > 1.0);
    near(pinch_zoom_factor(10.0), 0.9);
    near(pinch_zoom_factor(-10.0), 1.0 / 0.9);
    near(candle_width(8.0), 5.6);
    assert_eq!(candle_width(80.0), 56.0);
}

#[test]
fn candle_bodies_scale_with_slots_without_overlapping_dense_neighbors() {
    for slot in [2.0, 8.0, 40.0, 80.0, 160.0] {
        near(candle_width(slot) / slot, 0.7);
        near((slot - candle_width(slot)) / slot, 0.3);
    }
    for slot in [0.001, 0.25, 0.75, 1.0, 1.25] {
        let width = candle_width(slot);
        assert!(width > 0.0 && width <= slot);
        near(width, (slot * 0.7).max(1.0).min(slot));
    }
    for slot in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(candle_width(slot), 0.0);
    }
}

#[test]
fn gaps_shrink_fill_and_ignore_hidden_or_future_bars() {
    let up = unfilled_gaps(&[bar(10.0, 9.0), bar(13.0, 12.0)], 0, None);
    assert_eq!(
        up,
        vec![Gap {
            start_index: 1,
            lower: 10.0,
            upper: 12.0,
            upward: true
        }]
    );
    assert_eq!(
        unfilled_gaps(&[bar(10.0, 9.0), bar(13.0, 12.0), bar(13.0, 11.0)], 0, None)[0].upper,
        11.0
    );
    assert!(unfilled_gaps(&[bar(10.0, 9.0), bar(13.0, 12.0), bar(13.0, 10.0)], 0, None).is_empty());
    assert_eq!(
        unfilled_gaps(&[bar(13.0, 12.0), bar(10.0, 9.0), bar(11.0, 9.0)], 0, None),
        vec![Gap {
            start_index: 1,
            lower: 11.0,
            upper: 12.0,
            upward: false
        }]
    );
    assert!(unfilled_gaps(&[bar(13.0, 12.0), bar(10.0, 9.0), bar(12.0, 9.0)], 0, None).is_empty());
    assert!(unfilled_gaps(&[bar(11.0, 9.0), bar(13.0, 10.0)], 0, None).is_empty());
    assert!(unfilled_gaps(&[bar(10.0, 9.0), bar(13.0, 12.0), bar(13.0, 12.0)], 1, None).is_empty());
    assert_eq!(
        unfilled_gaps(
            &[
                bar(10.0, 9.0),
                bar(13.0, 12.0),
                bar(16.0, 15.0),
                bar(16.0, 14.0)
            ],
            0,
            None
        )
        .len(),
        2
    );
    assert_eq!(
        unfilled_gaps(
            &[bar(10.0, 9.0), bar(13.0, 12.0), bar(13.0, 10.0)],
            0,
            Some(2)
        ),
        up
    );
}

#[test]
fn units_amplitude_market_value_candles_and_marker_geometry_match_legacy() {
    assert_eq!(format_amount(Some(2.4e8)), "2.40亿");
    assert_eq!(format_amount(Some(3.2e11)), "3200亿");
    assert_eq!(format_amount(Some(2.5e12)), "2.50万亿");
    assert_eq!(format_amount(Some(12345.0)), "1.23万");
    assert_eq!(format_amount(None), "--");
    assert_eq!(format_amount(Some(f64::NAN)), "--");
    near(
        amplitude_pct(Some(10.8), Some(10.1), Some(10.2)).unwrap(),
        0.7 / 10.2 * 100.0,
    );
    assert_eq!(amplitude_pct(Some(10.8), Some(10.1), Some(0.0)), None);
    near(market_value(Some(10.6), Some(100000.0)).unwrap(), 10.6e9);
    assert!(!candle_body_filled("hollow", Some(4.1), Some(4.2)));
    assert!(candle_body_filled("hollow", Some(4.2), Some(4.1)));
    assert!(candle_body_filled("hollow", Some(4.2), Some(4.2)));
    assert!(candle_body_filled("solid", Some(4.1), Some(4.2)));
    let plot = PlotRect::new(70.0, 48.0, 469.0, 200.0);
    for x in [73.908333333, 304.5, 535.091666667] {
        for width in [30.0, 80.0, 600.0] {
            let marker = price_marker_layout(plot, Point::new(x, 100.0), width, 18.0);
            assert_eq!(marker.tip, Point::new(x, 100.0));
            assert!(marker.label.x >= plot.x && marker.label.right() <= plot.right());
            assert!(if marker.label_on_right {
                marker.label.x > x
            } else {
                marker.label.right() < x
            });
        }
    }
}

#[test]
fn volume_compares_previous_minute_and_preserves_flat_direction_through_missing_volume() {
    let values = [
        (101.0, Some(10.0)),
        (100.5, Some(20.0)),
        (100.5, Some(15.0)),
        (102.0, Some(0.0)),
        (101.5, Some(5.0)),
        (101.0, None),
    ];
    let points: Vec<_> = values
        .into_iter()
        .map(|(price, volume)| {
            let mut point = TimelinePoint::new(at("2026-10-14T09:30:00+08:00"));
            point.price = Some(price);
            point.volume = volume;
            point
        })
        .collect();
    let xs = [60.0, 63.0, 66.0, 69.0, 72.0, 75.0];
    let plot = PlotRect::new(60.0, 10.0, 120.0, 60.0);
    let layout = timeline_volume_bars(&points, &xs, plot, Some(100.0));
    assert_eq!(layout.width, 2.0);
    assert_eq!(layout.maximum, Some(20.0));
    assert_eq!(
        layout
            .bars
            .iter()
            .map(|bar| bar.point_index)
            .collect::<Vec<_>>(),
        vec![0, 1, 2, 4]
    );
    assert_eq!(
        layout
            .bars
            .iter()
            .map(|bar| bar.direction)
            .collect::<Vec<_>>(),
        vec![
            VolumeDirection::Up,
            VolumeDirection::Down,
            VolumeDirection::Down,
            VolumeDirection::Down
        ]
    );
    assert!(
        layout
            .bars
            .iter()
            .all(|bar| bar.rect.x >= plot.x && bar.rect.right() <= plot.right())
    );
    assert_eq!(layout.bars[1].rect.height, 59.0);
}

#[test]
fn early_etf_volume_uses_full_minute_counts_and_bounded_width() {
    let points: Vec<_> = [(4.229, 1355308.0), (4.238, 421948.0), (4.234, 419112.0)]
        .into_iter()
        .map(|(price, volume)| {
            let mut point = TimelinePoint::new(at("2026-10-14T09:30:00+08:00"));
            point.price = Some(price);
            point.volume = Some(volume);
            point
        })
        .collect();
    let layout = timeline_volume_bars(
        &points,
        &[60.0, 70.0, 80.0],
        PlotRect::new(60.0, 10.0, 180.0, 100.0),
        Some(4.294),
    );
    assert_eq!(layout.width, 4.0);
    assert_eq!(layout.bars[0].rect.height, 99.0);
    assert_eq!(layout.bars[0].direction, VolumeDirection::Down);
    assert_eq!(layout.bars[1].direction, VolumeDirection::Up);
    assert_eq!(layout.bars[2].direction, VolumeDirection::Down);
    assert_eq!(layout.bars[1].rect.height, 31.0);
}
