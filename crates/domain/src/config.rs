use crate::{Color, Rect};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const FLOATING_WINDOW_PADDING_PX: i32 = 6;
pub const MARKET_BREADTH_POPUP_DEFAULT_WIDTH_PX: i32 = 860;
pub const MARKET_BREADTH_POPUP_DEFAULT_HEIGHT_PX: i32 = 715;
pub const DAILY_KLINE_MA_PERIODS: [i32; 7] = [5, 10, 20, 30, 60, 120, 250];

/// 已持久化的逻辑列编号。只能向末尾追加，不能重排或复用编号。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(i32)]
pub enum QuoteColumn {
    Code = 0,
    Name = 1,
    Price = 2,
    Pct = 3,
    Change = 4,
    Indicator = 5,
    Cost = 6,
    CostPct = 7,
    BreakevenGain = 8,
    RiseSpeed = 9,
}
impl QuoteColumn {
    pub const COUNT: usize = 10;
    pub const ALL: [Self; 10] = [
        Self::Code,
        Self::Name,
        Self::Price,
        Self::Pct,
        Self::Change,
        Self::Indicator,
        Self::Cost,
        Self::CostPct,
        Self::BreakevenGain,
        Self::RiseSpeed,
    ];
    pub const fn id(self) -> i32 {
        self as i32
    }
    pub fn from_id(id: i32) -> Option<Self> {
        Self::ALL.into_iter().find(|column| column.id() == id)
    }
    pub const fn default_visible(self) -> bool {
        matches!(self, Self::Name | Self::Price | Self::Pct | Self::RiseSpeed)
    }
}

