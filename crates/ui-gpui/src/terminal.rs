use crate::terminal_text::render_table;
use crate::{AppView, components::send};
use gpui_kit::component::StyledExt;
use gpui_kit::*;
use mystocks_application::ui::{ChartPeriod, TerminalStyle, UiCommand, WindowKind};

fn rgba(color: u32) -> Hsla {
    let [r, g, b, a] = color.to_be_bytes();
    hsla(
        f32::from(r) / 255.,
        f32::from(g) / 255.,
        f32::from(b) / 255.,
        f32::from(a) / 255.,
    )
}

impl AppView {
    pub(crate) fn render_terminal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let snapshot = self.snapshot.clone();
        let style = &snapshot.terminal_style;
        let columns: Vec<_> = snapshot
            .columns
            .iter()
            .filter(|column| column.visible)
            .cloned()
            .collect();
        let rows: Vec<_> = snapshot
            .rows
            .iter()
            .filter(|row| row.is_index)
            .chain(snapshot.rows.iter().filter(|row| !row.is_index))
            .cloned()
            .collect();
        let bounds = window.bounds().size;
        let cell_width = (style.font_size * 0.62).max(1.);
        let terminal_width = ((f32::from(bounds.width) - style.padding * 2.) / cell_width)
            .floor()
            .clamp(12., f32::from(u16::MAX)) as u16;
        let grid = usize::from(style.grid_enabled);
        let table_height = 1_usize
            .saturating_add(grid)
            .saturating_add(rows.len())
            .saturating_add(rows.len().saturating_sub(1).saturating_mul(grid))
            .saturating_add(usize::from(style.border_enabled) * 2)
            .clamp(1, usize::from(u16::MAX)) as u16;
        let table = render_table(&columns, &rows, terminal_width, table_height, style);

        let focus_handle = self.terminal_focus.clone();
        let mut root = div()
            .id("terminal-root")
            .track_focus(&focus_handle)
            .on_click(cx.listener(|this, _, window, cx| {
                this.terminal_focus.focus(window, cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if !this.terminal_focus.is_focused(window)
                    || event.keystroke.modifiers.modified()
                    || window.default_prevented()
                {
                    return;
                }
                let delta = match event.keystroke.key.as_str() {
                    "left" => -1,
                    "right" => 1,
                    _ => return,
                };
                let groups = &this.snapshot.groups;
                let current = groups
                    .iter()
                    .position(|group| group.name == this.snapshot.active_group)
                    .unwrap_or(0);
                if let Some(next) =
                    crate::terminal_text::cycle_group_index(groups.len(), current, delta)
                {
                    window.prevent_default();
                    cx.stop_propagation();
                    this.command(UiCommand::SelectGroup(groups[next].name.clone()));
                }
            }))
            .v_flex()
            .w_full()
            .h_full()
            .overflow_hidden()
            .bg(rgba(style.background))
            .text_color(rgba(style.foreground))
            .font_family(style.font_family.clone())
            .text_size(px(style.font_size));
        if style.border_enabled {
            root = root
                .border(px(style.border_width))
                .border_color(rgba(style.border_color));
        }

        let close_bridge = self.bridge.clone();
        let mac_controls = div().h_flex().items_center().gap_2().children(
            [0xff5f57ff, 0xfebc2eff, 0x28c840ff]
                .into_iter()
                .enumerate()
                .map(move |(index, color)| {
                    let mut control = div()
                        .id(("terminal-control", index))
                        .w(px(12.))
                        .h(px(12.))
                        .rounded_full()
                        .bg(rgba(color))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
                    if index == 0 {
                        let bridge = close_bridge.clone();
                        control = control.on_click(move |_, _, _| {
                            send(
                                &bridge,
                                UiCommand::SetWindowVisible {
                                    window: WindowKind::Terminal,
                                    visible: false,
                                },
                            );
                        });
                    }
                    control
                }),
        );
        let title = div()
            .h_flex()
            .h(px(34.))
            .flex_1()
            .items_center()
            .justify_between()
            .px_3()
            .bg(rgba(style.header_background))
            .on_mouse_down(MouseButton::Left, |_, window, _| {
                crate::windows::start_window_drag(window);
            })
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .text_color(rgba(style.header_foreground))
                    .child("▣")
                    .child("myStocks"),
            )
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_4()
                    .text_color(rgba(style.header_foreground))
                    .child("—")
                    .child("□")
                    .child("×"),
            );
        let mut titlebar = div()
            .h_flex()
            .w_full()
            .h(px(36.))
            .flex_shrink_0()
            .items_center()
            .px(px(style.padding))
            .bg(rgba(style.header_background));
        if cfg!(target_os = "macos") {
            titlebar = titlebar.px_3().gap_4().child(mac_controls).child(title);
        } else {
            titlebar = titlebar.child(title);
        }
        root = root.child(titlebar);

        let mut output = div()
            .id("terminal-output")
            .v_flex()
            .flex_1()
            .w_full()
            .overflow_y_scroll()
            .p(px(style.padding))
            .font_family(style.font_family.clone())
            .text_size(px(style.font_size));
        output = output.child(plain_line(
            "terminal-prompt",
            "$ mystocks --watchlist",
            style.header_foreground,
            style,
        ));
        output = output.child(plain_line(
            "terminal-status",
            &format!("分组: {}    行情: {} 条", snapshot.active_group, rows.len()),
            style.foreground,
            style,
        ));
        for (line_index, rendered) in table.lines.iter().enumerate() {
            let text = StyledText::new(SharedString::from(rendered.text.clone())).with_runs(
                rendered
                    .runs
                    .iter()
                    .map(|run| TextRun {
                        len: run.end - run.start,
                        font: Font {
                            family: style.font_family.clone().into(),
                            ..Font::default()
                        },
                        color: rgba(run.foreground),
                        background_color: Some(rgba(run.background)),
                        underline: None,
                        strikethrough: None,
                    })
                    .collect(),
            );
            let mut line = if let Some(row_index) = rendered.data_row {
                div().id(("terminal-row", row_index))
            } else {
                div().id(("terminal-table-line", line_index))
            }
            .h_flex()
            .h(px(style.row_height))
            .flex_shrink_0()
            .whitespace_nowrap()
            .child(text);
            if let Some(row_index) = rendered.data_row
                && let Some(row) = rows.get(row_index)
            {
                let bridge = self.bridge.clone();
                let code = row.code.clone();
                let name = row.name.clone();
                line =
                    line.on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, _, cx| {
                        if event.click_count == 2 {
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
            }
            output = output.child(line);
        }

        let active = snapshot.active_group.as_str();
        let group_line = format!(
            "Groups: {}",
            snapshot
                .groups
                .iter()
                .map(|group| if group.name == active {
                    format!("[{}]", group.name)
                } else {
                    group.name.clone()
                })
                .collect::<Vec<_>>()
                .join("  ")
        );
        let groups = plain_line("terminal-groups", &group_line, style.foreground, style);
        root.child(output).child(groups)
    }
}

fn plain_line(
    id: impl Into<ElementId>,
    text: &str,
    color: u32,
    style: &TerminalStyle,
) -> Stateful<Div> {
    div()
        .id(id)
        .h_flex()
        .h(px(style.row_height))
        .flex_shrink_0()
        .items_center()
        .whitespace_nowrap()
        .text_color(rgba(color))
        .child(text.to_owned())
}
