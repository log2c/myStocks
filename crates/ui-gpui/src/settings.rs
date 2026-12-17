//! 设置表单只绑定应用提供的 schema；验证、迁移和保存由应用及存储层负责。
use crate::{AppView, components::*};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        button::*,
        checkbox::Checkbox,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        notification::Notification,
        select::{SearchableVec, Select, SelectItem, SelectState},
        slider::{Slider, SliderEvent, SliderState, SliderValue},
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

#[derive(Clone, PartialEq)]
struct AlertSecurityOption {
    code: String,
    label: SharedString,
}
impl SelectItem for AlertSecurityOption {
    type Value = String;

    fn title(&self) -> SharedString {
        self.label.clone()
    }
    fn value(&self) -> &String {
        &self.code
    }
}

#[derive(Default)]
pub(super) struct AlertSettingsState {
    securities: Vec<AlertSecurityOption>,
    picker: Option<Entity<SelectState<SearchableVec<AlertSecurityOption>>>>,
    pub(super) expanded: std::collections::BTreeSet<u64>,
    pub(super) history_open: bool,
    help_open: bool,
}

fn alert_condition_label(condition: mystocks_domain::AlertCondition) -> &'static str {
    use mystocks_domain::AlertCondition::*;
    match condition {
        PriceAbove => "价格高于",
        PriceBelow => "价格低于",
        DayPctAbove => "日涨跌幅高于",
        DayPctBelow => "日涨跌幅低于",
        CrossCostUp => "向上穿越成本",
        CrossCostDown => "向下穿越成本",
    }
}

fn alert_value(condition: mystocks_domain::AlertCondition, value: f64) -> String {
    use mystocks_domain::AlertCondition::*;
    match condition {
        DayPctAbove | DayPctBelow => format!("{value:+.2}%"),
        _ => format!("{value:.3}"),
    }
}

#[derive(Clone, Copy)]
struct SettingsSliderSpec {
    min: i32,
    step: i32,
    fractional: bool,
}
impl SettingsSliderSpec {
    fn for_key(key: &str) -> Option<Self> {
        match key {
            "appearance.opacity" => Some(Self {
                min: 20,
                step: 5,
                fractional: true,
            }),
            "appearance.transparent_background_opacity" => Some(Self {
                min: 0,
                step: 1,
                fractional: false,
            }),
            _ => None,
        }
    }
    fn percent(self, value: f64) -> i32 {
        let clamped = value.clamp(f64::from(self.min), 100.);
        let steps = ((clamped - f64::from(self.min)) / f64::from(self.step)).round() as i32;
        (self.min + steps * self.step).clamp(self.min, 100)
    }
    fn snapshot_percent(self, value: &Value) -> i32 {
        let percent = value.as_f64().unwrap_or_default() * if self.fractional { 100. } else { 1. };
        percent.clamp(f64::from(self.min), 100.).round() as i32
    }
    fn value(self, percent: i32) -> Value {
        if self.fractional {
            json!(f64::from(percent) / 100f64)
        } else {
            json!(percent)
        }
    }
}

// 两个滑块在设置 UI 主线程按 FIFO 发送；receipt 跨字段、跨 AppView 单调递增。
static NEXT_SETTING_RECEIPT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(super) struct SettingsSliderBaseline {
    snapshot: i32,
    acknowledged: u64,
    pending: Vec<(u64, i32)>,
}
impl SettingsSliderBaseline {
    fn new(snapshot: i32, acknowledged: u64) -> Self {
        Self {
            snapshot,
            acknowledged,
            pending: Vec::new(),
        }
    }
    fn current(&self) -> i32 {
        self.pending
            .last()
            .map_or(self.snapshot, |(_, percent)| *percent)
    }
    fn sync(&mut self, snapshot: i32, receipt: u64) -> i32 {
        if receipt < self.acknowledged {
            return self.current();
        }
        self.acknowledged = receipt;
        self.pending.retain(|(pending, _)| *pending > receipt);
        // 确认的是处理完成，不是值相等；clamp、拒绝、no-op 都接受实际回填值。
        self.snapshot = snapshot;
        self.current()
    }
    fn submit(
        &mut self,
        key: &str,
        event: &SliderEvent,
        send: impl FnOnce(UiCommand) -> Result<(), String>,
    ) -> Result<(), String> {
        let SliderEvent::Change(SliderValue::Single(raw)) = event else {
            return Ok(());
        };
        if !raw.is_finite() {
            return Ok(());
        }
        let Some(spec) = SettingsSliderSpec::for_key(key) else {
            return Ok(());
        };
        let percent = spec.percent(f64::from(*raw));
        if percent == self.current() {
            return Ok(());
        }
        let receipt = NEXT_SETTING_RECEIPT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        send(UiCommand::SetSettingWithReceipt {
            key: key.into(),
            value: spec.value(percent),
            receipt,
        })?;
        // send 是同步 try_send；只在入通道成功后排队，失败可重试同一值。
        self.pending.push((receipt, percent));
        Ok(())
    }
}

#[cfg(test)]
mod slider_tests {
    use super::{SettingsSliderBaseline, SettingsSliderSpec};
    use gpui_kit::component::slider::{SliderEvent, SliderValue};
    use mystocks_application::ui::UiCommand;
    use serde_json::json;

    #[test]
    fn percentages_quantize_and_keep_domain_types() {
        let opacity = SettingsSliderSpec::for_key("appearance.opacity").unwrap();
        for (raw, expected) in [(0., 20), (22.4, 20), (22.5, 25), (99., 100), (120., 100)] {
            assert_eq!(opacity.percent(raw), expected);
        }
        assert_eq!(opacity.snapshot_percent(&json!(0.9)), 90);
        assert_eq!(opacity.snapshot_percent(&json!(0.63)), 63);
        assert_eq!(opacity.value(25), json!(0.25));
        let background =
            SettingsSliderSpec::for_key("appearance.transparent_background_opacity").unwrap();
        for (raw, expected) in [(-1., 0), (0., 0), (60.6, 61), (100., 100)] {
            assert_eq!(background.percent(raw), expected);
        }
        assert_eq!(background.value(61), json!(61));
        assert!(background.value(61).is_i64());
        assert!(SettingsSliderSpec::for_key("network.proxy_port").is_none());
    }

    fn change(baseline: &mut SettingsSliderBaseline, percent: f32) -> Option<u64> {
        let mut sent = None;
        baseline
            .submit(
                "appearance.opacity",
                &SliderEvent::Change(SliderValue::Single(percent)),
                |command| {
                    let UiCommand::SetSettingWithReceipt { receipt, .. } = command else {
                        panic!("receipt command expected")
                    };
                    sent = Some(receipt);
                    Ok(())
                },
            )
            .unwrap();
        sent
    }

    #[test]
    fn slider_commands_deduplicate_and_release_does_not_submit() {
        let mut baseline = SettingsSliderBaseline::new(90, 0);
        assert_eq!(change(&mut baseline, 90.), None);
        let receipt = change(&mut baseline, 69.9).unwrap();
        assert_eq!(change(&mut baseline, 70.1), None);
        baseline
            .submit(
                "appearance.opacity",
                &SliderEvent::Release(SliderValue::Single(70.)),
                |_| panic!("release must not submit"),
            )
            .unwrap();
        assert_eq!(baseline.sync(70, receipt), 70);
        assert!(baseline.pending.is_empty());
    }

