//! 与具体 UI 无关的展示数据及用户动作。
//!
//! 金融计算由领域层完成。这里保存已计算的值、文字和操作能力，不引用 GPUI 类型。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use tokio::sync::{mpsc, watch};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tone {
    #[default]
    Neutral,
    Up,
    Down,
    Muted,
    Warning,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Cell {
    pub text: String,
    pub tone: Tone,
    pub value: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct QuoteRow {
    pub code: String,
    pub name: String,
    /// 稳定列 ID 对应的位置：代码、名称、价格、涨幅、涨额、指标、成本、成本收益、回本、涨速。
    pub cells: Vec<Cell>,
    pub is_index: bool,
    pub flash: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GroupView {
    pub name: String,
    pub codes: Vec<String>,
    pub is_all: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct WatchEntry {
    pub code: String,
    pub name: String,
    pub cost: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ColumnView {
    pub id: usize,
    pub title: String,
    pub visible: bool,
    pub max_width: f32,
    #[serde(default)]
    pub tone_enabled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FloatingStyle {
    pub opacity: f32,
    pub background: u32,
    pub foreground: u32,
    pub up: u32,
    pub down: u32,
    pub flat: u32,
    pub grid: u32,
    pub font_family: String,
    pub font_size: f32,
    pub bold: bool,
    pub padding: f32,
    pub row_height: f32,
    pub show_header: bool,
    pub show_grid: bool,
    pub transparent: bool,
    pub always_on_top: bool,
    pub mouse_passthrough: bool,
    pub activation_key: String,
    pub right_click_close: bool,
    pub double_click_detail: bool,
    pub hover_delay_ms: u64,
    pub hover_reading: bool,
    pub reading_delay_ms: u64,
    pub reading_dark: bool,
    pub reading_transparent: bool,
}

impl Default for FloatingStyle {
    fn default() -> Self {
        Self {
            opacity: 0.9,
            background: 0x121212be,
            foreground: 0xf5f5f5ff,
            up: 0xff4040ff,
            down: 0x3cc864ff,
            flat: 0xf5f5f5ff,
            grid: 0xffffff50,
            font_family: String::new(),
            font_size: 13.,
            bold: false,
            padding: 6.,
            row_height: 26.,
            show_header: false,
            show_grid: false,
            transparent: true,
            always_on_top: true,
            mouse_passthrough: false,
            activation_key: "ctrl".into(),
            right_click_close: true,
            double_click_detail: true,
            hover_delay_ms: 500,
            hover_reading: true,
            reading_delay_ms: 1000,
            reading_dark: true,
            reading_transparent: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WindowRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalDisguiseMode {
    Off,
    #[default]
    Blank,
    Processes,
    Simple,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageShortcutModifier {
    #[default]
    Alt,
    CtrlAlt,
    FunctionKeys,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalTheme {
    #[default]
    Auto,
    Light,
    Dark,
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalStyle {
    pub show_header: bool,
    pub show_borders: bool,
    pub show_grid: bool,
    pub bold: bool,
    pub color_enabled: bool,
    pub disguise_mode: TerminalDisguiseMode,
    pub page_shortcut_modifier: PageShortcutModifier,
    pub theme: TerminalTheme,
}

impl Default for TerminalStyle {
    fn default() -> Self {
        Self {
            show_header: true,
            show_borders: true,
            show_grid: false,
            bold: false,
            color_enabled: true,
            disguise_mode: TerminalDisguiseMode::Blank,
            page_shortcut_modifier: PageShortcutModifier::Alt,
            theme: TerminalTheme::Auto,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MarketSummary {
    pub up: Option<u32>,
    pub flat: Option<u32>,
    pub down: Option<u32>,
    pub limit_up: Option<u32>,
    pub limit_down: Option<u32>,
    pub turnover: Option<f64>,
    pub previous_turnover: Option<f64>,
    /// 服务端直接给出的较昨日变动；缺失时才回退到两个成交额相减。
    pub turnover_change: Option<f64>,
    pub forecast: Option<f64>,
    pub updated_at: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BreadthPoint {
    pub timestamp: i64,
    pub up: Option<u32>,
    pub down: Option<u32>,
    /// 平盘家数。上游趋势数据只给上涨/下跌，缺省表示“该来源不提供”，
    /// 不能按总数相减伪造，因此保持 None 并让界面显示 —
    #[serde(default)]
    pub flat: Option<u32>,
    pub limit_up: Option<u32>,
    pub limit_down: Option<u32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DistributionBucket {
    pub label: String,
    pub count: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RankedRow {
    pub code: String,
    pub name: String,
    pub price: Option<f64>,
    pub pct: Option<f64>,
    pub net_inflow: Option<f64>,
    pub year_pct: Option<f64>,
    pub market_cap: Option<f64>,
    pub turnover: Option<f64>,
    pub heat: Option<f64>,
    pub tags: Vec<String>,
    pub watched: bool,
    pub board: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LimitPoolSummaryView {
    pub up: Option<u32>,
    pub up_open: Option<u32>,
    pub up_previous: Option<u32>,
    pub down: Option<u32>,
    pub down_open: Option<u32>,
    pub down_previous: Option<u32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LimitPoolRow {
    pub code: String,
    pub name: String,
    pub pct: Option<f64>,
    pub price: Option<f64>,
    /// 成交额（元）
    #[serde(default)]
    pub turnover: Option<f64>,
    /// 首板 / 回封 / 跌停；未知形态留空
    pub streak: String,
    /// 当日曾开板后回封
    #[serde(default)]
    pub reopened: bool,
    pub first_time: String,
    pub last_time: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MarketView {
    pub summary: MarketSummary,
    pub timeline: Vec<BreadthPoint>,
    pub distribution: Vec<DistributionBucket>,
    pub indexes: Vec<QuoteRow>,
    pub sectors: Vec<RankedRow>,
    pub concepts: Vec<RankedRow>,
    pub hot_hour: Vec<RankedRow>,
    pub hot_day: Vec<RankedRow>,
    pub limit_up: Vec<LimitPoolRow>,
    pub limit_down: Vec<LimitPoolRow>,
    /// 涨跌停池的当日汇总（家数 / 曾开板 / 上一交易日）
    #[serde(default)]
    pub limit_pool_summary: LimitPoolSummaryView,
    pub loading: bool,
    pub error: Option<String>,
    /// 行业/概念榜单各自的失败原因，用于列表为空时给出明确提示。
    #[serde(default)]
    pub sectors_error: Option<String>,
    #[serde(default)]
    pub concepts_error: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChartPeriod {
    #[default]
    Timeline,
    Day,
    FiveDay,
    Week,
    Month,
}

impl ChartPeriod {
    pub const fn is_timeline(self) -> bool {
        matches!(self, Self::Timeline | Self::FiveDay)
    }
}

/// K 线复权方式。设置里以字符串持久化，这里是界面与端口共用的类型。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum KlineAdjustment {
    #[default]
    Forward,
    None,
    Backward,
}

impl KlineAdjustment {
    pub const ALL: [Self; 3] = [Self::Forward, Self::None, Self::Backward];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Forward => "forward",
            Self::None => "none",
            Self::Backward => "backward",
        }
    }

    pub fn from_id(raw: &str) -> Self {
        match mystocks_domain::normalize_kline_adjustment(raw) {
            "none" => Self::None,
            "backward" => Self::Backward,
            _ => Self::Forward,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Forward => "前复权",
            Self::None => "除权",
            Self::Backward => "后复权",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TimelineSession {
    pub date: String,
    pub begin_ms: i64,
    pub end_ms: i64,
    pub previous_close: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ChartTradePeriod {
    pub begin_ms: i64,
    pub end_ms: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TimelinePoint {
    pub timestamp: i64,
    pub label: String,
    pub price: f64,
    pub average: Option<f64>,
    pub volume: f64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Candle {
    pub timestamp: i64,
    pub label: String,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
    pub amount: Option<f64>,
    pub turnover: Option<f64>,
    pub pre_close: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChartStyle {
    pub background: u32,
    pub grid: u32,
    pub price: u32,
    pub average: u32,
    /// 分时价格线/均价线的线宽（逻辑像素）。
    pub price_width: f32,
    pub average_width: f32,
    pub foreground: u32,
    pub up: u32,
    pub down: u32,
    pub cost: u32,
    pub solid_candles: bool,
    /// K 线复权方式，取自设置。
    #[serde(default)]
    pub adjustment: KlineAdjustment,
    pub fixed_range: bool,
    pub default_count: usize,
    pub ma_periods: Vec<usize>,
}

impl Default for ChartStyle {
    fn default() -> Self {
        Self {
            background: 0x0e1218ee,
            grid: 0xffffff2d,
            price: 0x3cb2efff,
            average: 0xe5c268ff,
            price_width: 1.,
            average_width: 0.8,
            foreground: 0xecf0f5ff,
            up: 0xff595eff,
            down: 0x4eba70ff,
            cost: 0xd66823ff,
            solid_candles: false,
            adjustment: KlineAdjustment::default(),
            fixed_range: false,
            default_count: 60,
            ma_periods: vec![5, 10, 20, 30],
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ChartView {
    pub code: String,
    pub name: String,
    pub period: ChartPeriod,
    pub timeline: Vec<TimelinePoint>,
    pub trade_periods: Vec<ChartTradePeriod>,
    #[serde(default)]
    pub timeline_sessions: Vec<TimelineSession>,
    #[serde(default)]
    pub timeline_high: Option<f64>,
    #[serde(default)]
    pub timeline_low: Option<f64>,
    #[serde(default)]
    pub quote_updated_at_ms: Option<i64>,
    pub candles: Vec<Candle>,
    pub pre_close: Option<f64>,
    pub cost: Option<f64>,
    pub total_shares: Option<f64>,
    pub float_shares: Option<f64>,
    pub style: ChartStyle,
    pub loading: bool,
    pub error: Option<String>,
    pub generation: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum FieldKind {
    Bool,
    Text,
    Secret,
    Number { min: f64, max: f64, step: f64 },
    Choice { options: Vec<(String, String)> },
    Color,
    MultiChoice { options: Vec<(String, String)> },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SettingField {
    pub key: String,
    pub label: String,
    pub help: String,
    pub value: Value,
    pub kind: FieldKind,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SettingsSection {
    pub id: String,
    pub title: String,
    pub fields: Vec<SettingField>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SettingsNotice {
    pub sequence: u64,
    pub message: String,
    pub is_error: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SettingsView {
    pub sections: Vec<SettingsSection>,
    #[serde(default)]
    pub alert_rules: Vec<mystocks_domain::AlertRule>,
    pub watchlist: Vec<WatchEntry>,
    pub indexes: Vec<WatchEntry>,
    pub available_indexes: Vec<WatchEntry>,
    pub groups: Vec<GroupView>,
    pub search_results: Vec<WatchEntry>,
    pub search_loading: bool,
    #[serde(default)]
    pub search_error: Option<String>,
    pub dirty: bool,
    pub status: String,
    /// 启动或手动检查发现远端 Gist 自选与本地基线不一致。
    #[serde(default)]
    pub sync_conflict: bool,
    /// 正在进行的测速方向；两者都为 false 表示空闲。界面据此禁用按钮并
    /// 在对应按钮上显示“正在测速…”，而不是让点击看起来毫无反应。
    #[serde(default)]
    pub probe_main_pending: bool,
    #[serde(default)]
    pub probe_extended_pending: bool,
    #[serde(default)]
    pub notice: Option<SettingsNotice>,
    /// FIFO setting commands processed by the runtime, including rejected/no-op edits.
    #[serde(default)]
    pub last_setting_receipt: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ConstituentView {
    pub code: String,
    pub name: String,
    pub rows: Vec<RankedRow>,
    pub loading: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub enum StartupState {
    #[default]
    Preparing,
    Connecting {
        extended: bool,
        message: String,
    },
    Failed {
        message: String,
    },
    Ready,
    Offline,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateInstallStage {
    #[default]
    Preparing,
    Extracting,
    PreparingRestart,
    StartingHelper,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInstallProgress {
    pub stage: UpdateInstallStage,
    pub completed_bytes: u64,
    pub total_bytes: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UpdateView {
    pub checking: bool,
    pub available: bool,
    pub version: String,
    pub notes: String,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub speed_bytes_per_second: u64,
    pub downloading: bool,
    pub installing: bool,
    #[serde(default)]
    pub install_progress: Option<UpdateInstallProgress>,
    pub error: Option<String>,
    pub path: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Visibility {
    pub floating: bool,
    pub market: bool,
    pub settings: bool,
    pub chart: bool,
    pub hover_chart: bool,
    pub constituents: bool,
    pub update: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AppSnapshot {
    pub revision: u64,
    /// Session-local bounded log; sequence is never reset by clearing the list.
    #[serde(default)]
    pub alert_events: Vec<mystocks_domain::AlertEvent>,
    #[serde(default)]
    pub alert_sequence: u64,
    pub startup: StartupState,
    pub visibility: Visibility,
    pub language: String,
    pub active_group: String,
    pub groups: Vec<GroupView>,
    pub rows: Vec<QuoteRow>,
    pub columns: Vec<ColumnView>,
    #[serde(default)]
    pub terminal_columns: Vec<ColumnView>,
    #[serde(default)]
    pub terminal_tone_columns: Vec<i32>,
    pub floating_style: FloatingStyle,
    #[serde(default)]
    pub terminal_style: TerminalStyle,
    pub committed_settings: Vec<SettingsSection>,
    pub floating_rect: Option<WindowRect>,
    #[serde(default)]
    pub floating_display: String,
    pub position_reset_revision: u64,
    pub market_rect: Option<WindowRect>,
    #[serde(default)]
    pub market_display: String,
    pub chart_rect: Option<WindowRect>,
    #[serde(default)]
    pub chart_display: String,
    pub market: MarketView,
    pub chart: ChartView,
    pub hover_chart: ChartView,
    #[serde(default)]
    pub hover_chart_source: Option<WindowKind>,
    pub constituents: ConstituentView,
    pub settings: SettingsView,
    pub update: UpdateView,
    pub status: String,
    pub error: Option<String>,
    pub quit: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowKind {
    Floating,
    Market,
    Settings,
    Chart,
    HoverChart,
    Constituents,
    Update,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum WatchMutation {
    Add(WatchEntry),
    Remove(String),
    SetCost {
        code: String,
        cost: Option<f64>,
    },
    Reorder(Vec<String>),
    Replace(Vec<WatchEntry>),
    SetIndexes(Vec<String>),
    SetGroupMember {
        group: String,
        code: String,
        checked: bool,
    },
    SetGroupMembers {
        group: String,
        codes: Vec<String>,
        checked: bool,
    },
    MoveGroupMember {
        group: String,
        code: String,
        delta: i32,
    },
    SaveGroups {
        groups: Vec<GroupView>,
        all_position: usize,
        ungrouped_only: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncChoice {
    Inspect,
    Upload,
    Download,
    Ignore,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum AlertMutation {
    Create {
        code: String,
    },
    Remove(u64),
    SetEnabled {
        id: u64,
        enabled: bool,
    },
    SetCondition {
        id: u64,
        condition: mystocks_domain::AlertCondition,
    },
    SetThreshold {
        id: u64,
        threshold: f64,
    },
    SetCooldown {
        id: u64,
        seconds: u64,
    },
    SetOneShot {
        id: u64,
        one_shot: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum UiCommand {
    MutateAlert(AlertMutation),
    ClearAlertEvents,
    RetryStartup,
    WorkOffline,
    Reload,
    Refresh,
    ToggleWindow(WindowKind),
    SetWindowVisible {
        window: WindowKind,
        visible: bool,
    },
    SaveWindowRect {
        window: WindowKind,
        rect: WindowRect,
        #[serde(default)]
        display: String,
    },
    ResetPosition,
    SelectGroup(String),
    OpenChart {
        code: String,
        name: String,
        period: ChartPeriod,
        hover: bool,
    },
    OpenHoverChart {
        code: String,
        name: String,
        source: WindowKind,
    },
    CloseHoverChart {
        source: WindowKind,
    },
    SetChartPeriod {
        period: ChartPeriod,
        hover: bool,
    },
    /// 切换 K 线复权方式：立即按新设置重载图表，并写入设置文件。
    SetChartAdjustment {
        adjustment: KlineAdjustment,
    },
    CloseChart {
        hover: bool,
    },
    OpenConstituents {
        code: String,
        name: String,
    },
    Search(String),
    MutateWatchlist(WatchMutation),
    SaveWatchlist,
    SetSetting {
        key: String,
        value: Value,
    },
    /// Same setting path, with a processing receipt for optimistic slider state.
    SetSettingWithReceipt {
        key: String,
        value: Value,
        receipt: u64,
    },
    SaveSettings,
    ExportDiagnostics,
    /// Explicit compatibility boundary; imports without modifying the source file.
    ImportLegacyWatchlist {
        path: String,
    },
    CloseSettings,
    CancelSettings,
    ProbeServers {
        extended: bool,
    },
    Sync(SyncChoice),
    CheckUpdates,
    DownloadUpdate {
        accelerated: bool,
    },
    CancelDownload,
    OpenDownload,
    OpenDirectory(String),
    DismissError,
    Quit,
}

/// 非阻塞界面句柄。更新使用 watch 合并快照，慢界面不会堆积所有行情帧。
#[derive(Clone)]
pub struct UiBridge {
    pub(crate) commands: mpsc::Sender<UiCommand>,
    pub(crate) snapshots: watch::Receiver<Arc<AppSnapshot>>,
}

impl UiBridge {
    /// 为嵌入式界面、回放和集成测试建立同一套通道，不依赖后台运行时。
    pub fn channel(
        initial: AppSnapshot,
        capacity: usize,
    ) -> (
        Self,
        mpsc::Receiver<UiCommand>,
        watch::Sender<Arc<AppSnapshot>>,
    ) {
        let (commands, receiver) = mpsc::channel(capacity.max(1));
        let (publisher, snapshots) = watch::channel(Arc::new(initial));
        (
            Self {
                commands,
                snapshots,
            },
            receiver,
            publisher,
        )
    }

    pub fn snapshot(&self) -> Arc<AppSnapshot> {
        self.snapshots.borrow().clone()
    }

    pub fn has_changed(&self) -> bool {
        self.snapshots.has_changed().unwrap_or(false)
    }

    pub fn take_snapshot(&mut self) -> Arc<AppSnapshot> {
        self.snapshots.borrow_and_update().clone()
    }

    pub fn send(&self, command: UiCommand) -> Result<(), String> {
        self.commands
            .try_send(command)
            .map_err(|error| format!("应用命令未送达：{error}"))
    }

    pub async fn send_async(&self, command: UiCommand) -> Result<(), String> {
        self.commands
            .send(command)
            .await
            .map_err(|error| format!("应用已退出：{error}"))
    }
}
