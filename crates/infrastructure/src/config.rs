//! 全部旧 AppConfig 活跃字段与 Qt INI 键的映射；未知键在保存时保留。

use crate::{
    Error, Result,
    atomic_file::{FileTransaction, WriteReport, read_optional},
    qt_ini::{QtColor, QtIniDocument, QtRect, QtValue},
};
use mystocks_domain::{Config, LogConfig, NetworkConfig, SecurityId, TdxConfig, WatchItem};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct ConfigLoad {
    pub config: Config,
    pub missing: bool,
    pub migrations: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ConnectionConfig {
    pub network: NetworkConfig,
    pub tdx: TdxConfig,
    pub language: String,
    pub log: LogConfig,
}
impl ConnectionConfig {
    pub fn into_config(self) -> Config {
        Config {
            network: self.network,
            tdx: self.tdx,
            appearance: mystocks_domain::AppearanceConfig {
                language: self.language,
                ..Default::default()
            },
            log: self.log,
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug)]
pub struct WatchIndexes {
    pub items: Vec<WatchItem>,
    pub hidden: Vec<WatchItem>,
    pub missing: bool,
    pub migrated: bool,
}

#[derive(Clone, Debug)]
pub struct ConfigStore {
    path: PathBuf,
}
impl ConfigStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn load(&self) -> Result<ConfigLoad> {
        let bytes = read_optional(&self.path)?;
        let document = QtIniDocument::parse(bytes.as_deref().unwrap_or_default())
            .map_err(|e| self.corrupt(e))?;
        let mut loaded = decode_config(&document)?;
        loaded.missing = bytes.is_none();
        Ok(loaded)
    }
    pub fn load_config(&self) -> Result<Config> {
        Ok(self.load()?.config)
    }
    /// 连接预热只返回路由、令牌、语言、日志，避免应用提前使用完整 UI/刷新设置。
    pub fn load_connection(&self) -> Result<ConnectionConfig> {
        let config = self.load()?.config;
        Ok(ConnectionConfig {
            network: config.network,
            tdx: config.tdx,
            language: config.appearance.language,
            log: config.log,
        })
    }
    pub fn save(&self, config: &Config) -> Result<WriteReport> {
        self.edit(|document| encode_config(document, config))
    }
    /// 设置与指数选择在同一个读改写事务中提交，任何一步失败都不产生半份保存。
    pub fn save_with_indexes(&self, config: &Config, items: &[WatchItem]) -> Result<WriteReport> {
        self.edit(|document| {
            encode_config(document, config)?;
            encode_indexes(document, items);
            Ok(())
        })
    }
    pub fn load_watch_indexes(&self) -> Result<WatchIndexes> {
        let bytes = read_optional(&self.path)?;
        let document = QtIniDocument::parse(bytes.as_deref().unwrap_or_default())
            .map_err(|e| self.corrupt(e))?;
        Ok(decode_indexes(&document))
    }
    pub fn save_watch_indexes(&self, items: &[WatchItem]) -> Result<WriteReport> {
        self.edit(|document| {
            encode_indexes(document, items);
            Ok(())
        })
    }
    pub fn save_sync_state(
        &self,
        local_time: &str,
        remote_updated_at: &str,
    ) -> Result<WriteReport> {
        self.edit(|document| {
            document.insert("sync/gistLastSyncTime", local_time);
            document.insert("sync/gistRemoteUpdatedAt", remote_updated_at);
            Ok(())
        })
    }
    pub fn load_document(&self) -> Result<QtIniDocument> {
        QtIniDocument::parse(read_optional(&self.path)?.as_deref().unwrap_or_default())
            .map_err(|e| self.corrupt(e))
    }
    pub fn edit(&self, edit: impl FnOnce(&mut QtIniDocument) -> Result<()>) -> Result<WriteReport> {
        let transaction = FileTransaction::begin(&self.path)?;
        let mut document = QtIniDocument::parse(transaction.original().unwrap_or_default())
            .map_err(|e| self.corrupt(e))?;
        edit(&mut document)?;
        transaction.commit(&document.to_bytes())
    }
    fn corrupt(&self, error: Error) -> Error {
        Error::CorruptFile {
            path: self.path.clone(),
            reason: error.to_string(),
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    String,
    Bool,
    Int,
    Float,
    Strings,
    Ints,
    Color,
    Rect,
}
struct Field {
    group: &'static str,
    field: &'static str,
    key: &'static str,
    kind: Kind,
}
macro_rules! f {
    ($g:literal, $f:ident, $k:literal, $t:ident) => {
        Field {
            group: $g,
            field: stringify!($f),
            key: $k,
            kind: Kind::$t,
        }
    };
}

// 每个旧活跃字段都在此表显式列出。列宽/列序、watch/indexes 是下面独立的集合映射。
const FIELDS: &[Field] = &[
    f!("refresh", poll_ms, "cfg/pollMs", Int),
    f!("refresh", quote_snapshot_secs, "cfg/quoteSnapshotSecs", Int),
    f!("appearance", opacity, "cfg/opacity", Float),
    f!("appearance", floating_style, "ui/floatingStyle", String),
    f!("interaction", hotkey, "cfg/hotkey", String),
    f!(
        "interaction",
        market_breadth_hotkey,
        "cfg/marketBreadthHotkey",
        String
    ),
    f!(
        "appearance",
        startup_show_floating_window,
        "cfg/startupShowFloatingWindow",
        Bool
    ),
    f!("appearance", language, "cfg/language", String),
    f!("tdx", quote_source, "cfg/quoteSource", String),
    f!("tdx", user_id, "cfg/tdxUserId", String),
    f!("tdx", token, "cfg/tdxToken", String),
    f!("tdx", remember_token, "cfg/tdxRememberToken", Bool),
    f!("tdx", main_auto_select, "cfg/tdxMainAutoSelect", Bool),
    f!("tdx", ex_auto_select, "cfg/tdxExAutoSelect", Bool),
    f!("tdx", main_server, "cfg/tdxMainServer", String),
    f!("tdx", ex_server, "cfg/tdxExServer", String),
    f!("tdx", main_server_pool, "cfg/tdxMainServerPool", Strings),
    f!("tdx", ex_server_pool, "cfg/tdxExServerPool", Strings),
    f!("network", user_agent_mode, "cfg/userAgentMode", String),
    f!("network", user_agent, "cfg/userAgent", String),
    f!("network", network_interface, "cfg/networkInterface", String),
    f!("network", proxy_type, "cfg/proxyType", String),
    f!("network", proxy_host, "cfg/proxyHost", String),
    f!("network", proxy_port, "cfg/proxyPort", Int),
    f!("network", proxy_user, "cfg/proxyUser", String),
    f!("network", proxy_password, "cfg/proxyPassword", String),
    f!(
        "refresh",
        debug_ignore_trading_time,
        "cfg/debugIgnoreTradingTime",
        Bool
    ),
    f!("update", accept_beta_updates, "cfg/acceptBetaUpdates", Bool),
    f!("update", auto_check_updates, "cfg/autoCheckUpdates", Bool),
    f!(
        "appearance",
        simple_mode_enabled,
        "ui/simpleModeEnabled",
        Bool
    ),
    f!(
        "appearance",
        blink_reminder_enabled,
        "ui/blinkReminderEnabled",
        Bool
    ),
    f!(
        "appearance",
        tray_tooltip_enabled,
        "ui/trayTooltipEnabled",
        Bool
    ),
    f!(
        "appearance",
        floating_window_always_on_top,
        "ui/floatingWindowAlwaysOnTop",
        Bool
    ),
    f!("log", enabled, "log/enabled", Bool),
    f!("log", level, "log/level", String),
    f!(
        "appearance",
        transparent_background_enabled,
        "ui/transparentBackgroundEnabled",
        Bool
    ),
    f!(
        "appearance",
        transparent_background_opacity,
        "ui/transparentBackgroundOpacity",
        Int
    ),
    f!(
        "appearance",
        floating_window_font_family,
        "ui/floatingWindowFontFamily",
        String
    ),
    f!(
        "appearance",
        floating_window_font_size,
        "ui/floatingWindowFontSize",
        Int
    ),
    f!(
        "appearance",
        floating_window_font_bold,
        "ui/floatingWindowFontBold",
        Bool
    ),
    f!(
        "interaction",
        hover_reading_enabled,
        "ui/hoverReadingEnabled",
        Bool
    ),
    f!(
        "interaction",
        hover_reading_delay_secs,
        "ui/hoverReadingDelaySecs",
        Float
    ),
    f!(
        "interaction",
        hover_reading_ui_mode,
        "ui/hoverReadingUiMode",
        String
    ),
    f!(
        "interaction",
        hover_reading_transparent_background_enabled,
        "ui/hoverReadingTransparentBackgroundEnabled",
        Bool
    ),
    f!(
        "chart",
        timeline_chart_enabled,
        "ui/timelineChartEnabled",
        Bool
    ),
    f!(
        "refresh",
        timeline_chart_refresh_secs,
        "ui/timelineChartRefreshSecs",
        Int
    ),
    f!(
        "chart",
        timeline_chart_hover_delay_ms,
        "ui/timelineChartHoverDelayMs",
        Int
    ),
    f!("chart", daily_kline_days, "ui/dailyKlineDays", Int),
    f!(
        "refresh",
        daily_kline_refresh_secs,
        "ui/dailyKlineRefreshSecs",
        Int
    ),
    f!(
        "chart",
        daily_kline_ma_periods,
        "ui/dailyKlineMAPeriods",
        Ints
    ),
    f!(
        "chart",
        market_breadth_enabled,
        "ui/marketBreadthEnabled",
        Bool
    ),
    f!(
        "refresh",
        market_breadth_refresh_secs,
        "ui/marketBreadthRefreshSecs",
        Int
    ),
    f!(
        "chart",
        timeline_chart_fixed_range_enabled,
        "ui/timelineChartFixedRangeEnabled",
        Bool
    ),
    f!(
        "chart",
        timeline_chart_candle_style,
        "ui/timelineChartCandleStyle",
        String
    ),
    f!(
        "chart",
        timeline_chart_adjustment,
        "ui/timelineChartAdjustment",
        String
    ),
    f!(
        "chart",
        timeline_chart_bg_color,
        "ui/timelineChartBgColor",
        Color
    ),
    f!(
        "chart",
        timeline_chart_grid_color,
        "ui/timelineChartGridColor",
        Color
    ),
    f!(
        "chart",
        timeline_chart_price_line_color,
        "ui/timelineChartPriceLineColor",
        Color
    ),
    f!(
        "chart",
        timeline_chart_avg_line_color,
        "ui/timelineChartAvgLineColor",
        Color
    ),
    f!(
        "chart",
        timeline_chart_text_color,
        "ui/timelineChartTextColor",
        Color
    ),
    f!(
        "chart",
        timeline_chart_up_color,
        "ui/timelineChartUpColor",
        Color
    ),
    f!(
        "chart",
        timeline_chart_down_color,
        "ui/timelineChartDownColor",
        Color
    ),
    f!("watch", hot_rank_enabled, "ui/hotRankEnabled", Bool),
    f!("refresh", hot_rank_poll_secs, "ui/hotRankPollSecs", Int),
    f!("watch", hot_rank_flip_secs, "ui/hotRankFlipSecs", Float),
    f!("watch", hot_sector_visible, "ui/hotSectorVisible", Bool),
    f!("watch", hot_sector_count, "ui/hotSectorCount", Int),
    f!(
        "watch",
        hot_sector_sort_field,
        "ui/hotSectorSortField",
        String
    ),
    f!(
        "watch",
        hot_sector_sort_order,
        "ui/hotSectorSortOrder",
        String
    ),
    f!("watch", hot_concept_visible, "ui/hotConceptVisible", Bool),
    f!("watch", hot_concept_count, "ui/hotConceptCount", Int),
    f!(
        "watch",
        hot_concept_sort_field,
        "ui/hotConceptSortField",
        String
    ),
    f!(
        "watch",
        hot_concept_sort_order,
        "ui/hotConceptSortOrder",
        String
    ),
    f!(
        "interaction",
        mouse_passthrough_enabled,
        "ui/mousePassthroughEnabled",
        Bool
    ),
    f!(
        "interaction",
        mouse_passthrough_activation_key,
        "ui/mousePassthroughActivationKey",
        String
    ),
    f!(
        "interaction",
        global_right_click_close,
        "ui/globalRightClickClose",
        Bool
    ),
    f!(
        "interaction",
        floating_window_double_click_stock_detail,
        "ui/floatingWindowDoubleClickStockDetail",
        Bool
    ),
    f!(
        "appearance",
        floating_window_padding_px,
        "ui/floatingWindowPaddingPx",
        Float
    ),
    f!("appearance", tray_icon_path, "ui/trayIconPath", String),
    f!("appearance", show_header, "ui/showHeader", Bool),
    f!("appearance", show_grid, "ui/showGrid", Bool),
    f!("appearance", grid_color, "ui/gridColor", Color),
    f!("appearance", bg_color, "ui/bgColor", Color),
    f!("appearance", text_color, "ui/textColor", Color),
    f!("appearance", up_color, "ui/upColor", Color),
    f!("appearance", down_color, "ui/downColor", Color),
    f!("appearance", flat_color, "ui/flatColor", Color),
    f!("appearance", cost_line_color, "ui/costLineColor", Color),
    f!("appearance", window_rect, "ui/windowRect", Rect),
    f!("appearance", chart_window_rect, "ui/chartWindowRect", Rect),
    f!(
        "appearance",
        market_breadth_window_rect,
        "ui/marketBreadthWindowRect",
        Rect
    ),
    f!(
        "appearance",
        window_rect_display,
        "ui/windowRectDisplay",
        String
    ),
    f!(
        "appearance",
        chart_window_rect_display,
        "ui/chartWindowRectDisplay",
        String
    ),
    f!(
        "appearance",
        market_breadth_window_rect_display,
        "ui/marketBreadthWindowRectDisplay",
        String
    ),
    f!(
        "interaction",
        group_switch_hotkey_prefix,
        "ui/groupSwitchHotkeyPrefix",
        String
    ),
    f!("interaction", privacy_hotkey, "ui/privacyHotkey", String),
    f!("interaction", peek_hotkey, "ui/peekHotkey", String),
    f!("watch", group_all_position, "ui/groupAllPosition", Int),
    f!(
        "watch",
        all_group_show_ungrouped_only,
        "ui/allGroupShowUngroupedOnly",
        Bool
    ),
    f!("sync", gist_token, "sync/gistToken", String),
    f!("sync", gist_id, "sync/gistId", String),
    f!("sync", gist_last_sync_time, "sync/gistLastSyncTime", String),
    f!(
        "sync",
        gist_remote_updated_at,
        "sync/gistRemoteUpdatedAt",
        String
    ),
];

fn raw_field<'a>(document: &'a QtIniDocument, field: &Field) -> Option<&'a QtValue> {
    if let Some(leaf) = field.key.strip_prefix("cfg/") {
        document.config_value(leaf)
    } else {
        document.get(field.key).or_else(|| match field.key {
            "log/enabled" => document.config_value("logEnabled"),
            "log/level" => document.config_value("logLevel"),
            _ => None,
        })
    }
}
fn decode_config(document: &QtIniDocument) -> Result<ConfigLoad> {
    let mut json = serde_json::to_value(Config::default())
        .map_err(|_| Error::Config("无法创建默认配置".into()))?;
    let mut migrations = Vec::new();
    let mut warnings = Vec::new();
    for field in FIELDS {
        if let Some(raw) = raw_field(document, field) {
            if let Some(value) = to_json(raw, field.kind) {
                json[field.group][field.field] = value;
            } else {
                warnings.push(format!("{} 格式无效，使用默认值", field.key));
            }
            if let Some(leaf) = field.key.strip_prefix("cfg/")
                && !document.contains(field.key)
                && document.config_value(leaf).is_some()
            {
                migrations.push(field.key.into());
            }
        }
    }
    if let Some(raw) = document
        .get("ui/terminalStyle")
        .and_then(QtValue::as_string)
    {
        match serde_json::from_str::<Value>(&raw) {
            Ok(value) if value.is_object() => json["terminal"] = value,
            _ => warnings.push("ui/terminalStyle 格式无效，使用默认值".into()),
        }
    }
    if document.config_value("userAgentMode").is_none()
        && document.config_value("userAgent").is_some()
    {
        json["network"]["user_agent_mode"] = Value::String("custom".into());
        migrations.push("legacy-user-agent-mode".into());
    }
    if !document.contains("ui/floatingWindowFontBold")
        && let Some(weight) = document
            .get("ui/floatingWindowFontWeight")
            .and_then(QtValue::as_i64)
    {
        // Qt 5 QFont::DemiBold=63；Qt 6 使用 OpenType 的 600。
        json["appearance"]["floating_window_font_bold"] = Value::Bool(if weight <= 99 {
            weight >= 63
        } else {
            weight >= 600
        });
        migrations.push("ui/floatingWindowFontWeight".into());
    }
    if !document.contains("ui/globalRightClickClose")
        && let Some(value) = document
            .get("ui/floatingWindowRightClickToHide")
            .or_else(|| document.get("ui/floatingWindowDoubleClickToHide"))
            .and_then(QtValue::as_bool)
    {
        json["interaction"]["global_right_click_close"] = Value::Bool(value);
        migrations.push("ui/globalRightClickClose".into());
    }
    let mut config: Config =
        serde_json::from_value(json).map_err(|_| Error::Config("字段超出领域类型范围".into()))?;
    for id in 0..10 {
        if let Some(value) = document
            .get(&format!("ui/columns/{id}"))
            .and_then(QtValue::as_bool)
        {
            config.appearance.visible_columns.insert(id, value);
        }
        if let Some(value) = document
            .get(&format!("ui/columnWidth/{id}"))
            .and_then(QtValue::as_i64)
            .and_then(|v| i32::try_from(v).ok())
        {
            config.appearance.column_widths.insert(id, value);
        }
        if let Some(value) = document
            .get(&format!("ui/columnMaxWidth/{id}"))
            .and_then(QtValue::as_i64)
            .and_then(|v| i32::try_from(v).ok())
        {
            config.appearance.column_max_widths.insert(id, value.max(0));
        }
    }
    if let Some(order) = document
        .get("ui/columnOrder")
        .and_then(QtValue::as_list)
        .filter(|v| !v.is_empty())
    {
        config.appearance.column_order = order
            .iter()
            .filter_map(QtValue::as_i64)
            .filter_map(|v| i32::try_from(v).ok())
            .collect();
    }
    if let Some(raw) = document.get("alerts/rulesJson") {
        let parsed = raw
            .as_string()
            .and_then(|text| serde_json::from_str::<Vec<mystocks_domain::AlertRule>>(&text).ok());
        match parsed {
            Some(rules) => {
                let count = rules.len();
                config.alert_rules = rules;
                mystocks_domain::normalize_alert_rules(&mut config.alert_rules);
                if config.alert_rules.len() != count {
                    warnings.push("alerts/rulesJson 包含无效或重复规则，已忽略".into());
                }
            }
            None => warnings.push("alerts/rulesJson 格式无效，已禁用条件提醒".into()),
        }
    }
    if !config.tdx.remember_token {
        config.tdx.token.clear();
    }
    config.normalize();
    Ok(ConfigLoad {
        config,
        missing: false,
        migrations,
        warnings,
    })
}
fn encode_config(document: &mut QtIniDocument, config: &Config) -> Result<()> {
    let config = config.for_persistence();
    let json = serde_json::to_value(&config).map_err(|_| Error::Config("无法序列化配置".into()))?;
    document.insert(
        "alerts/rulesJson",
        serde_json::to_string(&config.alert_rules)
            .map_err(|_| Error::Config("无法序列化提醒规则".into()))?,
    );
    document.insert(
        "ui/terminalStyle",
        serde_json::to_string(&config.terminal)
            .map_err(|_| Error::Config("无法序列化 Terminal 样式".into()))?,
    );
    for field in FIELDS {
        document.insert(
            field.key,
            from_json(&json[field.group][field.field], field.kind)?,
        );
        if let Some(leaf) = field.key.strip_prefix("cfg/") {
            for prefix in ["general/", "General/", ""] {
                document.remove(&format!("{prefix}{leaf}"));
            }
        }
    }
    for prefix in ["general/", "General/", ""] {
        for key in ["logEnabled", "logLevel", "tdxToken"] {
            document.remove(&format!("{prefix}{key}"));
        }
    }
    for key in [
        "ui/floatingWindowFontWeight",
        "ui/floatingWindowRightClickToHide",
        "ui/floatingWindowDoubleClickToHide",
    ] {
        document.remove(key);
    }
    for id in 0..10 {
        document.insert(
            format!("ui/columns/{id}"),
            config
                .appearance
                .visible_columns
                .get(&id)
                .copied()
                .unwrap_or(true),
        );
        if let Some(width) = config.appearance.column_widths.get(&id) {
            document.insert(format!("ui/columnWidth/{id}"), *width);
        } else {
            document.remove(&format!("ui/columnWidth/{id}"));
        }
        document.insert(
            format!("ui/columnMaxWidth/{id}"),
            config
                .appearance
                .column_max_widths
                .get(&id)
                .copied()
                .unwrap_or(0)
                .max(0),
        );
    }
    document.insert(
        "ui/columnOrder",
        QtValue::List(
            config
                .appearance
                .column_order
                .iter()
                .map(|id| QtValue::Integer(i64::from(*id)))
                .collect(),
        ),
    );
    Ok(())
}
fn to_json(value: &QtValue, kind: Kind) -> Option<Value> {
    Some(match kind {
        Kind::String => Value::String(value.as_string()?),
        Kind::Bool => Value::Bool(value.as_bool()?),
        Kind::Int => Value::from(i32::try_from(value.as_i64()?).ok()?),
        Kind::Float => Value::from(value.as_f64()?),
        Kind::Strings => Value::Array(value.as_strings()?.into_iter().map(Value::String).collect()),
        Kind::Ints => Value::Array(
            value
                .as_strings()?
                .iter()
                .filter_map(|s| s.trim().parse::<i32>().ok())
                .map(Value::from)
                .collect(),
        ),
        Kind::Color => {
            let c = value.as_color()?;
            serde_json::json!({"r":c.r,"g":c.g,"b":c.b,"a":c.a})
        }
        Kind::Rect => {
            let r = value.as_rect()?;
            serde_json::json!({"x":r.x,"y":r.y,"width":r.width,"height":r.height})
        }
    })
}
fn from_json(value: &Value, kind: Kind) -> Result<QtValue> {
    let invalid = || Error::Config("领域字段与 INI 映射不匹配".into());
    Ok(match kind {
        Kind::String => QtValue::String(value.as_str().ok_or_else(invalid)?.into()),
        Kind::Bool => QtValue::Bool(value.as_bool().ok_or_else(invalid)?),
        Kind::Int => QtValue::Integer(value.as_i64().ok_or_else(invalid)?),
        Kind::Float => QtValue::Double(value.as_f64().ok_or_else(invalid)?),
        Kind::Strings => QtValue::StringList(
            value
                .as_array()
                .ok_or_else(invalid)?
                .iter()
                .map(|v| v.as_str().map(str::to_owned).ok_or_else(invalid))
                .collect::<Result<_>>()?,
        ),
        Kind::Ints => QtValue::StringList(
            value
                .as_array()
                .ok_or_else(invalid)?
                .iter()
                .map(|v| v.as_i64().map(|i| i.to_string()).ok_or_else(invalid))
                .collect::<Result<_>>()?,
        ),
        Kind::Color => QtValue::Color(QtColor {
            r: value["r"].as_u64().ok_or_else(invalid)? as u8,
            g: value["g"].as_u64().ok_or_else(invalid)? as u8,
            b: value["b"].as_u64().ok_or_else(invalid)? as u8,
            a: value["a"].as_u64().ok_or_else(invalid)? as u8,
        }),
        Kind::Rect => QtValue::Rect(QtRect {
            x: value["x"].as_i64().ok_or_else(invalid)? as i32,
            y: value["y"].as_i64().ok_or_else(invalid)? as i32,
            width: value["width"].as_i64().ok_or_else(invalid)? as i32,
            height: value["height"].as_i64().ok_or_else(invalid)? as i32,
        }),
    })
}

pub fn decode_watch_items(values: &[String]) -> Vec<WatchItem> {
    let mut seen = BTreeSet::new();
    values
        .iter()
        .filter_map(|raw| {
            let (code, name) = raw.split_once('\t').unwrap_or((raw, ""));
            let security = SecurityId::parse(code.trim()).ok()?;
            if !seen.insert(security.clone()) {
                return None;
            }
            Some(WatchItem::new(security, name.trim()))
        })
        .collect()
}
pub fn encode_watch_items(items: &[WatchItem]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    items
        .iter()
        .filter(|item| seen.insert(item.security.clone()))
        .map(|item| format!("{}\t{}", item.security.canonical(), item.name.trim()))
        .collect()
}
fn encode_indexes(document: &mut QtIniDocument, items: &[WatchItem]) {
    let previous = decode_indexes(document);
    let mut persisted = items.to_vec();
    let mut seen: BTreeSet<_> = persisted.iter().map(|item| item.security.clone()).collect();
    for item in previous.hidden {
        if !item.security.is_supported() && seen.insert(item.security.clone()) {
            persisted.push(item);
        }
    }
    document.insert(
        "watch/indexes",
        QtValue::StringList(encode_watch_items(&persisted)),
    );
}

fn decode_indexes(document: &QtIniDocument) -> WatchIndexes {
    let missing = !document.contains("watch/indexes");
    if missing {
        let items = [
            ("tdx:main:1:000001", "上证指数"),
            ("tdx:main:0:399006", "创业板指"),
            ("1.000680", "科创综指"),
            ("tdx:ex:27:HZ5017", "恒生科技指数"),
        ]
        .into_iter()
        .filter_map(|(code, name)| {
            SecurityId::parse(code)
                .ok()
                .map(|id| WatchItem::new(id, name))
        })
        .collect();
        return WatchIndexes {
            items,
            hidden: vec![],
            missing: true,
            migrated: false,
        };
    }
    let raw = document
        .get("watch/indexes")
        .and_then(QtValue::as_strings)
        .unwrap_or_default();
    let decoded = decode_watch_items(&raw);
    let migrated = encode_watch_items(&decoded) != raw;
    let (items, hidden) = decoded
        .into_iter()
        .partition(|item| item.security.is_supported() && item.security.is_predefined_index());
    WatchIndexes {
        items,
        hidden,
        missing,
        migrated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn alert_rules_json_roundtrip_legacy_defaults_and_malformed_fallback() {
        use mystocks_domain::{AlertCondition, AlertRule};
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().join("settings.ini"));
        assert!(store.load_config().unwrap().alert_rules.is_empty());
        store
            .edit(|doc| {
                doc.insert("future/keep", "preserved");
                Ok(())
            })
            .unwrap();
        let config = Config {
            alert_rules: AlertCondition::ALL
                .into_iter()
                .enumerate()
                .map(|(i, condition)| AlertRule {
                    id: i as u64 + 1,
                    security: SecurityId::parse("600519").unwrap(),
                    condition,
                    threshold: 12.5,
                    enabled: i % 2 == 0,
                    one_shot: i % 2 == 1,
                    cooldown_secs: 60,
                })
                .collect(),
            ..Config::default()
        };
        store.save(&config).unwrap();
        assert_eq!(store.load_config().unwrap(), config);
        let doc = store.load_document().unwrap();
        assert_eq!(
            doc.get("future/keep").unwrap().as_string().unwrap(),
            "preserved"
        );
        let rules = doc.get("alerts/rulesJson").unwrap().as_string().unwrap();
        assert_eq!(
            serde_json::from_str::<Vec<AlertRule>>(&rules).unwrap(),
            config.alert_rules
        );
        store
            .edit(|doc| {
                doc.insert("alerts/rulesJson", "{broken");
                Ok(())
            })
            .unwrap();
        let loaded = store.load().unwrap();
        assert!(loaded.config.alert_rules.is_empty());
        assert!(
            loaded
                .warnings
                .iter()
                .any(|w| w.contains("alerts/rulesJson"))
        );
        store.save(&loaded.config).unwrap();
        assert!(store.load().unwrap().warnings.is_empty());
        assert_eq!(
            store
                .load_document()
                .unwrap()
                .get("future/keep")
                .unwrap()
                .as_string()
                .unwrap(),
            "preserved"
        );
    }
    #[test]
    fn terminal_style_settings_roundtrip_and_missing_keys_keep_legacy_mode() {
        use mystocks_domain::Color;
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().join("settings.ini"));
        let legacy = store.load_config().unwrap();
        assert_eq!(legacy.appearance.floating_style, "floating");
        let mut config = legacy;
        config.appearance.floating_style = "terminal".into();
        config.terminal.font_family = "Consolas".into();
        config
            .terminal
            .column_text_colors
            .insert(2, Color::rgb(1, 2, 3));
        config
            .terminal
            .column_background_colors
            .insert(3, Color::rgba(4, 5, 6, 7));
        store.save(&config).unwrap();
        let loaded = store.load_config().unwrap();
        assert_eq!(loaded, config);
        let document = store.load_document().unwrap();
        assert!(document.contains("ui/terminalStyle"));
        assert_eq!(
            document
                .get("ui/floatingStyle")
                .unwrap()
                .as_string()
                .unwrap(),
            "terminal"
        );
    }

    #[test]
    fn historical_groups_migrations_and_token_opt_in() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.ini");
        let store = ConfigStore::new(&path);
        fs::write(&path, "[General]\npollMs=700\n[%General]\npollMs=800\n[%general]\npollMs=900\ntdxToken=do-not-persist\n[cfg]\npollMs=4700\nquoteSnapshotSecs=9\nquoteSource=eastmoney\nuserAgent=old-agent\nnetworkInterface=test-interface\nproxyType=socks\nproxyHost=proxy.example\nproxyPort=1080\n[ui]\nfloatingWindowFontWeight=75\nfloatingWindowDoubleClickToHide=false\ndailyKlineMAPeriods=250, 10, 10, 99, 60\n[log]\nenabled=false\nlevel=warning\n[future]\nkeep=this\n").unwrap();
        let loaded = store.load().unwrap();
        let config = loaded.config;
        assert_eq!(config.refresh.poll_ms, 4700);
        assert_eq!(config.refresh.quote_snapshot_secs, 9);
        assert_eq!(config.network.user_agent_mode, "custom");
        assert_eq!(config.network.proxy_type, "none");
        assert_eq!(config.network.proxy_host, "proxy.example");
        assert_eq!(config.tdx.quote_source, "tdx");
        assert!(config.tdx.token.is_empty());
        assert!(config.appearance.floating_window_font_bold);
        assert!(!config.interaction.global_right_click_close);
        assert!(!config.log.enabled);
        assert_eq!(config.chart.daily_kline_ma_periods, [10, 60, 250]);
        let connection = store.load_connection().unwrap().into_config();
        assert_eq!(
            connection.refresh.poll_ms,
            Config::default().refresh.poll_ms
        );
        assert_eq!(connection.network.network_interface, "test-interface");
        store.save(&config).unwrap();
        let document = store.load_document().unwrap();
        assert!(!document.contains("general/tdxToken"));
        assert!(!document.contains("General/pollMs"));
        assert_eq!(
            document.get("future/keep").unwrap().as_string().unwrap(),
            "this"
        );
        assert_eq!(store.load_config().unwrap(), config);
    }
    #[test]
    fn chart_geometry_ini_defaults_roundtrip_and_invalid_sizes() {
        use mystocks_domain::Rect;
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().join("settings.ini"));
        let default = Rect::new(120, 120, 810, 587);
        assert_eq!(
            store.load_config().unwrap().appearance.chart_window_rect,
            default
        );
        // An existing INI without chart history also uses the domain default.
        store
            .edit(|doc| {
                doc.insert("ui/showGrid", true);
                Ok(())
            })
            .unwrap();
        let mut config = store.load_config().unwrap();
        assert_eq!(config.appearance.chart_window_rect, default);
        let saved = Rect::new(-320, 240, 945, 684);
        config.appearance.chart_window_rect = saved;
        store.save(&config).unwrap();
        let document = store.load_document().unwrap();
        assert!(document.contains("ui/chartWindowRect"));
        assert_eq!(
            store.load_config().unwrap().appearance.chart_window_rect,
            saved
        );
        store
            .edit(|doc| {
                doc.insert(
                    "ui/chartWindowRect",
                    QtValue::Rect(QtRect {
                        x: 5,
                        y: 6,
                        width: 0,
                        height: -1,
                    }),
                );
                Ok(())
            })
            .unwrap();
        assert_eq!(
            store.load_config().unwrap().appearance.chart_window_rect,
            default
        );
    }

    #[test]
    fn every_active_field_roundtrips_and_empty_ma_stays_empty() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().join("settings.ini"));
        let mut config = Config::default();
        let mut json = serde_json::to_value(&config).unwrap();
        for (index, field) in FIELDS.iter().enumerate() {
            let value = match field.kind {
                Kind::Bool => Value::Bool(!json[field.group][field.field].as_bool().unwrap()),
                Kind::String => Value::String(format!("value-{index}")),
                Kind::Int => Value::from(42),
                Kind::Float => Value::from(0.75),
                Kind::Strings => serde_json::json!(["one", "二"]),
                Kind::Ints => serde_json::json!([250, 10, 10, 99, 60]),
                Kind::Color => serde_json::json!({"r":index as u8,"g":123,"b":45,"a":67}),
                Kind::Rect => serde_json::json!({"x":-100,"y":40,"width":760,"height":280}),
            };
            json[field.group][field.field] = value;
        }
        config = serde_json::from_value(json).unwrap();
        config.chart.daily_kline_ma_periods.clear();
        config.tdx.remember_token = false;
        config.tdx.token = "runtime-only-token".into();
        config.appearance.column_order = vec![9, 2, 1, 9, -1, 100];
        config.appearance.column_widths.insert(2, 123);
        let expected = config.for_persistence();
        store.save(&config).unwrap();
        assert_eq!(store.load_config().unwrap(), expected);
        assert!(
            !fs::read_to_string(store.path())
                .unwrap()
                .contains("runtime-only-token")
        );
        assert_eq!(config.tdx.token, "runtime-only-token");
    }
    #[test]
    fn star_indexes_distinct_deduplicated_and_hidden_entries_retained() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().join("settings.ini"));
        store
            .edit(|doc| {
                doc.insert(
                    "watch/indexes",
                    QtValue::StringList(vec![
                        "1.000001\t上证".into(),
                        "tdx:main:1:000688\t科创50".into(),
                        "1.000688\t科创50".into(),
                        "tdx:main:1:000680\t科创综指".into(),
                        "1.000680\t科创综指".into(),
                        "90.BK0420\t旧板块".into(),
                    ]),
                );
                Ok(())
            })
            .unwrap();
        let indexes = store.load_watch_indexes().unwrap();
        assert_eq!(indexes.items.len(), 3);
        assert_eq!(indexes.items[1].security.symbol(), "000688");
        assert_eq!(indexes.items[2].security.symbol(), "000680");
        assert_eq!(indexes.hidden.len(), 1);
        store.save_watch_indexes(&indexes.items).unwrap();
        assert_eq!(store.load_watch_indexes().unwrap().hidden.len(), 1);
        store.save_watch_indexes(&[]).unwrap();
        let empty = store.load_watch_indexes().unwrap();
        assert!(empty.items.is_empty());
        assert!(!empty.missing);
    }
    #[test]
    fn config_and_indexes_commit_once_preserving_hidden_and_backup() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().join("settings.ini"));
        store
            .edit(|document| {
                document.insert(
                    "watch/indexes",
                    QtValue::StringList(vec!["90.BK0420\t旧板块".into()]),
                );
                document.insert("cfg/pollMs", 1000);
                Ok(())
            })
            .unwrap();
        let before = fs::read(store.path()).unwrap();
        let mut config = Config::default();
        config.refresh.poll_ms = 2300;
        let indexes = vec![WatchItem::new(
            SecurityId::parse("1.000680").unwrap(),
            "科创综指",
        )];
        let report = store.save_with_indexes(&config, &indexes).unwrap();
        assert_eq!(fs::read(report.backup.unwrap()).unwrap(), before);
        assert_eq!(store.load_config().unwrap().refresh.poll_ms, 2300);
        let saved = store.load_watch_indexes().unwrap();
        assert_eq!(saved.items, indexes);
        assert_eq!(saved.hidden.len(), 1);
        let good = fs::read(store.path()).unwrap();
        assert!(
            store
                .edit(|document| {
                    encode_config(document, &Config::default())?;
                    Err(Error::Config("事务验证拒绝".into()))
                })
                .is_err()
        );
        assert_eq!(fs::read(store.path()).unwrap(), good);
    }
    #[test]
    fn bad_ini_remains_byte_identical() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.ini");
        let store = ConfigStore::new(&path);
        fs::write(&path, b"[ui\nbgColor=@Variant(\\0)").unwrap();
        let before = fs::read(&path).unwrap();
        assert!(store.load().is_err());
        assert!(store.save(&Config::default()).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}