    #[test]
    fn merged_return_to_baseline_confirms_all_then_accepts_programmatic_value() {
        let mut baseline = SettingsSliderBaseline::new(90, 0);
        change(&mut baseline, 70.).unwrap();
        let receipt = change(&mut baseline, 90.).unwrap();
        assert_eq!(baseline.sync(90, 0), 90);
        assert_eq!(
            baseline.pending.len(),
            2,
            "old same-value snapshot is not confirmation"
        );
        assert_eq!(baseline.sync(90, receipt), 90);
        assert!(baseline.pending.is_empty());
        assert_eq!(baseline.sync(60, receipt), 60);
    }

    #[test]
    fn repeated_values_clear_by_receipt_without_a_tail() {
        let mut baseline = SettingsSliderBaseline::new(90, 0);
        let first = change(&mut baseline, 70.).unwrap();
        change(&mut baseline, 80.).unwrap();
        let last = change(&mut baseline, 70.).unwrap();
        assert_eq!(baseline.sync(70, first), 70);
        assert_eq!(baseline.pending.len(), 2);
        assert_eq!(baseline.sync(70, last), 70);
        assert!(baseline.pending.is_empty());
        assert_eq!(baseline.sync(60, last), 60);
    }

    #[test]
    fn old_ack_never_confirms_pending_even_when_value_matches() {
        let mut baseline = SettingsSliderBaseline::new(90, 0);
        let first = change(&mut baseline, 70.).unwrap();
        let last = change(&mut baseline, 80.).unwrap();
        assert_eq!(baseline.sync(80, 0), 80);
        assert_eq!(baseline.pending.len(), 2);
        assert_eq!(baseline.sync(70, first), 80);
        assert_eq!(baseline.pending, vec![(last, 80)]);
        assert_eq!(baseline.sync(80, 0), 80);
        assert_eq!(baseline.pending, vec![(last, 80)]);
        assert_eq!(baseline.sync(80, last), 80);
        assert!(baseline.pending.is_empty());
        assert_eq!(baseline.sync(70, first), 80);
    }

    #[test]
    fn processed_clamp_or_rejection_accepts_actual_snapshot() {
        for actual in [20, 90] {
            let mut baseline = SettingsSliderBaseline::new(90, 0);
            let receipt = change(&mut baseline, 70.).unwrap();
            assert_eq!(baseline.sync(actual, receipt), actual);
            assert!(baseline.pending.is_empty());
            assert_eq!(baseline.sync(60, receipt), 60);
        }
    }

