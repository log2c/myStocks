//! 设置表单只绑定应用提供的 schema；验证、迁移和保存由应用及存储层负责。
use crate::{AppView, components::*};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        button::*,
        checkbox::Checkbox,
        input::{Input, InputEvent, InputState},
        notification::Notification,
        *,
    },
    *,
};
use mystocks_application::ui::WindowKind;
use mystocks_application::ui::*;
use serde_json::{Value, json};

const COLUMN_TITLES: [&str; 10] = [
    "代码",
    "名称",
    "价格",
    "涨跌幅",
    "涨跌额",
    "指标",
    "成本",
    "成本收益",
    "回本涨幅",
    "涨速",
];
const COST_SORT_COLUMN: usize = 6;

#[derive(Clone, Copy)]
enum InputScope {
    Ordinary,
    Watchlist,
    Groups,
}
impl InputScope {
    fn contains(self, key: &str) -> bool {
        match self {
            Self::Ordinary => !key.starts_with("cost:") && !key.starts_with("group-name:"),
            Self::Watchlist => key.starts_with("cost:"),
            Self::Groups => key.starts_with("group-name:"),
        }
    }
}

fn hidden_internal_field(key: &str) -> bool {
    matches!(
        key,
        "appearance.column_order"
            | "appearance.visible_columns"
            | "appearance.column_max_widths"
            | "appearance.column_widths"
            | "appearance.window_rect"
            | "appearance.market_breadth_window_rect"
            | "watch.group_all_position"
            | "watch.all_group_show_ungrouped_only"
    )
}
fn schema_text(field: &SettingField) -> String {
    match &field.kind {
        FieldKind::Color => color_text(&field.value),
        _ if field.value.is_array() => field
            .value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", "),
        _ => field
            .value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| field.value.to_string()),
    }
}
fn text_setting_value(field: &SettingField, text: &str) -> Result<Value, String> {
    match &field.kind {
        FieldKind::Number { min, max, .. } => {
            let value = text
                .trim()
                .parse::<f64>()
                .map_err(|_| format!("{}需要有效数字", field.label))?;
            if !value.is_finite() || value < *min || value > *max {
                return Err(format!("{}范围为 {min}–{max}", field.label));
            }
            if field.value.is_i64() || field.value.is_u64() {
                if value.fract() != 0.0 {
                    return Err(format!("{}需要整数", field.label));
                }
                Ok(json!(value as i64))
            } else {
                Ok(json!(value))
            }
        }
        FieldKind::Color => {
            let raw = text.trim().trim_start_matches('#');
            if !matches!(raw.len(), 6 | 8) || !raw.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err("颜色格式为 #RRGGBB 或 #RRGGBBAA".into());
            }
            Ok(Value::String(text.trim().into()))
        }
        _ if field.value.is_array() => Ok(Value::Array(
            text.split([',', '\n', ';'])
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| Value::String(value.into()))
                .collect(),
        )),
        _ => Ok(Value::String(text.into())),
    }
}
fn cost_value(text: &str) -> Result<Option<f64>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|cost| cost.is_finite() && *cost > 0.0)
        .map(Some)
        .ok_or_else(|| "成本必须为正数，或留空取消".into())
}
fn sorted_watch_entries(mut entries: Vec<WatchEntry>, descending: bool) -> Vec<WatchEntry> {
    entries.sort_by(|a, b| {
        match (
            a.cost.filter(|cost| cost.is_finite()),
            b.cost.filter(|cost| cost.is_finite()),
        ) {
            (Some(a), Some(b)) => {
                if descending {
                    b.total_cmp(&a)
                } else {
                    a.total_cmp(&b)
                }
            }
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
    });
    entries
}

impl AppView {
    pub(crate) fn render_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.show_settings_notice(window, cx);
        let view = self.snapshot.settings.clone();
        let fields: Vec<_> = view
            .sections
            .iter()
            .flat_map(|section| &section.fields)
            .cloned()
            .collect();
        let input_errors: Vec<_> = self
            .inputs
            .iter()
            .filter_map(|(key, input)| {
                let text = input.read(cx).value().to_string();
                if self.settings_input_baselines.get(key) == Some(&text) {
                    return None;
                }
                input_validation_error(key, &text, &fields, &view.groups)
            })
            .collect();
        let mut navigation = div()
            .id("settings-nav")
            .h_full()
            .v_flex()
            .w(px(210.))
            .flex_shrink_0()
            .p_3()
            .gap_1()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(rgb(BORDER));
        let pages = [
            ("watchlist", "自选股票"),
            ("indexes", "常用指数"),
            ("groups", "自选分组"),
        ];
        for (id, label) in pages
            .into_iter()
            .chain(
                view.sections
                    .iter()
                    .map(|section| (section.id.as_str(), section.title.as_str())),
            )
            .chain([("about", "关于 myStocks")])
        {
            let id = id.to_string();
            let selected = self.selected_section == id;
            navigation = navigation.child(
                Button::new(SharedString::from(format!("nav-{id}")))
                    .label(label.to_string())
                    .ghost()
                    .w_full()
                    .when(selected, |button| button.primary())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_section = id.clone();
                        cx.notify();
                    })),
            );
        }
        let body = match self.selected_section.as_str() {
            "watchlist" => self.settings_watchlist(window, cx),
            "indexes" => self.settings_indexes(cx),
            "groups" => self.settings_groups(window, cx),
            "about" => {
                section("myStocks", cx)
                    .gap_4()
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("myStocks"),
                    )
                    .child(format!(
                        "版本 {} · Rust / GPUI Kit",
                        env!("CARGO_PKG_VERSION")
                    ))
                    .child(div().text_color(rgb(MUTED)).child(
                        "悬浮行情、自选分组与市场全景。业务核心和界面分离，数据保存在本机。",
                    ))
                    .child(action_button(
                        "about-update",
                        "检查更新",
                        &self.bridge,
                        UiCommand::CheckUpdates,
                    ))
                    .child(action_button(
                        "about-data",
                        "打开数据目录",
                        &self.bridge,
                        UiCommand::OpenDirectory("data".into()),
                    ))
                    .child(action_button(
                        "about-logs",
                        "打开日志目录",
                        &self.bridge,
                        UiCommand::OpenDirectory("log".into()),
                    ))
                    .child(action_button(
                        "about-diagnostics",
                        "导出诊断资料",
                        &self.bridge,
                        UiCommand::ExportDiagnostics,
                    ))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(
                        "在本机收集近期日志和崩溃记录，不包含原始配置、自选文件或内存转储。",
                    ))
            }
            _ => {
                let section_view = view
                    .sections
                    .iter()
                    .find(|section| section.id == self.selected_section)
                    .cloned();
                let mut body = div().v_flex().gap_4();
                if let Some(section_view) = section_view {
                    body = body.child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(section_view.title),
                    );
                    let appearance = self.selected_section == "appearance";
                    for field in section_view.fields {
                        if !hidden_internal_field(&field.key) {
                            body = body.child(self.setting_field(field, window, cx));
                        }
                    }
                    if appearance {
                        body = body.child(self.settings_columns(window, cx));
                        body = body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child("窗口位置和历史列宽会自动记住，无需手动编辑。"),
                        );
                    }
                    if self.selected_section == "tdx" {
                        body = body.child(
                            div()
                                .h_flex()
                                .gap_2()
                                .child(
                                    Button::new("probe-main")
                                        .label("测速主行情")
                                        .small()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if this.flush_settings_inputs(InputScope::Ordinary, cx)
                                            {
                                                this.command(UiCommand::ProbeServers {
                                                    extended: false,
                                                });
                                            }
                                        })),
                                )
                                .child(
                                    Button::new("probe-ex")
                                        .label("测速扩展行情")
                                        .small()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if this.flush_settings_inputs(InputScope::Ordinary, cx)
                                            {
                                                this.command(UiCommand::ProbeServers {
                                                    extended: true,
                                                });
                                            }
                                        })),
                                ),
                        );
                    } else if self.selected_section == "sync" {
                        body = body.child(div().v_flex().gap_2().p_4().rounded_lg().border_1().border_color(rgb(BORDER))
                            .child("仅同步 data.yaml。手动操作立即生效，关闭设置不会撤回已完成的同步。")
                            .child(div().h_flex().gap_2()
                                .child(action_button("sync-inspect","检查远端",&self.bridge,UiCommand::Sync(SyncChoice::Inspect)))
                                .child(action_button("sync-upload","上传本地",&self.bridge,UiCommand::Sync(SyncChoice::Upload)))
                                .child(action_button("sync-download","使用远端",&self.bridge,UiCommand::Sync(SyncChoice::Download)))
                                .child(action_button("sync-ignore","忽略",&self.bridge,UiCommand::Sync(SyncChoice::Ignore)))));
                    }
                }
                body
            }
        };
        let drag = cx.listener(|_: &mut AppView, _: &MouseDownEvent, window, _| {
            crate::windows::start_window_drag(window)
        });
        base()
            .child(window_header_with_close(
                "设置",
                "普通设置自动保存；自选与分组请在各自区域保存",
                WindowKind::Settings,
                &self.bridge,
                drag,
                Button::new("window-close")
                    .label("关闭")
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.request_close(cx))),
            ))
            .child(
                div()
                    .h_flex()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .child(navigation)
                    .child(
                        div()
                            .id("settings-body")
                            .h_full()
                            .flex_1()
                            .min_w_0()
                            .overflow_y_scroll()
                            .p_5()
                            .child(body),
                    ),
            )
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .px_5()
                    .py_3()
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(rgb(if input_errors.is_empty() { MUTED } else { UP }))
                            .child(input_errors.first().cloned().unwrap_or_else(|| {
                                "普通设置自动保存；自选与分组草稿仅通过区域按钮保存。".into()
                            })),
                    ),
            )
    }

    pub(crate) fn request_close(&mut self, cx: &mut Context<Self>) {
        if self.kind != WindowKind::Settings || self.flush_settings_inputs(InputScope::Ordinary, cx)
        {
            self.command(crate::components::close_command(self.kind));
        }
        cx.notify();
    }

    fn show_settings_notice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(notice) = &self.snapshot.settings.notice else {
            return;
        };
        if self
            .last_settings_notice
            .is_some_and(|sequence| notice.sequence <= sequence)
        {
            return;
        }
        self.last_settings_notice = Some(notice.sequence);
        let notification = if notice.is_error {
            Notification::error(notice.message.clone())
        } else {
            Notification::success(notice.message.clone())
        };
        window.push_notification(notification.placement(Anchor::BottomCenter), cx);
    }

    fn setting_field(
        &mut self,
        field: SettingField,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        if field.key == "network.network_interface" {
            return self.settings_network_interface(field);
        }
        let key = field.key.clone();
        let mut row = div()
            .v_flex()
            .gap_2()
            .py_3()
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(field.label.clone()),
            );
        if !field.help.is_empty() && !field.value.is_array() {
            row = row.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(field.help.clone()),
            );
        }
        match field.kind.clone() {
            FieldKind::Bool => {
                let bridge = self.bridge.clone();
                row = row.child(
                    Checkbox::new(SharedString::from(key.clone()))
                        .label(if field.value.as_bool().unwrap_or(false) {
                            "已启用"
                        } else {
                            "未启用"
                        })
                        .checked(field.value.as_bool().unwrap_or(false))
                        .disabled(!field.enabled)
                        .on_click(move |checked, _, _| {
                            send(
                                &bridge,
                                UiCommand::SetSetting {
                                    key: key.clone(),
                                    value: json!(*checked),
                                },
                            )
                        }),
                );
            }
            FieldKind::Choice { options } => {
                row = row.child(
                    div().h_flex().flex_wrap().gap_2().children(
                        options
                            .into_iter()
                            .enumerate()
                            .map(|(index, (value, label))| {
                                let bridge = self.bridge.clone();
                                let key = key.clone();
                                let selected = field.value.as_str() == Some(&value);
                                Button::new((SharedString::from(key.clone()), index))
                                    .label(label)
                                    .small()
                                    .disabled(!field.enabled)
                                    .when(selected, |button| button.primary())
                                    .on_click(move |_, _, _| {
                                        send(
                                            &bridge,
                                            UiCommand::SetSetting {
                                                key: key.clone(),
                                                value: json!(value),
                                            },
                                        )
                                    })
                            }),
                    ),
                );
            }
            FieldKind::MultiChoice { options } => {
                let selected = field.value.as_array().cloned().unwrap_or_default();
                row = row.child(
                    div().h_flex().flex_wrap().gap_3().children(
                        options
                            .into_iter()
                            .enumerate()
                            .map(|(index, (value, label))| {
                                let number = value.parse::<i64>().ok();
                                let checked = number.is_some_and(|n| selected.contains(&json!(n)));
                                let mut next = selected.clone();
                                if let Some(number) = number {
                                    if checked {
                                        next.retain(|value| value != &json!(number));
                                    } else {
                                        next.push(json!(number));
                                    }
                                }
                                let bridge = self.bridge.clone();
                                let key = key.clone();
                                Checkbox::new((SharedString::from(key.clone()), index))
                                    .label(label)
                                    .checked(checked)
                                    .disabled(!field.enabled)
                                    .on_click(move |_, _, _| {
                                        send(
                                            &bridge,
                                            UiCommand::SetSetting {
                                                key: key.clone(),
                                                value: Value::Array(next.clone()),
                                            },
                                        )
                                    })
                            }),
                    ),
                );
            }
            kind => {
                let text = schema_text(&field);
                let input = self.settings_bound_input(
                    &key,
                    &text,
                    matches!(kind, FieldKind::Secret),
                    window,
                    cx,
                );
                row = row.child(
                    Input::new(&input)
                        .accessibility_id(SharedString::from(key.clone()))
                        .disabled(!field.enabled)
                        .small(),
                );
                if let FieldKind::Number { min, max, step } = kind {
                    row = row.child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(format!("范围 {min}–{max}，建议步进 {step}")),
                    );
                } else if field.value.is_array() {
                    row = row.child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("填写 host:port，多个节点用逗号分隔；留空使用内置节点。"),
                    );
                } else {
                    row = row.child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("按 Enter 或离开输入框自动保存。"),
                    );
                }
            }
        }
        row
    }

    fn settings_value(&self, key: &str) -> Option<&Value> {
        self.snapshot
            .settings
            .sections
            .iter()
            .flat_map(|section| &section.fields)
            .find(|field| field.key == key)
            .map(|field| &field.value)
    }
    fn settings_bound_input(
        &mut self,
        key: &str,
        value: &str,
        secret: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let first = !self.inputs.contains_key(key);
        let input = self.ensure_input(key, value, secret, window, cx);
        if first {
            self.settings_input_baselines
                .insert(key.into(), value.into());
            let key = key.to_owned();
            self._subscriptions
                .push(cx.subscribe(&input, move |this, _, event, cx| {
                    if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                        if let Err(error) = this.submit_settings_input(&key, cx) {
                            this.settings_input_error(&key, &error);
                        }
                        cx.notify();
                    } else if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                }));
        } else {
            let previous = self
                .settings_input_baselines
                .get(key)
                .cloned()
                .unwrap_or_default();
            let current = input.read(cx).value().to_string();
            if previous != value && (current == previous || current == value) {
                self.settings_input_baselines
                    .insert(key.into(), value.into());
                if current != value {
                    input.update(cx, |input, cx| {
                        input.set_value(value.to_owned(), window, cx)
                    });
                }
            }
        }
        input
    }
    fn settings_input_error(&self, key: &str, error: &str) {
        // 错误只包含字段/范围，不插入输入内容，避免凭据进入日志或提示。
        tracing::debug!(
            field = key,
            reason = error,
            "settings input requires correction"
        );
    }
    fn submit_settings_input(&mut self, key: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(input) = self.inputs.get(key) else {
            return Ok(());
        };
        let text = input.read(cx).value().to_string();
        if self.settings_input_baselines.get(key) == Some(&text) {
            return Ok(());
        }
        if let Some(code) = key.strip_prefix("cost:") {
            self.command(UiCommand::MutateWatchlist(WatchMutation::SetCost {
                code: code.into(),
                cost: cost_value(&text)?,
            }));
        } else if let Some(column) = key.strip_prefix("column-max:") {
            let width = text
                .trim()
                .parse::<i32>()
                .map_err(|_| "最大宽度需要非负整数")?;
            if width < 0 {
                return Err("最大宽度需要非负整数".into());
            }
            let mut widths = self
                .settings_value("appearance.column_max_widths")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            widths.insert(column.into(), json!(width));
            self.command(UiCommand::SetSetting {
                key: "appearance.column_max_widths".into(),
                value: Value::Object(widths),
            });
        } else if key.starts_with("group-name:") {
            let mut groups = self.snapshot.settings.groups.clone();
            if apply_group_rename(&mut groups, key, &text)? {
                self.save_groups(groups);
            }
        } else {
            let Some(field) = self
                .snapshot
                .settings
                .sections
                .iter()
                .flat_map(|section| &section.fields)
                .find(|field| field.key == key)
                .cloned()
            else {
                return Ok(());
            };
            if !field.enabled
                || matches!(
                    field.kind,
                    FieldKind::Bool | FieldKind::Choice { .. } | FieldKind::MultiChoice { .. }
                )
            {
                return Ok(());
            }
            let value = text_setting_value(&field, &text)?;
            self.command(UiCommand::SetSetting {
                key: key.into(),
                value,
            });
        }
        Ok(())
    }
    fn flush_settings_inputs(&mut self, scope: InputScope, cx: &mut Context<Self>) -> bool {
        let mut commands = Vec::new();
        let mut widths = self
            .settings_value("appearance.column_max_widths")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut widths_changed = false;
        let mut groups = self.snapshot.settings.groups.clone();
        let mut groups_changed = false;
        for (key, input) in &self.inputs {
            if !scope.contains(key) {
                continue;
            }
            let text = input.read(cx).value().to_string();
            if self.settings_input_baselines.get(key) == Some(&text) {
                continue;
            }
            let result: Result<(), String> = (|| {
                if let Some(code) = key.strip_prefix("cost:") {
                    if self
                        .snapshot
                        .settings
                        .watchlist
                        .iter()
                        .any(|entry| entry.code == code)
                    {
                        commands.push(UiCommand::MutateWatchlist(WatchMutation::SetCost {
                            code: code.into(),
                            cost: cost_value(&text)?,
                        }));
                    }
                } else if let Some(column) = key.strip_prefix("column-max:") {
                    let width = text
                        .trim()
                        .parse::<i32>()
                        .map_err(|_| "最大宽度需要非负整数")?;
                    if width < 0 {
                        return Err("最大宽度需要非负整数".into());
                    }
                    widths.insert(column.into(), json!(width));
                    widths_changed = true;
                } else if key.starts_with("group-name:") {
                    groups_changed |= apply_group_rename(&mut groups, key, &text)?;
                } else if let Some(field) = self
                    .snapshot
                    .settings
                    .sections
                    .iter()
                    .flat_map(|section| &section.fields)
                    .find(|field| field.key == *key)
                    && field.enabled
                    && !hidden_internal_field(key)
                    && !matches!(
                        field.kind,
                        FieldKind::Bool | FieldKind::Choice { .. } | FieldKind::MultiChoice { .. }
                    )
                {
                    commands.push(UiCommand::SetSetting {
                        key: key.clone(),
                        value: text_setting_value(field, &text)?,
                    });
                }
                Ok(())
            })();
            if let Err(error) = result {
                self.settings_input_error(key, &error);
                return false;
            }
        }
        if widths_changed {
            commands.push(UiCommand::SetSetting {
                key: "appearance.column_max_widths".into(),
                value: Value::Object(widths),
            });
        }
        if groups_changed {
            commands.push(self.groups_command(groups));
        }
        for command in commands {
            self.command(command);
        }
        true
    }
    fn settings_network_interface(&self, field: SettingField) -> Div {
        let selected = field.value.as_str().unwrap_or_default();
        let mut options = vec![(String::new(), "自动选择路由".to_owned())];
        if let Ok(interfaces) = mystocks_platform::network::interfaces() {
            options.extend(
                interfaces
                    .into_iter()
                    .filter(|interface| interface.is_up && !interface.is_loopback)
                    .map(|interface| (interface.stable_id.clone(), interface.label())),
            );
        }
        if !selected.is_empty() && !options.iter().any(|(value, _)| value == selected) {
            options.push((selected.into(), format!("{selected}（当前保存的网卡）")));
        }
        div()
            .v_flex()
            .gap_2()
            .py_3()
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(div().font_weight(FontWeight::MEDIUM).child(field.label))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("选择本机可用网卡；选择网卡会自动关闭代理。"),
            )
            .child(
                div()
                    .v_flex()
                    .gap_2()
                    .children(
                        options
                            .into_iter()
                            .enumerate()
                            .map(|(index, (value, label))| {
                                let bridge = self.bridge.clone();
                                let checked = value == selected;
                                Button::new(("network-interface", index))
                                    .label(label)
                                    .small()
                                    .disabled(!field.enabled)
                                    .when(checked, |button| button.primary())
                                    .on_click(move |_, _, _| {
                                        send(
                                            &bridge,
                                            UiCommand::SetSetting {
                                                key: "network.network_interface".into(),
                                                value: json!(value),
                                            },
                                        )
                                    })
                            }),
                    ),
            )
    }
    fn settings_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let order: Vec<i32> = self
            .settings_value("appearance.column_order")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_i64)
                    .map(|id| id as i32)
                    .collect()
            })
            .unwrap_or_default();
        let order = mystocks_domain::normalized_column_order(&order);
        let visible = self
            .settings_value("appearance.visible_columns")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let widths = self
            .settings_value("appearance.column_max_widths")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut body = div()
            .v_flex()
            .gap_2()
            .py_3()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("行情显示列"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("勾选显示，箭头调整顺序；最大宽度 0 表示按内容自动适应。"),
            );
        for (position, id) in order.iter().copied().enumerate() {
            let title = COLUMN_TITLES[id as usize];
            let key = id.to_string();
            let checked = visible
                .get(&key)
                .and_then(Value::as_bool)
                .unwrap_or(matches!(id, 1 | 2 | 3 | 9));
            let mut next_visible = visible.clone();
            next_visible.insert(key.clone(), json!(!checked));
            let mut up = order.clone();
            if position > 0 {
                up.swap(position, position - 1);
            }
            let mut down = order.clone();
            if position + 1 < order.len() {
                down.swap(position, position + 1);
            }
            let width = widths
                .get(&key)
                .and_then(Value::as_i64)
                .unwrap_or(0)
                .to_string();
            let input =
                self.settings_bound_input(&format!("column-max:{id}"), &width, false, window, cx);
            let bridge = self.bridge.clone();
            body = body.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .child(
                        div().flex_1().child(
                            Checkbox::new(("column-visible", id as usize))
                                .label(title)
                                .checked(checked)
                                .on_click(move |_, _, _| {
                                    send(
                                        &bridge,
                                        UiCommand::SetSetting {
                                            key: "appearance.visible_columns".into(),
                                            value: Value::Object(next_visible.clone()),
                                        },
                                    )
                                }),
                        ),
                    )
                    .child(
                        action_button(
                            ("column-up", id as usize),
                            "↑",
                            &self.bridge,
                            UiCommand::SetSetting {
                                key: "appearance.column_order".into(),
                                value: json!(up),
                            },
                        )
                        .disabled(position == 0),
                    )
                    .child(
                        action_button(
                            ("column-down", id as usize),
                            "↓",
                            &self.bridge,
                            UiCommand::SetSetting {
                                key: "appearance.column_order".into(),
                                value: json!(down),
                            },
                        )
                        .disabled(position + 1 == order.len()),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).child("最大宽度"))
                    .child(
                        div().w(px(90.)).child(
                            Input::new(&input)
                                .accessibility_id(SharedString::from(format!("column-max-{id}")))
                                .small(),
                        ),
                    ),
            );
        }
        body
    }

    fn settings_watchlist(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let original = self.snapshot.settings.watchlist.clone();
        let entries = if self.sort_column == COST_SORT_COLUMN {
            sorted_watch_entries(original.clone(), self.sort_desc)
        } else {
            original.clone()
        };
        let search = self.snapshot.settings.search_results.clone();
        let mut body = div()
            .v_flex()
            .gap_4()
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.search).cleanable(true)),
                    )
                    .child(
                        Button::new("watch-cost-sort")
                            .label(if self.sort_column == COST_SORT_COLUMN {
                                if self.sort_desc {
                                    "成本 ↓"
                                } else {
                                    "成本 ↑"
                                }
                            } else {
                                "按成本排序"
                            })
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.sort_column == COST_SORT_COLUMN {
                                    this.sort_desc = !this.sort_desc;
                                } else {
                                    this.sort_column = COST_SORT_COLUMN;
                                    this.sort_desc = true;
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("watch-order-original")
                            .label("自选顺序")
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sort_column = 0;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("watch-save")
                            .label("保存自选")
                            .small()
                            .primary()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.flush_settings_inputs(InputScope::Watchlist, cx) {
                                    this.command(UiCommand::SaveWatchlist);
                                }
                            })),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("保存自选立即写入 data.yaml。成本为空代表未设置；使用箭头调整顺序。"),
            );
        if self.snapshot.settings.search_loading {
            body = body.child("正在搜索…");
        }
        for (index, entry) in search.iter().take(30).enumerate() {
            let mut added = original.clone();
            if !added.iter().any(|item| item.code == entry.code) {
                added.push(entry.clone());
            }
            body = body.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(PANEL))
                    .child(
                        div()
                            .flex_1()
                            .child(format!("{}  {}", entry.name, entry.code)),
                    )
                    .child(action_button(
                        ("search-add", index),
                        "添加",
                        &self.bridge,
                        UiCommand::MutateWatchlist(WatchMutation::Replace(added)),
                    )),
            );
        }
        for (index, entry) in entries.iter().enumerate() {
            let key = format!("cost:{}", entry.code);
            let input = self.settings_bound_input(
                &key,
                &entry.cost.map(|cost| cost.to_string()).unwrap_or_default(),
                false,
                window,
                cx,
            );
            let mut up: Vec<_> = entries.iter().map(|entry| entry.code.clone()).collect();
            if index > 0 {
                up.swap(index, index - 1);
            }
            let mut down: Vec<_> = entries.iter().map(|entry| entry.code.clone()).collect();
            if index + 1 < down.len() {
                down.swap(index, index + 1);
            }
            body = body.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(
                        div().w(px(150.)).v_flex().child(entry.name.clone()).child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(entry.code.clone()),
                        ),
                    )
                    .child(
                        div().w(px(120.)).child(
                            Input::new(&input)
                                .accessibility_id(SharedString::from(format!("watch-cost-{index}")))
                                .small(),
                        ),
                    )
                    .child(
                        Button::new(("watch-up", index))
                            .label("↑")
                            .small()
                            .disabled(index == 0)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.command(UiCommand::MutateWatchlist(WatchMutation::Reorder(
                                    up.clone(),
                                )));
                                this.sort_column = 0;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new(("watch-down", index))
                            .label("↓")
                            .small()
                            .disabled(index + 1 == entries.len())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.command(UiCommand::MutateWatchlist(WatchMutation::Reorder(
                                    down.clone(),
                                )));
                                this.sort_column = 0;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new(("watch-remove", index))
                            .label("删除")
                            .small()
                            .ghost()
                            .on_click({
                                let code = entry.code.clone();
                                cx.listener(move |this, _, _, cx| {
                                    this.confirm_watch_delete = Some(code.clone());
                                    cx.notify();
                                })
                            }),
                    ),
            );
            if self.confirm_watch_delete.as_deref() == Some(entry.code.as_str()) {
                let code = entry.code.clone();
                body = body.child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .p_3()
                        .rounded_md()
                        .bg(rgb(PANEL))
                        .child(div().flex_1().child(format!(
                            "确认从自选及分组中移除 {}？点击保存自选后写入。",
                            entry.name
                        )))
                        .child(
                            Button::new(("confirm-watch-remove", index))
                                .label("确认删除")
                                .small()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let entries = this
                                        .snapshot
                                        .settings
                                        .watchlist
                                        .iter()
                                        .filter(|entry| entry.code != code)
                                        .cloned()
                                        .collect();
                                    this.command(UiCommand::MutateWatchlist(
                                        WatchMutation::Replace(entries),
                                    ));
                                    this.inputs.remove(&format!("cost:{code}"));
                                    this.settings_input_baselines
                                        .remove(&format!("cost:{code}"));
                                    this.confirm_watch_delete = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new(("cancel-watch-remove", index))
                                .label("保留")
                                .small()
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.confirm_watch_delete = None;
                                    cx.notify();
                                })),
                        ),
                );
            }
        }
        body
    }

    fn settings_indexes(&self, cx: &mut Context<Self>) -> Div {
        let indexes = &self.snapshot.settings.indexes;
        section("常用指数", cx)
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("常用指数固定显示在每个分组上方，勾选后自动保存。"),
            )
            .children(
                self.snapshot
                    .settings
                    .available_indexes
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| {
                        let checked = indexes.iter().any(|item| item.code == entry.code);
                        let bridge = self.bridge.clone();
                        let code = entry.code.clone();
                        let current: Vec<_> =
                            indexes.iter().map(|item| item.code.clone()).collect();
                        Checkbox::new(("index-choice", index))
                            .label(format!("{}  {}", entry.name, entry.code))
                            .checked(checked)
                            .on_click(move |checked, _, _| {
                                let mut next = current.clone();
                                next.retain(|item| item != &code);
                                if *checked {
                                    next.push(code.clone());
                                }
                                send(
                                    &bridge,
                                    UiCommand::MutateWatchlist(WatchMutation::SetIndexes(next)),
                                );
                            })
                    }),
            )
    }

    fn settings_groups(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let groups = self.snapshot.settings.groups.clone();
        let watch = self.snapshot.settings.watchlist.clone();
        if !groups
            .iter()
            .any(|group| Some(&group.name) == self.selected_settings_group.as_ref())
        {
            self.selected_settings_group = groups.first().map(|group| group.name.clone());
        }
        let mut list = div()
            .id("settings-group-list")
            .v_flex()
            .gap_2()
            .w(px(200.))
            .flex_shrink_0();
        for (index, group) in groups.iter().enumerate() {
            let name = group.name.clone();
            let selected = self.selected_settings_group.as_deref() == Some(&name);
            let mut row = div()
                .v_flex()
                .gap_1()
                .p_2()
                .border_1()
                .border_color(rgb(BORDER))
                .rounded_md()
                .child(
                    Button::new(group_control_id("group-select", &name, ""))
                        .label(name.clone())
                        .small()
                        .w_full()
                        .when(selected, |button| button.primary())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.selected_settings_group = Some(name.clone());
                            cx.notify();
                        })),
                );
            let mut up = groups.clone();
            if index > 0 {
                up.swap(index, index - 1);
            }
            let mut down = groups.clone();
            if index + 1 < groups.len() {
                down.swap(index, index + 1);
            }
            let mut controls = div()
                .h_flex()
                .gap_1()
                .child(
                    Button::new(group_control_id("group-up", &group.name, ""))
                        .label("↑")
                        .small()
                        .disabled(index == 0)
                        .on_click(cx.listener(move |this, _, _, _| this.save_groups(up.clone()))),
                )
                .child(
                    Button::new(group_control_id("group-down", &group.name, ""))
                        .label("↓")
                        .small()
                        .disabled(index + 1 == groups.len())
                        .on_click(cx.listener(move |this, _, _, _| this.save_groups(down.clone()))),
                );
            if !group.is_all {
                let mut removed = groups.clone();
                removed.remove(index);
                controls = controls.child(
                    Button::new(group_control_id("group-remove", &group.name, ""))
                        .label("删除")
                        .small()
                        .ghost()
                        .on_click(
                            cx.listener(move |this, _, _, _| this.save_groups(removed.clone())),
                        ),
                );
            }
            row = row.child(controls);
            list = list.child(row);
        }
        let mut editor = div().v_flex().gap_3().flex_1().min_w_0();
        if let Some(group) = groups
            .iter()
            .find(|group| Some(&group.name) == self.selected_settings_group.as_ref())
        {
            if group.is_all {
                editor = editor.child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(format!("{}（自动分组，成员不可编辑）", group.name)),
                );
            } else {
                let input = self.settings_bound_input(
                    &group_rename_key(&group.name),
                    &group.name,
                    false,
                    window,
                    cx,
                );
                editor = editor.child(
                    Input::new(&input)
                        .accessibility_id(group_control_id("group-name", &group.name, ""))
                        .small(),
                );
            }
            let mut members = div()
                .id("settings-group-members")
                .v_flex()
                .gap_1()
                .max_h(px(180.))
                .overflow_y_scroll()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child("当前组成员（箭头调整组内顺序）"),
                );
            for (index, code) in group.codes.iter().enumerate() {
                let label = watch
                    .iter()
                    .find(|entry| &entry.code == code)
                    .map(|entry| {
                        format!(
                            "{}  {}",
                            entry.name,
                            entry.code.rsplit(':').next().unwrap_or(&entry.code)
                        )
                    })
                    .unwrap_or_else(|| code.clone());
                let mut row = div()
                    .id(group_control_id("group-ordered-member", &group.name, code))
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(label));
                if !group.is_all {
                    row = row
                        .child(
                            action_button(
                                group_control_id("member-up", &group.name, code),
                                "↑",
                                &self.bridge,
                                UiCommand::MutateWatchlist(WatchMutation::MoveGroupMember {
                                    group: group.name.clone(),
                                    code: code.clone(),
                                    delta: -1,
                                }),
                            )
                            .disabled(index == 0),
                        )
                        .child(
                            action_button(
                                group_control_id("member-down", &group.name, code),
                                "↓",
                                &self.bridge,
                                UiCommand::MutateWatchlist(WatchMutation::MoveGroupMember {
                                    group: group.name.clone(),
                                    code: code.clone(),
                                    delta: 1,
                                }),
                            )
                            .disabled(index + 1 == group.codes.len()),
                        );
                }
                members = members.child(row);
            }
            if group.codes.is_empty() {
                members = members.child(
                    div()
                        .text_color(rgb(MUTED))
                        .child("暂无成员，请从下方勾选。"),
                );
            }
            let mut candidates = div()
                .id("settings-group-candidates")
                .v_flex()
                .gap_2()
                .max_h(px(240.))
                .overflow_y_scroll()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child("候选自选（保持自选顺序；勾选追加到组尾）"),
                );
            // 候选始终按自选顺序，不能随组内排序或勾选状态重排。
            for entry in &watch {
                let bridge = self.bridge.clone();
                let name = group.name.clone();
                let code = entry.code.clone();
                candidates = candidates.child(
                    Checkbox::new(group_control_id("group-member", &name, &code))
                        .label(format!(
                            "{}  {}",
                            entry.name,
                            entry.code.rsplit(':').next().unwrap_or(&entry.code)
                        ))
                        .checked(group.codes.contains(&code))
                        .disabled(group.is_all)
                        .on_click(move |checked, _, _| {
                            send(
                                &bridge,
                                UiCommand::MutateWatchlist(WatchMutation::SetGroupMember {
                                    group: name.clone(),
                                    code: code.clone(),
                                    checked: *checked,
                                }),
                            )
                        }),
                );
            }
            editor = editor.child(members).child(candidates);
        }
        section("分组与成员", cx)
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.new_group)))
                    .child(Button::new("new-group").label("创建分组").small().on_click(
                        cx.listener(|this, _, window, cx| {
                            let name = this.new_group.read(cx).value().trim().to_owned();
                            if name.is_empty()
                                || this
                                    .snapshot
                                    .settings
                                    .groups
                                    .iter()
                                    .any(|group| group.name == name)
                            {
                                return;
                            }
                            let mut groups = this.snapshot.settings.groups.clone();
                            groups.push(GroupView {
                                name,
                                codes: Vec::new(),
                                is_all: false,
                            });
                            this.save_groups(groups);
                            this.new_group
                                .update(cx, |input, cx| input.set_value("", window, cx));
                        }),
                    ))
                    .child(
                        Button::new("groups-save")
                            .label("保存分组")
                            .small()
                            .primary()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.flush_settings_inputs(InputScope::Groups, cx) {
                                    this.command(UiCommand::SaveWatchlist);
                                }
                            })),
                    ),
            )
            .child(
                Checkbox::new("groups-ungrouped-only")
                    .label("“所有”仅显示未分组股票")
                    .checked(self.ungrouped_only())
                    .on_click({
                        let bridge = self.bridge.clone();
                        move |checked, _, _| {
                            send(
                                &bridge,
                                UiCommand::SetSetting {
                                    key: "watch.all_group_show_ungrouped_only".into(),
                                    value: json!(*checked),
                                },
                            )
                        }
                    }),
            )
            .child(
                div()
                    .h_flex()
                    .items_start()
                    .gap_3()
                    .child(list)
                    .child(editor),
            )
    }
    fn ungrouped_only(&self) -> bool {
        self.settings_value("watch.all_group_show_ungrouped_only")
            .and_then(Value::as_bool)
            .unwrap_or(true)
    }
    fn groups_command(&self, groups: Vec<GroupView>) -> UiCommand {
        let all_position = groups.iter().position(|group| group.is_all).unwrap_or(0);
        UiCommand::MutateWatchlist(WatchMutation::SaveGroups {
            groups,
            all_position,
            ungrouped_only: self.ungrouped_only(),
        })
    }
    fn save_groups(&self, groups: Vec<GroupView>) {
        self.command(self.groups_command(groups));
    }
}

