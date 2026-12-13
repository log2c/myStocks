use gpui_kit::component::{
    StyledExt,
    button::*,
    scroll::{Scrollbar, ScrollbarMode},
    *,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mystocks_application::ui::{UiBridge, UiCommand, WindowKind};

pub(crate) const BG: u32 = 0x0c111b;
pub(crate) const PANEL: u32 = 0x121a27;
pub(crate) const BORDER: u32 = 0x243044;
pub(crate) const TEXT: u32 = 0xe7edf7;
pub(crate) const MUTED: u32 = 0x8999b1;
pub(crate) const ACCENT: u32 = 0x609bff;
pub(crate) const UP: u32 = 0xf56c76;
pub(crate) const DOWN: u32 = 0x38c99b;

pub(crate) fn price_color(value: Option<f64>) -> Hsla {
    rgb(match value {
        Some(value) if value > 0. => UP,
        Some(value) if value < 0. => DOWN,
        _ => MUTED,
    })
    .into()
}

pub(crate) fn send(bridge: &UiBridge, command: UiCommand) {
    if let Err(error) = bridge.send(command) {
        tracing::error!(%error, "UI command delivery failed");
    }
}

pub(crate) fn action_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    bridge: &UiBridge,
    command: UiCommand,
) -> Button {
    let bridge = bridge.clone();
    Button::new(id)
        .label(label)
        .small()
        .on_click(move |_, _, _| send(&bridge, command.clone()))
}

pub(crate) fn empty_state(
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    _: &App,
) -> Div {
    div()
        .v_flex()
        .flex_1()
        .min_h(px(120.))
        .items_center()
        .justify_center()
        .gap_2()
        .p_6()
        .child(
            div()
                .text_base()
                .text_color(rgb(TEXT))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.into()),
        )
        .child(
            div()
                .max_w(px(600.))
                .text_sm()
                .text_color(rgb(MUTED))
                .child(detail.into()),
        )
}

/// 固定外壳约束 viewport；滚动条独立覆盖在右侧预留空间中。
pub(crate) fn scroll_area(
    viewport_id: &'static str,
    bar_id: &'static str,
    handle: &ScrollHandle,
    content: Div,
) -> Div {
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .child(
            div()
                .id(viewport_id)
                .size_full()
                .overflow_y_scroll()
                .track_scroll(handle)
                .pr(px(16.))
                .child(content),
        )
        .child(
            Scrollbar::vertical(handle)
                .id(bar_id)
                .mode(ScrollbarMode::Always),
        )
}

pub(crate) fn section(title: impl Into<SharedString>, _: &App) -> Div {
    div()
        .v_flex()
        .gap_3()
        .p_4()
        .rounded_lg()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(PANEL))
        .child(
            div()
                .text_sm()
                .text_color(rgb(TEXT))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.into()),
        )
}

pub(crate) fn window_header(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    kind: WindowKind,
    bridge: &UiBridge,
    on_drag: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    window_header_with_close(
        title,
        subtitle,
        kind,
        bridge,
        on_drag,
        close_button("window-close", bridge, kind),
    )
}

pub(crate) fn close_button(
    id: impl Into<ElementId>,
    bridge: &UiBridge,
    kind: WindowKind,
) -> Button {
    let bridge = bridge.clone();
    Button::new(id)
        .small()
        .ghost()
        .child(div().text_color(rgb(0xffffff)).child("✕"))
        .on_click(move |_, _, _| send(&bridge, close_command(kind)))
}

pub(crate) fn window_header_with_close(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    kind: WindowKind,
    bridge: &UiBridge,
    on_drag: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    close: Button,
) -> Div {
    div()
        .h_flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .px_5()
        .py_4()
        .border_b_1()
        .border_color(rgb(BORDER))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .v_flex()
                .gap_1()
                .on_mouse_down(MouseButton::Left, on_drag)
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(subtitle.into()),
                ),
        )
        .child(
            div()
                .h_flex()
                .gap_2()
                .when(kind != WindowKind::Settings, |controls| {
                    controls
                        .child(action_button(
                            "window-refresh",
                            "刷新",
                            bridge,
                            UiCommand::Refresh,
                        ))
                        .child(action_button(
                            "window-settings",
                            "设置",
                            bridge,
                            UiCommand::SetWindowVisible {
                                window: WindowKind::Settings,
                                visible: true,
                            },
                        ))
                })
                .child(close),
        )
}

pub(crate) fn close_command(kind: WindowKind) -> UiCommand {
    match kind {
        WindowKind::Chart => UiCommand::CloseChart { hover: false },
        WindowKind::HoverChart => UiCommand::CloseChart { hover: true },
        WindowKind::Settings => UiCommand::CloseSettings,
        _ => UiCommand::SetWindowVisible {
            window: kind,
            visible: false,
        },
    }
}

pub(crate) fn number(value: Option<f64>, digits: usize) -> String {
    value
        .filter(|v| v.is_finite())
        .map(|v| format!("{v:.digits$}"))
        .unwrap_or_else(|| "—".into())
}
pub(crate) fn percent(value: Option<f64>) -> String {
    value
        .filter(|v| v.is_finite())
        .map(|v| format!("{v:+.2}%"))
        .unwrap_or_else(|| "—".into())
}
pub(crate) fn amount(value: Option<f64>) -> String {
    match value.filter(|v| v.is_finite()) {
        Some(v) if v.abs() >= 1e12 => format!("{:.2}万亿", v / 1e12),
        Some(v) if v.abs() >= 1e8 => format!("{:.2}亿", v / 1e8),
        Some(v) if v.abs() >= 1e4 => format!("{:.2}万", v / 1e4),
        Some(v) => format!("{v:.0}"),
        None => "—".into(),
    }
}
pub(crate) fn count(value: Option<u32>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| "—".into())
}
pub(crate) fn base() -> Div {
    div()
        .v_flex()
        .size_full()
        .overflow_hidden()
        .bg(rgb(BG))
        .text_color(rgb(TEXT))
        .text_sm()
}