    #[test]
    fn failed_send_does_not_queue_and_same_value_can_retry() {
        let mut baseline = SettingsSliderBaseline::new(90, 0);
        let event = SliderEvent::Change(SliderValue::Single(70.));
        assert!(
            baseline
                .submit("appearance.opacity", &event, |_| Err("full".into()))
                .is_err()
        );
        assert!(baseline.pending.is_empty());
        assert_eq!(baseline.current(), 90);
        assert_eq!(baseline.sync(90, 0), 90);
        assert!(change(&mut baseline, 70.).is_some());
        assert_eq!(baseline.pending.len(), 1);
    }
}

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
        "appearance.floating_style"
            | "appearance.column_order"
            | "appearance.visible_columns"
            | "appearance.column_max_widths"
            | "appearance.column_widths"
            | "appearance.window_rect"
            | "appearance.window_rect_display"
            | "appearance.market_breadth_window_rect"
            | "appearance.market_breadth_window_rect_display"
            | "appearance.chart_window_rect"
            | "appearance.chart_window_rect_display"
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
                if key.starts_with("alert-") {
                    alert_input_command(key, &text, &view.alert_rules).err()
                } else {
                    input_validation_error(key, &text, &fields, &view.groups)
                }
            })
            .collect();
        if view.probe_main_pending || view.probe_extended_pending || !view.status.is_empty() {
            // 应用状态已接管（进行中或已出结果），不再需要本地回显。
            self.probe_notice = None;
        }
        let mut navigation = div().v_flex().p_3().gap_1();
        let pages = [
            ("watchlist", "自选股票"),
            ("indexes", "常用指数"),
            ("groups", "自选分组"),
            ("alerts", "条件提醒"),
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
            if id == "appearance" {
                navigation = navigation.child(
                    div()
                        .pt_3()
                        .pb_1()
                        .px_3()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(MUTED))
                        .child("风格化"),
                );
                for (style_id, label, page) in [
                    ("floating", "悬浮窗", "appearance"),
                    ("terminal", "Terminal", "terminal"),
                ] {
                    let current_style = self
                        .settings_value("appearance.floating_style")
                        .and_then(Value::as_str)
                        .unwrap_or("floating");
                    let selected = self.selected_section == page;
                    let bridge = self.bridge.clone();
                    navigation = navigation.child(
                        Button::new(SharedString::from(if style_id == "floating" {
                            "nav-appearance".to_owned()
                        } else {
                            format!("nav-style-{style_id}")
                        }))
                        .label(if current_style == style_id {
                            format!("● {label}")
                        } else {
                            format!("　{label}")
                        })
                        .ghost()
                        .w_full()
                        .when(selected, |button| button.primary())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.selected_section = page.to_owned();
                            this.settings_body_scroll.set_offset(Point::default());
                            send(
                                &bridge,
                                UiCommand::SetSetting {
                                    key: "appearance.floating_style".into(),
                                    value: json!(style_id),
                                },
                            );
                            cx.notify();
                        })),
                    );
                }
                continue;
            }
            if id == "terminal" {
                continue;
            }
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
                        this.settings_body_scroll.set_offset(Point::default());
                        cx.notify();
                    })),
            );
        }
        let body = match self.selected_section.as_str() {
            "watchlist" => self.settings_watchlist(window, cx),
            "indexes" => self.settings_indexes(cx),
            "groups" => self.settings_groups(window, cx),
            "alerts" => self.settings_alerts(window, cx),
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
                        // 测速会重建连接，可能要几秒；按钮必须给出点击已受理的反馈，
                        // 否则用户会以为按钮没反应而重复点击。
                        let busy = view.probe_main_pending || view.probe_extended_pending;
                        body = body.child(
                            div()
                                .v_flex()
                                .gap_2()
                                .child(
                                    div()
                                        .h_flex()
                                        .gap_2()
                                        .child(
                                            Button::new("probe-main")
                                                .label(if view.probe_main_pending {
                                                    "正在测速主行情…"
                                                } else {
                                                    "测速主行情"
                                                })
                                                .small()
                                                .disabled(busy)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    if this.flush_settings_inputs(
                                                        InputScope::Ordinary,
                                                        cx,
                                                    ) {
                                                        this.probe_feedback("主行情", cx);
                                                        this.command(UiCommand::ProbeServers {
                                                            extended: false,
                                                        });
                                                    }
                                                })),
                                        )
                                        .child(
                                            Button::new("probe-ex")
                                                .label(if view.probe_extended_pending {
                                                    "正在测速扩展行情…"
                                                } else {
                                                    "测速扩展行情"
                                                })
                                                .small()
                                                .disabled(busy)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    if this.flush_settings_inputs(
                                                        InputScope::Ordinary,
                                                        cx,
                                                    ) {
                                                        this.probe_feedback("扩展行情", cx);
                                                        this.command(UiCommand::ProbeServers {
                                                            extended: true,
                                                        });
                                                    }
                                                })),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("probe-status")
                                        .test_support()
                                        .text_xs()
                                        .text_color(rgb(MUTED))
                                        .child({
                                            // 优先显示应用的测速结果；点击后、快照回来前
                                            // 先显示本地回显，避免中间真空。
                                            let status = self
                                                .probe_notice
                                                .clone()
                                                .filter(|_| busy && view.status.trim().is_empty());
                                            status.unwrap_or_else(|| {
                                                if view.status.trim().is_empty() {
                                                    "测速会临时使用上方配置连接行情节点，完成后自动恢复当前连接。".into()
                                                } else {
                                                    view.status.clone()
                                                }
                                            })
                                        }),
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
                    .small()
                    .ghost()
                    .child(div().text_color(rgb(0xffffff)).child("✕"))
                    .on_click(cx.listener(|this, _, _, cx| this.request_close(cx))),
            ))
            .child(
                div()
                    .h_flex()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .child(
                        scroll_area(
                            "settings-nav",
                            "settings-nav-scrollbar",
                            &self.settings_nav_scroll,
                            navigation,
                        )
                        .h_full()
                        .w(px(210.))
                        .flex_none()
                        .border_r_1()
                        .border_color(rgb(BORDER)),
                    )
                    .child(
                        if matches!(self.selected_section.as_str(), "groups" | "watchlist") {
                            div()
                                .child(
                                    div()
                                        .id("settings-body")
                                        .size_full()
                                        .v_flex()
                                        .overflow_hidden()
                                        .p_5()
                                        .child(body),
                                )
                                .h_full()
                                .flex_1()
                                .min_w_0()
                                .min_h_0()
                        } else {
                            scroll_area(
                                "settings-body",
                                "settings-body-scrollbar",
                                &self.settings_body_scroll,
                                div().p_5().child(body),
                            )
                            .h_full()
                        },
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
                                let status = view.status.trim();
                                if status.is_empty() {
                                    "普通设置自动保存；自选与分组草稿仅通过区域按钮保存。"
                                        .to_string()
                                } else {
                                    status.to_string()
                                }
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
            FieldKind::Number { .. } if SettingsSliderSpec::for_key(&key).is_some() => {
                let slider = self.settings_bound_slider(&field, window, cx);
                let percent = slider.read(cx).value().end() as i32;
                row = row.child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_3()
                        .child(
                            Slider::new(&slider)
                                .accessibility_label(field.label.clone())
                                .disabled(!field.enabled),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("{key}-percent")))
                                .w(px(48.))
                                .flex_shrink_0()
                                .child(format!("{percent}%")),
                        ),
                );
            }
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

    fn settings_bound_slider(
        &mut self,
        field: &SettingField,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SliderState> {
        let spec = SettingsSliderSpec::for_key(&field.key).expect("slider field");
        let percent = spec.snapshot_percent(&field.value);
        if let Some(slider) = self.settings_sliders.get(&field.key).cloned() {
            let next = self
                .settings_slider_baselines
                .get_mut(&field.key)
                .expect("slider baseline")
                .sync(percent, self.snapshot.settings.last_setting_receipt);
            if slider.read(cx).value() != SliderValue::Single(next as f32) {
                // set_value 只 notify，不 emit Change；在 render 中取得 Window 后回填。
                slider.update(cx, |slider, cx| slider.set_value(next as f32, window, cx));
            }
            return slider;
        }
        let slider = cx.new(|_| {
            SliderState::new()
                .min(spec.min as f32)
                .max(100.)
                .step(spec.step as f32)
                .default_value(percent as f32)
        });
        self.settings_slider_baselines.insert(
            field.key.clone(),
            SettingsSliderBaseline::new(percent, self.snapshot.settings.last_setting_receipt),
        );
        let key = field.key.clone();
        // 每个实体仅在创建时订阅一次，沿用 AppView 的 Subscription 生命周期。
        self._subscriptions
            .push(cx.subscribe(&slider, move |this, _, event, cx| {
                let enabled = this
                    .snapshot
                    .settings
                    .sections
                    .iter()
                    .flat_map(|section| &section.fields)
                    .any(|field| field.key == key && field.enabled);
                let bridge = &this.bridge;
                if enabled && let Some(baseline) = this.settings_slider_baselines.get_mut(&key) {
                    // 复用应用层 300ms 防抖；Release 不强制保存。
                    if let Err(error) = baseline.submit(&key, event, |command| bridge.send(command))
                    {
                        tracing::error!(%error, "slider command delivery failed");
                    }
                }
                cx.notify(); // 百分比标签跟随本地值，无额外 timer。
            }));
        self.settings_sliders
            .insert(field.key.clone(), slider.clone());
        slider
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
                    if matches!(event, InputEvent::PressEnter { .. })
                        || (matches!(event, InputEvent::Blur) && !key.starts_with("group-name:"))
                    {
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
        if let Some(command) = alert_input_command(key, &text, &self.snapshot.settings.alert_rules)?
        {
            self.command(command);
        } else if let Some(code) = key.strip_prefix("cost:") {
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
                if let Some(command) =
                    alert_input_command(key, &text, &self.snapshot.settings.alert_rules)?
                {
                    commands.push(command);
                } else if let Some(code) = key.strip_prefix("cost:") {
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
    /// 点击测速后先本地回显，等待应用状态；输入未通过校验时也会给出原因。
    fn probe_feedback(&mut self, target: &str, cx: &mut Context<Self>) {
        self.probe_notice = Some(format!("正在测速{target}…"));
        cx.notify();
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

    fn settings_alerts(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        use mystocks_domain::AlertCondition;
        let mut seen = std::collections::BTreeSet::new();
        let securities: Vec<_> = self
            .snapshot
            .settings
            .watchlist
            .iter()
            .chain(&self.snapshot.settings.indexes)
            .filter_map(|entry| {
                let security = mystocks_domain::SecurityId::parse(&entry.code).ok()?;
                if !security.is_supported() || !seen.insert(security.clone()) {
                    return None;
                }
                Some(AlertSecurityOption {
                    code: entry.code.clone(),
                    label: format!("{}  {}", entry.name, security.symbol()).into(),
                })
            })
            .collect();
        if let Some(picker) = self.alert_settings.picker.clone() {
            if self.alert_settings.securities != securities {
                picker.update(cx, |picker, cx| {
                    picker.set_items(SearchableVec::new(securities.clone()), window, cx);
                });
            }
        } else {
            let picker = cx.new(|cx| {
                SelectState::new(SearchableVec::new(securities.clone()), None, window, cx)
                    .searchable(true)
            });
            self._subscriptions
                .push(cx.observe(&picker, |_, _, cx| cx.notify()));
            self.alert_settings.picker = Some(picker);
        }
        self.alert_settings.securities = securities;
        let picker = self.alert_settings.picker.clone().unwrap();
        let selected = picker.read(cx).selected_value().cloned();
        let rules = self.snapshot.settings.alert_rules.clone();
        let enabled = rules.iter().filter(|rule| rule.enabled).count();
        self.alert_settings
            .expanded
            .retain(|id| rules.iter().any(|rule| rule.id == *id));
        let mut body = div().v_flex().gap_3().child(
            section("条件提醒", cx)
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(MUTED))
                        .child("选择自选或指数，设置触发条件。修改后自动保存。"),
                )
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div().flex_1().min_w_0().child(
                                Select::new(&picker)
                                    .id("alert-security-picker")
                                    .accessibility_label("选择提醒股票或指数")
                                    .placeholder("选择股票或指数")
                                    .search_placeholder("搜索名称或代码")
                                    .w_full(),
                            ),
                        )
                        .child(
                            Button::new("alert-add")
                                .label("添加提醒")
                                .primary()
                                .disabled(selected.is_none())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(code) = selected.clone() {
                                        this.command(UiCommand::MutateAlert(
                                            AlertMutation::Create { code },
                                        ));
                                        cx.notify();
                                    }
                                })),
                        ),
                ),
        );
        if rules.is_empty() {
            body = body.child(section("我的提醒", cx).child(empty_state(
                "还没有设置提醒",
                if self.alert_settings.securities.is_empty() {
                    "先在自选或指数中添加证券，再回来设置提醒。"
                } else {
                    "从上方选择一只股票或指数，添加第一条提醒。"
                },
                cx,
            )));
        } else {
            body = body.child(
                div()
                    .h_flex()
                    .justify_between()
                    .text_sm()
                    .child(format!("我的提醒 · {} 条", rules.len()))
                    .child(
                        div()
                            .text_color(rgb(MUTED))
                            .child(format!("{enabled} 条已启用")),
                    ),
            );
        }
        for rule in rules {
            let id = rule.id;
            let entry = self
                .snapshot
                .settings
                .indexes
                .iter()
                .chain(&self.snapshot.settings.watchlist)
                .find(|entry| {
                    mystocks_domain::SecurityId::parse(&entry.code)
                        .is_ok_and(|security| security == rule.security)
                });
            let name = entry
                .map(|entry| entry.name.clone())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| rule.security.symbol().to_owned());
            let cost = entry
                .and_then(|entry| entry.cost)
                .filter(|cost| cost.is_finite() && *cost > 0.);
            let bridge = self.bridge.clone();
            let mut card = div()
                .v_flex()
                .gap_3()
                .p_4()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(PANEL))
                .rounded_lg()
                .child(
                    div()
                        .h_flex()
                        .justify_between()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .gap_2()
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(MUTED))
                                        .child(rule.security.symbol().to_owned()),
                                ),
                        )
                        .child(
                            Checkbox::new(SharedString::from(format!("alert-toggle-{id}")))
                                .label(if rule.enabled {
                                    "已启用"
                                } else {
                                    "已暂停"
                                })
                                .checked(rule.enabled)
                                .on_click(move |checked, _, _| {
                                    send(
                                        &bridge,
                                        UiCommand::MutateAlert(AlertMutation::SetEnabled {
                                            id,
                                            enabled: *checked,
                                        }),
                                    );
                                }),
                        ),
                );
            let condition = rule.condition;
            let bridge = self.bridge.clone();
            let mut trigger = div().h_flex().flex_wrap().items_center().gap_2().child(
                Button::new(SharedString::from(format!("alert-kind-{id}")))
                    .label(alert_condition_label(condition))
                    .small()
                    .icon(gpui_kit::assets::IconName::ChevronDown)
                    .dropdown_menu(move |menu, _, _| {
                        AlertCondition::ALL.into_iter().fold(menu, |menu, option| {
                            let bridge = bridge.clone();
                            menu.item(
                                PopupMenuItem::new(alert_condition_label(option))
                                    .checked(option == condition)
                                    .on_click(move |_, _, _| {
                                        send(
                                            &bridge,
                                            UiCommand::MutateAlert(AlertMutation::SetCondition {
                                                id,
                                                condition: option,
                                            }),
                                        );
                                    }),
                            )
                        })
                    }),
            );
            if !condition.uses_cost() {
                let input = self.settings_bound_input(
                    &format!("alert-threshold:{id}"),
                    &rule.threshold.to_string(),
                    false,
                    window,
                    cx,
                );
                trigger = trigger.child(Input::new(&input).small().w(px(112.))).child(
                    div().text_sm().text_color(rgb(MUTED)).child(
                        if matches!(
                            condition,
                            AlertCondition::DayPctAbove | AlertCondition::DayPctBelow
                        ) {
                            "% 时提醒"
                        } else {
                            "时提醒"
                        },
                    ),
                );
            } else {
                trigger = trigger.child(
                    div().text_sm().text_color(rgb(MUTED)).child(
                        cost.map(|cost| format!("成本 {cost:.3}"))
                            .unwrap_or_else(|| "未设置成本，暂不触发".into()),
                    ),
                );
            }
            card = card.child(trigger);
            if matches!(
                condition,
                AlertCondition::DayPctAbove | AlertCondition::DayPctBelow
            ) {
                card = card.child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child("下跌用负数，例如低于 -5%"),
                );
            }
            let expanded = self.alert_settings.expanded.contains(&id);
            card = card.child(
                div()
                    .h_flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(if rule.one_shot {
                                "仅提醒一次 · 触发后自动暂停".into()
                            } else {
                                format!("重复提醒 · 间隔 {} 秒", rule.cooldown_secs)
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("alert-more-{id}")))
                            .label(if expanded {
                                "收起设置"
                            } else {
                                "更多设置"
                            })
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.alert_settings.expanded.remove(&id) {
                                    this.alert_settings.expanded.insert(id);
                                }
                                cx.notify();
                            })),
                    ),
            );
            if expanded {
                let bridge = self.bridge.clone();
                let input = self.settings_bound_input(
                    &format!("alert-cooldown:{id}"),
                    &rule.cooldown_secs.to_string(),
                    false,
                    window,
                    cx,
                );
                card = card.child(
                    div()
                        .v_flex()
                        .gap_3()
                        .pt_3()
                        .border_t_1()
                        .border_color(rgb(BORDER))
                        .child(
                            Checkbox::new(SharedString::from(format!("alert-once-{id}")))
                                .label("仅提醒一次，触发后自动暂停")
                                .checked(rule.one_shot)
                                .on_click(move |checked, _, _| {
                                    send(
                                        &bridge,
                                        UiCommand::MutateAlert(AlertMutation::SetOneShot {
                                            id,
                                            one_shot: *checked,
                                        }),
                                    );
                                }),
                        )
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .gap_2()
                                .text_sm()
                                .child("重复提醒间隔")
                                .child(
                                    Input::new(&input)
                                        .small()
                                        .w(px(88.))
                                        .disabled(rule.one_shot),
                                )
                                .child("秒")
                                .child(div().flex_1())
                                .child(
                                    action_button(
                                        SharedString::from(format!("alert-delete-{id}")),
                                        "删除提醒",
                                        &self.bridge,
                                        UiCommand::MutateAlert(AlertMutation::Remove(id)),
                                    )
                                    .ghost(),
                                ),
                        ),
                );
            }
            body = body.child(card);
        }
        let history_open = self.alert_settings.history_open;
        let mut history = div()
            .v_flex()
            .gap_3()
            .p_4()
            .border_1()
            .border_color(rgb(BORDER))
            .rounded_lg()
            .bg(rgb(PANEL))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        Button::new("alert-history")
                            .label(format!(
                                "最近触发 · {} 条",
                                self.snapshot.alert_events.len()
                            ))
                            .icon(if history_open {
                                gpui_kit::assets::IconName::ChevronUp
                            } else {
                                gpui_kit::assets::IconName::ChevronDown
                            })
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.alert_settings.history_open =
                                    !this.alert_settings.history_open;
                                cx.notify();
                            })),
                    )
                    .when(
                        history_open && !self.snapshot.alert_events.is_empty(),
                        |row| {
                            row.child(
                                action_button(
                                    "alert-clear",
                                    "清空记录",
                                    &self.bridge,
                                    UiCommand::ClearAlertEvents,
                                )
                                .ghost(),
                            )
                        },
                    ),
            );
        if history_open {
            history = history.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "仅保留本次运行的最近 {} 条记录",
                mystocks_domain::ALERT_EVENT_LIMIT,
            )));
            if self.snapshot.alert_events.is_empty() {
                history =
                    history.child(div().text_sm().text_color(rgb(MUTED)).child("暂无触发记录"));
            }
            for event in self.snapshot.alert_events.iter().rev() {
                let time = chrono::DateTime::from_timestamp_millis(event.triggered_at_ms)
                    .map(|time| {
                        time.with_timezone(&chrono::Local)
                            .format("%m-%d %H:%M:%S")
                            .to_string()
                    })
                    .unwrap_or_default();
                history = history.child(
                    div()
                        .v_flex()
                        .gap_1()
                        .pt_2()
                        .border_t_1()
                        .border_color(rgb(BORDER))
                        .child(
                            div()
                                .h_flex()
                                .justify_between()
                                .gap_2()
                                .text_sm()
                                .child(format!("{} {}", event.name, event.security.symbol()))
                                .child(div().text_xs().text_color(rgb(MUTED)).child(time)),
                        )
                        .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                            "{} {} · 触发时 {}",
                            alert_condition_label(event.condition),
                            alert_value(event.condition, event.threshold),
                            alert_value(event.condition, event.value),
                        ))),
                );
            }
        }
        body = body.child(history).child(
            Button::new("alert-help")
                .label(if self.alert_settings.help_open {
                    "收起使用说明"
                } else {
                    "提醒如何触发？"
                })
                .small()
                .ghost()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.alert_settings.help_open = !this.alert_settings.help_open;
                    cx.notify();
                })),
        );
        if self.alert_settings.help_open {
            body = body.child(
                div().v_flex().gap_2().text_xs().text_color(rgb(MUTED))
                    .child("数值输入后按回车或移开焦点保存。日涨跌幅可填写负数；成本条件使用自选中已保存的成本。")
                    .child("提醒为静默记录，可在本页或浮窗查看。行情从不满足变为满足时才记录一次，持续满足不会重复记录。")
                    .child("首次报价仅建立基线；修改规则、成本或重新连接后重新建立基线。间隔内触发的提醒不会补发。"),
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
        let search_query = self.search.read(cx).value().trim().to_string();
        let filter = self.watchlist_filter.read(cx).value().to_string();
        let filter = filter.trim().to_lowercase();
        let entries: Vec<_> = entries
            .into_iter()
            .filter(|entry| {
                filter.is_empty()
                    || entry.name.to_lowercase().contains(&filter)
                    || entry.code.to_lowercase().contains(&filter)
                    || mystocks_domain::SecurityId::parse(&entry.code)
                        .ok()
                        .is_some_and(|security| security.symbol().to_lowercase().contains(&filter))
            })
            .collect();
        let body = div()
            .v_flex()
            .gap_3()
            .size_full()
            .min_h_0()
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
                Input::new(&self.watchlist_filter)
                    .accessibility_id(SharedString::from("watchlist-filter"))
                    .cleanable(true),
            );
        let mut content = div().v_flex().gap_2();
        if self.snapshot.settings.search_loading {
            content = content.child("正在搜索证券目录，首次加载可能需要一些时间…");
        } else if let Some(error) = &self.snapshot.settings.search_error {
            content = content.child(
                div()
                    .text_color(rgb(UP))
                    .child(format!("搜索失败：{error}")),
            );
        } else if !search_query.is_empty() && search.is_empty() {
            content = content.child("没有找到匹配的股票，请检查名称或代码后重试。");
        }
        if !search.is_empty() {
            content = content.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("添加会先加入待保存的自选草稿；点击“保存自选”后生效。"),
            );
        }
        for (index, entry) in search.iter().take(30).enumerate() {
            let already_added = original.iter().any(|item| item.code == entry.code);
            let mut added = original.clone();
            if !already_added {
                added.push(entry.clone());
            }
            let symbol = mystocks_domain::SecurityId::parse(&entry.code)
                .map(|security| security.symbol().to_owned())
                .unwrap_or_else(|_| entry.code.clone());
            content = content.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(PANEL))
                    .child(div().flex_1().child(format!("{}  {}", entry.name, symbol)))
                    .child(
                        action_button(
                            ("search-add", index),
                            if already_added { "已添加" } else { "添加" },
                            &self.bridge,
                            UiCommand::MutateWatchlist(WatchMutation::Replace(added)),
                        )
                        .disabled(already_added),
                    ),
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
            let symbol = mystocks_domain::SecurityId::parse(&entry.code)
                .map(|security| security.symbol().to_owned())
                .unwrap_or_else(|_| entry.code.clone());
            content = content.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(div().flex_1().child(format!("{}  {}", entry.name, symbol)))
                    .child(
                        div().w(px(120.)).child(
                            Input::new(&input)
                                .accessibility_id(SharedString::from(format!("watch-cost-{index}")))
                                .small(),
                        ),
                    )
                    .child(div().flex_1())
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
                content = content.child(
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
        body.child(
            scroll_area(
                "settings-watchlist-results",
                "settings-watchlist-scrollbar",
                &self.settings_body_scroll,
                content,
            )
            .flex_1()
            .min_h_0(),
        )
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
        if !groups
            .iter()
            .any(|group| Some(&group.name) == self.selected_settings_group.as_ref())
            && self.pending_settings_group != self.selected_settings_group
        {
            self.selected_settings_group = groups.first().map(|group| group.name.clone());
            self.selected_group_members.clear();
        }
        if self.selected_settings_group.is_none() {
            self.selected_settings_group = groups.first().map(|group| group.name.clone());
        }
        let mut list = div().v_flex().gap_1();
        for group in &groups {
            let name = group.name.clone();
            let selected = self.selected_settings_group.as_deref() == Some(&name);
            list = list.child(
                Button::new(group_control_id("group-select", &name, ""))
                    .label(format!("{}  ·  {}", name, group.codes.len()))
                    .small()
                    .ghost()
                    .w_full()
                    .when(selected, |button| button.primary())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.selected_settings_group = Some(name.clone());
                        this.settings_group_members_scroll
                            .set_offset(Point::default());
                        this.selected_group_members.clear();
                        this.confirm_group_delete = None;
                        this.group_member_search
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        cx.notify();
                    })),
            );
        }
        let sidebar = div()
            .v_flex()
            .gap_2()
            .w(px(170.))
            .flex_shrink_0()
            .min_h_0()
            .pr_3()
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(
                Input::new(&self.new_group)
                    .accessibility_id("new-group-name")
                    .small(),
            )
            .child(
                Button::new("new-group")
                    .label("新建分组")
                    .small()
                    .w_full()
                    .on_click(cx.listener(|this, _, window, cx| {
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
                            name: name.clone(),
                            codes: Vec::new(),
                            is_all: false,
                        });
                        this.save_groups(groups);
                        this.selected_settings_group = Some(name.clone());
                        this.pending_settings_group = Some(name);
                        this.selected_group_members.clear();
                        this.confirm_group_delete = None;
                        this.group_member_search
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        this.new_group
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        cx.notify();
                    })),
            )
            .child(scroll_area(
                "settings-group-list",
                "settings-group-list-scrollbar",
                &self.settings_group_list_scroll,
                list,
            ));
        let mut editor = div().v_flex().gap_2().flex_1().min_w_0().min_h_0();
        if let Some((position, group)) = groups
            .iter()
            .enumerate()
            .find(|(_, group)| Some(&group.name) == self.selected_settings_group.as_ref())
        {
            self.selected_group_members
                .retain(|code| !group.is_all && group.codes.contains(code));
            let mut toolbar = div()
                .id("settings-group-toolbar")
                .h_flex()
                .items_center()
                .flex_wrap()
                .gap_1();
            if group.is_all {
                toolbar = toolbar.child(div().flex_1().child(group.name.clone()));
            } else {
                let input = self.settings_bound_input(
                    &group_rename_key(&group.name),
                    &group.name,
                    false,
                    window,
                    cx,
                );
                let key = group_rename_key(&group.name);
                toolbar = toolbar
                    .child(
                        div().flex_1().min_w(px(100.)).child(
                            Input::new(&input)
                                .accessibility_id(group_control_id("group-name", &group.name, ""))
                                .small(),
                        ),
                    )
                    .child(
                        Button::new("group-rename")
                            .label("重命名")
                            .small()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Err(error) = this.submit_settings_input(&key, cx) {
                                    this.settings_input_error(&key, &error);
                                }
                                cx.notify();
                            })),
                    );
            }
            for (action, label, delta, disabled) in [
                ("group-up", "↑", -1, position == 0),
                ("group-down", "↓", 1, position + 1 == groups.len()),
            ] {
                let name = group.name.clone();
                toolbar = toolbar.child(
                    Button::new(group_control_id(action, &name, ""))
                        .label(label)
                        .small()
                        .disabled(disabled)
                        .on_click(cx.listener(move |this, _, _, _| {
                            let mut groups = this.snapshot.settings.groups.clone();
                            if let Some(index) = groups.iter().position(|group| group.name == name)
                            {
                                let target = index as isize + delta;
                                if target >= 0 && (target as usize) < groups.len() {
                                    groups.swap(index, target as usize);
                                    this.save_groups(groups);
                                }
                            }
                        })),
                );
            }
            if !group.is_all {
                let name = group.name.clone();
                toolbar = toolbar.child(
                    Button::new(group_control_id("group-remove", &name, ""))
                        .label("删除")
                        .small()
                        .ghost()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.confirm_group_delete = Some(name.clone());
                            cx.notify();
                        })),
                );
            }
            editor = editor.child(toolbar);
            if self.confirm_group_delete.as_deref() == Some(group.name.as_str()) && !group.is_all {
                let name = group.name.clone();
                editor = editor.child(
                    div()
                        .v_flex()
                        .gap_2()
                        .p_2()
                        .bg(rgb(PANEL))
                        .child(format!("删除“{name}”？仅删除分组，股票保留在自选中。"))
                        .child(
                            div()
                                .h_flex()
                                .gap_2()
                                .child(
                                    Button::new("group-delete-confirm")
                                        .label("确认删除")
                                        .small()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let mut groups = this.snapshot.settings.groups.clone();
                                            groups
                                                .retain(|group| group.name != name || group.is_all);
                                            this.save_groups(groups);
                                            let key = group_rename_key(&name);
                                            this.inputs.remove(&key);
                                            this.settings_input_baselines.remove(&key);
                                            this.confirm_group_delete = None;
                                            this.selected_group_members.clear();
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("group-delete-cancel")
                                        .label("取消")
                                        .small()
                                        .ghost()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.confirm_group_delete = None;
                                            cx.notify();
                                        })),
                                ),
                        ),
                );
            }
            if group.is_all {
                editor = editor.child(
                    div()
                        .id("settings-group-automatic")
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child("自动汇总自选股票；成员不可添加、移出或排序。"),
                );
            }
            let visible = self.visible_settings_group_codes(cx);
            let visible_selected = visible
                .iter()
                .filter(|code| self.selected_group_members.contains(*code))
                .count();
            let all_selected = !visible.is_empty() && visible_selected == visible.len();
            let name = group.name.clone();
            editor = editor
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&self.group_member_search)
                                    .accessibility_id("group-member-search")
                                    .cleanable(true)
                                    .small(),
                            ),
                        )
                        .child(
                            Button::new("group-add-open")
                                .label("添加股票")
                                .small()
                                .disabled(group.is_all)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_group_add_dialog(&name, window, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            Checkbox::new("group-members-select-visible")
                                .label("全选搜索结果")
                                .checked(all_selected)
                                .disabled(group.is_all || visible.is_empty())
                                .on_click(cx.listener(|this, checked, _, cx| {
                                    if this
                                        .current_settings_group()
                                        .is_some_and(|group| !group.is_all)
                                    {
                                        for code in this.visible_settings_group_codes(cx) {
                                            if *checked {
                                                this.selected_group_members.insert(code);
                                            } else {
                                                this.selected_group_members.remove(&code);
                                            }
                                        }
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(format!(
                                    "{} / {} 项 · 已选 {}",
                                    visible.len(),
                                    group.codes.len(),
                                    self.selected_group_members.len()
                                )),
                        )
                        .child(
                            Button::new("group-members-remove-selected")
                                .label("移出选中")
                                .small()
                                .disabled(group.is_all || self.selected_group_members.is_empty())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(group) =
                                        this.current_settings_group().filter(|group| !group.is_all)
                                    {
                                        let codes: Vec<_> = group
                                            .codes
                                            .iter()
                                            .filter(|code| {
                                                this.selected_group_members.contains(*code)
                                            })
                                            .cloned()
                                            .collect();
                                        if !codes.is_empty() {
                                            this.command(UiCommand::MutateWatchlist(
                                                WatchMutation::SetGroupMembers {
                                                    group: group.name.clone(),
                                                    codes,
                                                    checked: false,
                                                },
                                            ));
                                        }
                                        this.selected_group_members.clear();
                                        cx.notify();
                                    }
                                })),
                        ),
                );
            let mut members = div().v_flex().gap_1();
            for (index, code) in group
                .codes
                .iter()
                .enumerate()
                .filter(|(_, code)| visible.contains(code))
            {
                let label = group_stock_label(&self.snapshot.settings.watchlist, code);
                let name = group.name.clone();
                let member = code.clone();
                let mut row = div()
                    .id(group_control_id("group-ordered-member", &group.name, code))
                    .h_flex()
                    .items_center()
                    .gap_1()
                    .py_1()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(
                        Checkbox::new(group_control_id("group-member-select", &group.name, code))
                            .checked(self.selected_group_members.contains(code))
                            .disabled(group.is_all)
                            .on_click(cx.listener(move |this, checked, _, cx| {
                                if this
                                    .current_settings_group()
                                    .is_some_and(|group| group.name == name && !group.is_all)
                                {
                                    if *checked {
                                        this.selected_group_members.insert(member.clone());
                                    } else {
                                        this.selected_group_members.remove(&member);
                                    }
                                    cx.notify();
                                }
                            })),
                    )
                    .child(div().flex_1().min_w_0().text_sm().child(label));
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
                        )
                        .child(
                            action_button(
                                group_control_id("member-top", &group.name, code),
                                "置顶",
                                &self.bridge,
                                UiCommand::MutateWatchlist(WatchMutation::MoveGroupMember {
                                    group: group.name.clone(),
                                    code: code.clone(),
                                    delta: i32::MIN,
                                }),
                            )
                            .disabled(index == 0),
                        )
                        .child(
                            action_button(
                                group_control_id("member-bottom", &group.name, code),
                                "置底",
                                &self.bridge,
                                UiCommand::MutateWatchlist(WatchMutation::MoveGroupMember {
                                    group: group.name.clone(),
                                    code: code.clone(),
                                    delta: i32::MAX,
                                }),
                            )
                            .disabled(index + 1 == group.codes.len()),
                        )
                        .child(action_button(
                            group_control_id("member-remove", &group.name, code),
                            "移出",
                            &self.bridge,
                            UiCommand::MutateWatchlist(WatchMutation::SetGroupMember {
                                group: group.name.clone(),
                                code: code.clone(),
                                checked: false,
                            }),
                        ));
                }
                members = members.child(row);
            }
            if visible.is_empty() {
                members = members.child(div().p_3().text_color(rgb(MUTED)).child(
                    if group.is_all && group.codes.is_empty() {
                        "当前没有符合显示条件的自选股票。"
                    } else if group.codes.is_empty() {
                        "暂无成员，点击添加股票。"
                    } else {
                        "没有匹配的成员。"
                    },
                ));
            }
            editor = editor.child(scroll_area(
                "settings-group-members",
                "settings-group-members-scrollbar",
                &self.settings_group_members_scroll,
                members,
            ));
        } else {
            editor = editor.child("新建或选择一个分组");
        }
        let pending_name = self.inputs.iter().any(|(key, input)| {
            key.starts_with("group-name:")
                && self.settings_input_baselines.get(key)
                    != Some(&input.read(cx).value().to_string())
        });
        div()
            .v_flex()
            .h_full()
            .min_h_0()
            .gap_3()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .v_flex()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("自选分组"),
                            )
                            .child(
                                div()
                                    .id("groups-save-state")
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(if self.snapshot.settings.dirty || pending_name {
                                        "有待保存修改 · 点击保存分组写入"
                                    } else {
                                        "分组修改后请点击保存分组"
                                    }),
                            ),
                    )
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
                div()
                    .id("settings-groups-layout")
                    .h_flex()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .gap_3()
                    .child(sidebar)
                    .child(editor),
            )
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(BORDER))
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
                                    );
                                }
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("此显示选项自动保存；删除分组或移出成员不会删除自选。"),
                    ),
            )
    }

    fn current_settings_group(&self) -> Option<&GroupView> {
        self.snapshot
            .settings
            .groups
            .iter()
            .find(|group| Some(&group.name) == self.selected_settings_group.as_ref())
    }

    fn visible_settings_group_codes(&self, cx: &App) -> Vec<String> {
        let query = self
            .group_member_search
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        self.current_settings_group()
            .into_iter()
            .flat_map(|group| &group.codes)
            .filter(|code| group_stock_matches(&self.snapshot.settings.watchlist, code, &query))
            .cloned()
            .collect()
    }

    fn open_group_add_dialog(&self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self
            .snapshot
            .settings
            .groups
            .iter()
            .any(|group| group.name == name && !group.is_all)
        {
            return;
        }
        let parent = cx.entity().downgrade();
        let name = name.to_owned();
        let picker = cx.new(|cx| GroupAddDialog::new(parent, name, window, cx));
        let initial_focus = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if initial_focus.replace(false) {
                picker.read(cx).search.focus_handle(cx).focus(window, cx);
            }
            let confirm = picker.clone();
            dialog
                .title("添加股票")
                .w(px(560.))
                .centered()
                .entrance(dialog::DialogEntrance::None)
                .overlay_closable(false)
                .on_ok(move |_, _, cx| confirm.update(cx, |picker, cx| picker.confirm(cx)))
                .child(picker.clone())
        });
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

