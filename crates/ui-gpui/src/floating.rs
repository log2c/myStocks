//! 自选悬浮窗保留旧版固定行高、列顺序、首列悬停与输入语义。
use crate::{AppView, components::*};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{component::*, *};
use mystocks_application::ui::WindowKind;
use mystocks_application::ui::*;
use std::ops::Range;
use std::time::Instant;

fn floating_background(style: &FloatingStyle, reading: bool) -> u32 {
    if !reading || style.reading_transparent {
        // Already contains the configured background transparency; do not apply it twice.
        style.background
    } else if style.reading_dark {
        0x12151fef
    } else {
        0xf6f8fcee
    }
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
        for column in &columns {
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
            let width = if column.max_width > 0. {
                width.min(column.max_width)
            } else {
                width
            };
            self.floating_widths
                .entry(column.id)
                .and_modify(|maximum| *maximum = maximum.max(width))
                .or_insert(width);
        }
        let total_width = columns
            .iter()
            .map(|column| self.floating_widths.get(&column.id).copied().unwrap_or(72.))
            .sum::<f32>()
            .max(200.);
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
        let foreground: Hsla = if self.reading && !style.reading_dark {
            rgb(0x172033).into()
        } else {
            rgba(style.foreground).into()
        };
        let mut panel = div()
            .id("floating-root")
            .v_flex()
            .w_full()
            .h_full()
            .overflow_hidden()
            .p(px(style.padding))
            .rounded(px(8.))
            .bg(rgba(background))
            .text_color(foreground)
            .font_family(style.font_family.clone())
            .text_size(px(style.font_size))
            .when(style.bold, |this| this.font_weight(FontWeight::BOLD))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.press = Some(event.position);
                    this.dragging = false;
                    this.hover_code = None;
                    this.command(UiCommand::CloseChart { hover: true });
                    this.command(UiCommand::CloseChart { hover: false });
                    if event.click_count == 1 && !cfg!(feature = "visual-tests") {
                        crate::windows::start_window_drag(window);
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, _| {
                if event.pressed_button.is_some()
                    && this.press.is_some_and(|press| {
                        (event.position.x - press.x).abs() + (event.position.y - press.y).abs()
                            > px(5.)
                    })
                {
                    this.dragging = true;
                    this.hover_code = None;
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
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    this.press = Some(event.position);
                    this.dragging = false;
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
            .on_hover(cx.listener(|this, hovered, _, cx| {
                if !hovered {
                    this.hover_code = None;
                    this.reading = false;
                    this.command(UiCommand::CloseChart { hover: true });
                } else {
                    this.reading_at = Instant::now();
                }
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
                    .children(columns.iter().map(|column| {
                        div()
                            .w(px(*self.floating_widths.get(&column.id).unwrap_or(&72.)))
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
                for (position, column) in columns.iter().enumerate() {
                    let Some(cell) = row.cells.get(column.id) else {
                        continue;
                    };
                    let color = match cell.tone {
                        Tone::Up => style.up,
                        Tone::Down => style.down,
                        Tone::Muted => 0x9aa4b4ff,
                        Tone::Warning => 0xe5b667ff,
                        Tone::Neutral => style.foreground,
                    };
                    let mut cell_div = div()
                        .id((SharedString::from(format!("cell-{row_index}")), column.id))
                        .w(px(*this.floating_widths.get(&column.id).unwrap_or(&72.)))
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
                            if *hovered {
                                if this.hover_code.as_deref() != Some(&code) {
                                    this.hover_code = Some(code.clone());
                                    this.hover_at = Some(Instant::now());
                                    this.reading_at = Instant::now();
                                }
                            } else if this.hover_code.as_deref() == Some(&code) {
                                this.hover_code = None;
                                this.command(UiCommand::CloseChart { hover: true });
                            }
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
                                .border_color(rgba(style.foreground))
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
    use super::{floating_background, floating_breadth_geometry};
    use mystocks_application::ui::FloatingStyle;

    #[test]
    fn transparent_reading_preserves_configured_rgba() {
        for alpha in [0_u32, 1, 102, 254, 255] {
            for reading_dark in [false, true] {
                let style = FloatingStyle {
                    background: 0x34567800 | alpha,
                    reading_transparent: true,
                    reading_dark,
                    ..FloatingStyle::default()
                };
                assert_eq!(floating_background(&style, true), style.background);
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