mod int_key_map {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
    use std::collections::BTreeMap;
    pub fn serialize<S, V>(value: &BTreeMap<i32, V>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        V: Serialize,
    {
        value
            .iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect::<BTreeMap<_, _>>()
            .serialize(serializer)
    }
    pub fn deserialize<'de, D, V>(deserializer: D) -> Result<BTreeMap<i32, V>, D::Error>
    where
        D: Deserializer<'de>,
        V: serde::Deserialize<'de>,
    {
        let keyed = BTreeMap::<String, V>::deserialize(deserializer)?;
        keyed
            .into_iter()
            .map(|(key, value)| {
                key.parse::<i32>()
                    .map(|key| (key, value))
                    .map_err(D::Error::custom)
            })
            .collect()
    }
}

/// 完整设置按职责分组；各分组均可独立读取和持久化。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub network: NetworkConfig,
    pub tdx: TdxConfig,
    pub refresh: RefreshConfig,
    pub appearance: AppearanceConfig,
    pub chart: ChartConfig,
    pub interaction: InteractionConfig,
    pub watch: WatchConfig,
    pub sync: SyncConfig,
    pub update: UpdateConfig,
    pub log: LogConfig,
    pub alert_rules: Vec<crate::AlertRule>,
}
/// 便于旧应用层逐步迁移的别名，与 `Config` 完全相同。
pub type AppConfig = Config;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkConfig {
    pub user_agent_mode: String,
    pub user_agent: String,
    pub network_interface: String,
    pub proxy_type: String,
    pub proxy_host: String,
    pub proxy_port: i32,
    pub proxy_user: String,
    pub proxy_password: String,
}
impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            user_agent_mode: "random".into(),
            user_agent: default_chrome100_user_agent().into(),
            network_interface: String::new(),
            proxy_type: "none".into(),
            proxy_host: String::new(),
            proxy_port: 0,
            proxy_user: String::new(),
            proxy_password: String::new(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NetworkConfigError {
    #[error("已启用代理，请填写代理主机")]
    MissingProxyHost,
    #[error("已启用代理，端口必须为 1–65535")]
    InvalidProxyPort,
}

impl NetworkConfig {
    pub fn validate(&self) -> Result<(), NetworkConfigError> {
        if self.network_interface.trim().is_empty()
            && matches!(self.proxy_type.as_str(), "http" | "socks5")
        {
            if self.proxy_host.trim().is_empty() {
                return Err(NetworkConfigError::MissingProxyHost);
            }
            if !(1..=65535).contains(&self.proxy_port) {
                return Err(NetworkConfigError::InvalidProxyPort);
            }
        }
        Ok(())
    }

    /// 绑定网卡与代理互斥；保留代理地址与凭据，便于切回自动路由。
    pub fn normalize(&mut self) {
        self.network_interface = self.network_interface.trim().into();
        self.proxy_type = match self.proxy_type.trim().to_ascii_lowercase().as_str() {
            "http" => "http",
            "socks" | "socks5" => "socks5",
            _ => "none",
        }
        .into();
        if !(0..=65535).contains(&self.proxy_port) {
            self.proxy_port = 0;
        }
        if !self.network_interface.is_empty() {
            self.proxy_type = "none".into();
        }
        self.proxy_host = self.proxy_host.trim().into();
        self.user_agent_mode = normalize_user_agent_mode(&self.user_agent_mode).into();
        self.user_agent = self.user_agent.trim().into();
        if self.user_agent.is_empty() {
            self.user_agent = default_chrome100_user_agent().into();
        }
    }
    /// 旧文件仅有 UA、没有模式时保持旧行为；新安装默认随机预设。
    pub fn migrate_user_agent_mode(
        &mut self,
        stored_mode: Option<&str>,
        stored_agent: Option<&str>,
    ) {
        self.user_agent_mode = stored_mode
            .map(normalize_user_agent_mode)
            .unwrap_or(if stored_agent.is_some() {
                "custom"
            } else {
                "random"
            })
            .into();
        if let Some(agent) = stored_agent {
            self.user_agent = agent.into();
        }
        self.normalize();
    }
    /// 外层在进程启动时传入一次随机种子，并保存结果，所有请求复用它。
    /// 此方法不访问随机源、时钟或环境，重复传入同一输入可重现结果。
    pub fn session_user_agent(&self, seed: u64) -> SessionUserAgent {
        let value = if normalize_user_agent_mode(&self.user_agent_mode) == "custom" {
            let agent = self.user_agent.trim();
            if agent.is_empty() {
                default_chrome100_user_agent()
            } else {
                agent
            }
        } else {
            let presets = builtin_user_agent_presets();
            presets[(seed % presets.len() as u64) as usize]
        };
        SessionUserAgent(value.into())
    }
    pub fn proxy_active(&self) -> bool {
        self.network_interface.trim().is_empty()
            && matches!(self.proxy_type.as_str(), "http" | "socks5")
            && !self.proxy_host.trim().is_empty()
            && (1..=65535).contains(&self.proxy_port)
    }
}

/// 一次启动选定的 UA；不随请求、配置刷新或线程切换再次随机。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionUserAgent(String);
impl SessionUserAgent {
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn into_string(self) -> String {
        self.0
    }
}
impl AsRef<str> for SessionUserAgent {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TdxConfig {
    pub quote_source: String,
    pub user_id: String,
    pub token: String,
    pub remember_token: bool,
    pub main_auto_select: bool,
    pub ex_auto_select: bool,
    pub main_server: String,
    pub ex_server: String,
    pub main_server_pool: Vec<String>,
    pub ex_server_pool: Vec<String>,
}
impl Default for TdxConfig {
    fn default() -> Self {
        Self {
            quote_source: "tdx".into(),
            user_id: String::new(),
            token: String::new(),
            remember_token: false,
            main_auto_select: true,
            ex_auto_select: true,
            main_server: String::new(),
            ex_server: String::new(),
            main_server_pool: Vec::new(),
            ex_server_pool: Vec::new(),
        }
    }
}
impl TdxConfig {
    pub fn normalize(&mut self) {
        self.quote_source = "tdx".into();
        self.user_id = self.user_id.trim().into();
        self.main_server = self.main_server.trim().into();
        self.ex_server = self.ex_server.trim().into();
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RefreshConfig {
    pub poll_ms: i32,
    pub quote_snapshot_secs: i32,
    pub timeline_chart_refresh_secs: i32,
    pub daily_kline_refresh_secs: i32,
    pub market_breadth_refresh_secs: i32,
    pub hot_rank_poll_secs: i32,
    pub debug_ignore_trading_time: bool,
}
impl Default for RefreshConfig {
    fn default() -> Self {
        Self {
            poll_ms: 1000,
            quote_snapshot_secs: 3,
            timeline_chart_refresh_secs: 10,
            daily_kline_refresh_secs: 2,
            market_breadth_refresh_secs: 10,
            hot_rank_poll_secs: 60,
            debug_ignore_trading_time: false,
        }
    }
}
impl RefreshConfig {
    pub fn normalize(&mut self) {
        self.poll_ms = self.poll_ms.max(500);
        self.quote_snapshot_secs = self.quote_snapshot_secs.clamp(1, 300);
        self.timeline_chart_refresh_secs = self.timeline_chart_refresh_secs.clamp(1, 3600);
        self.daily_kline_refresh_secs = self.daily_kline_refresh_secs.clamp(1, 300);
        self.market_breadth_refresh_secs = self.market_breadth_refresh_secs.clamp(10, 3600);
        self.hot_rank_poll_secs = self.hot_rank_poll_secs.clamp(10, 3600);
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    pub opacity: f64,
    pub startup_show_floating_window: bool,
    pub language: String,
    pub simple_mode_enabled: bool,
    pub blink_reminder_enabled: bool,
    pub tray_tooltip_enabled: bool,
    pub floating_window_always_on_top: bool,
    pub transparent_background_enabled: bool,
    pub transparent_background_opacity: i32,
    pub floating_window_font_family: String,
    pub floating_window_font_size: i32,
    pub floating_window_font_bold: bool,
    pub show_header: bool,
    pub show_grid: bool,
    pub grid_color: Color,
    pub bg_color: Color,
    pub text_color: Color,
    pub cost_line_color: Color,
    pub up_color: Color,
    pub down_color: Color,
    pub flat_color: Color,
    #[serde(with = "int_key_map")]
    pub visible_columns: BTreeMap<i32, bool>,
    pub column_order: Vec<i32>,
    #[serde(with = "int_key_map")]
    pub column_max_widths: BTreeMap<i32, i32>,
    #[serde(with = "int_key_map")]
    pub column_widths: BTreeMap<i32, i32>,
    pub terminal_visible_columns: Vec<i32>,
    pub terminal_column_order: Vec<i32>,
    #[serde(with = "int_key_map")]
    pub terminal_column_widths: BTreeMap<i32, i32>,
    pub terminal_tone_columns: Vec<i32>,
    pub terminal_show_header: bool,
    pub terminal_show_borders: bool,
    pub terminal_show_grid: bool,
    pub terminal_bold: bool,
    pub terminal_color_enabled: bool,
    /// Optional new single-choice value; `None` means migrate legacy settings.
    #[serde(default)]
    pub terminal_disguise_choice: Option<String>,
    /// Retained only to migrate configurations written before the single-choice setting.
    pub terminal_disguise_enabled: Option<bool>,
    /// Retained only to migrate configurations written before the single-choice setting.
    pub terminal_disguise_mode: String,
    pub terminal_page_shortcut_modifier: String,
    pub terminal_theme: String,
    pub floating_window_padding_px: f64,
    pub tray_icon_path: String,
    pub window_rect: Rect,
    pub market_breadth_window_rect: Rect,
    pub chart_window_rect: Rect,
    /// Stable display UUID paired with each saved window rectangle.
    pub window_rect_display: String,
    pub market_breadth_window_rect_display: String,
    pub chart_window_rect_display: String,
}
impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            opacity: 0.9,
            startup_show_floating_window: true,
            language: "auto".into(),
            simple_mode_enabled: false,
            blink_reminder_enabled: false,
            tray_tooltip_enabled: false,
            floating_window_always_on_top: true,
            transparent_background_enabled: true,
            transparent_background_opacity: 60,
            floating_window_font_family: default_floating_window_font_family().into(),
            floating_window_font_size: 0,
            floating_window_font_bold: false,
            show_header: false,
            show_grid: false,
            grid_color: Color::rgba(255, 255, 255, 80),
            bg_color: Color::rgba(18, 18, 18, 190),
            text_color: Color::rgb(245, 245, 245),
            cost_line_color: Color::rgb(214, 104, 35),
            up_color: Color::rgb(255, 64, 64),
            down_color: Color::rgb(60, 200, 100),
            flat_color: Color::rgb(245, 245, 245),
            visible_columns: QuoteColumn::ALL
                .into_iter()
                .map(|c| (c.id(), c.default_visible()))
                .collect(),
            column_order: QuoteColumn::ALL.into_iter().map(QuoteColumn::id).collect(),
            column_max_widths: QuoteColumn::ALL.into_iter().map(|c| (c.id(), 0)).collect(),
            column_widths: BTreeMap::new(),
            terminal_visible_columns: vec![1, 2, 3],
            terminal_column_order: QuoteColumn::ALL.into_iter().map(QuoteColumn::id).collect(),
            terminal_column_widths: BTreeMap::from([(1, 16), (2, 12), (3, 12)]),
            terminal_tone_columns: QuoteColumn::ALL.into_iter().map(QuoteColumn::id).collect(),
            terminal_show_header: true,
            terminal_show_borders: true,
            terminal_show_grid: false,
            terminal_bold: false,
            terminal_color_enabled: true,
            terminal_disguise_choice: Some("blank".into()),
            terminal_disguise_enabled: None,
            terminal_disguise_mode: "blank".into(),
            terminal_page_shortcut_modifier: "alt".into(),
            terminal_theme: "auto".into(),
            floating_window_padding_px: f64::from(FLOATING_WINDOW_PADDING_PX),
            tray_icon_path: String::new(),
            window_rect: Rect::new(120, 120, 760, 280),
            market_breadth_window_rect: Rect::default(),
            chart_window_rect: Rect::new(120, 120, 810, 587),
            window_rect_display: String::new(),
            market_breadth_window_rect_display: String::new(),
            chart_window_rect_display: String::new(),
        }
    }
}
impl AppearanceConfig {
    pub fn effective_terminal_disguise_choice(&self) -> &'static str {
        if let Some(choice) = self.terminal_disguise_choice.as_deref() {
            normalize_terminal_disguise_choice(choice)
        } else if self.terminal_disguise_enabled == Some(false) {
            "off"
        } else {
            normalize_terminal_disguise_choice(&self.terminal_disguise_mode)
        }
    }

    pub fn normalize(&mut self) {
        self.chart_window_rect = crate::normalize_chart_window_rect(self.chart_window_rect);
        self.opacity = clamp_finite(self.opacity, 0.2, 1.0, 0.9);
        self.language = normalize_language(&self.language).into();
        self.terminal_disguise_mode =
            normalize_terminal_disguise_choice(&self.terminal_disguise_mode).into();
        self.terminal_disguise_choice = Some(self.effective_terminal_disguise_choice().into());
        self.terminal_page_shortcut_modifier = match self
            .terminal_page_shortcut_modifier
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "ctrl_alt" => "ctrl_alt",
            "function_keys" => "function_keys",
            _ => "alt",
        }
        .into();
        self.terminal_theme = match self.terminal_theme.trim().to_ascii_lowercase().as_str() {
            "light" => "light",
            "dark" => "dark",
            "custom" => "custom",
            _ => "auto",
        }
        .into();
        self.transparent_background_opacity = self.transparent_background_opacity.clamp(0, 100);
        self.floating_window_font_family = self.floating_window_font_family.trim().into();
        self.floating_window_font_size = self.floating_window_font_size.clamp(0, 72);
        self.floating_window_padding_px = if self.floating_window_padding_px.is_finite() {
            self.floating_window_padding_px.max(0.0)
        } else {
            f64::from(FLOATING_WINDOW_PADDING_PX)
        };
        self.column_order = normalized_column_order(&self.column_order);
        self.visible_columns
            .retain(|id, _| QuoteColumn::from_id(*id).is_some());
        self.column_max_widths
            .retain(|id, _| QuoteColumn::from_id(*id).is_some());
        self.column_widths
            .retain(|id, width| QuoteColumn::from_id(*id).is_some() && *width > 0);
        for column in QuoteColumn::ALL {
            self.visible_columns
                .entry(column.id())
                .or_insert(column.default_visible());
            let width = self.column_max_widths.entry(column.id()).or_insert(0);
            *width = (*width).max(0);
        }
        let mut seen = std::collections::BTreeSet::new();
        self.terminal_visible_columns
            .retain(|id| QuoteColumn::from_id(*id).is_some() && seen.insert(*id));
        if self.terminal_visible_columns.is_empty() {
            self.terminal_visible_columns = vec![
                QuoteColumn::Name.id(),
                QuoteColumn::Price.id(),
                QuoteColumn::Pct.id(),
            ];
        }
        self.terminal_column_order = normalized_column_order(&self.terminal_column_order);
        self.terminal_column_widths
            .retain(|id, width| QuoteColumn::from_id(*id).is_some() && *width >= 4);
        for width in self.terminal_column_widths.values_mut() {
            *width = (*width).min(60);
        }
        seen.clear();
        self.terminal_tone_columns
            .retain(|id| QuoteColumn::from_id(*id).is_some() && seen.insert(*id));
    }
    pub fn visible_logical_columns(&self) -> Vec<QuoteColumn> {
        normalized_column_order(&self.column_order)
            .into_iter()
            .filter_map(QuoteColumn::from_id)
            .filter(|column| {
                self.visible_columns
                    .get(&column.id())
                    .copied()
                    .unwrap_or(column.default_visible())
            })
            .collect()
    }
}