/// 弹层只维护临时选择；确认时才读取最新快照并发送一条成员批量命令。
struct GroupAddDialog {
    parent: WeakEntity<AppView>,
    group: String,
    search: Entity<InputState>,
    candidates_scroll: ScrollHandle,
    selected: std::collections::BTreeSet<String>,
    _subscriptions: Vec<Subscription>,
    error: Option<String>,
}

impl GroupAddDialog {
    fn new(
        parent: WeakEntity<AppView>,
        group: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索自选代码或名称"));
        let subscription = cx.subscribe(&search, |this: &mut Self, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.candidates_scroll.set_offset(Point::default());
                cx.notify();
            }
        });
        let mut subscriptions = vec![subscription];
        if let Some(parent) = parent.upgrade() {
            subscriptions.push(cx.observe(&parent, |_, _, cx| cx.notify()));
        }
        Self {
            parent,
            group,
            search,
            candidates_scroll: ScrollHandle::new(),
            selected: Default::default(),
            _subscriptions: subscriptions,
            error: None,
        }
    }

    fn confirm(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(parent) = self.parent.upgrade() else {
            return false;
        };
        let parent = parent.read(cx);
        let Some(group) = parent
            .snapshot
            .settings
            .groups
            .iter()
            .find(|group| group.name == self.group && !group.is_all)
        else {
            self.error = Some("分组已变更，请取消后重新打开。".into());
            cx.notify();
            return false;
        };
        // 点击顺序和搜索结果顺序均不影响追加顺序；已在组内的成员再次排除。
        let mut seen = std::collections::BTreeSet::new();
        let codes: Vec<_> = parent
            .snapshot
            .settings
            .watchlist
            .iter()
            .filter(|entry| {
                self.selected.contains(&entry.code) && !group.codes.contains(&entry.code)
            })
            .filter(|entry| seen.insert(entry.code.clone()))
            .map(|entry| entry.code.clone())
            .collect();
        if codes.is_empty() {
            return false;
        }
        match parent
            .bridge
            .send(UiCommand::MutateWatchlist(WatchMutation::SetGroupMembers {
                group: group.name.clone(),
                codes,
                checked: true,
            })) {
            Ok(()) => true,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                false
            }
        }
    }
}

