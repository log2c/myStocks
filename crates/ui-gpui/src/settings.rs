//! 设置表单只绑定应用提供的 schema；验证、迁移和保存由应用及存储层负责。
use crate::{AppView, components::*};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        button::*,
        checkbox::Checkbox,
        input::{Input, InputEvent, InputState},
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

fn hidden_internal_field(key: &str) -> bool {
    matches!(
        key,
        "appearance.column_order"
            | "appearance.visible_columns"
            | "appearance.column_max_widths"
            | "appearance.column_widths"
            | "appearance.window_rect"
            | "appearance.market_breadth_window_rect"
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
                                            if this.flush_settings_inputs(cx) {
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
                                            if this.flush_settings_inputs(cx) {
                                                this.command(UiCommand::ProbeServers {
                                                    extended: true,
                                                });
                                            }
                                        })),
                                ),
                        );
                    } else if self.selected_section == "sync" {
                        body = body.child(div().v_flex().gap_2().p_4().rounded_lg().border_1().border_color(rgb(BORDER))
                            .child("仅同步 data.yaml。手动操作立即生效，取消设置不会撤回已完成的同步。")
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
            .child(window_header(
                "设置",
                "配置按分类保存，自选和同步可单独立即保存",
                WindowKind::Settings,
                &self.bridge,
                drag,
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
                            .text_color(rgb(if view.status.is_empty() {
                                MUTED
                            } else {
                                ACCENT
                            }))
                            .child(if let Some(error) = input_errors.first() {
                                error.clone()
                            } else if view.status.is_empty() {
                                if view.dirty {
                                    "有未保存的更改"
                                } else {
                                    "设置已同步"
                                }
                                .to_string()
                            } else {
                                view.status
                            }),
                    )
                    .child(
                        Button::new("settings-cancel")
                            .label("取消")
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.inputs.clear();
                                this.settings_input_baselines.clear();
                                this.confirm_watch_delete = None;
                                this.command(UiCommand::CancelSettings);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("settings-save")
                            .label("保存设置")
                            .small()
                            .primary()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.flush_settings_inputs(cx) {
                                    this.command(UiCommand::SaveSettings);
                                }
                            })),
                    ),
            )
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
                            .child("按 Enter 或离开输入框更新草稿，最后点击保存设置。"),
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
    fn flush_settings_inputs(&mut self, cx: &mut Context<Self>) -> bool {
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
                                if this.flush_settings_inputs(cx) {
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
                            "确认从自选及分组中移除 {}？保存前可取消设置。",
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
                    .child("常用指数固定显示在每个分组上方，保存设置后生效。"),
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
        let ungrouped = self.ungrouped_only();
        let mut body = section("分组与成员", cx)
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
                    )),
            )
            .child(
                Checkbox::new("groups-ungrouped-only")
                    .label("“所有”仅显示未分组股票")
                    .checked(ungrouped)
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
                Button::new("groups-save")
                    .label("保存分组")
                    .small()
                    .primary()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.flush_settings_inputs(cx) {
                            this.command(UiCommand::SaveWatchlist);
                        }
                    })),
            );
        for (index, group) in groups.iter().enumerate() {
            let mut up = groups.clone();
            if index > 0 {
                up.swap(index, index - 1);
            }
            let mut down = groups.clone();
            if index + 1 < groups.len() {
                down.swap(index, index + 1);
            }
            let mut header = div().h_flex().items_center().gap_2();
            if group.is_all {
                header = header.child(
                    div()
                        .flex_1()
                        .font_weight(FontWeight::MEDIUM)
                        .child(format!("{}（自动分组）", group.name)),
                );
            } else {
                let key = group_rename_key(&group.name);
                let input = self.settings_bound_input(&key, &group.name, false, window, cx);
                header = header.child(
                    div().flex_1().child(
                        Input::new(&input)
                            .accessibility_id(SharedString::from(format!("group-name-{index}")))
                            .small(),
                    ),
                );
            }
            header = header
                .child(
                    Button::new(("group-up", index))
                        .label("↑")
                        .small()
                        .disabled(index == 0)
                        .on_click(cx.listener(move |this, _, _, _| this.save_groups(up.clone()))),
                )
                .child(
                    Button::new(("group-down", index))
                        .label("↓")
                        .small()
                        .disabled(index + 1 == groups.len())
                        .on_click(cx.listener(move |this, _, _, _| this.save_groups(down.clone()))),
                );
            if !group.is_all {
                let mut removed = groups.clone();
                removed.remove(index);
                header = header.child(
                    Button::new(("group-remove", index))
                        .label("删除分组")
                        .small()
                        .ghost()
                        .on_click(
                            cx.listener(move |this, _, _, _| this.save_groups(removed.clone())),
                        ),
                );
            }
            let mut block = div()
                .v_flex()
                .gap_2()
                .p_3()
                .border_1()
                .border_color(rgb(BORDER))
                .rounded_md()
                .child(header);
            if group.is_all {
                body = body.child(block);
                continue;
            }
            let watch = self.snapshot.settings.watchlist.clone();
            let mut ordered: Vec<_> = group
                .codes
                .iter()
                .filter_map(|code| watch.iter().find(|entry| &entry.code == code))
                .collect();
            ordered.extend(
                watch
                    .iter()
                    .filter(|entry| !group.codes.contains(&entry.code)),
            );
            for (stock_index, entry) in ordered.into_iter().enumerate() {
                let checked = group.codes.contains(&entry.code);
                let mut next = groups.clone();
                let code = entry.code.clone();
                if checked {
                    next[index].codes.retain(|member| member != &code);
                } else {
                    next[index].codes.push(code.clone());
                }
                let bridge = self.bridge.clone();
                let command = self.groups_command(next);
                let mut row = div().h_flex().items_center().gap_2().child(
                    div().flex_1().child(
                        Checkbox::new((
                            SharedString::from(format!("group-member-{index}")),
                            stock_index,
                        ))
                        .label(format!(
                            "{}  {}",
                            entry.name,
                            entry.code.rsplit(':').next().unwrap_or(&entry.code)
                        ))
                        .checked(checked)
                        .on_click(move |_, _, _| send(&bridge, command.clone())),
                    ),
                );
                if let Some(member_index) = group.codes.iter().position(|member| member == &code) {
                    let mut previous = groups.clone();
                    if member_index > 0 {
                        previous[index].codes.swap(member_index, member_index - 1);
                    }
                    let mut following = groups.clone();
                    if member_index + 1 < group.codes.len() {
                        following[index].codes.swap(member_index, member_index + 1);
                    }
                    row = row
                        .child(
                            action_button(
                                (
                                    SharedString::from(format!("member-up-{index}")),
                                    stock_index,
                                ),
                                "↑",
                                &self.bridge,
                                self.groups_command(previous),
                            )
                            .disabled(member_index == 0),
                        )
                        .child(
                            action_button(
                                (
                                    SharedString::from(format!("member-down-{index}")),
                                    stock_index,
                                ),
                                "↓",
                                &self.bridge,
                                self.groups_command(following),
                            )
                            .disabled(member_index + 1 == group.codes.len()),
                        );
                }
                block = block.child(row);
            }
            body = body.child(block);
        }
        body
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
