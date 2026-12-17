//! 将领域值映射成中立展示数据；同一套格式化规则可用于桌面、托盘和其他 UI。

use crate::ui::*;
use mystocks_domain::{Config, QuoteSnapshot, SecurityId, WatchItem, Watchlist};
use std::collections::BTreeMap;

/// 占位代码不是市场名称，不能覆盖已知的 API 元数据。
pub(crate) fn market_name<'a>(security: &SecurityId, name: &'a str) -> Option<&'a str> {
    let name = name.trim();
    (!name.is_empty() && name != security.canonical() && name != security.symbol()).then_some(name)
}

pub(crate) fn quote_row(quote: &QuoteSnapshot, is_index: bool, flash: bool) -> QuoteRow {
    let mut name = market_name(&quote.security, &quote.name)
        .unwrap_or_else(|| quote.security.symbol())
        .to_string();
    if quote.security.is_hong_kong()
        && !is_index
        && name != quote.security.symbol()
        && !name.starts_with('H')
    {
        name = format!("H{}", name.trim());
    }
    let indicator = quote.indicator();
    let normal_tone = if quote.reset_data {
        Tone::Neutral
    } else {
        tone(quote.pct)
    };
    let pct = if quote.reset_data { None } else { quote.pct };
    let change = if quote.reset_data { None } else { quote.change };
    let cost_return = quote.cost_return_pct();
    let breakeven = quote.breakeven_gain_pct();
    QuoteRow {
        code: quote.security.canonical(),
        name: name.clone(),
        is_index,
        flash,
        cells: vec![
            Cell {
                text: quote.security.symbol().into(),
                ..Cell::default()
            },
            Cell {
                text: name,
                ..Cell::default()
            },
            numeric(quote.price, 3, false, "", normal_tone),
            if quote.reset_data {
                blank(normal_tone)
            } else {
                numeric(pct, 2, true, "%", normal_tone)
            },
            if quote.reset_data {
                blank(normal_tone)
            } else {
                numeric(change, 3, true, "", normal_tone)
            },
            Cell {
                text: if quote.reset_data {
                    String::new()
                } else {
                    indicator.symbol().into()
                },
                tone: normal_tone,
                value: if quote.reset_data {
                    None
                } else {
                    Some(f64::from(indicator.level()))
                },
            },
            if mystocks_domain::positive(quote.cost).is_none() {
                blank(Tone::Neutral)
            } else {
                numeric(quote.cost, 3, false, "", tone(cost_return))
            },
            if cost_return.is_none() {
                blank(Tone::Neutral)
            } else {
                numeric(cost_return, 2, true, "%", tone(cost_return))
            },
            if breakeven.is_none() {
                blank(Tone::Neutral)
            } else {
                numeric(breakeven, 2, true, "%", Tone::Up)
            },
            if is_index || quote.reset_data {
                blank(Tone::Neutral)
            } else {
                numeric(
                    quote.visible_rise_speed(),
                    2,
                    true,
                    "%",
                    tone(quote.visible_rise_speed()),
                )
            },
        ],
    }
}

fn blank(tone: Tone) -> Cell {
    Cell {
        text: String::new(),
        tone,
        value: None,
    }
}

pub(crate) fn tone(value: Option<f64>) -> Tone {
    match value.filter(|number| number.is_finite()) {
        Some(value) if value > 0.0 => Tone::Up,
        Some(value) if value < 0.0 => Tone::Down,
        _ => Tone::Neutral,
    }
}
fn numeric(value: Option<f64>, precision: usize, signed: bool, suffix: &str, tone: Tone) -> Cell {
    let value = value.filter(|n| n.is_finite());
    let text = match value {
        Some(n) if signed && n > 0.0 => format!("+{n:.precision$}{suffix}"),
        Some(n) => format!("{n:.precision$}{suffix}"),
        None => "--".into(),
    };
    Cell { text, tone, value }
}

pub(crate) fn watch_entry(item: &WatchItem) -> WatchEntry {
    WatchEntry {
        code: item.security.canonical(),
        name: item.name.clone(),
        cost: item.cost,
    }
}

pub(crate) fn groups(watchlist: &Watchlist) -> Vec<GroupView> {
    let mut groups: Vec<_> = watchlist
        .groups
        .iter()
        .map(|group| GroupView {
            name: group.name.clone(),
            codes: group
                .stock_codes
                .iter()
                .map(SecurityId::canonical)
                .collect(),
            is_all: false,
        })
        .collect();
    groups.insert(
        watchlist.group_all_position.min(groups.len()),
        GroupView {
            name: "所有".into(),
            codes: Vec::new(),
            is_all: true,
        },
    );
    groups
}