impl Render for GroupAddDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self
            .parent
            .upgrade()
            .map(|parent| parent.read(cx).snapshot.clone());
        let group = snapshot.as_ref().and_then(|snapshot| {
            snapshot
                .settings
                .groups
                .iter()
                .find(|group| group.name == self.group && !group.is_all)
        });
        let watch = snapshot
            .as_ref()
            .map(|snapshot| snapshot.settings.watchlist.as_slice())
            .unwrap_or_default();
        self.selected.retain(|code| {
            group.is_some_and(|group| !group.codes.contains(code))
                && watch.iter().any(|entry| &entry.code == code)
        });
        let query = self.search.read(cx).value().trim().to_lowercase();
        let visible: Vec<_> = watch
            .iter()
            .filter(|entry| stock_matches(entry, &query))
            .collect();
        let eligible: Vec<_> = visible
            .iter()
            .filter(|entry| group.is_some_and(|group| !group.codes.contains(&entry.code)))
            .map(|entry| entry.code.clone())
            .collect();
        let all_selected =
            !eligible.is_empty() && eligible.iter().all(|code| self.selected.contains(code));
        let mut rows = div().v_flex().gap_1();
        for entry in &visible {
            let existing = group.is_some_and(|group| group.codes.contains(&entry.code));
            let code = entry.code.clone();
            rows = rows.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(
                        div().flex_1().child(
                            Checkbox::new(group_control_id("group-add-choice", &self.group, &code))
                                .label(format!(
                                    "{}  {}",
                                    entry.name,
                                    entry.code.rsplit(':').next().unwrap_or(&entry.code)
                                ))
                                .checked(existing || self.selected.contains(&code))
                                .disabled(existing || group.is_none())
                                .on_click(cx.listener(move |this, checked, _, cx| {
                                    if *checked {
                                        this.selected.insert(code.clone());
                                    } else {
                                        this.selected.remove(&code);
                                    }
                                    this.error = None;
                                    cx.notify();
                                })),
                        ),
                    )
                    .when(existing, |row| {
                        row.child(div().text_xs().text_color(rgb(MUTED)).child("已在组内"))
                    }),
            );
        }
        if visible.is_empty() {
            rows = rows.child(
                div()
                    .p_3()
                    .text_color(rgb(MUTED))
                    .child("没有匹配的自选股票。"),
            );
        }
        let height: f32 = window.bounds().size.height.into();
        div()
            .id("group-add-dialog")
            .v_flex()
            .gap_3()
            .h(px((height - 240.).clamp(180., 500.)))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(format!("添加到“{}” · 确认后按自选顺序追加", self.group)),
            )
            .child(
                Input::new(&self.search)
                    .accessibility_id("group-add-search")
                    .cleanable(true)
                    .small(),
            )
            .child(
                Checkbox::new("group-add-select-visible")
                    .label("全选可添加的搜索结果")
                    .checked(all_selected)
                    .disabled(eligible.is_empty())
                    .on_click(cx.listener(move |this, checked, _, cx| {
                        for code in &eligible {
                            if *checked {
                                this.selected.insert(code.clone());
                            } else {
                                this.selected.remove(code);
                            }
                        }
                        cx.notify();
                    })),
            )
            .child(scroll_area(
                "group-add-candidates",
                "group-add-candidates-scrollbar",
                &self.candidates_scroll,
                rows,
            ))
            .when(self.error.is_some(), |body| {
                body.child(
                    div()
                        .text_xs()
                        .text_color(rgb(UP))
                        .child(self.error.clone().unwrap_or_default()),
                )
            })
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("group-add-selected-count")
                            .flex_1()
                            .text_xs()
                            .child(format!("已选 {} 项", self.selected.len())),
                    )
                    .child(
                        Button::new("group-add-cancel")
                            .label("取消")
                            .small()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("group-add-confirm")
                            .label("确认添加")
                            .small()
                            .primary()
                            .disabled(group.is_none() || self.selected.is_empty())
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.confirm(cx) {
                                    window.close_dialog(cx);
                                }
                            })),
                    ),
            )
    }
}

