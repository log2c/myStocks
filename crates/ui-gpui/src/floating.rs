//! 自选悬浮窗保留旧版固定行高、列顺序、首列悬停与输入语义。
use crate::{AppView, components::*};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{component::*, *};
use mystocks_application::ui::WindowKind;
use mystocks_application::ui::*;
use std::time::Instant;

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
        let background = if self.reading {
            if style.reading_dark {
                0x12151fef
            } else {
                0xf6f8fcee
            }
        } else {
            style.background
        };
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
            let total = values
                .iter()
                .map(|value| u64::from(*value))
                .sum::<u64>()
                .max(1) as f32;
            let colors = [style.up, style.flat, style.down];
            let background_color = background;
            let font_size = style.font_size;
            let content_width = total_width - 4.;
            let mut left_offset = 0.;
            let segments = values
                .into_iter()
                .zip(colors)
                .map(|(value, color)| {
                    let segment_width =
                        (content_width * value as f32 / total).max(if value > 0 { 1. } else { 0. });
                    let left = left_offset;
                    left_offset += segment_width;
                    div()
                        .absolute()
                        .left(px(left))
                        .top(px(style.row_height / 2. - 1.))
                        .h(px(2.))
                        .w(px(segment_width))
                        .bg(rgba(color))
                })
                .collect::<Vec<_>>();
            left_offset = 0.;
            let labels = values
                .into_iter()
                .zip(colors)
                .filter_map(|(value, color)| {
                    let segment_width = content_width * value as f32 / total;
                    let label_width = value.to_string().len() as f32 * font_size * 0.61 + 6.;
                    let left = left_offset;
                    left_offset += segment_width;
                    if value == 0 || segment_width < label_width {
                        return None;
                    }
                    Some(
                        div()
                            .absolute()
                            .left(px(left + (segment_width - label_width) / 2.))
                            .top_0()
                            .h(px(style.row_height))
                            .w(px(label_width))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(rgba(background_color))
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
                                    this.hover_at = Instant::now();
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
