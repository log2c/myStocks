//! 设置表单的声明式描述，供不同 UI 复用相同字段、校验和保存流程。

use crate::ui::{FieldKind, SettingField, SettingsSection};
use mystocks_domain::{Config, QuoteColumn};
use serde_json::{Value, json};

#[cfg(test)]
pub(crate) fn sections(config: &Config) -> Vec<SettingsSection> {
    sections_with_network_interfaces(config, &[], None)
}

pub(crate) fn sections_with_network_interfaces(
    config: &Config,
    interfaces: &[crate::ports::NetworkInterfaceChoice],
    interface_error: Option<&str>,
) -> Vec<SettingsSection> {
    let value = serde_json::to_value(config).unwrap_or_default();
    let english = crate::presentation::resolved_language(&config.appearance.language) == "en_US";
    let definitions: &[(&str, &str)] = &[
        ("refresh", "刷新与交易时段"),
        ("network", "网络与代理"),
        ("tdx", "通达信节点"),
        ("style", "样式"),
        ("chart", "分时与 K 线"),
        ("watch", "自选与分组行为"),
        ("sync", "GitHub Gist 同步"),
        ("update", "更新"),
        ("log", "日志"),
    ];
    definitions
        .iter()
        .map(|(id, title)| {
            let source_id = if *id == "style" { "appearance" } else { id };
            let style_section = *id == "style";
            let mut fields: Vec<SettingField> = value
                .get(source_id)
                .and_then(Value::as_object)
                .map(|object| {
                    object
                        .iter()
                        .filter(|(leaf, _)| {
                            leaf.as_str() != "terminal_column_widths"
                                && !is_hidden_field(leaf)
                                && is_terminal_field(leaf) == style_section
                                && (source_id != "chart" || !is_style_chart_field(leaf))
                        })
                        .map(|(leaf, stored_current)| {
                            let current = if leaf == "terminal_disguise_choice" {
                                json!(config.appearance.effective_terminal_disguise_choice())
                            } else {
                                stored_current.clone()
                            };
                            let key = format!("{source_id}.{leaf}");
                            let choices = if leaf == "network_interface" {
                                Some(network_interface_choices(config, interfaces))
                            } else {
                                choices(leaf).map(|options| {
                                    options
                                        .into_iter()
                                        .map(|(value, label)| {
                                            let label = if english {
                                                english_choice(leaf, &value, &label)
                                            } else {
                                                label
                                            };
                                            (value, label)
                                        })
                                        .collect()
                                })
                            };
                            let kind = if leaf.ends_with("color") {
                                FieldKind::Color
                            } else if current.is_boolean() {
                                FieldKind::Bool
                            } else if leaf.ends_with("password")
                                || leaf == "token"
                                || leaf == "gist_token"
                            {
                                FieldKind::Secret
                            } else if let Some(options) = choices {
                                FieldKind::Choice { options }
                            } else if leaf == "terminal_visible_columns"
                                || leaf == "terminal_tone_columns"
                                || leaf == "terminal_column_order"
                            {
                                FieldKind::MultiChoice {
                                    options: QuoteColumn::ALL
                                        .map(|column| {
                                            let value = column.id().to_string();
                                            let label = column_label(column, english);
                                            (value, label.to_owned())
                                        })
                                        .to_vec(),
                                }
                            } else if leaf == "daily_kline_ma_periods" {
                                FieldKind::MultiChoice {
                                    options: [5, 10, 20, 30, 60, 120, 250]
                                        .map(|n| (n.to_string(), format!("MA{n}")))
                                        .to_vec(),
                                }
                            } else if current.is_number() {
                                let (min, max, step) = bounds(leaf);
                                FieldKind::Number { min, max, step }
                            } else {
                                FieldKind::Text
                            };
                            let network_selected =
                                !config.network.network_interface.trim().is_empty();
                            let enabled = !(leaf == "proxy_type" && network_selected)
                                && !matches!(
                                    leaf.as_str(),
                                    "quote_source" | "user_id" | "token" | "remember_token"
                                );
                            SettingField {
                                key,
                                label: if english {
                                    english_label(leaf)
                                } else {
                                    label(leaf).to_owned()
                                },
                                help: if leaf == "network_interface" {
                                    let base = if english {
                                        english_help(leaf)
                                    } else {
                                        help(leaf)
                                    };
                                    interface_error
                                        .map(|error| {
                                            format!("{base} Interface enumeration failed: {error}")
                                        })
                                        .unwrap_or_else(|| base.to_owned())
                                } else if english {
                                    english_help(leaf).to_owned()
                                } else {
                                    help(leaf).to_owned()
                                },
                                value: current.clone(),
                                kind,
                                enabled,
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
            if style_section {
                let widths = &config.appearance.terminal_column_widths;
                for column in QuoteColumn::ALL {
                    let id = column.id();
                    let width = widths
                        .get(&id)
                        .copied()
                        .unwrap_or_else(|| default_terminal_width(column));
                    fields.push(SettingField {
                        key: format!("appearance.terminal_width_{id}"),
                        label: if english {
                            format!("{} column width", column_label(column, true))
                        } else {
                            format!("{}列宽", column_label(column, false))
                        },
                        help: if english {
                            "4–60 characters; default shown when unset."
                        } else {
                            "范围 4–60 字符；未单独设置时采用推荐宽度。"
                        }
                        .into(),
                        value: json!(width),
                        kind: FieldKind::Number {
                            min: 4.0,
                            max: 60.0,
                            step: 1.0,
                        },
                        enabled: true,
                    });
                }
            }
            if style_section && let Some(object) = value.get("chart").and_then(Value::as_object) {
                for (leaf, current) in object {
                    if !is_style_chart_field(leaf) {
                        continue;
                    }
                    let kind = if leaf.ends_with("color") {
                        FieldKind::Color
                    } else if current.is_boolean() {
                        FieldKind::Bool
                    } else if let Some(options) = choices(leaf) {
                        FieldKind::Choice {
                            options: options
                                .into_iter()
                                .map(|(value, label)| {
                                    let label = if english {
                                        english_choice(leaf, &value, &label)
                                    } else {
                                        label
                                    };
                                    (value, label)
                                })
                                .collect(),
                        }
                    } else if leaf == "daily_kline_ma_periods" {
                        FieldKind::MultiChoice {
                            options: [5, 10, 20, 30, 60, 120, 250]
                                .map(|n| (n.to_string(), format!("MA{n}")))
                                .to_vec(),
                        }
                    } else if current.is_number() {
                        let (min, max, step) = bounds(leaf);
                        FieldKind::Number { min, max, step }
                    } else {
                        FieldKind::Text
                    };
                    fields.push(SettingField {
                        key: format!("chart.{leaf}"),
                        label: if english {
                            english_label(leaf)
                        } else {
                            label(leaf).to_owned()
                        },
                        help: if english {
                            english_help(leaf).to_owned()
                        } else {
                            help(leaf).to_owned()
                        },
                        value: current.clone(),
                        kind,
                        enabled: true,
                    });
                }
            }
            SettingsSection {
                id: id.to_string(),
                title: if english {
                    english_section(id).to_owned()
                } else {
                    title.to_string()
                },
                fields,
            }
        })
        .collect()
}

pub(crate) fn set_value(config: &mut Config, key: &str, mut value: Value) -> Result<(), String> {
    if let Some(raw_id) = key.strip_prefix("appearance.terminal_width_") {
        let id = raw_id.parse::<i32>().map_err(|_| "终端列 ID 无效")?;
        if QuoteColumn::from_id(id).is_none() {
            return Err("终端列 ID 无效".into());
        }
        let width = value
            .as_i64()
            .or_else(|| value.as_str()?.parse::<i64>().ok())
            .ok_or("列宽必须是整数")?;
        if !(4..=60).contains(&width) {
            return Err("列宽范围为 4–60".into());
        }
        config
            .appearance
            .terminal_column_widths
            .insert(id, width as i32);
        config.normalize();
        return Ok(());
    }
    let (group, field) = key.split_once('.').ok_or("设置键格式无效")?;
    let mut document = serde_json::to_value(&*config).map_err(|e| e.to_string())?;
    let target = document
        .get_mut(group)
        .and_then(Value::as_object_mut)
        .and_then(|g| g.get_mut(field))
        .ok_or_else(|| format!("未识别设置：{key}"))?;
    if target.is_array() && value.is_string() {
        let text = value.as_str().unwrap_or_default();
        value = serde_json::from_str(text).unwrap_or_else(|_| {
            Value::Array(
                text.lines()
                    .flat_map(|line| line.split(','))
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(|line| Value::String(line.into()))
                    .collect(),
            )
        });
    } else if target.is_object() && value.is_string() {
        let text = value.as_str().unwrap_or_default();
        value = if field.ends_with("color") {
            parse_color(text)?
        } else {
            serde_json::from_str(text).map_err(|e| format!("需要有效 JSON：{e}"))?
        };
    } else if target.is_number() && value.is_string() {
        let text = value.as_str().unwrap_or_default();
        value = if target.is_i64() || target.is_u64() {
            json!(text.parse::<i64>().map_err(|_| "需要整数")?)
        } else {
            json!(text.parse::<f64>().map_err(|_| "需要数字")?)
        };
    }
    *target = value;
    let mut candidate: Config = serde_json::from_value(document).map_err(|e| e.to_string())?;
    candidate.normalize();
    *config = candidate;
    Ok(())
}

fn network_interface_choices(
    config: &Config,
    interfaces: &[crate::ports::NetworkInterfaceChoice],
) -> Vec<(String, String)> {
    let english = crate::presentation::resolved_language(&config.appearance.language) == "en_US";
    let mut choices = vec![(
        String::new(),
        if english {
            "System default"
        } else {
            "系统默认"
        }
        .into(),
    )];
    let mut seen = std::collections::BTreeSet::from([String::new()]);
    for interface in interfaces {
        if !interface.value.trim().is_empty() && seen.insert(interface.value.clone()) {
            choices.push((interface.value.clone(), interface.label.clone()));
        }
    }
    let selected = config.network.network_interface.trim();
    if !selected.is_empty() && seen.insert(selected.to_owned()) {
        choices.push((
            selected.into(),
            if crate::presentation::resolved_language(&config.appearance.language) == "en_US" {
                format!("{selected} (currently unavailable)")
            } else {
                format!("{selected}（当前不可用）")
            },
        ));
    }
    choices
}

fn parse_color(text: &str) -> Result<Value, String> {
    let raw = text.trim().trim_start_matches('#');
    if !matches!(raw.len(), 6 | 8) {
        return Err("颜色格式为 #RRGGBB 或 #RRGGBBAA".into());
    }
    let number = u32::from_str_radix(raw, 16).map_err(|_| "颜色包含非十六进制字符")?;
    let rgba = if raw.len() == 6 {
        (number << 8) | 255
    } else {
        number
    };
    Ok(json!({"r":(rgba>>24) as u8,"g":(rgba>>16) as u8,"b":(rgba>>8) as u8,"a":rgba as u8}))
}

fn default_terminal_width(column: QuoteColumn) -> i32 {
    match column {
        QuoteColumn::Code => 10,
        QuoteColumn::Name => 16,
        QuoteColumn::Price => 12,
        QuoteColumn::Pct => 12,
        QuoteColumn::Change => 10,
        QuoteColumn::Indicator => 10,
        QuoteColumn::Cost => 10,
        QuoteColumn::CostPct | QuoteColumn::BreakevenGain => 12,
        QuoteColumn::RiseSpeed => 10,
    }
}

fn is_style_chart_field(field: &str) -> bool {
    matches!(
        field,
        "daily_kline_days"
            | "daily_kline_ma_periods"
            | "timeline_chart_fixed_range_enabled"
            | "timeline_chart_candle_style"
            | "timeline_chart_adjustment"
            | "timeline_chart_bg_color"
            | "timeline_chart_grid_color"
            | "timeline_chart_price_line_color"
            | "timeline_chart_avg_line_color"
            | "timeline_chart_price_line_width"
            | "timeline_chart_avg_line_width"
            | "timeline_chart_text_color"
            | "timeline_chart_up_color"
            | "timeline_chart_down_color"
    )
}

fn is_terminal_field(field: &str) -> bool {
    matches!(
        field,
        "language"
            | "simple_mode_enabled"
            | "text_color"
            | "up_color"
            | "down_color"
            | "flat_color"
            | "terminal_visible_columns"
            | "terminal_column_order"
            | "terminal_column_widths"
            | "terminal_tone_columns"
            | "terminal_show_header"
            | "terminal_show_borders"
            | "terminal_show_grid"
            | "terminal_bold"
            | "terminal_color_enabled"
            | "terminal_disguise_choice"
            | "terminal_page_shortcut_modifier"
            | "terminal_theme"
    )
}

fn is_hidden_field(field: &str) -> bool {
    matches!(
        field,
        "user_id"
            | "terminal_disguise_enabled"
            | "terminal_disguise_mode"
            | "token"
            | "remember_token"
            | "hotkey"
            | "market_breadth_hotkey"
            | "hover_reading_enabled"
            | "hover_reading_delay_secs"
            | "hover_reading_ui_mode"
            | "hover_reading_transparent_background_enabled"
            | "mouse_passthrough_enabled"
            | "mouse_passthrough_activation_key"
            | "global_right_click_close"
            | "floating_window_double_click_stock_detail"
            | "group_switch_hotkey_prefix"
            | "privacy_hotkey"
            | "peek_hotkey"
            | "hot_rank_enabled"
            | "hot_rank_flip_secs"
            | "opacity"
            | "startup_show_floating_window"
            | "blink_reminder_enabled"
            | "tray_tooltip_enabled"
            | "floating_window_always_on_top"
            | "transparent_background_enabled"
            | "transparent_background_opacity"
            | "floating_window_font_family"
            | "floating_window_font_size"
            | "floating_window_font_bold"
            | "show_header"
            | "show_grid"
            | "grid_color"
            | "bg_color"
            | "cost_line_color"
            | "visible_columns"
            | "column_order"
            | "column_max_widths"
            | "column_widths"
            | "floating_window_padding_px"
            | "tray_icon_path"
            | "window_rect"
            | "market_breadth_window_rect"
            | "chart_window_rect"
            | "window_rect_display"
            | "market_breadth_window_rect_display"
            | "chart_window_rect_display"
    )
}

fn column_label(column: QuoteColumn, english: bool) -> &'static str {
    match (column, english) {
        (QuoteColumn::Code, false) => "代码",
        (QuoteColumn::Name, false) => "股票名称",
        (QuoteColumn::Price, false) => "价格",
        (QuoteColumn::Pct, false) => "涨跌幅",
        (QuoteColumn::Change, false) => "涨跌额",
        (QuoteColumn::Indicator, false) => "指标",
        (QuoteColumn::Cost, false) => "成本",
        (QuoteColumn::CostPct, false) => "成本收益",
        (QuoteColumn::BreakevenGain, false) => "回本涨幅",
        (QuoteColumn::RiseSpeed, false) => "涨速",
        (QuoteColumn::Code, true) => "Code",
        (QuoteColumn::Name, true) => "Stock name",
        (QuoteColumn::Price, true) => "Price",
        (QuoteColumn::Pct, true) => "Change %",
        (QuoteColumn::Change, true) => "Change",
        (QuoteColumn::Indicator, true) => "Signal",
        (QuoteColumn::Cost, true) => "Cost",
        (QuoteColumn::CostPct, true) => "Return %",
        (QuoteColumn::BreakevenGain, true) => "Breakeven %",
        (QuoteColumn::RiseSpeed, true) => "Speed %",
    }
}

fn choices(field: &str) -> Option<Vec<(String, String)>> {
    let options: &[(&str, &str)] = match field {
        "language" => &[
            ("auto", "跟随系统"),
            ("zh_CN", "简体中文"),
            ("en_US", "English"),
        ],
        "user_agent_mode" => &[("random", "每次启动随机选择"), ("custom", "自定义")],
        "proxy_type" => &[
            ("none", "不使用代理"),
            ("http", "HTTP CONNECT"),
            ("socks5", "SOCKS5"),
        ],
        "hover_reading_ui_mode" => &[("dark", "深色"), ("light", "浅色")],
        "mouse_passthrough_activation_key" => &[
            ("ctrl", "Ctrl"),
            ("shift", "Shift"),
            ("alt", "Alt"),
            ("command", "Command (macOS)"),
        ],
        "timeline_chart_candle_style" => &[("hollow", "上涨空心"), ("solid", "全部实心")],
        "timeline_chart_adjustment" => &[
            ("forward", "前复权"),
            ("none", "除权"),
            ("backward", "后复权"),
        ],
        "terminal_disguise_choice" => &[
            ("off", "关闭"),
            ("blank", "空白"),
            ("processes", "top/ps"),
            ("simple", "简洁模式"),
        ],
        "terminal_page_shortcut_modifier" => &[
            ("alt", "Alt"),
            ("ctrl_alt", "Ctrl+Alt"),
            ("function_keys", "功能键"),
        ],
        "terminal_theme" => &[
            ("auto", "自动"),
            ("light", "浅色"),
            ("dark", "深色"),
            ("custom", "自定义"),
        ],
        "hot_sector_sort_field" | "hot_concept_sort_field" => {
            &[("mainnetinflow", "主力净流入"), ("pct", "涨跌幅")]
        }
        "hot_sector_sort_order" | "hot_concept_sort_order" => {
            &[("desc", "从高到低"), ("asc", "从低到高")]
        }
        "level" => &[
            ("debug", "调试"),
            ("info", "信息"),
            ("warn", "警告"),
            ("error", "错误"),
        ],
        _ => return None,
    };
    Some(
        options
            .iter()
            .map(|(value, label)| (value.to_string(), label.to_string()))
            .collect(),
    )
}

fn bounds(field: &str) -> (f64, f64, f64) {
    match field {
        "poll_ms" => (500., 60_000., 100.),
        "quote_snapshot_secs" | "daily_kline_refresh_secs" => (1., 300., 1.),
        "timeline_chart_refresh_secs" => (1., 3600., 1.),
        "market_breadth_refresh_secs" => (10., 3600., 1.),
        "daily_kline_days" => (1., 800., 1.),
        "timeline_chart_hover_delay_ms" => (0., 10000., 100.),
        "opacity" => (0.2, 1., 0.05),
        "transparent_background_opacity" => (0., 100., 1.),
        "floating_window_font_size" => (0., 72., 1.),
        "floating_window_padding_px" => (0., 120., 1.),
        "proxy_port" => (0., 65535., 1.),
        "hover_reading_delay_secs" => (0., 60., 0.1),
        "hot_rank_flip_secs" => (0.5, 60., 0.1),
        "hot_sector_count" | "hot_concept_count" => (1., 30., 1.),
        "timeline_chart_price_line_width" | "timeline_chart_avg_line_width" => (0.5, 4., 0.1),
        _ => (0., 1_000_000., 1.),
    }
}

fn help(field: &str) -> &'static str {
    match field {
        "network_interface" => "留空由系统路由；选择网卡会自动关闭代理。失效网卡会报告错误。",
        "proxy_type" => "HTTP 和 SOCKS5 代理适用于行情 TCP 与 HTTP 请求。",
        "user_agent_mode" => "随机模式每次启动选定一次，本次运行保持一致。",
        "daily_kline_days" => "默认可见根数。图表仍加载 1049 根历史，支持拖动与缩放。",
        "daily_kline_ma_periods" => "可以全部取消；不足周期的历史不会生成虚假均线。",
        "timeline_chart_price_line_width" | "timeline_chart_avg_line_width" => {
            "0.5–4 像素；默认价格线 1.0、均价线 0.8。"
        }
        "timeline_chart_adjustment" => "前复权、除权、后复权对全部股票生效，并在重启后保持。",
        "main_server_pool" | "ex_server_pool" => {
            "每行一个 host:port，或输入 JSON 数组。最多 64 个节点。"
        }
        "auto_check_updates" => "启动后自动检查更新；发现新版本会下载、安装并重启应用。",
        "visible_columns" => "JSON 对象的键为稳定列 ID 0–9，值为是否显示。",
        "terminal_visible_columns" => "选择终端行情表中显示的列；默认显示股票名称、价格、涨跌幅。",
        "terminal_column_order" => "勾选终端列及其顺序；取消后重新勾选会移到末尾。",
        "terminal_column_widths" => "终端列宽 JSON；缺省宽度按内容适配。",
        "terminal_tone_columns" => "选择按涨跌颜色显示的列；未选择的列使用终端默认文字色。",
        "terminal_disguise_choice" => {
            "首页伪装样式。关闭显示正常行情；按住空格临时显示真实页面，松开恢复伪装。"
        }
        "terminal_page_shortcut_modifier" => "设置页面切换快捷键使用的修饰键。",
        "terminal_theme" => "终端界面主题；自定义使用终端当前颜色设置。",
        "column_order" => "按稳定列 ID 输入 JSON 数组，调整悬浮窗列顺序。",
        "column_max_widths" => "JSON 对象的键为列 ID，值 0 表示内容自适应。",
        "window_rect" | "market_breadth_window_rect" | "chart_window_rect" => {
            "逻辑坐标 JSON：x、y、width、height。"
        }
        "token" | "remember_token" | "user_id" => {
            "当前服务不提供登录能力，这些字段仅保留历史兼容。"
        }
        "gist_token" => "仅用于访问指定 Gist；同步内容仅为 data.yaml。",
        "group_switch_hotkey_prefix" => "例如 Ctrl+Shift；加 F1–F10 按视觉顺序切换分组。",
        "privacy_hotkey" => {
            "全局隐藏或恢复所有窗口；留空可禁用。Windows/macOS 默认为 Ctrl+Shift+H。"
        }
        "peek_hotkey" => {
            "全局隐藏时按住查看，松开后立即重新隐藏。Windows/macOS 默认为 Ctrl+Shift+Space。留空可禁用。"
        }
        "global_right_click_close" => "同一窗口按下与松开才关闭，拖动不关闭；穿透时主窗不响应。",
        "debug_ignore_trading_time" => "调试时允许在非交易时间持续请求行情。",
        _ => "",
    }
}

fn label(field: &str) -> &str {
    match field {
        "poll_ms" => "行情轮询间隔（毫秒）",
        "quote_snapshot_secs" => "完整快照间隔（秒）",
        "timeline_chart_refresh_secs" => "分时刷新（秒）",
        "daily_kline_refresh_secs" => "K 线刷新（秒）",
        "market_breadth_refresh_secs" => "大盘刷新（秒）",
        "hot_rank_poll_secs" => "榜单刷新（秒）",
        "debug_ignore_trading_time" => "忽略交易时间",
        "user_agent_mode" => "User-Agent 模式",
        "user_agent" => "自定义 User-Agent",
        "network_interface" => "绑定网卡",
        "proxy_type" => "代理类型",
        "proxy_host" => "代理地址",
        "proxy_port" => "代理端口",
        "proxy_user" => "代理用户名",
        "proxy_password" => "代理密码",
        "quote_source" => "行情源",
        "user_id" => "用户 ID（预留）",
        "token" => "会话令牌（预留）",
        "remember_token" => "记住令牌",
        "main_auto_select" => "主行情自动选站",
        "ex_auto_select" => "扩展行情自动选站",
        "main_server" => "主行情固定节点",
        "ex_server" => "扩展行情固定节点",
        "main_server_pool" => "主行情节点池",
        "ex_server_pool" => "扩展行情节点池",
        "opacity" => "窗口透明度",
        "startup_show_floating_window" => "启动显示悬浮窗",
        "language" => "语言",
        "blink_reminder_enabled" => "价格变动闪烁",
        "tray_tooltip_enabled" => "托盘行情提示",
        "transparent_background_enabled" => "透明背景",
        "transparent_background_opacity" => "背景透明度",
        "floating_window_font_family" => "悬浮窗字体",
        "floating_window_font_size" => "字体大小（0 为默认）",
        "floating_window_font_bold" => "粗体",
        "show_header" => "显示表头",
        "show_grid" => "显示行网格",
        "grid_color" => "网格颜色",
        "bg_color" => "背景颜色",
        "visible_columns" => "显示列",
        "column_order" => "列顺序",
        "column_max_widths" => "列最大宽度",
        "column_widths" => "保存的列宽",
        "text_color" => "终端文字颜色",
        "up_color" => "上涨颜色",
        "down_color" => "下跌颜色",
        "flat_color" => "平盘颜色",
        "simple_mode_enabled" => "简洁显示模式",
        "terminal_visible_columns" => "终端显示列",
        "terminal_column_order" => "终端列顺序",
        "terminal_column_widths" => "终端列宽（JSON）",
        "terminal_tone_columns" => "终端涨跌颜色列",
        "terminal_show_header" => "显示表头",
        "terminal_show_borders" => "显示边框",
        "terminal_show_grid" => "显示网格",
        "terminal_bold" => "粗体文字",
        "terminal_color_enabled" => "启用终端颜色",
        "terminal_disguise_choice" => "摸鱼伪装 / 简洁模式",
        "terminal_page_shortcut_modifier" => "页面快捷键修饰键",
        "terminal_theme" => "终端主题",
        "market_breadth_hotkey" => "大盘全局快捷键",
        "hover_reading_enabled" => "悬停阅读增强",
        "hover_reading_delay_secs" => "阅读增强等待（秒）",
        "hover_reading_ui_mode" => "阅读主题",
        "hover_reading_transparent_background_enabled" => "阅读背景透明",
        "mouse_passthrough_enabled" => "鼠标穿透",
        "mouse_passthrough_activation_key" => "临时交互按键",
        "global_right_click_close" => "右键关闭窗口",
        "floating_window_double_click_stock_detail" => "双击打开股票详情",
        "group_switch_hotkey_prefix" => "分组快捷键前缀",
        "privacy_hotkey" => "一键隐藏/恢复快捷键",
        "peek_hotkey" => "按住临时查看快捷键",
        "timeline_chart_enabled" => "启用图表",
        "timeline_chart_hover_delay_ms" => "悬停图表等待（毫秒）",
        "daily_kline_days" => "默认 K 线显示根数",
        "daily_kline_ma_periods" => "均线周期",
        "market_breadth_enabled" => "启用大盘行情",
        "timeline_chart_fixed_range_enabled" => "分时固定涨跌范围",
        "timeline_chart_candle_style" => "蜡烛实体样式",
        "timeline_chart_adjustment" => "K 线复权",
        "timeline_chart_bg_color" => "图表背景",
        "timeline_chart_grid_color" => "图表网格",
        "timeline_chart_price_line_color" => "分时价格线",
        "timeline_chart_avg_line_color" => "均价线",
        "timeline_chart_price_line_width" => "分时价格线宽",
        "timeline_chart_avg_line_width" => "均价线宽",
        "timeline_chart_text_color" => "图表文字",
        "timeline_chart_up_color" => "图表上涨色",
        "timeline_chart_down_color" => "图表下跌色",
        "group_all_position" => "“所有”分组位置",
        "all_group_show_ungrouped_only" => "“所有”仅显示未分组股票",
        "hot_rank_enabled" => "浮窗热点行（历史设置）",
        "hot_rank_flip_secs" => "热点翻页间隔",
        "hot_sector_visible" => "行业热点可见",
        "hot_sector_count" => "行业数量",
        "hot_sector_sort_field" => "行业排序依据",
        "hot_sector_sort_order" => "行业排序方向",
        "hot_concept_visible" => "概念热点可见",
        "hot_concept_count" => "概念数量",
        "hot_concept_sort_field" => "概念排序依据",
        "hot_concept_sort_order" => "概念排序方向",
        "gist_token" => "GitHub Token",
        "gist_id" => "Gist ID",
        "gist_last_sync_time" => "上次同步时间",
        "gist_remote_updated_at" => "远端版本时间",
        "accept_beta_updates" => "接收测试版更新",
        "auto_check_updates" => "自动检查并安装更新",
        "enabled" => "启用日志",
        "level" => "日志级别",
        _ => field,
    }
}

fn english_section(id: &str) -> &str {
    match id {
        "refresh" => "Refresh and trading hours",
        "network" => "Network and proxy",
        "tdx" => "TDX servers",
        "style" => "Style",
        "chart" => "Timeline and candles",
        "interaction" => "Interaction and shortcuts",
        "watch" => "Watchlist and groups",
        "sync" => "GitHub Gist sync",
        "update" => "Updates",
        "log" => "Logging",
        _ => id,
    }
}
fn english_label(field: &str) -> String {
    match field {
        "poll_ms" => "Quote polling interval (ms)".into(),
        "quote_snapshot_secs" => "Full snapshot interval (seconds)".into(),
        "daily_kline_ma_periods" => "Moving average periods".into(),
        "daily_kline_days" => "Visible candle count".into(),
        "terminal_visible_columns" => "Terminal visible columns".into(),
        "terminal_column_order" => "Terminal column order".into(),
        "terminal_column_widths" => "Terminal column widths (JSON)".into(),
        "terminal_tone_columns" => "Columns using change colors".into(),
        "terminal_show_header" => "Show header".into(),
        "terminal_show_borders" => "Show borders".into(),
        "terminal_show_grid" => "Show grid".into(),
        "terminal_bold" => "Bold text".into(),
        "terminal_color_enabled" => "Enable terminal colors".into(),
        "terminal_disguise_choice" => "Disguise / simple mode".into(),
        "terminal_page_shortcut_modifier" => "Page shortcut modifier".into(),
        "terminal_theme" => "Terminal theme".into(),
        "timeline_chart_adjustment" => "K-line adjustment".into(),
        "timeline_chart_price_line_width" => "Timeline price line width (px)".into(),
        "timeline_chart_avg_line_width" => "Average line width (px)".into(),
        "global_right_click_close" => "Close windows with right click".into(),
        "all_group_show_ungrouped_only" => "All group shows ungrouped stocks only".into(),
        "gist_token" => "GitHub token".into(),
        "gist_id" => "Gist ID".into(),
        "user_agent" => "Custom User-Agent".into(),
        "auto_check_updates" => "Check, install and restart automatically".into(),
        _ => {
            let text = field.replace('_', " ");
            let mut chars = text.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().collect::<String>() + chars.as_str())
                .unwrap_or_default()
        }
    }
}
fn english_help(field: &str) -> &'static str {
    match field {
        "terminal_disguise_choice" => {
            "Home page disguise. Off shows quotes; hold Space to peek and release to restore."
        }
        "terminal_page_shortcut_modifier" => "Choose the modifier for page switching shortcuts.",
        "terminal_theme" => "Terminal theme; Custom uses the configured terminal colors.",
        "network_interface" => {
            "Leave empty for system routing. A selected interface disables the remote proxy."
        }
        "user_agent_mode" => "Select one preset at startup and reuse it for the whole session.",
        "auto_check_updates" => {
            "When a newer release is found, download it, install it and restart automatically."
        }
        "daily_kline_days" => "The chart loads 1049 history bars for panning and moving averages.",
        "daily_kline_ma_periods" => {
            "All periods can be disabled. Incomplete periods remain unavailable."
        }
        "timeline_chart_price_line_width" | "timeline_chart_avg_line_width" => {
            "0.5–4 px. Defaults: 1.0 for price, 0.8 for the average line."
        }
        "main_server_pool" | "ex_server_pool" => {
            "One host:port per line, or a JSON array. Up to 64 servers."
        }
        "gist_token" => {
            "Only data.yaml is synced. Manual actions use the credentials currently entered here."
        }
        "window_rect" | "market_breadth_window_rect" | "chart_window_rect" => {
            "Logical coordinates as JSON: x, y, width, height."
        }
        _ => "",
    }
}
fn english_choice(field: &str, value: &str, fallback: &str) -> String {
    match (field, value) {
        ("language", "auto") => "System default",
        ("language", "zh_CN") => "Simplified Chinese",
        ("language", "en_US") => "English",
        ("user_agent_mode", "random") => "One random preset per startup",
        ("user_agent_mode", "custom") => "Custom",
        ("proxy_type", "none") => "No proxy",
        ("hover_reading_ui_mode", "dark") => "Dark",
        ("hover_reading_ui_mode", "light") => "Light",
        ("timeline_chart_candle_style", "hollow") => "Hollow rising candles",
        ("timeline_chart_candle_style", "solid") => "Solid candles",
        ("timeline_chart_adjustment", "forward") => "Forward adjusted",
        ("timeline_chart_adjustment", "none") => "Ex-rights",
        ("timeline_chart_adjustment", "backward") => "Backward adjusted",
        ("terminal_disguise_choice", "off") => "Off",
        ("terminal_disguise_choice", "blank") => "Blank",
        ("terminal_disguise_choice", "processes") => "top/ps",
        ("terminal_disguise_choice", "simple") => "Simple mode",
        ("terminal_page_shortcut_modifier", "alt") => "Alt",
        ("terminal_page_shortcut_modifier", "ctrl_alt") => "Ctrl+Alt",
        ("terminal_page_shortcut_modifier", "function_keys") => "Function keys",
        ("terminal_theme", "auto") => "Automatic",
        ("terminal_theme", "light") => "Light",
        ("terminal_theme", "dark") => "Dark",
        ("terminal_theme", "custom") => "Custom",
        (_, "mainnetinflow") => "Main net inflow",
        (_, "pct") => "Change %",
        (_, "desc") => "Highest first",
        (_, "asc") => "Lowest first",
        ("level", "debug") => "Debug",
        ("level", "info") => "Info",
        ("level", "warn") => "Warning",
        ("level", "error") => "Error",
        _ => fallback,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_settings_hide_desktop_only_fields_and_preserve_terminal_options() {
        let fields: Vec<_> = sections(&Config::default())
            .into_iter()
            .flat_map(|section| section.fields)
            .collect();
        assert!(
            !fields
                .iter()
                .any(|field| field.key.starts_with("interaction."))
        );
        assert!(!fields.iter().any(|field| field.key == "appearance.opacity"));
        assert!(
            !fields
                .iter()
                .any(|field| field.key == "appearance.window_rect")
        );
        assert!(
            fields
                .iter()
                .any(|field| field.key == "appearance.language")
        );
        assert!(
            fields
                .iter()
                .any(|field| field.key == "appearance.up_color")
        );
        assert!(
            fields
                .iter()
                .any(|field| field.key == "appearance.terminal_width_1")
        );
        assert!(
            fields
                .iter()
                .any(|field| field.key == "appearance.terminal_tone_columns")
        );
    }

    #[test]
    fn invalid_setting_does_not_mutate_config() {
        let mut config = Config::default();
        let original = config.clone();
        assert!(set_value(&mut config, "network.proxy_port", json!("invalid")).is_err());
        assert_eq!(config, original);
    }
    #[test]
    fn interface_selection_works_while_a_proxy_is_configured() {
        let mut config = Config::default();
        config.network.proxy_type = "http".into();
        config.network.proxy_host = "127.0.0.1".into();
        config.network.proxy_port = 8080;
        let field = sections(&config)
            .into_iter()
            .flat_map(|section| section.fields)
            .find(|field| field.key == "network.network_interface")
            .unwrap();
        assert!(
            field.enabled,
            "interface selection must not be disabled by a proxy"
        );
        set_value(&mut config, "network.network_interface", json!("en0")).unwrap();
        assert_eq!(config.network.network_interface, "en0");
        assert_eq!(config.network.proxy_type, "none");
    }

    #[test]
    fn style_settings_are_grouped_and_chart_visual_fields_move_without_key_changes() {
        let mut config = Config::default();
        config.appearance.language = "zh_CN".into();
        let sections = sections(&config);
        assert!(!sections.iter().any(|section| section.id == "appearance"));
        assert!(!sections.iter().any(|section| section.id == "interaction"));
        let style = sections
            .iter()
            .find(|section| section.id == "style")
            .unwrap();
        assert_eq!(style.title, "样式");
        assert!(style.fields.iter().all(|field| {
            field.key.starts_with("appearance.") || field.key.starts_with("chart.")
        }));
        assert!(style.fields.iter().any(|field| {
            field.key == "appearance.terminal_disguise_choice"
                && matches!(&field.kind, FieldKind::Choice { options } if options.iter().map(|(value, _)| value.as_str()).collect::<Vec<_>>() == vec!["off", "blank", "processes", "simple"])
        }));
        assert!(!style.fields.iter().any(|field| {
            field.key == "appearance.terminal_disguise_enabled"
                || field.key == "appearance.terminal_disguise_mode"
        }));
        for key in [
            "appearance.language",
            "appearance.terminal_visible_columns",
            "appearance.terminal_show_header",
            "appearance.terminal_show_borders",
            "appearance.terminal_show_grid",
            "appearance.terminal_bold",
            "appearance.terminal_color_enabled",
            "appearance.terminal_disguise_choice",
            "appearance.terminal_page_shortcut_modifier",
            "appearance.terminal_theme",
            "chart.daily_kline_ma_periods",
            "chart.timeline_chart_fixed_range_enabled",
            "chart.timeline_chart_candle_style",
            "chart.timeline_chart_adjustment",
            "chart.timeline_chart_price_line_color",
        ] {
            assert!(style.fields.iter().any(|field| field.key == key), "{key}");
        }
        let chart = sections
            .iter()
            .find(|section| section.id == "chart")
            .unwrap();
        assert!(
            chart
                .fields
                .iter()
                .any(|field| { field.key == "chart.timeline_chart_hover_delay_ms" })
        );
        assert!(!chart.fields.iter().any(|field| {
            field.key == "chart.timeline_chart_adjustment"
                || field.key == "chart.timeline_chart_price_line_color"
        }));
    }

    #[test]
    fn terminal_style_snapshot_is_typed_and_defaults_when_older_snapshots_omit_it() {
        let default = crate::ui::TerminalStyle::default();
        assert!(default.show_header && default.show_borders && default.color_enabled);
        assert!(!default.show_grid && !default.bold);
        assert_eq!(
            default.page_shortcut_modifier,
            crate::ui::PageShortcutModifier::Alt
        );
        assert_eq!(default.theme, crate::ui::TerminalTheme::Auto);
        assert_eq!(
            default.disguise_mode,
            crate::ui::TerminalDisguiseMode::Blank
        );

        let mut value = serde_json::to_value(crate::ui::AppSnapshot::default()).unwrap();
        value.as_object_mut().unwrap().remove("terminal_style");
        let old_snapshot: crate::ui::AppSnapshot = serde_json::from_value(value).unwrap();
        assert_eq!(old_snapshot.terminal_style, default);

        let partial: crate::ui::TerminalStyle =
            serde_json::from_value(json!({"show_grid": true})).unwrap();
        assert!(partial.show_grid);
        assert!(partial.show_header && partial.show_borders && partial.color_enabled);
        assert_eq!(
            partial.page_shortcut_modifier,
            crate::ui::PageShortcutModifier::Alt
        );
        assert_eq!(partial.theme, crate::ui::TerminalTheme::Auto);
        assert_eq!(
            serde_json::to_value(crate::ui::PageShortcutModifier::CtrlAlt).unwrap(),
            json!("ctrl_alt")
        );
        assert_eq!(
            serde_json::to_value(crate::ui::PageShortcutModifier::FunctionKeys).unwrap(),
            json!("function_keys")
        );
        assert_eq!(
            serde_json::to_value(crate::ui::TerminalTheme::Custom).unwrap(),
            json!("custom")
        );
        assert_eq!(
            serde_json::to_value(crate::ui::TerminalDisguiseMode::Processes).unwrap(),
            json!("processes")
        );
    }

    #[test]
    fn network_choice_contains_default_discovered_and_stale_values_and_exposes_error() {
        let mut config = Config::default();
        config.appearance.language = "zh_CN".into();
        config.network.network_interface = "removed0".into();
        let interfaces = vec![crate::ports::NetworkInterfaceChoice {
            value: "en0".into(),
            label: "en0 · 192.0.2.1".into(),
        }];
        let sections = sections_with_network_interfaces(
            &config,
            &interfaces,
            Some("system enumeration unavailable"),
        );
        let field = sections
            .iter()
            .flat_map(|section| &section.fields)
            .find(|field| field.key == "network.network_interface")
            .unwrap();
        let FieldKind::Choice { options } = &field.kind else {
            panic!("network interface must be a single-choice field");
        };
        assert_eq!(options[0], (String::new(), "系统默认".into()));
        assert!(options.iter().any(|(value, _)| value == "en0"));
        assert!(
            options
                .iter()
                .any(|(value, label)| { value == "removed0" && label.contains("当前不可用") })
        );
        assert!(field.help.contains("system enumeration unavailable"));
    }

    #[test]
    fn terminal_columns_are_configurable_and_width_map_is_validated() {
        let mut config = Config::default();
        let fields: Vec<_> = sections(&config)
            .into_iter()
            .flat_map(|section| section.fields)
            .collect();
        let visible = fields
            .iter()
            .find(|field| field.key == "appearance.terminal_visible_columns")
            .unwrap();
        assert_eq!(visible.value, json!([1, 2, 3]));
        assert!(matches!(visible.kind, FieldKind::MultiChoice { .. }));
        set_value(
            &mut config,
            "appearance.terminal_visible_columns",
            json!([1, 2, 3, 9]),
        )
        .unwrap();
        set_value(
            &mut config,
            "appearance.terminal_column_widths",
            json!("{\"1\":18,\"2\":12,\"3\":11}"),
        )
        .unwrap();
        assert_eq!(config.appearance.terminal_visible_columns, vec![1, 2, 3, 9]);
        assert_eq!(config.appearance.terminal_column_widths[&1], 18);
        set_value(&mut config, "appearance.terminal_width_1", json!(20)).unwrap();
        assert_eq!(config.appearance.terminal_column_widths[&1], 20);
        set_value(
            &mut config,
            "appearance.terminal_tone_columns",
            json!([2, 3]),
        )
        .unwrap();
        assert_eq!(config.appearance.terminal_tone_columns, vec![2, 3]);
        assert!(
            fields
                .iter()
                .any(|field| field.key == "appearance.terminal_tone_columns")
        );
        assert!(
            sections(&Config::default())
                .into_iter()
                .flat_map(|section| section.fields)
                .any(|field| field.key == "appearance.terminal_column_order")
        );
    }

    #[test]
    fn empty_ma_selection_is_preserved() {
        let mut config = Config::default();
        set_value(&mut config, "chart.daily_kline_ma_periods", json!([])).unwrap();
        assert!(config.chart.daily_kline_ma_periods.is_empty());
    }

    #[test]
    fn timeline_line_width_fields_are_bounded_numbers() {
        let fields: Vec<_> = sections(&Config::default())
            .into_iter()
            .flat_map(|section| section.fields)
            .collect();
        for key in [
            "chart.timeline_chart_price_line_width",
            "chart.timeline_chart_avg_line_width",
        ] {
            let field = fields.iter().find(|field| field.key == key).unwrap();
            let FieldKind::Number { min, max, step } = &field.kind else {
                panic!("{key} must be Number");
            };
            assert_eq!((*min, *max, *step), (0.5, 4., 0.1), "{key}");
        }
        let mut config = Config::default();
        assert_eq!(config.chart.timeline_chart_price_line_width, 1.);
        assert_eq!(config.chart.timeline_chart_avg_line_width, 0.8);
        // 写入越界值后 normalize 收敛到 0.5。
        set_value(
            &mut config,
            "chart.timeline_chart_price_line_width",
            json!(0.1),
        )
        .unwrap();
        assert_eq!(config.chart.timeline_chart_price_line_width, 0.5);
        assert!(
            set_value(
                &mut config,
                "chart.timeline_chart_avg_line_width",
                json!("invalid")
            )
            .is_err()
        );
    }
}