fn stock_matches(entry: &WatchEntry, query: &str) -> bool {
    query.is_empty()
        || entry.code.to_lowercase().contains(query)
        || entry.name.to_lowercase().contains(query)
}

fn group_stock_matches(watch: &[WatchEntry], code: &str, query: &str) -> bool {
    query.is_empty()
        || code.to_lowercase().contains(query)
        || watch
            .iter()
            .find(|entry| entry.code == code)
            .is_some_and(|entry| stock_matches(entry, query))
}

fn group_stock_label(watch: &[WatchEntry], code: &str) -> String {
    watch
        .iter()
        .find(|entry| entry.code == code)
        .map(|entry| {
            format!(
                "{}  {}",
                entry.name,
                code.rsplit(':').next().unwrap_or(code)
            )
        })
        .unwrap_or_else(|| code.into())
}

fn alert_input_command(
    key: &str,
    text: &str,
    rules: &[mystocks_domain::AlertRule],
) -> Result<Option<UiCommand>, String> {
    let (kind, raw_id) = match key.split_once(':') {
        Some((kind @ ("alert-threshold" | "alert-cooldown"), id)) => (kind, id),
        _ => return Ok(None),
    };
    let id = raw_id.parse::<u64>().map_err(|_| "提醒 ID 无效")?;
    let Some(rule) = rules.iter().find(|r| r.id == id) else {
        return Ok(None);
    };
    let mutation = if kind == "alert-threshold" {
        let threshold = text
            .trim()
            .parse::<f64>()
            .map_err(|_| "提醒阈值需要有效数字")?;
        let mut candidate = rule.clone();
        candidate.threshold = threshold;
        candidate.validate()?;
        AlertMutation::SetThreshold { id, threshold }
    } else {
        let seconds = text
            .trim()
            .parse::<u64>()
            .map_err(|_| "冷却时间需要非负整数秒")?;
        if seconds > mystocks_domain::ALERT_MAX_COOLDOWN_SECS {
            return Err("冷却时间范围为 0–86400 秒".into());
        }
        AlertMutation::SetCooldown { id, seconds }
    };
    Ok(Some(UiCommand::MutateAlert(mutation)))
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
