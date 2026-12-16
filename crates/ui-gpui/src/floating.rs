//! 自选悬浮窗保留旧版固定行高、列顺序、首列悬停与输入语义。
use crate::{AppView, components::*};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{component::*, *};
use mystocks_application::ui::WindowKind;
use mystocks_application::ui::*;
use std::ops::Range;
use std::time::Duration;

pub(crate) fn floating_reading_active(
    style: &FloatingStyle,
    hovered: bool,
    passthrough: bool,
    dragging: bool,
    elapsed: Duration,
) -> bool {
    style.hover_reading
        && hovered
        && !passthrough
        && !dragging
        && elapsed.as_millis() >= u128::from(style.reading_delay_ms)
}

pub(crate) fn floating_pointer_entered(
    visible: bool,
    dragging: bool,
    pressed: bool,
    passthrough: bool,
    inside: bool,
) -> bool {
    visible && !dragging && !pressed && !passthrough && inside
}

/// Pointer-containment fallback for missed `on_hover(false)` events: a fast
/// exit, layered-window pointer jump or alt-tab can leave reading and the hover
/// preview stuck. Only an outside pointer with no drag/press may release them.
pub(crate) fn floating_pointer_left(
    hovered: bool,
    visible: bool,
    dragging: bool,
    pressed: bool,
    inside: bool,
) -> bool {
    hovered && visible && !dragging && !pressed && !inside
}

pub(crate) fn effective_floating_opacity(style: &FloatingStyle, reading: bool) -> f32 {
    if reading {
        1.0
    } else {
        style.opacity.clamp(0., 1.)
    }
}

fn floating_background(style: &FloatingStyle, reading: bool) -> u32 {
    if !reading {
        return style.background;
    }
    let theme = if style.reading_dark {
        0x12151fef
    } else {
        0xf6f8fcee
    };
    if style.reading_transparent {
        // Use reading-theme RGB without raising or multiplying the user's alpha.
        (theme & 0xffffff00) | (style.background & 0xff)
    } else {
        theme
    }
}

fn effective_floating_foreground(style: &FloatingStyle, reading: bool) -> u32 {
    if !reading {
        style.foreground
    } else if style.reading_dark {
        0xf5f5f5ff
    } else {
        0x172033ff
    }
}

fn floating_cell_color(style: &FloatingStyle, reading: bool, tone: Tone) -> u32 {
    match tone {
        Tone::Up => style.up,
        Tone::Down => style.down,
        Tone::Muted => 0x9aa4b4ff,
        Tone::Warning => 0xe5b667ff,
        Tone::Neutral => effective_floating_foreground(style, reading),
    }
}

fn floating_column_widths(widths: &[f32], minimum_total: f32) -> Vec<f32> {
    let mut widths = widths.to_vec();
    let total = widths.iter().sum::<f32>();
    if let Some(last) = widths.last_mut()
        && total < minimum_total
    {
        *last += minimum_total - total;
    }
    widths
}

#[derive(Debug)]
struct FloatingBreadthSegment {
    bounds: Range<f32>,
    label: Option<Range<f32>>,
}

impl FloatingBreadthSegment {
    fn line_spans(&self) -> [Range<f32>; 2] {
        match &self.label {
            Some(label) => [self.bounds.start..label.start, label.end..self.bounds.end],
            None => [self.bounds.clone(), self.bounds.end..self.bounds.end],
        }
    }
}

fn floating_breadth_geometry(
    values: [u32; 3],
    content_width: f32,
    label_widths: [f32; 3],
) -> [FloatingBreadthSegment; 3] {
    let content_width = content_width.max(0.);
    let total = values.iter().map(|value| u64::from(*value)).sum::<u64>();
    let mut cumulative = 0_u64;
    let mut left = 0.;
    std::array::from_fn(|index| {
        let value = values[index];
        cumulative += u64::from(value);
        // Shared cumulative boundaries avoid drift and minimum-width overflow.
        let right = (f64::from(content_width) * cumulative as f64 / total.max(1) as f64) as f32;
        let right = right.clamp(left, content_width);
        let bounds = left..right;
        let label_width = label_widths[index].max(0.) + 6.;
        let label = if value > 0 && right - left >= label_width {
            let label_left =
                (left + (right - left - label_width) / 2.).clamp(left, right - label_width);
            Some(label_left..(label_left + label_width).min(right))
        } else {
            None
        };
        left = right;
        FloatingBreadthSegment { bounds, label }
    })
}