fn normalize_terminal_disguise_choice(value: &str) -> &'static str {
    match value.trim().to_ascii_lowercase().as_str() {
        "off" => "off",
        "processes" => "processes",
        "simple" => "simple",
        _ => "blank",
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartConfig {
    pub timeline_chart_enabled: bool,
    pub timeline_chart_hover_delay_ms: i32,
    pub daily_kline_days: i32,
    pub daily_kline_ma_periods: Vec<i32>,
    pub market_breadth_enabled: bool,
    pub timeline_chart_fixed_range_enabled: bool,
    pub timeline_chart_candle_style: String,
    /// K 线复权方式：`forward` 前复权、`none` 除权、`backward` 后复权。
    pub timeline_chart_adjustment: String,
    pub timeline_chart_bg_color: Color,
    pub timeline_chart_grid_color: Color,
    pub timeline_chart_price_line_color: Color,
    pub timeline_chart_avg_line_color: Color,
    /// 分时价格线与均价线的线宽（像素）。
    pub timeline_chart_price_line_width: f64,
    pub timeline_chart_avg_line_width: f64,
    pub timeline_chart_text_color: Color,
    pub timeline_chart_up_color: Color,
    pub timeline_chart_down_color: Color,
}
impl Default for ChartConfig {
    fn default() -> Self {
        Self {
            timeline_chart_enabled: true,
            timeline_chart_hover_delay_ms: 500,
            daily_kline_days: 60,
            daily_kline_ma_periods: vec![5, 10, 20, 30],
            market_breadth_enabled: true,
            timeline_chart_fixed_range_enabled: false,
            timeline_chart_candle_style: "hollow".into(),
            timeline_chart_adjustment: "forward".into(),
            timeline_chart_bg_color: Color::rgba(14, 18, 24, 238),
            timeline_chart_grid_color: Color::rgba(255, 255, 255, 45),
            timeline_chart_price_line_color: Color::rgb(60, 178, 239),
            timeline_chart_avg_line_color: Color::rgb(229, 194, 104),
            timeline_chart_price_line_width: 1.,
            timeline_chart_avg_line_width: 0.8,
            timeline_chart_text_color: Color::rgb(236, 240, 245),
            timeline_chart_up_color: Color::rgb(255, 89, 94),
            timeline_chart_down_color: Color::rgb(78, 186, 112),
        }
    }
}
impl ChartConfig {
    pub fn normalize(&mut self) {
        self.timeline_chart_hover_delay_ms = self.timeline_chart_hover_delay_ms.clamp(0, 10000);
        self.daily_kline_days = self.daily_kline_days.clamp(1, 800);
        self.daily_kline_ma_periods =
            normalize_daily_kline_ma_periods(&self.daily_kline_ma_periods);
        self.timeline_chart_candle_style =
            normalize_timeline_candle_style(&self.timeline_chart_candle_style).into();
        self.timeline_chart_adjustment =
            normalize_kline_adjustment(&self.timeline_chart_adjustment).into();
        self.timeline_chart_price_line_width =
            normalize_line_width(self.timeline_chart_price_line_width, 1.);
        self.timeline_chart_avg_line_width =
            normalize_line_width(self.timeline_chart_avg_line_width, 0.8);
    }
}

/// 线宽限制在 0.5–4 像素；非有限值回落到默认值。
fn normalize_line_width(value: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.5, 4.)
    } else {
        fallback
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InteractionConfig {
    pub hotkey: String,
    pub market_breadth_hotkey: String,
    pub hover_reading_enabled: bool,
    pub hover_reading_delay_secs: f64,
    pub hover_reading_ui_mode: String,
    pub hover_reading_transparent_background_enabled: bool,
    pub mouse_passthrough_enabled: bool,
    pub mouse_passthrough_activation_key: String,
    pub global_right_click_close: bool,
    pub floating_window_double_click_stock_detail: bool,
    pub group_switch_hotkey_prefix: String,
    pub privacy_hotkey: String,
    pub peek_hotkey: String,
}
impl Default for InteractionConfig {
    fn default() -> Self {
        Self {
            hotkey: String::new(),
            market_breadth_hotkey: String::new(),
            hover_reading_enabled: true,
            hover_reading_delay_secs: 1.0,
            hover_reading_ui_mode: "dark".into(),
            hover_reading_transparent_background_enabled: true,
            mouse_passthrough_enabled: false,
            mouse_passthrough_activation_key: "ctrl".into(),
            global_right_click_close: true,
            floating_window_double_click_stock_detail: true,
            group_switch_hotkey_prefix: String::new(),
            privacy_hotkey: "Ctrl+Shift+H".into(),
            peek_hotkey: "Ctrl+Shift+Space".into(),
        }
    }
}
impl InteractionConfig {
    pub fn normalize(&mut self) {
        self.hover_reading_delay_secs = clamp_finite(self.hover_reading_delay_secs, 0.1, 60.0, 1.0);
        self.hover_reading_ui_mode =
            normalize_hover_reading_ui_mode(&self.hover_reading_ui_mode).into();
        self.mouse_passthrough_activation_key =
            normalize_mouse_passthrough_activation_key(&self.mouse_passthrough_activation_key)
                .into();
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchConfig {
    pub group_all_position: i32,
    pub all_group_show_ungrouped_only: bool,
    pub hot_rank_enabled: bool,
    pub hot_rank_flip_secs: f64,
    pub hot_sector_visible: bool,
    pub hot_sector_count: i32,
    pub hot_sector_sort_field: String,
    pub hot_sector_sort_order: String,
    pub hot_concept_visible: bool,
    pub hot_concept_count: i32,
    pub hot_concept_sort_field: String,
    pub hot_concept_sort_order: String,
}
impl Default for WatchConfig {
    fn default() -> Self {
        Self {
            group_all_position: 0,
            all_group_show_ungrouped_only: true,
            hot_rank_enabled: false,
            hot_rank_flip_secs: 2.6,
            hot_sector_visible: true,
            hot_sector_count: 5,
            hot_sector_sort_field: "mainnetinflow".into(),
            hot_sector_sort_order: "desc".into(),
            hot_concept_visible: true,
            hot_concept_count: 5,
            hot_concept_sort_field: "mainnetinflow".into(),
            hot_concept_sort_order: "desc".into(),
        }
    }
}
impl WatchConfig {
    pub fn normalize(&mut self) {
        self.group_all_position = self.group_all_position.max(0);
        self.hot_rank_flip_secs = clamp_finite(self.hot_rank_flip_secs, 0.5, 60.0, 2.6);
        self.hot_sector_count = self.hot_sector_count.max(1);
        self.hot_concept_count = self.hot_concept_count.max(1);
        self.hot_sector_sort_field =
            normalize_hot_rank_sort_field(&self.hot_sector_sort_field).into();
        self.hot_concept_sort_field =
            normalize_hot_rank_sort_field(&self.hot_concept_sort_field).into();
        self.hot_sector_sort_order =
            normalize_hot_rank_sort_order(&self.hot_sector_sort_order).into();
        self.hot_concept_sort_order =
            normalize_hot_rank_sort_order(&self.hot_concept_sort_order).into();
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncConfig {
    pub gist_token: String,
    pub gist_id: String,
    /// 保留旧本地 ISO 时间字符串，避免迁移时改变显示与冲突判断。
    pub gist_last_sync_time: String,
    pub gist_remote_updated_at: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateConfig {
    pub accept_beta_updates: bool,
    pub auto_check_updates: bool,
}
impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            accept_beta_updates: false,
            auto_check_updates: true,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogConfig {
    pub enabled: bool,
    pub level: String,
}
impl Default for LogConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            level: "info".into(),
        }
    }
}
impl LogConfig {
    pub fn normalize(&mut self) {
        self.level = normalize_log_level(&self.level).into();
    }
}

impl Config {
    /// 所有范围、互斥条件和旧模式字符串的唯一规范化入口。
    pub fn normalize(&mut self) {
        self.network.normalize();
        self.tdx.normalize();
        self.refresh.normalize();
        self.appearance.normalize();
        self.chart.normalize();
        self.interaction.normalize();
        self.watch.normalize();
        self.log.normalize();
        crate::normalize_alert_rules(&mut self.alert_rules);
    }
    pub fn normalized(mut self) -> Self {
        self.normalize();
        self
    }
    /// 持久化副本遵守令牌显式保存规则；运行时令牌不受影响。
    pub fn for_persistence(&self) -> Self {
        let mut copy = self.clone().normalized();
        if !copy.tdx.remember_token {
            copy.tdx.token.clear();
        }
        copy
    }
}

pub fn normalized_column_order(order: &[i32]) -> Vec<i32> {
    let mut result = Vec::with_capacity(QuoteColumn::COUNT);
    for id in order.iter().copied().chain(0..QuoteColumn::COUNT as i32) {
        if QuoteColumn::from_id(id).is_some() && !result.contains(&id) {
            result.push(id);
        }
    }
    result
}
pub fn normalize_daily_kline_ma_periods(periods: &[i32]) -> Vec<i32> {
    DAILY_KLINE_MA_PERIODS
        .into_iter()
        .filter(|period| periods.contains(period))
        .collect()
}
pub fn normalize_user_agent_mode(raw: &str) -> &'static str {
    if raw.trim().eq_ignore_ascii_case("custom") {
        "custom"
    } else {
        "random"
    }
}
pub fn normalize_timeline_candle_style(raw: &str) -> &'static str {
    if raw.trim().eq_ignore_ascii_case("solid") {
        "solid"
    } else {
        "hollow"
    }
}
/// K 线复权设置；未知值回落到默认的前复权。
pub fn normalize_kline_adjustment(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "none" => "none",
        "backward" => "backward",
        _ => "forward",
    }
}
pub fn normalize_hover_reading_ui_mode(raw: &str) -> &'static str {
    if raw.trim().eq_ignore_ascii_case("light") {
        "light"
    } else {
        "dark"
    }
}
pub fn normalize_hot_rank_sort_field(raw: &str) -> &'static str {
    if raw.trim().eq_ignore_ascii_case("pct") {
        "pct"
    } else {
        "mainnetinflow"
    }
}
pub fn normalize_hot_rank_sort_order(raw: &str) -> &'static str {
    if raw.trim().eq_ignore_ascii_case("asc") {
        "asc"
    } else {
        "desc"
    }
}
pub fn normalize_quote_source(_raw: &str) -> &'static str {
    "tdx"
}
pub fn normalize_language(raw: &str) -> &'static str {
    let language = raw.trim().to_ascii_lowercase();
    if language.starts_with("zh") {
        "zh_CN"
    } else if language.starts_with("en") {
        "en_US"
    } else {
        "auto"
    }
}
pub fn normalize_log_level(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "debug" => "debug",
        "warning" | "warn" => "warn",
        "error" => "error",
        _ => "info",
    }
}
pub fn normalize_mouse_passthrough_activation_key(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "shift" => "shift",
        "alt" => "alt",
        "command" if cfg!(target_os = "macos") => "command",
        _ => "ctrl",
    }
}
pub fn default_floating_window_font_family() -> &'static str {
    if cfg!(target_os = "macos") {
        "PingFang SC"
    } else if cfg!(target_os = "windows") {
        "Microsoft YaHei"
    } else {
        ""
    }
}
pub const fn default_chrome100_user_agent() -> &'static str {
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/100.0.4896.75 Safari/537.36"
}
pub const fn builtin_user_agent_presets() -> &'static [&'static str] {
    &[
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36",
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36",
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36",
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.6 Safari/605.1.15",
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.6 Safari/605.1.15",
    ]
}
fn clamp_finite(value: f64, minimum: f64, maximum: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.clamp(minimum, maximum)
    } else {
        fallback
    }
}