pub(crate) fn rows(
    config: &Config,
    watchlist: &Watchlist,
    indexes: &[WatchItem],
    quotes: &BTreeMap<SecurityId, QuoteSnapshot>,
    active_group: &str,
) -> Vec<QuoteRow> {
    let mut rows = Vec::new();
    for index in indexes.iter().filter(|item| item.security.is_supported()) {
        let mut quote = quotes
            .get(&index.security)
            .cloned()
            .unwrap_or_else(|| QuoteSnapshot::new(index.security.clone()));
        quote.name = index.display_name(market_name(&index.security, &quote.name));
        quote.cost = index.cost;
        rows.push(quote_row(&quote, true, false));
    }
    let selected = if active_group == "所有" || active_group == "All" {
        None
    } else {
        Some(active_group)
    };
    for item in watchlist.items_for_group(selected, config.watch.all_group_show_ungrouped_only) {
        if !item.security.is_supported()
            || indexes.iter().any(|index| index.security == item.security)
        {
            continue;
        }
        let mut quote = quotes
            .get(&item.security)
            .cloned()
            .unwrap_or_else(|| QuoteSnapshot::new(item.security.clone()));
        quote.name = item.display_name(market_name(&item.security, &quote.name));
        quote.cost = item.cost;
        rows.push(quote_row(&quote, false, false));
    }
    if config.appearance.simple_mode_enabled {
        for row in &mut rows {
            for (column, cell) in row.cells.iter_mut().enumerate() {
                if column != 5 {
                    cell.tone = Tone::Neutral;
                }
            }
        }
    }
    rows
}

fn rgba(color: mystocks_domain::Color) -> u32 {
    u32::from_be_bytes([color.r, color.g, color.b, color.a])
}

pub(crate) fn floating_style(config: &Config) -> FloatingStyle {
    let a = &config.appearance;
    let i = &config.interaction;
    let mut background = a.bg_color;
    if a.transparent_background_enabled {
        background.a =
            ((100 - a.transparent_background_opacity).clamp(0, 100) as f32 * 2.55).round() as u8;
    }
    FloatingStyle {
        opacity: a.opacity as f32,
        background: rgba(background),
        foreground: rgba(a.text_color),
        up: rgba(a.up_color),
        down: rgba(a.down_color),
        flat: rgba(a.flat_color),
        grid: rgba(a.grid_color),
        font_family: a.floating_window_font_family.clone(),
        font_size: if a.floating_window_font_size > 0 {
            a.floating_window_font_size as f32
        } else {
            13.
        },
        bold: a.floating_window_font_bold,
        padding: a.floating_window_padding_px as f32,
        row_height: 26.,
        show_header: a.show_header,
        show_grid: a.show_grid,
        transparent: a.transparent_background_enabled,
        always_on_top: a.floating_window_always_on_top,
        mouse_passthrough: i.mouse_passthrough_enabled,
        activation_key: i.mouse_passthrough_activation_key.clone(),
        right_click_close: i.global_right_click_close,
        double_click_detail: i.floating_window_double_click_stock_detail,
        hover_delay_ms: config.chart.timeline_chart_hover_delay_ms as u64,
        hover_reading: i.hover_reading_enabled,
        reading_delay_ms: (i.hover_reading_delay_secs * 1000.) as u64,
        reading_dark: i.hover_reading_ui_mode != "light",
        reading_transparent: i.hover_reading_transparent_background_enabled,
    }
}

pub(crate) fn chart_style(config: &Config) -> ChartStyle {
    let c = &config.chart;
    ChartStyle {
        background: rgba(c.timeline_chart_bg_color),
        grid: rgba(c.timeline_chart_grid_color),
        price: rgba(c.timeline_chart_price_line_color),
        average: rgba(c.timeline_chart_avg_line_color),
        price_width: c.timeline_chart_price_line_width.clamp(0.5, 4.) as f32,
        average_width: c.timeline_chart_avg_line_width.clamp(0.5, 4.) as f32,
        foreground: rgba(c.timeline_chart_text_color),
        up: rgba(c.timeline_chart_up_color),
        down: rgba(c.timeline_chart_down_color),
        cost: rgba(config.appearance.cost_line_color),
        solid_candles: c.timeline_chart_candle_style == "solid",
        adjustment: crate::ui::KlineAdjustment::from_id(&c.timeline_chart_adjustment),
        fixed_range: c.timeline_chart_fixed_range_enabled,
        default_count: c.daily_kline_days as usize,
        ma_periods: c
            .daily_kline_ma_periods
            .iter()
            .map(|p| *p as usize)
            .collect(),
    }
}

pub(crate) fn columns(config: &Config) -> Vec<ColumnView> {
    columns_for(config, false)
}

pub(crate) fn terminal_columns(config: &Config) -> Vec<ColumnView> {
    columns_for(config, true)
}