impl AppView {
    pub(crate) fn render_floating(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let snapshot = self.snapshot.clone();
        let style = &snapshot.floating_style;
        let breadth_visible = snapshot
            .committed_settings
            .iter()
            .flat_map(|section| &section.fields)
            .find(|field| field.key == "chart.market_breadth_enabled")
            .and_then(|field| field.value.as_bool())
            .unwrap_or(true);
        let columns: Vec<_> = snapshot
            .columns
            .iter()
            .filter(|column| column.visible)
            .cloned()
            .collect();
        let measured_widths = columns
            .iter()
            .map(|column| {
                let header = if style.show_header {
                    column.title.chars().count() as f32 * style.font_size + 14.
                } else {
                    0.
                };
                let width = snapshot
                    .rows
                    .iter()
                    .filter_map(|row| row.cells.get(column.id))
                    .map(|cell| {
                        cell.text
                            .chars()
                            .map(|c| if c.is_ascii() { 0.61 } else { 1.0 })
                            .sum::<f32>()
                            * style.font_size
                            + 14.
                    })
                    .fold(header.max(26.), f32::max);
                if column.max_width > 0. {
                    width.min(column.max_width)
                } else {
                    width
                }
            })
            .collect::<Vec<_>>();
        for (column, width) in columns.iter().zip(measured_widths) {
            self.floating_widths
                .entry(column.id)
                .and_modify(|maximum| *maximum = maximum.max(width))
                .or_insert(width);
        }
        let natural_widths = columns
            .iter()
            .map(|column| self.floating_widths.get(&column.id).copied().unwrap_or(72.))
            .collect::<Vec<_>>();
        let column_widths = floating_column_widths(&natural_widths, 200.);
        let total_width = column_widths.iter().sum::<f32>().max(200.);
        let height = style.padding * 2.
            + snapshot.rows.len() as f32 * style.row_height
            + 28.
            + if style.show_header {
                style.row_height
            } else {
                0.
            }
            + if snapshot.market.summary.up.is_some() && breadth_visible {
                style.row_height
            } else {
                0.
            };
        let desired = size(px(total_width + style.padding * 2.), px(height.max(70.)));
        if self.floating_size != desired {
            window.resize(desired);
            self.floating_size = desired;
        }
        let background = floating_background(style, self.reading);
        let foreground = effective_floating_foreground(style, self.reading);
        let mut panel = div()
            .id("floating-root")
            .v_flex()
            .w_full()
            .h_full()
            .overflow_hidden()
            .p(px(style.padding))
            .rounded(px(8.))
            .bg(rgba(background))
            .text_color(rgba(foreground))
            .font_family(style.font_family.clone())
            .text_size(px(style.font_size))
            .when(style.bold, |this| this.font_weight(FontWeight::BOLD))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.press = Some(event.position);
                    this.dragging = false;
                    this.reading = false;
                    crate::windows::sync_floating_opacity(
                        window,
                        &this.snapshot.floating_style,
                        false,
                    );
                    this.close_preview();
                    this.command(UiCommand::CloseChart { hover: false });
                    if event.click_count == 1 && !cfg!(feature = "visual-tests") {
                        crate::windows::start_window_drag(window);
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                if event.pressed_button.is_some()
                    && this.press.is_some_and(|press| {
                        (event.position.x - press.x).abs() + (event.position.y - press.y).abs()
                            > px(5.)
                    })
                {
                    this.dragging = true;
                    this.reading = false;
                    crate::windows::sync_floating_opacity(
                        window,
                        &this.snapshot.floating_style,
                        false,
                    );
                    this.hover_code = None;
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.press = None;
                    this.dragging = false;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.press = Some(event.position);
                    this.dragging = false;
                    this.reading = false;
                    crate::windows::sync_floating_opacity(
                        window,
                        &this.snapshot.floating_style,
                        false,
                    );
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    if this.snapshot.floating_style.right_click_close
                        && !this.snapshot.floating_style.mouse_passthrough
                        && !this.dragging
                        && this.press.is_some()
                    {
                        this.command(UiCommand::SetWindowVisible {
                            window: WindowKind::Floating,
                            visible: false,
                        });
                    }
                    this.press = None;
                    this.dragging = false;
                    cx.notify();
                }),
            )
            .on_hover(cx.listener(|this, hovered, window, cx| {
                this.set_floating_hovered(*hovered);
                if !hovered {
                    this.close_preview();
                }
                crate::windows::sync_floating_opacity(
                    window,
                    &this.snapshot.floating_style,
                    this.reading,
                );
                cx.notify();
            }))
            .on_scroll(|_, _, cx| cx.stop_propagation());
        let summary = &snapshot.market.summary;
        if summary.up.is_some() && breadth_visible {
            let bridge = self.bridge.clone();
            let values = [
                summary.up.unwrap_or_default(),
                summary.flat.unwrap_or_default(),
                summary.down.unwrap_or_default(),
            ];
            let colors = [style.up, style.flat, style.down];
            let content_width = (total_width - 4.).max(0.);
            let font = Font {
                family: style.font_family.clone().into(),
                weight: if style.bold {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                },
                ..Font::default()
            };
            let label_widths = std::array::from_fn(|index| {
                let text = values[index].to_string();
                let run = TextRun {
                    len: text.len(),
                    font: font.clone(),
                    color: rgba(colors[index]).into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped =
                    window
                        .text_system()
                        .shape_line(text.into(), px(style.font_size), &[run], None);
                f32::from(shaped.width)
            });
            let geometry = floating_breadth_geometry(values, content_width, label_widths);
            let segments = geometry
                .iter()
                .zip(colors)
                .flat_map(|(segment, color)| {
                    segment
                        .line_spans()
                        .into_iter()
                        .filter(|span| span.end > span.start)
                        .map(move |span| {
                            div()
                                .absolute()
                                .left(px(span.start))
                                .top(px(style.row_height / 2. - 1.))
                                .h(px(2.))
                                .w(px(span.end - span.start))
                                .bg(rgba(color))
                        })
                })
                .collect::<Vec<_>>();
            let labels = geometry
                .iter()
                .zip(values)
                .zip(colors)
                .filter_map(|((segment, value), color)| {
                    let label = segment.label.as_ref()?;
                    Some(
                        div()
                            .absolute()
                            .left(px(label.start))
                            .top_0()
                            .h(px(style.row_height))
                            .w(px(label.end - label.start))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(rgba(color))
                            .child(value.to_string()),
                    )
                })
                .collect::<Vec<_>>();
            panel = panel.child(
                div()
                    .id("floating-breadth")
                    .relative()
                    .h(px(style.row_height))
                    .w(px(content_width))
                    .mx(px(2.))
                    .cursor_pointer()
                    .children(segments)
                    .children(labels)
                    .on_click(move |_, _, _| {
                        send(
                            &bridge,
                            UiCommand::SetWindowVisible {
                                window: WindowKind::Market,
                                visible: true,
                            },
                        )
                    }),
            );
        }
        if style.show_header {
            panel = panel.child(
                div()
                    .h_flex()
                    .h(px(style.row_height))
                    .items_center()
                    .children(columns.iter().enumerate().map(|(index, column)| {
                        div()
                            .w(px(column_widths[index]))
                            .px_1()
                            .overflow_hidden()
                            .child(column.title.clone())
                    })),
            );
        }
        let render_row =
            |this: &mut Self, row: &QuoteRow, row_index: usize, cx: &mut Context<Self>| {
                let code = row.code.clone();
                let name = row.name.clone();
                let double_click = style.double_click_detail;
                let bridge = this.bridge.clone();
                let mut line = div()
                    .id(("floating-row", row_index))
                    .h_flex()
                    .h(px(style.row_height))
                    .items_center()
                    .when(style.show_grid, |line| {
                        line.border_b_1().border_color(rgba(style.grid))
                    })
                    .when(
                        this.flashes
                            .get(&row.code)
                            .is_some_and(|at| at.elapsed().as_millis() / 200 % 2 == 0),
                        |line| line.bg(rgba(0xffffff18)),
                    )
                    .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, _, cx| {
                        if event.click_count == 2 && double_click {
                            send(
                                &bridge,
                                UiCommand::OpenChart {
                                    code: code.clone(),
                                    name: name.clone(),
                                    period: ChartPeriod::Timeline,
                                    hover: false,
                                },
                            );
                            cx.stop_propagation();
                        }
                    });
                for (position, (column, width)) in columns.iter().zip(&column_widths).enumerate() {
                    let Some(cell) = row.cells.get(column.id) else {
                        continue;
                    };
                    let color = floating_cell_color(style, this.reading, cell.tone);
                    let mut cell_div = div()
                        .id((SharedString::from(format!("cell-{row_index}")), column.id))
                        .w(px(*width))
                        .h_full()
                        .px_1()
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .text_color(rgba(color))
                        .when(column.id > 1, |cell| cell.justify_end())
                        .child(cell.text.clone());
                    if position == 0 {
                        let code = row.code.clone();
                        cell_div = cell_div.on_hover(cx.listener(move |this, hovered, _, cx| {
                            this.floating_preview_hover(&code, *hovered);
                            cx.notify();
                        }));
                    }
                    line = line.child(cell_div);
                }
                line
            };
        for (index, row) in snapshot
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.is_index)
        {
            panel = panel.child(render_row(self, row, index, cx));
        }
        panel = panel.child(
            div()
                .id("floating-groups")
                .h_flex()
                .h(px(28.))
                .items_center()
                .gap_2()
                .overflow_hidden()
                .when(!snapshot.alert_events.is_empty(), |bar| {
                    bar.child(
                        div()
                            .id("floating-alerts")
                            .px_1()
                            .cursor_pointer()
                            .text_color(rgba(0xe5b667ff))
                            .child(format!("提醒 {}", snapshot.alert_events.len()))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, _| {
                                this.command(UiCommand::SetWindowVisible {
                                    window: WindowKind::Settings,
                                    visible: true,
                                });
                            })),
                    )
                })
                .children(snapshot.groups.iter().enumerate().map(|(index, group)| {
                    let bridge = self.bridge.clone();
                    let name = group.name.clone();
                    let selected = group.name == snapshot.active_group;
                    div()
                        .id(("floating-group", index))
                        .px_1()
                        .py_1()
                        .cursor_pointer()
                        .when(selected, |group| {
                            group
                                .font_weight(FontWeight::BOLD)
                                .border_b_1()
                                .border_color(rgba(foreground))
                        })
                        .child(group.name.clone())
                        .on_click(move |_, _, _| {
                            send(&bridge, UiCommand::SelectGroup(name.clone()))
                        })
                })),
        );
        for (index, row) in snapshot
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| !row.is_index)
        {
            panel = panel.child(render_row(self, row, index, cx));
        }
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::{
        effective_floating_foreground, effective_floating_opacity, floating_background,
        floating_breadth_geometry, floating_cell_color, floating_column_widths,
        floating_pointer_entered, floating_pointer_left, floating_reading_active,
    };
    use mystocks_application::ui::{FloatingStyle, Tone};
    use std::time::Duration;

    #[test]
    fn narrow_floating_columns_expand_last_column_to_fill_minimum_width() {
        let widths = floating_column_widths(&[48., 52.], 200.);
        assert_eq!(widths, [48., 152.]);
        assert_eq!(widths.iter().sum::<f32>(), 200.);
    }

    #[test]
    fn floating_column_widths_preserve_wide_layout_and_empty_columns() {
        assert_eq!(floating_column_widths(&[80., 150.], 200.), [80., 150.]);
        assert!(floating_column_widths(&[], 200.).is_empty());
    }

    #[test]
    fn pointer_poll_repairs_enter_state_for_transparent_windows() {
        assert!(floating_pointer_entered(true, false, false, false, true));
        for (visible, dragging, pressed, passthrough, inside) in [
            (false, false, false, false, true),
            (true, true, false, false, true),
            (true, false, true, false, true),
            // Input is still passed through until activation is pressed.
            (true, false, false, true, true),
            (true, false, false, false, false),
        ] {
            assert!(!floating_pointer_entered(
                visible,
                dragging,
                pressed,
                passthrough,
                inside
            ));
        }
    }

    #[test]
    fn pointer_containment_releases_reading_only_outside_without_interaction() {
        assert!(floating_pointer_left(true, true, false, false, false));
        for (hovered, visible, dragging, pressed, inside) in [
            (false, true, false, false, false),
            (true, false, false, false, false),
            (true, true, true, false, false),
            (true, true, false, true, false),
            (true, true, false, false, true),
        ] {
            assert!(!floating_pointer_left(
                hovered, visible, dragging, pressed, inside
            ));
        }
    }

    #[test]
    fn reading_requires_whole_window_dwell_and_all_interaction_gates() {
        let mut style = FloatingStyle {
            reading_delay_ms: 100,
            ..FloatingStyle::default()
        };
        for elapsed in [0, 99, 100, 101] {
            assert_eq!(
                floating_reading_active(&style, true, false, false, Duration::from_millis(elapsed)),
                elapsed >= 100,
            );
        }
        let elapsed = Duration::from_secs(2);
        for (hovered, passthrough, dragging) in [
            (false, false, false),
            (true, true, false),
            (true, false, true),
        ] {
            assert!(!floating_reading_active(
                &style,
                hovered,
                passthrough,
                dragging,
                elapsed
            ));
        }
        style.hover_reading = false;
        assert!(!floating_reading_active(
            &style, true, false, false, elapsed
        ));
        style.hover_reading = true;
        style.reading_delay_ms = 0;
        assert!(floating_reading_active(
            &style,
            true,
            false,
            false,
            Duration::ZERO
        ));
        assert!(!floating_reading_active(
            &style,
            false,
            false,
            false,
            Duration::ZERO
        ));
    }

    #[test]
    fn neutral_cells_use_effective_theme_foreground_and_keep_quote_tones() {
        let mut style = FloatingStyle {
            foreground: 0x34567866,
            ..FloatingStyle::default()
        };
        for dark in [false, true] {
            style.reading_dark = dark;
            let expected = if dark { 0xf5f5f5ff } else { 0x172033ff };
            assert_eq!(effective_floating_foreground(&style, true), expected);
            assert_eq!(floating_cell_color(&style, true, Tone::Neutral), expected);
            assert_eq!(floating_cell_color(&style, true, Tone::Up), style.up);
            assert_eq!(floating_cell_color(&style, true, Tone::Down), style.down);
            assert_eq!(
                floating_cell_color(&style, false, Tone::Neutral),
                style.foreground
            );
        }
    }

    #[test]
    fn reading_opacity_is_temporary_and_restores_latest_configuration() {
        let mut style = FloatingStyle::default();
        for configured in [0., 0.25, 0.9, 1.] {
            style.opacity = configured;
            assert_eq!(effective_floating_opacity(&style, true), 1.);
            assert_eq!(style.opacity, configured);
            assert_eq!(effective_floating_opacity(&style, false), configured);
        }
        style.opacity = 0.42;
        assert_eq!(effective_floating_opacity(&style, true), 1.);
        style.opacity = 0.63;
        assert_eq!(effective_floating_opacity(&style, true), 1.);
        assert_eq!(effective_floating_opacity(&style, false), 0.63);
        assert_eq!(style.opacity, 0.63);
    }

    #[test]
    fn transparent_reading_uses_theme_rgb_and_exact_configured_alpha() {
        for alpha in [0_u32, 1, 102, 254, 255] {
            for reading_dark in [false, true] {
                let style = FloatingStyle {
                    background: 0x34567800 | alpha,
                    reading_transparent: true,
                    reading_dark,
                    ..FloatingStyle::default()
                };
                let background = floating_background(&style, true);
                assert_eq!(background & 0xff, alpha);
                assert_eq!(
                    background >> 8,
                    if reading_dark { 0x12151f } else { 0xf6f8fc }
                );
                assert_eq!(style.background, 0x34567800 | alpha);
            }
        }
    }

    #[test]
    fn nontransparent_reading_keeps_existing_light_and_dark_surfaces() {
        let mut style = FloatingStyle {
            background: 0x34567800,
            reading_transparent: false,
            ..FloatingStyle::default()
        };
        assert_eq!(floating_background(&style, true), 0x12151fef);
        style.reading_dark = false;
        assert_eq!(floating_background(&style, true), 0xf6f8fcee);
    }

    #[test]
    fn outside_reading_always_uses_configured_background() {
        for reading_transparent in [false, true] {
            for reading_dark in [false, true] {
                let style = FloatingStyle {
                    background: 0x34567866,
                    reading_transparent,
                    reading_dark,
                    ..FloatingStyle::default()
                };
                assert_eq!(floating_background(&style, false), style.background);
            }
        }
    }

    #[test]
    fn breadth_lines_leave_label_rectangles_empty() {
        let geometry = floating_breadth_geometry([1200, 80, 900], 600., [30., 14., 25.]);
        assert!(geometry.iter().all(|segment| segment.label.is_some()));
        for segment in &geometry {
            let label = segment.label.as_ref().unwrap();
            let [before, after] = segment.line_spans();
            assert_eq!(before.start, segment.bounds.start);
            assert_eq!(before.end, label.start);
            assert_eq!(after.start, label.end);
            assert_eq!(after.end, segment.bounds.end);
            assert!(
                ((label.start + label.end) - (segment.bounds.start + segment.bounds.end)).abs()
                    < 0.001
            );
            for span in [before, after] {
                for other in &geometry {
                    let other_label = other.label.as_ref().unwrap();
                    assert!(span.end <= other_label.start || span.start >= other_label.end);
                }
            }
        }
    }

    #[test]
    fn breadth_hides_zero_and_too_narrow_labels() {
        let empty = floating_breadth_geometry([0, 0, 0], 200., [8.; 3]);
        assert!(
            empty
                .iter()
                .all(|segment| { segment.bounds == (0. ..0.) && segment.label.is_none() })
        );

        let geometry = floating_breadth_geometry([0, 1, 9999], 200., [8.; 3]);
        assert_eq!(geometry[0].bounds, 0. ..0.);
        assert!(geometry[0].label.is_none());
        assert!(geometry[1].bounds.end - geometry[1].bounds.start < 1.);
        assert!(geometry[1].label.is_none());
        assert_eq!(geometry[1].line_spans()[0], geometry[1].bounds);
        assert!(geometry[2].label.is_some());

        let label_width = 8. + 6.;
        let exact = floating_breadth_geometry([1, 0, 0], label_width, [8.; 3]);
        assert_eq!(exact[0].label, Some(0. ..label_width));
        assert!(exact[0].line_spans().iter().all(|span| span.is_empty()));
        let narrow = floating_breadth_geometry([1, 0, 0], label_width - 0.01, [8.; 3]);
        assert!(narrow[0].label.is_none());
    }

    #[test]
    fn measured_wide_labels_get_matching_transparent_gaps() {
        let widths = [72., 44., 66.];
        let geometry = floating_breadth_geometry([1, 1, 1], 240., widths);
        for (segment, width) in geometry.iter().zip(widths) {
            let label = segment.label.as_ref().unwrap();
            assert_eq!(label.end - label.start, width + 6.);
            for span in segment.line_spans() {
                assert!(span.end <= label.start || span.start >= label.end);
            }
        }
    }

    #[test]
    fn breadth_geometry_stays_within_content_width() {
        for values in [
            [1, 1, 1],
            [1, 1, u32::MAX],
            [u32::MAX, u32::MAX, u32::MAX],
            [0, 1, 0],
            [0, 0, 0],
        ] {
            for width in [-1_f32, 0., 0.5, 1., 196., 200.25] {
                let content_width = width.max(0.);
                let geometry = floating_breadth_geometry(values, width, [8.; 3]);
                let mut previous_end = 0.;
                for segment in &geometry {
                    assert_eq!(segment.bounds.start, previous_end);
                    assert!(segment.bounds.start <= segment.bounds.end);
                    assert!(segment.bounds.end <= content_width);
                    previous_end = segment.bounds.end;
                    for span in segment.line_spans() {
                        assert!(span.start >= segment.bounds.start);
                        assert!(span.start <= span.end);
                        assert!(span.end <= segment.bounds.end);
                    }
                    if let Some(label) = &segment.label {
                        assert!(label.start >= segment.bounds.start);
                        assert!(label.start <= label.end);
                        assert!(label.end <= segment.bounds.end);
                    }
                }
                assert_eq!(
                    previous_end,
                    if values == [0, 0, 0] {
                        0.
                    } else {
                        content_width
                    }
                );
            }
        }
    }
}