fn input_validation_error(
    key: &str,
    text: &str,
    fields: &[SettingField],
    groups: &[GroupView],
) -> Option<String> {
    if key.starts_with("cost:") {
        return cost_value(text).err();
    }
    if key.starts_with("column-max:") {
        return (!text.trim().parse::<i32>().is_ok_and(|width| width >= 0))
            .then(|| "最大宽度需要非负整数".into());
    }
    if key.starts_with("group-name:") {
        return apply_group_rename(&mut groups.to_vec(), key, text).err();
    }
    fields
        .iter()
        .find(|field| field.key == key && field.enabled)
        .and_then(|field| text_setting_value(field, text).err())
}

pub(crate) fn group_control_id(action: &str, group: &str, code: &str) -> SharedString {
    json!([action, group, code]).to_string().into()
}

fn group_rename_key(name: &str) -> String {
    format!("group-name:{name}")
}
fn apply_group_rename(groups: &mut [GroupView], key: &str, value: &str) -> Result<bool, String> {
    let Some(old) = key.strip_prefix("group-name:") else {
        return Ok(false);
    };
    let name = value.trim();
    if name == old {
        return Ok(false);
    }
    if name.is_empty() {
        return Err("分组名称不能为空".into());
    }
    let Some(index) = groups
        .iter()
        .position(|group| group.name == old && !group.is_all)
    else {
        return Ok(false);
    };
    if groups
        .iter()
        .enumerate()
        .any(|(other, group)| other != index && group.name == name)
    {
        return Err("已存在同名分组".into());
    }
    groups[index].name = name.into();
    Ok(true)
}

fn color_text(value: &Value) -> String {
    let channel = |key| value.get(key).and_then(Value::as_u64).unwrap_or(255) as u8;
    format!(
        "#{:02x}{:02x}{:02x}{:02x}",
        channel("r"),
        channel("g"),
        channel("b"),
        channel("a")
    )
}