fn columns_for(config: &Config, terminal: bool) -> Vec<ColumnView> {
    let english = resolved_language(&config.appearance.language) == "en_US";
    let titles = if english {
        [
            "Code",
            "Name",
            "Price",
            "Change %",
            "Change",
            "Signal",
            "Cost",
            "Return %",
            "Breakeven %",
            "Speed %",
        ]
    } else {
        [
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
        ]
    };
    let order = if terminal {
        &config.appearance.terminal_column_order
    } else {
        &config.appearance.column_order
    };
    mystocks_domain::normalized_column_order(order)
        .iter()
        .filter_map(|id| {
            let idu = usize::try_from(*id).ok()?;
            let (visible, width) = if terminal {
                (
                    config.appearance.terminal_visible_columns.contains(id),
                    config
                        .appearance
                        .terminal_column_widths
                        .get(id)
                        .copied()
                        .unwrap_or(0),
                )
            } else {
                (
                    config
                        .appearance
                        .visible_columns
                        .get(id)
                        .copied()
                        .unwrap_or(false),
                    config
                        .appearance
                        .column_max_widths
                        .get(id)
                        .copied()
                        .unwrap_or(0),
                )
            };
            let tone_enabled = terminal && config.appearance.terminal_tone_columns.contains(id);
            Some(ColumnView {
                id: idu,
                title: titles.get(idu)?.to_string(),
                visible,
                max_width: width.max(0) as f32,
                tone_enabled,
            })
        })
        .collect()
}

/// 只在映射层解析 auto，不把平台环境推断回写到持久化配置。
pub(crate) fn resolved_language(raw: &str) -> String {
    match mystocks_domain::normalize_language(raw) {
        "en_US" => "en_US".into(),
        "zh_CN" => "zh_CN".into(),
        _ => {
            let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
                .into_iter()
                .filter_map(|key| std::env::var(key).ok())
                .find(|value| !value.trim().is_empty())
                .unwrap_or_default();
            if locale.to_ascii_lowercase().starts_with("en") {
                "en_US".into()
            } else {
                "zh_CN".into()
            }
        }
    }
}
pub(crate) fn message<'a>(language: &str, chinese: &'a str, english: &'a str) -> &'a str {
    if resolved_language(language) == "en_US" {
        english
    } else {
        chinese
    }
}
pub(crate) fn localize_groups(groups: &mut [GroupView], language: &str) {
    if resolved_language(language) == "en_US" {
        for group in groups {
            if group.is_all {
                group.name = "All".into();
            }
        }
    }
}

pub(crate) fn rect(rect: mystocks_domain::Rect) -> Option<WindowRect> {
    if rect.width <= 0 || rect.height <= 0 {
        return None;
    }
    Some(WindowRect {
        x: rect.x as f32,
        y: rect.y as f32,
        width: rect.width as f32,
        height: rect.height as f32,
    })
}

pub(crate) fn available_indexes() -> Vec<WatchEntry> {
    [
        ("tdx:main:1:000001", "上证指数"),
        ("tdx:main:0:399001", "深证成指"),
        ("tdx:main:0:399006", "创业板指"),
        ("tdx:main:1:000688", "科创50"),
        ("tdx:main:1:000680", "科创综指"),
        ("tdx:main:0:399300", "沪深300"),
        ("tdx:main:1:000905", "中证500"),
        ("tdx:main:1:000852", "中证1000"),
        ("tdx:main:1:000016", "上证50"),
        ("tdx:ex:27:HSI", "恒生指数"),
        ("tdx:ex:27:HSCEI", "恒生国企"),
        ("tdx:ex:27:HZ5017", "恒生科技"),
    ]
    .into_iter()
    .map(|(code, name)| WatchEntry {
        code: code.into(),
        name: name.into(),
        cost: None,
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_columns_default_to_name_price_and_change_with_character_widths() {
        let config = Config::default();
        let visible: Vec<_> = terminal_columns(&config)
            .into_iter()
            .filter(|column| column.visible)
            .collect();
        assert_eq!(
            visible.iter().map(|column| column.id).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert_eq!(
            visible
                .iter()
                .map(|column| column.max_width as u16)
                .collect::<Vec<_>>(),
            [16, 12, 12]
        );
        assert_eq!(
            columns(&config)
                .iter()
                .filter(|column| column.visible)
                .map(|column| column.id)
                .collect::<Vec<_>>(),
            [1, 2, 3, 9]
        );
        let tone_columns: Vec<_> = terminal_columns(&config)
            .into_iter()
            .filter(|column| column.tone_enabled)
            .map(|column| column.id)
            .collect();
        assert_eq!(tone_columns, (0..10).collect::<Vec<_>>());
    }

    #[test]
    fn terminal_tone_setting_does_not_affect_floating_columns() {
        let mut config = Config::default();
        config.appearance.terminal_tone_columns = vec![2, 3];
        let terminal: Vec<_> = terminal_columns(&config)
            .into_iter()
            .filter(|column| column.tone_enabled)
            .map(|column| column.id)
            .collect();
        assert_eq!(terminal, [2, 3]);
        assert!(columns(&config).iter().all(|column| !column.tone_enabled));
    }

    #[test]
    fn quote_row_sanitizes_placeholder_names_and_keeps_canonical_identity() {
        let security = SecurityId::parse("688256").unwrap();
        for name in ["", "  ", "tdx:main:1:688256"] {
            let mut quote = QuoteSnapshot::new(security.clone());
            quote.name = name.into();
            let row = quote_row(&quote, false, false);
            assert_eq!(row.code, security.canonical());
            assert_eq!(row.name, "688256");
            assert_eq!(row.cells[0].text, "688256");
            assert_eq!(row.cells[1].text, "688256");
        }
    }
}
