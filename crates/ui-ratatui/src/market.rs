//! Terminal market overview and board constituents, backed only by `AppSnapshot`.
//!
//! Integration: keep one `MarketState` and one `ConstituentState` in the event loop.
//! Dispatch page keys here before generic arrow/Tab handlers. Successful open commands
//! return `Navigation`; the caller owns page history and window visibility.
//!
//! Market keys: Tab / Shift-Tab cycle left pane, right pane, index grid. Left/Right
//! switch the focused pane's tabs; `[` / `]` always switch left tabs, `{` / `}` right
//! tabs (also Ctrl-[ / Ctrl-]). Up/Down or j/k select; Home/End and PageUp/PageDown
//! move through lists. `s` cycles the visible numeric sort column, `S` reverses it.
//! Enter opens a board's constituents or a stock/index chart; `c` opens constituents
//! for a board/index. `a` adds a stock to the watchlist, `x` removes it, Space toggles.
//! `r` refreshes. Constituents use the same list/sort/watch keys and Enter opens a chart.
//! Escape, global function keys, page transitions, and chart closing belong to the caller.
//!
//! At >=110 columns the body has two panes; smaller terminals stack them when tall,
//! or show the focused pane when short. The bottom grid always has the same logical
//! seven columns and two rows (slot 14 is blank). Narrow terminals show a horizontal
//! column window; focus the grid and use arrows to reveal the other fixed slots.
//! No floating-window or future terminal-style settings are read here. The default
//! entry points inherit the frame's base style; `*_with_styles` accept central styles.

use crossterm::event::{KeyCode, KeyModifiers};
use mystocks_application::ui::{
    AppSnapshot, BreadthPoint, ChartPeriod, LimitPoolRow, MarketSummary, MarketView, QuoteRow,
    RankedRow, UiBridge, UiCommand, WatchEntry, WatchMutation,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    symbols,
    text::{Line, Span},
    widgets::{
        Axis, Block, Borders, Cell, Chart, Dataset, GraphType, Paragraph, Row, Table, TableState,
        Wrap,
    },
};
use std::cmp::Ordering;

const MARKET_INDEX_COLUMNS: usize = 7;
const MARKET_INDEX_ROWS: usize = 2;
const LEFT_TABS: [&str; 4] = ["趋势", "分布", "涨停池", "跌停池"];
const RIGHT_TABS: [&str; 4] = ["热门板块", "热门概念", "1小时热度", "24小时热度"];
const INDEXES: [(&str, &str); 13] = [
    ("tdx:main:1:000001", "上证指数"),
    ("tdx:main:0:399001", "深证成指"),
    ("tdx:main:0:399006", "创业板指"),
    ("tdx:main:1:000680", "科创综指"),
    ("tdx:ex:27:HSI", "恒生指数"),
    ("tdx:ex:27:HZ5017", "恒生科技"),
    ("tdx:ex:10:USDCNH", "美元/人民币"),
    ("tdx:ex:12:A_IXIC", "纳斯达克综合"),
    ("tdx:ex:74:DJIA", "道琼斯BuyWrite"),
    ("tdx:main:1:880003", "平均股价"),
    ("tdx:ex:30:AUL8", "黄金主连"),
    ("tdx:ex:12:CNY0", "富时A50期指连续"),
    ("tdx:ex:17:BZ00W", "布油金融主连"),
];

/// Commands have already been sent when a navigation result is returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Navigation {
    Chart,
    Constituents,
}

/// All styles can be supplied by the terminal adapter's central theme controls.
#[derive(Clone, Copy, Debug)]
pub(super) struct MarketStyles {
    pub base: Style,
    pub muted: Style,
    pub up: Style,
    pub down: Style,
    pub flat: Style,
    pub limit_up: Style,
    pub limit_down: Style,
    pub accent: Style,
    pub error: Style,
    pub selected: Style,
}

impl Default for MarketStyles {
    fn default() -> Self {
        Self {
            base: Style::default(),
            muted: Style::default().add_modifier(Modifier::DIM),
            up: Style::default().fg(Color::Red),
            down: Style::default().fg(Color::Green),
            flat: Style::default(),
            limit_up: Style::default().fg(Color::Magenta),
            limit_down: Style::default().fg(Color::Rgb(252, 125, 2)),
            accent: Style::default().add_modifier(Modifier::BOLD),
            error: Style::default().fg(Color::Yellow),
            selected: Style::default().add_modifier(Modifier::REVERSED),
        }
    }
}

impl MarketStyles {
    fn change(self, value: Option<f64>) -> Style {
        match finite(value) {
            Some(value) if value > 0.0 => self.up,
            Some(value) if value < 0.0 => self.down,
            Some(_) => self.flat,
            None => self.muted,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Focus {
    #[default]
    Left,
    Right,
    Indexes,
}

#[derive(Clone, Copy, Debug, Default)]
struct Sort {
    column: usize,
    ascending: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct MarketState {
    left_tab: usize,
    right_tab: usize,
    focus: Focus,
    left_selected: [usize; 4],
    right_selected: [usize; 4],
    index_selected: usize,
    right_sort: [Sort; 4],
    pool_sort: [Sort; 2],
    message: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct ConstituentState {
    selected: usize,
    sort: Sort,
    code: String,
    message: Option<String>,
}

#[derive(Clone, Copy, Debug)]
enum Column {
    Pct,
    Price,
    Inflow,
    Year,
    Cap,
    Turnover,
    Heat,
}

impl Column {
    fn label(self) -> &'static str {
        match self {
            Self::Pct => "涨跌幅",
            Self::Price => "现价",
            Self::Inflow => "主力净流入",
            Self::Year => "今年涨幅",
            Self::Cap => "市值",
            Self::Turnover => "成交额",
            Self::Heat => "热度",
        }
    }

    fn value(self, row: &RankedRow) -> Option<f64> {
        finite(match self {
            Self::Pct => row.pct,
            Self::Price => row.price,
            Self::Inflow => row.net_inflow,
            Self::Year => row.year_pct,
            Self::Cap => row.market_cap,
            Self::Turnover => row.turnover,
            Self::Heat => row.heat,
        })
    }

    fn text(self, row: &RankedRow) -> String {
        let value = self.value(row);
        match self {
            Self::Pct | Self::Year => percent(value),
            Self::Inflow | Self::Cap | Self::Turnover => amount(value),
            Self::Price => number(value),
            Self::Heat => value.map(|v| format!("{v:.0}")).unwrap_or_else(missing),
        }
    }

    fn style(self, row: &RankedRow, styles: MarketStyles) -> Style {
        match self {
            Self::Pct | Self::Year | Self::Inflow => styles.change(self.value(row)),
            _ if self.value(row).is_none() => styles.muted,
            _ => styles.base,
        }
    }
}

const BOARD_COLUMNS: &[Column] = &[Column::Pct, Column::Inflow, Column::Year];
const HEAT_COLUMNS: &[Column] = &[Column::Pct, Column::Heat, Column::Price];
const DETAIL_COLUMNS: &[Column] = &[
    Column::Pct,
    Column::Price,
    Column::Cap,
    Column::Turnover,
    Column::Year,
];
const POOL_COLUMNS: &[Column] = &[Column::Pct, Column::Price, Column::Turnover];

fn rank_columns(tab: usize) -> &'static [Column] {
    if tab < 2 { BOARD_COLUMNS } else { HEAT_COLUMNS }
}

fn ranked_rows(market: &MarketView, tab: usize) -> &[RankedRow] {
    match tab {
        0 => &market.sectors,
        1 => &market.concepts,
        2 => &market.hot_hour,
        _ => &market.hot_day,
    }
}

fn pool_rows(market: &MarketView, tab: usize) -> &[LimitPoolRow] {
    if tab == 2 {
        &market.limit_up
    } else {
        &market.limit_down
    }
}

fn compare_numbers(a: Option<f64>, b: Option<f64>, ascending: bool) -> Ordering {
    match (finite(a), finite(b)) {
        (Some(a), Some(b)) if ascending => a.total_cmp(&b),
        (Some(a), Some(b)) => b.total_cmp(&a),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn sorted_rows<'a>(rows: &'a [RankedRow], columns: &[Column], sort: Sort) -> Vec<&'a RankedRow> {
    let column = columns[sort.column % columns.len()];
    let mut rows: Vec<_> = rows.iter().collect();
    rows.sort_by(|a, b| compare_numbers(column.value(a), column.value(b), sort.ascending));
    rows
}

fn sorted_pool(rows: &[LimitPoolRow], sort: Sort) -> Vec<&LimitPoolRow> {
    let value = |row: &LimitPoolRow| match sort.column % POOL_COLUMNS.len() {
        0 => row.pct,
        1 => row.price,
        _ => row.turnover,
    };
    let mut rows: Vec<_> = rows.iter().collect();
    rows.sort_by(|a, b| compare_numbers(value(a), value(b), sort.ascending));
    rows
}

fn left_count(snapshot: &AppSnapshot, state: &MarketState) -> usize {
    match state.left_tab {
        0 => snapshot.market.timeline.len(),
        1 => snapshot.market.distribution.len(),
        tab => pool_rows(&snapshot.market, tab).len(),
    }
}

fn move_selection(selected: &mut usize, key: KeyCode, count: usize) {
    let last = count.saturating_sub(1);
    *selected = (*selected).min(last);
    *selected = match key {
        KeyCode::Down | KeyCode::Char('j') => selected.saturating_add(1).min(last),
        KeyCode::Up | KeyCode::Char('k') => selected.saturating_sub(1),
        KeyCode::PageDown => selected.saturating_add(10).min(last),
        KeyCode::PageUp => selected.saturating_sub(10),
        KeyCode::Home => 0,
        KeyCode::End => last,
        _ => *selected,
    };
}

fn cycle(value: &mut usize, backwards: bool, count: usize) {
    *value = (*value + if backwards { count - 1 } else { 1 }) % count;
}

fn send(bridge: &UiBridge, command: UiCommand, message: &mut Option<String>) -> bool {
    match bridge.send(command) {
        Ok(()) => {
            *message = None;
            true
        }
        Err(error) => {
            *message = Some(format!("命令失败: {error}"));
            false
        }
    }
}

fn open(
    code: &str,
    name: &str,
    constituents: bool,
    bridge: &UiBridge,
    message: &mut Option<String>,
) -> Option<Navigation> {
    if code.trim().is_empty() {
        *message = Some("此条目缺少证券代码".into());
        return None;
    }
    let (command, navigation) = if constituents {
        (
            UiCommand::OpenConstituents {
                code: code.into(),
                name: name.into(),
            },
            Navigation::Constituents,
        )
    } else {
        (
            UiCommand::OpenChart {
                code: code.into(),
                name: name.into(),
                period: ChartPeriod::Timeline,
                hover: false,
            },
            Navigation::Chart,
        )
    };
    send(bridge, command, message).then_some(navigation)
}

fn watched(snapshot: &AppSnapshot, code: &str, row_watched: bool) -> bool {
    row_watched
        || snapshot
            .settings
            .watchlist
            .iter()
            .any(|item| item.code == code)
}

fn mutate_watch(
    key: KeyCode,
    code: &str,
    name: &str,
    is_watched: bool,
    bridge: &UiBridge,
    message: &mut Option<String>,
) {
    if code.trim().is_empty() {
        return;
    }
    let remove = key == KeyCode::Char('x') || (key == KeyCode::Char(' ') && is_watched);
    if key == KeyCode::Char('a') && is_watched {
        return;
    }
    let mutation = if remove {
        WatchMutation::Remove(code.into())
    } else {
        WatchMutation::Add(WatchEntry {
            code: code.into(),
            name: name.into(),
            cost: None,
        })
    };
    if send(bridge, UiCommand::MutateWatchlist(mutation), message) {
        *message = Some(
            if remove {
                "已请求移出自选"
            } else {
                "已请求加入自选"
            }
            .into(),
        );
    }
}

pub(super) fn handle_key(
    key: KeyCode,
    modifiers: KeyModifiers,
    snapshot: &AppSnapshot,
    bridge: &UiBridge,
    state: &mut MarketState,
) -> Option<Navigation> {
    // Global Ctrl shortcuts must remain available to the caller.
    if modifiers.intersects(KeyModifiers::ALT | KeyModifiers::SUPER)
        || (modifiers.contains(KeyModifiers::CONTROL) && !matches!(key, KeyCode::Char('[' | ']')))
    {
        return None;
    }
    match key {
        KeyCode::Tab | KeyCode::BackTab => {
            let back = key == KeyCode::BackTab || modifiers.contains(KeyModifiers::SHIFT);
            state.focus = match (state.focus, back) {
                (Focus::Left, false) | (Focus::Indexes, true) => Focus::Right,
                (Focus::Right, false) | (Focus::Left, true) => Focus::Indexes,
                _ => Focus::Left,
            };
        }
        KeyCode::Char('[' | ']') if modifiers.contains(KeyModifiers::CONTROL) => {
            cycle(&mut state.right_tab, key == KeyCode::Char('['), 4);
            state.focus = Focus::Right;
        }
        KeyCode::Char('[' | ']') => {
            cycle(&mut state.left_tab, key == KeyCode::Char('['), 4);
            state.focus = Focus::Left;
        }
        KeyCode::Char('{' | '}') => {
            cycle(&mut state.right_tab, key == KeyCode::Char('{'), 4);
            state.focus = Focus::Right;
        }
        KeyCode::Left | KeyCode::Right => match state.focus {
            Focus::Left => cycle(&mut state.left_tab, key == KeyCode::Left, 4),
            Focus::Right => cycle(&mut state.right_tab, key == KeyCode::Left, 4),
            Focus::Indexes => {
                if key == KeyCode::Left {
                    state.index_selected = state.index_selected.saturating_sub(1);
                } else {
                    state.index_selected = (state.index_selected + 1).min(INDEXES.len() - 1);
                }
            }
        },
        KeyCode::Char('s' | 'S') => {
            let (sort, selected, count) = match state.focus {
                Focus::Left if state.left_tab >= 2 => (
                    &mut state.pool_sort[state.left_tab - 2],
                    &mut state.left_selected[state.left_tab],
                    POOL_COLUMNS.len(),
                ),
                Focus::Right => (
                    &mut state.right_sort[state.right_tab],
                    &mut state.right_selected[state.right_tab],
                    rank_columns(state.right_tab).len(),
                ),
                _ => return None,
            };
            if key == KeyCode::Char('S') {
                sort.ascending = !sort.ascending;
            } else {
                cycle(&mut sort.column, false, count);
            }
            *selected = 0;
        }
        KeyCode::Enter | KeyCode::Char('c' | 'a' | 'x' | ' ') => match state.focus {
            Focus::Right => {
                let rows = sorted_rows(
                    ranked_rows(&snapshot.market, state.right_tab),
                    rank_columns(state.right_tab),
                    state.right_sort[state.right_tab],
                );
                let selected =
                    state.right_selected[state.right_tab].min(rows.len().saturating_sub(1));
                if let Some(row) = rows.get(selected) {
                    if key == KeyCode::Enter || key == KeyCode::Char('c') {
                        if key == KeyCode::Char('c') && !row.board {
                            return None;
                        }
                        return open(&row.code, &row.name, row.board, bridge, &mut state.message);
                    }
                    if !row.board {
                        mutate_watch(
                            key,
                            &row.code,
                            &row.name,
                            watched(snapshot, &row.code, row.watched),
                            bridge,
                            &mut state.message,
                        );
                    }
                }
            }
            Focus::Left if state.left_tab >= 2 => {
                let rows = sorted_pool(
                    pool_rows(&snapshot.market, state.left_tab),
                    state.pool_sort[state.left_tab - 2],
                );
                let selected =
                    state.left_selected[state.left_tab].min(rows.len().saturating_sub(1));
                if let Some(row) = rows.get(selected) {
                    if key == KeyCode::Enter {
                        return open(&row.code, &row.name, false, bridge, &mut state.message);
                    }
                    if key != KeyCode::Char('c') {
                        mutate_watch(
                            key,
                            &row.code,
                            &row.name,
                            watched(snapshot, &row.code, false),
                            bridge,
                            &mut state.message,
                        );
                    }
                }
            }
            Focus::Indexes if matches!(key, KeyCode::Enter | KeyCode::Char('c')) => {
                let (code, name) = INDEXES[state.index_selected.min(INDEXES.len() - 1)];
                return open(
                    code,
                    name,
                    key == KeyCode::Char('c'),
                    bridge,
                    &mut state.message,
                );
            }
            _ => {}
        },
        KeyCode::Char('r') => {
            send(bridge, UiCommand::Refresh, &mut state.message);
        }
        _ => {
            let count = left_count(snapshot, state);
            match state.focus {
                Focus::Left => move_selection(&mut state.left_selected[state.left_tab], key, count),
                Focus::Right => move_selection(
                    &mut state.right_selected[state.right_tab],
                    key,
                    ranked_rows(&snapshot.market, state.right_tab).len(),
                ),
                Focus::Indexes => {
                    state.index_selected = match key {
                        KeyCode::Up | KeyCode::Char('k') => state.index_selected.saturating_sub(7),
                        KeyCode::Down | KeyCode::Char('j') => {
                            (state.index_selected + 7).min(INDEXES.len() - 1)
                        }
                        KeyCode::Home => 0,
                        KeyCode::End => INDEXES.len() - 1,
                        _ => state.index_selected,
                    };
                }
            }
        }
    }
    None
}

fn sync_constituents(snapshot: &AppSnapshot, state: &mut ConstituentState) {
    if state.code != snapshot.constituents.code {
        state.code.clone_from(&snapshot.constituents.code);
        state.selected = 0;
        state.message = None;
    }
    state.selected = state
        .selected
        .min(snapshot.constituents.rows.len().saturating_sub(1));
}

pub(super) fn handle_constituents_key(
    key: KeyCode,
    modifiers: KeyModifiers,
    snapshot: &AppSnapshot,
    bridge: &UiBridge,
    state: &mut ConstituentState,
) -> Option<Navigation> {
    if modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        return None;
    }
    sync_constituents(snapshot, state);
    match key {
        KeyCode::Char('s') => {
            cycle(&mut state.sort.column, false, DETAIL_COLUMNS.len());
            state.selected = 0;
        }
        KeyCode::Char('S') => {
            state.sort.ascending = !state.sort.ascending;
            state.selected = 0;
        }
        KeyCode::Enter | KeyCode::Char('a' | 'x' | ' ') => {
            let rows = sorted_rows(&snapshot.constituents.rows, DETAIL_COLUMNS, state.sort);
            if let Some(row) = rows.get(state.selected) {
                if key == KeyCode::Enter {
                    return open(&row.code, &row.name, false, bridge, &mut state.message);
                }
                if !row.board {
                    mutate_watch(
                        key,
                        &row.code,
                        &row.name,
                        watched(snapshot, &row.code, row.watched),
                        bridge,
                        &mut state.message,
                    );
                }
            }
        }
        KeyCode::Char('r') => {
            let view = &snapshot.constituents;
            if !view.code.is_empty() {
                send(
                    bridge,
                    UiCommand::OpenConstituents {
                        code: view.code.clone(),
                        name: view.name.clone(),
                    },
                    &mut state.message,
                );
            }
        }
        _ => move_selection(&mut state.selected, key, snapshot.constituents.rows.len()),
    }
    None
}

#[cfg(test)]
pub(super) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    snapshot: &AppSnapshot,
    state: &mut MarketState,
) {
    draw_with_styles(frame, area, snapshot, state, MarketStyles::default());
}

pub(super) fn draw_with_styles(
    frame: &mut Frame<'_>,
    area: Rect,
    snapshot: &AppSnapshot,
    state: &mut MarketState,
    styles: MarketStyles,
) {
    if area.is_empty() {
        return;
    }
    frame.render_widget(Block::default().style(styles.base), area);
    let market = &snapshot.market;
    let wide = area.width >= 110;
    let summary_height = if area.height >= 26 { 6 } else { 5 };
    let grid_height = if area.height >= 32 {
        8
    } else if area.height >= 18 {
        6
    } else {
        0
    };
    let footer_height = if area.height >= 22 { 2 } else { 1 };
    let chunks = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(summary_height),
        Constraint::Min(1),
        Constraint::Length(grid_height),
        Constraint::Length(footer_height),
    ])
    .split(area);
    let status = if market.loading { "加载中…" } else { "" };
    let title = format!(
        "大盘行情  {}  更新于 {}",
        status,
        text(&market.summary.updated_at)
    );
    let error = state
        .message
        .as_deref()
        .or(market.error.as_deref())
        .or(snapshot.error.as_deref())
        .unwrap_or("");
    frame.render_widget(
        Paragraph::new(vec![
            Line::styled(title, styles.accent),
            Line::styled(error, styles.error),
        ]),
        chunks[0],
    );
    draw_summary(frame, chunks[1], market, styles);
    if wide {
        let body = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(chunks[2]);
        draw_left(frame, body[0], snapshot, state, styles);
        draw_right(frame, body[1], snapshot, state, styles);
    } else if chunks[2].height >= 18 {
        let body = Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(chunks[2]);
        draw_left(frame, body[0], snapshot, state, styles);
        draw_right(frame, body[1], snapshot, state, styles);
    } else if state.focus == Focus::Right {
        draw_right(frame, chunks[2], snapshot, state, styles);
    } else {
        draw_left(frame, chunks[2], snapshot, state, styles);
    }
    if grid_height > 0 {
        draw_indexes(frame, chunks[3], market, state, styles);
    }
    let hint = if area.width >= 110 {
        "Tab/Shift-Tab 焦点  ←/→ 标签/指数  [/] 左标签  {/} 右标签  ↑/↓ 选择  Enter 打开  c 成分股"
    } else {
        "Tab 焦点  ←/→ 标签/指数  [/] 左  {/} 右  ↑/↓ 选择  Enter 打开"
    };
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(hint),
            Line::from("s 排序列  S 升/降序  a/x 加/删自选  Space 切换自选  r 刷新  Esc 返回"),
        ])
        .style(styles.muted),
        chunks[4],
    );
}

fn draw_summary(frame: &mut Frame<'_>, area: Rect, market: &MarketView, styles: MarketStyles) {
    let summary = &market.summary;
    let block = Block::default()
        .title("涨跌家数 / 成交额")
        .borders(Borders::ALL);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let counts = [
        ("上涨", summary.up, styles.up),
        ("平盘", summary.flat, styles.flat),
        ("下跌", summary.down, styles.down),
        ("涨停", summary.limit_up, styles.limit_up),
        ("跌停", summary.limit_down, styles.limit_down),
    ];
    let change = finite(summary.turnover_change).or_else(|| {
        finite(summary.turnover)
            .zip(finite(summary.previous_turnover))
            .and_then(|(a, b)| finite(Some(a - b)))
    });
    let amounts = [
        ("当日成交额", summary.turnover, styles.base),
        ("昨日成交", summary.previous_turnover, styles.base),
        ("较昨日变动", change, styles.change(change)),
        (
            "预测全天",
            forecast(summary, market.timeline.last().map(|p| p.timestamp)),
            styles.base,
        ),
    ];
    if inner.width >= 70 && inner.height >= 4 {
        let rows = Layout::vertical([Constraint::Length(2), Constraint::Length(2)]).split(inner);
        let cells = Layout::horizontal([Constraint::Ratio(1, 5); 5]).split(rows[0]);
        for ((label, value, style), cell) in counts.into_iter().zip(cells.iter()) {
            frame.render_widget(
                Paragraph::new(vec![Line::from(label), Line::from(count(value))]).style(style),
                *cell,
            );
        }
        let cells = Layout::horizontal([Constraint::Ratio(1, 4); 4]).split(rows[1]);
        for ((label, value, style), cell) in amounts.into_iter().zip(cells.iter()) {
            frame.render_widget(
                Paragraph::new(vec![Line::from(label), Line::from(amount(value))]).style(style),
                *cell,
            );
        }
    } else {
        let line = Line::from_iter(counts.into_iter().map(|(label, value, style)| {
            Span::styled(format!("{label} {}  ", count(value)), style)
        }));
        let mut lines = vec![line];
        for pair in amounts.chunks(2) {
            lines.push(Line::from_iter(pair.iter().map(|(label, value, style)| {
                Span::styled(format!("{label} {}  ", amount(*value)), *style)
            })));
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
    }
}

fn panel_title(tabs: &[&str], active: usize, focused: bool, styles: MarketStyles) -> Line<'static> {
    let mut spans = vec![Span::styled(
        if focused { "▶ " } else { "  " },
        styles.accent,
    )];
    spans.extend(tabs.iter().enumerate().map(|(index, label)| {
        Span::styled(
            format!(
                "{}{label}{} ",
                if index == active { "[" } else { "" },
                if index == active { "]" } else { "" }
            ),
            if index == active {
                styles.accent
            } else {
                styles.muted
            },
        )
    }));
    Line::from(spans)
}

fn draw_left(
    frame: &mut Frame<'_>,
    area: Rect,
    snapshot: &AppSnapshot,
    state: &mut MarketState,
    styles: MarketStyles,
) {
    let block = Block::default()
        .title(panel_title(
            &LEFT_TABS,
            state.left_tab,
            state.focus == Focus::Left,
            styles,
        ))
        .borders(Borders::ALL);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let count = left_count(snapshot, state);
    state.left_selected[state.left_tab] =
        state.left_selected[state.left_tab].min(count.saturating_sub(1));
    match state.left_tab {
        0 => draw_trend(frame, inner, &snapshot.market, styles),
        1 => draw_distribution(
            frame,
            inner,
            &snapshot.market,
            state.left_selected[1],
            state.focus == Focus::Left,
            styles,
        ),
        _ => draw_pool(frame, inner, snapshot, state, styles),
    }
}

fn draw_right(
    frame: &mut Frame<'_>,
    area: Rect,
    snapshot: &AppSnapshot,
    state: &mut MarketState,
    styles: MarketStyles,
) {
    let block = Block::default()
        .title(panel_title(
            &RIGHT_TABS,
            state.right_tab,
            state.focus == Focus::Right,
            styles,
        ))
        .borders(Borders::ALL);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let market = &snapshot.market;
    let error = match state.right_tab {
        0 => market.sectors_error.as_deref(),
        1 => market.concepts_error.as_deref(),
        _ => None,
    };
    let inner = if let Some(error) = error {
        let parts = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(inner);
        frame.render_widget(Paragraph::new(error).style(styles.error), parts[0]);
        parts[1]
    } else {
        inner
    };
    let columns = rank_columns(state.right_tab);
    let sort = state.right_sort[state.right_tab];
    let rows = sorted_rows(ranked_rows(market, state.right_tab), columns, sort);
    state.right_selected[state.right_tab] =
        state.right_selected[state.right_tab].min(rows.len().saturating_sub(1));
    if rows.is_empty() {
        empty(
            frame,
            inner,
            market.loading,
            if error.is_some() {
                "榜单暂不可用 · r 重试"
            } else {
                "暂无排行数据"
            },
            styles,
        );
        return;
    }
    draw_ranked_table(
        frame,
        inner,
        &rows,
        snapshot,
        columns,
        sort,
        state.right_selected[state.right_tab],
        state.focus == Focus::Right,
        false,
        styles,
    );
}

/// Shanghai local minutes, independent of host timezone and safe for arbitrary timestamps.
fn china_minutes(timestamp_ms: i64) -> i64 {
    (timestamp_ms.div_euclid(60_000).rem_euclid(1440) + 480).rem_euclid(1440)
}

fn session_minute(timestamp_ms: i64) -> f64 {
    let minute = china_minutes(timestamp_ms);
    match minute {
        ..=570 => 0.0,
        571..=690 => (minute - 570) as f64,
        691..=780 => 120.0,
        _ => (120 + minute - 780).min(240) as f64,
    }
}

fn forecast(summary: &MarketSummary, last_sample: Option<i64>) -> Option<f64> {
    let today = finite(summary.turnover).filter(|value| *value >= 0.0);
    if let Some(value) = finite(summary.forecast).filter(|value| *value >= 0.0) {
        return Some(today.map_or(value, |today| today.max(value)));
    }
    let today = today?;
    let elapsed = last_sample
        .filter(|timestamp| *timestamp > 0)
        .map(session_minute)
        .unwrap_or(240.0);
    finite(Some(today / (elapsed / 240.0).clamp(0.06, 1.0)))
}

fn trend_segments(
    points: &[BreadthPoint],
    field: fn(&BreadthPoint) -> Option<u32>,
) -> Vec<Vec<(f64, f64)>> {
    let mut ordered: Vec<_> = points.iter().collect();
    ordered.sort_by_key(|point| point.timestamp);
    let mut segments = Vec::new();
    let mut current = Vec::new();
    for point in ordered {
        if let Some(count) = field(point) {
            current.push((session_minute(point.timestamp), f64::from(count)));
        } else if !current.is_empty() {
            segments.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        segments.push(current);
    }
    segments
}

fn draw_trend(frame: &mut Frame<'_>, area: Rect, market: &MarketView, styles: MarketStyles) {
    type CountField = fn(&BreadthPoint) -> Option<u32>;
    let fields: [(&str, Style, CountField); 5] = [
        ("上涨", styles.up, |point| point.up),
        ("下跌", styles.down, |point| point.down),
        ("平盘", styles.flat, |point| point.flat),
        ("涨停", styles.limit_up, |point| point.limit_up),
        ("跌停", styles.limit_down, |point| point.limit_down),
    ];
    let series: Vec<_> = fields
        .iter()
        .map(|(_, _, field)| trend_segments(&market.timeline, *field))
        .collect();
    let max = series
        .iter()
        .flatten()
        .flatten()
        .map(|(_, y)| *y)
        .fold(1.0, f64::max);
    if series.iter().all(Vec::is_empty) {
        empty(
            frame,
            area,
            market.loading,
            "暂无趋势数据（缺失家数不会按零绘制）",
            styles,
        );
        return;
    }
    if area.height < 5 || area.width < 22 {
        frame.render_widget(
            Paragraph::new("趋势 · 上涨/下跌/平盘/涨停/跌停\n放大终端以查看曲线")
                .style(styles.muted),
            area,
        );
        return;
    }
    let mut datasets = Vec::new();
    for ((name, style, _), segments) in fields.iter().zip(series.iter()) {
        for (index, segment) in segments.iter().enumerate() {
            let dataset = Dataset::default()
                .marker(symbols::Marker::Braille)
                .graph_type(GraphType::Line)
                .style(*style)
                .data(segment);
            datasets.push(if index == 0 {
                dataset.name(*name)
            } else {
                dataset
            });
        }
    }
    let chart = Chart::new(datasets)
        .style(styles.base)
        .x_axis(
            Axis::default()
                .style(styles.muted)
                .bounds([0.0, 240.0])
                .labels(["09:30", "11:30/13:00", "15:00"]),
        )
        .y_axis(
            Axis::default()
                .style(styles.muted)
                .bounds([0.0, max * 1.05])
                .labels(["0".to_owned(), format!("{:.0}", max * 1.05)]),
        );
    frame.render_widget(chart, area);
}

fn bucket_style(label: &str, styles: MarketStyles) -> Style {
    let label = label.trim();
    if label.contains("平") || label == "0" || label == "0%" {
        styles.flat
    } else if label.contains('-')
        || label.contains('−')
        || label.contains('<')
        || label.contains('跌')
    {
        styles.down
    } else {
        styles.up
    }
}

fn draw_distribution(
    frame: &mut Frame<'_>,
    area: Rect,
    market: &MarketView,
    selected: usize,
    focused: bool,
    styles: MarketStyles,
) {
    if market.distribution.is_empty() {
        empty(frame, area, market.loading, "暂无涨跌分布", styles);
        return;
    }
    // A compact horizontal histogram retains every bucket's exact label and count.
    let maximum = market
        .distribution
        .iter()
        .map(|bucket| bucket.count)
        .max()
        .unwrap_or(0)
        .max(1);
    let bar_width = area.width.saturating_sub(21) as usize;
    let rows = market.distribution.iter().map(|bucket| {
        let width = (u64::from(bucket.count) * bar_width as u64 / u64::from(maximum)) as usize;
        Row::new(vec![
            Cell::from(bucket.label.clone()),
            Cell::from(bucket.count.to_string()),
            Cell::from("█".repeat(width)).style(bucket_style(&bucket.label, styles)),
        ])
    });
    let table = Table::new(
        rows,
        [
            Constraint::Length(12),
            Constraint::Length(6),
            Constraint::Min(1),
        ],
    )
    .header(Row::new(["涨跌区间", "家数", "分布"]).style(styles.accent))
    .row_highlight_style(if focused {
        styles.selected
    } else {
        Style::default()
    });
    let mut table_state = TableState::default().with_selected(Some(selected));
    frame.render_stateful_widget(table, area, &mut table_state);
}

#[allow(clippy::too_many_arguments)]
fn draw_ranked_table(
    frame: &mut Frame<'_>,
    area: Rect,
    rows: &[&RankedRow],
    snapshot: &AppSnapshot,
    columns: &[Column],
    sort: Sort,
    selected: usize,
    focused: bool,
    detailed: bool,
    styles: MarketStyles,
) {
    // Keep the active sort column visible even when the terminal fits fewer columns.
    let numeric_count =
        ((area.width.saturating_sub(if detailed { 26 } else { 15 })) / 12).max(1) as usize;
    let active = sort.column % columns.len();
    let mut visible: Vec<usize> = (0..columns.len().min(numeric_count)).collect();
    if !visible.contains(&active) {
        let last = visible.len() - 1;
        visible[last] = active;
    }
    let mut widths = vec![Constraint::Min(12)];
    let mut headers = vec![Cell::from("名称 / 自选")];
    if detailed {
        widths.push(Constraint::Length(8));
        headers.push(Cell::from("代码"));
    }
    for index in &visible {
        widths.push(Constraint::Length(12));
        headers.push(Cell::from(format!(
            "{}{}",
            columns[*index].label(),
            if *index == active {
                if sort.ascending { "↑" } else { "↓" }
            } else {
                ""
            }
        )));
    }
    let rows = rows.iter().map(|row| {
        let mark = if watched(snapshot, &row.code, row.watched) {
            "★"
        } else {
            " "
        };
        let name = if row.tags.is_empty() {
            text(&row.name).to_owned()
        } else {
            format!("{} · {}", text(&row.name), row.tags.join("/"))
        };
        let mut cells = vec![Cell::from(format!("{mark} {name}"))];
        if detailed {
            cells.push(Cell::from(symbol(&row.code).to_owned()));
        }
        cells.extend(visible.iter().map(|index| {
            Cell::from(columns[*index].text(row)).style(columns[*index].style(row, styles))
        }));
        Row::new(cells)
    });
    let table = Table::new(rows, widths)
        .header(Row::new(headers).style(styles.accent))
        .row_highlight_style(if focused {
            styles.selected
        } else {
            Style::default()
        });
    let mut table_state = TableState::default().with_selected(Some(selected));
    frame.render_stateful_widget(table, area, &mut table_state);
}

fn draw_pool(
    frame: &mut Frame<'_>,
    area: Rect,
    snapshot: &AppSnapshot,
    state: &MarketState,
    styles: MarketStyles,
) {
    let market = &snapshot.market;
    let down = state.left_tab == 3;
    let summary = &market.limit_pool_summary;
    let (total, opened, previous) = if down {
        (summary.down, summary.down_open, summary.down_previous)
    } else {
        (summary.up, summary.up_open, summary.up_previous)
    };
    let parts = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(area);
    frame.render_widget(
        Paragraph::new(format!(
            "家数 {}  曾开板 {}  上一交易日 {}",
            count(total),
            count(opened),
            count(previous)
        ))
        .style(if down {
            styles.limit_down
        } else {
            styles.limit_up
        }),
        parts[0],
    );
    let sort = state.pool_sort[state.left_tab - 2];
    let rows = sorted_pool(pool_rows(market, state.left_tab), sort);
    if rows.is_empty() {
        empty(frame, parts[1], market.loading, "暂无涨跌停池记录", styles);
        return;
    }
    let active = sort.column % POOL_COLUMNS.len();
    let direction = if sort.ascending { "↑" } else { "↓" };
    let mut headers: Vec<Cell<'static>> = vec![Cell::from("名称/代码")];
    let mut widths = vec![Constraint::Min(14)];
    // Price and turnover remain accessible by sorting when space is constrained.
    let visible: Vec<usize> = if area.width >= 65 {
        vec![0, 1, 2]
    } else if active == 0 {
        vec![0, 1]
    } else {
        vec![0, active]
    };
    for index in &visible {
        headers.push(Cell::from(format!(
            "{}{}",
            POOL_COLUMNS[*index].label(),
            if *index == active { direction } else { "" }
        )));
        widths.push(Constraint::Length(11));
    }
    let show_details = area.width >= 90;
    if show_details {
        headers.push(Cell::from("封板形态 / 首封 / 末封 / 原因"));
        widths.push(Constraint::Min(20));
    }
    let mut rendered = Vec::with_capacity(rows.len());
    for row in &rows {
        let mark = if watched(snapshot, &row.code, false) {
            "★"
        } else {
            " "
        };
        let details = format!(
            "{}{} {} / {} {}",
            text(&row.streak),
            if row.reopened { "·回封" } else { "" },
            text(&row.first_time),
            text(&row.last_time),
            row.reason
        );
        let title = format!("{mark}{} {}", text(&row.name), symbol(&row.code));
        let mut cells = vec![if show_details {
            Cell::from(title)
        } else {
            Cell::from(vec![
                Line::from(title),
                Line::styled(details.clone(), styles.muted),
            ])
        }];
        for index in &visible {
            cells.push(match index {
                0 => Cell::from(percent(row.pct)).style(styles.change(row.pct)),
                1 => Cell::from(number(row.price)),
                _ => Cell::from(amount(row.turnover)),
            });
        }
        if show_details {
            cells.push(Cell::from(details));
        }
        rendered.push(Row::new(cells).height(if show_details { 1 } else { 2 }));
    }
    let table = Table::new(rendered, widths)
        .header(Row::new(headers).style(styles.accent))
        .row_highlight_style(if state.focus == Focus::Left {
            styles.selected
        } else {
            Style::default()
        });
    let mut table_state =
        TableState::default().with_selected(Some(state.left_selected[state.left_tab]));
    frame.render_stateful_widget(table, parts[1], &mut table_state);
}

fn index_row(market: &MarketView, slot: usize) -> Option<&QuoteRow> {
    let (code, name) = INDEXES.get(slot)?;
    market
        .indexes
        .iter()
        .find(|row| row.code == *code)
        .or_else(|| market.indexes.iter().find(|row| row.name.trim() == *name))
}

fn index_text(row: Option<&QuoteRow>, column: usize) -> String {
    row.and_then(|row| row.cells.get(column))
        .filter(|cell| finite(cell.value).is_some())
        .map(|cell| text(&cell.text).to_owned())
        .unwrap_or_else(missing)
}

fn draw_indexes(
    frame: &mut Frame<'_>,
    area: Rect,
    market: &MarketView,
    state: &MarketState,
    styles: MarketStyles,
) {
    let columns = (area.width / 18).clamp(1, MARKET_INDEX_COLUMNS as u16) as usize;
    let selected_column = state.index_selected % MARKET_INDEX_COLUMNS;
    let first = selected_column
        .saturating_sub(columns - 1)
        .min(MARKET_INDEX_COLUMNS - columns);
    let title = format!(
        "{}指数 · 固定{}×{} · 列 {}–{}/{}",
        if state.focus == Focus::Indexes {
            "▶ "
        } else {
            ""
        },
        MARKET_INDEX_COLUMNS,
        MARKET_INDEX_ROWS,
        first + 1,
        first + columns,
        MARKET_INDEX_COLUMNS
    );
    let block = Block::default().title(title).borders(Borders::ALL);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let rows = Layout::vertical(vec![
        Constraint::Ratio(1, MARKET_INDEX_ROWS as u32);
        MARKET_INDEX_ROWS
    ])
    .split(inner);
    for (row_number, row_area) in rows.iter().enumerate() {
        let cells = Layout::horizontal(vec![Constraint::Ratio(1, columns as u32); columns])
            .split(*row_area);
        for (visible_column, cell_area) in cells.iter().enumerate() {
            let slot = row_number * MARKET_INDEX_COLUMNS + first + visible_column;
            let Some((_, name)) = INDEXES.get(slot) else {
                continue;
            };
            let quote = index_row(market, slot);
            let change = quote
                .and_then(|row| row.cells.get(3))
                .and_then(|cell| finite(cell.value));
            let style = styles.change(change);
            let selected = state.focus == Focus::Indexes && slot == state.index_selected;
            let change_text = format!("{} {}", index_text(quote, 4), index_text(quote, 3));
            let lines = if cell_area.height >= 3 {
                vec![
                    Line::from(*name),
                    Line::styled(index_text(quote, 2), style),
                    Line::styled(change_text, style),
                ]
            } else {
                vec![
                    Line::from(*name),
                    Line::styled(
                        format!("{} {}", index_text(quote, 2), index_text(quote, 3)),
                        style,
                    ),
                ]
            };
            let paragraph = Paragraph::new(lines).style(if selected {
                styles.selected
            } else {
                styles.base
            });
            frame.render_widget(paragraph, *cell_area);
        }
    }
}

#[cfg(test)]
pub(super) fn draw_constituents(
    frame: &mut Frame<'_>,
    area: Rect,
    snapshot: &AppSnapshot,
    state: &mut ConstituentState,
) {
    draw_constituents_with_styles(frame, area, snapshot, state, MarketStyles::default());
}

pub(super) fn draw_constituents_with_styles(
    frame: &mut Frame<'_>,
    area: Rect,
    snapshot: &AppSnapshot,
    state: &mut ConstituentState,
    styles: MarketStyles,
) {
    sync_constituents(snapshot, state);
    frame.render_widget(Block::default().style(styles.base), area);
    let view = &snapshot.constituents;
    let chunks = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(1),
        Constraint::Length(2),
    ])
    .split(area);
    frame.render_widget(
        Paragraph::new(vec![
            Line::styled(
                format!(
                    "{} · 成分股 ({})  {}",
                    text(&view.name),
                    view.rows.len(),
                    if view.loading { "加载中…" } else { "" }
                ),
                styles.accent,
            ),
            Line::styled(
                state
                    .message
                    .as_deref()
                    .or(view.error.as_deref())
                    .unwrap_or(""),
                styles.error,
            ),
        ]),
        chunks[0],
    );
    if view.rows.is_empty() {
        empty(
            frame,
            chunks[1],
            view.loading,
            if view.error.is_some() {
                "成分股加载失败 · r 重试"
            } else {
                "暂无成分股"
            },
            styles,
        );
    } else {
        let rows = sorted_rows(&view.rows, DETAIL_COLUMNS, state.sort);
        draw_ranked_table(
            frame,
            chunks[1],
            &rows,
            snapshot,
            DETAIL_COLUMNS,
            state.sort,
            state.selected,
            true,
            true,
            styles,
        );
    }
    frame.render_widget(
        Paragraph::new(vec![
            Line::from("↑/↓ j/k 选择  PgUp/PgDn 翻页  Home/End 首尾  Enter 分时图"),
            Line::from("s 排序列  S 升/降序  a 加自选  x 删除  Space 切换  r 重试  Esc 返回"),
        ])
        .style(styles.muted),
        chunks[2],
    );
}

fn empty(frame: &mut Frame<'_>, area: Rect, loading: bool, fallback: &str, styles: MarketStyles) {
    frame.render_widget(
        Paragraph::new(if loading { "正在加载…" } else { fallback })
            .style(styles.muted)
            .wrap(Wrap { trim: true }),
        area,
    );
}

fn finite(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite())
}
fn missing() -> String {
    "—".into()
}
fn text(value: &str) -> &str {
    if value.trim().is_empty() {
        "—"
    } else {
        value
    }
}
fn symbol(code: &str) -> &str {
    text(code.rsplit(':').next().unwrap_or(code))
}
fn count(value: Option<u32>) -> String {
    value.map(|value| value.to_string()).unwrap_or_else(missing)
}
fn number(value: Option<f64>) -> String {
    finite(value)
        .map(|value| format!("{value:.2}"))
        .unwrap_or_else(missing)
}
fn percent(value: Option<f64>) -> String {
    finite(value)
        .map(|value| format!("{value:+.2}%"))
        .unwrap_or_else(missing)
}
fn amount(value: Option<f64>) -> String {
    finite(value)
        .map(|value| {
            if value.abs() >= 1e12 {
                format!("{:.2}万亿", value / 1e12)
            } else if value.abs() >= 1e8 {
                format!("{:.2}亿", value / 1e8)
            } else if value.abs() >= 1e4 {
                format!("{:.2}万", value / 1e4)
            } else {
                format!("{value:.2}")
            }
        })
        .unwrap_or_else(missing)
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;
    use mystocks_application::ui::{Cell as QuoteCell, DistributionBucket};
    use ratatui::{Terminal, backend::TestBackend};

    fn rank(code: &str, name: &str, pct: Option<f64>, board: bool) -> RankedRow {
        RankedRow {
            code: code.into(),
            name: name.into(),
            pct,
            board,
            ..RankedRow::default()
        }
    }

    fn buffer_text(backend: &TestBackend) -> String {
        let buffer = backend.buffer();
        buffer
            .content
            .chunks(buffer.area.width as usize)
            .map(|row| {
                row.iter()
                    .map(|cell| cell.symbol())
                    .collect::<Vec<_>>()
                    .join("")
                    .chars()
                    .filter(|character| !character.is_whitespace())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn render_market(
        snapshot: &AppSnapshot,
        state: &mut MarketState,
        width: u16,
        height: u16,
    ) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                draw(frame, area, snapshot, state);
            })
            .unwrap();
        buffer_text(terminal.backend())
    }

    #[test]
    fn numeric_sort_is_real_numeric_and_keeps_missing_last_in_both_directions() {
        let rows = vec![
            rank("a", "ten", Some(10.0), false),
            rank("b", "one", Some(1.0), false),
            rank("c", "missing", None, false),
            rank("d", "nan", Some(f64::NAN), false),
        ];
        let descending = sorted_rows(&rows, BOARD_COLUMNS, Sort::default());
        assert_eq!(
            descending
                .iter()
                .map(|row| row.name.as_str())
                .collect::<Vec<_>>(),
            ["ten", "one", "missing", "nan"]
        );
        let ascending = sorted_rows(
            &rows,
            BOARD_COLUMNS,
            Sort {
                column: 0,
                ascending: true,
            },
        );
        assert_eq!(
            ascending
                .iter()
                .map(|row| row.name.as_str())
                .collect::<Vec<_>>(),
            ["one", "ten", "missing", "nan"]
        );
    }

    #[test]
    fn renders_overview_full_ranking_tabs_indexes_and_handles_narrow_terminals() {
        let mut snapshot = AppSnapshot::default();
        snapshot.market.summary = MarketSummary {
            up: Some(2924),
            flat: Some(176),
            down: Some(2479),
            limit_up: Some(61),
            limit_down: Some(12),
            turnover: Some(1.72e12),
            previous_turnover: Some(1.68e12),
            turnover_change: None,
            forecast: Some(1.8e12),
            updated_at: "18:03".into(),
        };
        snapshot.market.timeline.push(BreadthPoint {
            timestamp: 1_700_000_000_000,
            up: Some(10),
            down: Some(4),
            flat: None,
            limit_up: Some(1),
            limit_down: None,
        });
        snapshot.market.distribution.push(DistributionBucket {
            label: "0–3%".into(),
            count: 2472,
        });
        snapshot
            .market
            .sectors
            .push(rank("sector:1", "家用电器", Some(4.7), true));
        snapshot
            .market
            .concepts
            .push(rank("concept:1", "机器人", Some(3.2), true));
        snapshot.market.hot_hour.push(RankedRow {
            code: "600001".into(),
            name: "热度标的".into(),
            heat: Some(82.0),
            board: false,
            ..RankedRow::default()
        });
        snapshot
            .market
            .hot_day
            .push(rank("600002", "日热度榜", Some(-1.0), false));
        snapshot.market.limit_up.push(LimitPoolRow {
            code: "600003".into(),
            name: "涨停标的".into(),
            pct: Some(10.0),
            price: Some(12.3),
            streak: "首板".into(),
            first_time: "09:31".into(),
            last_time: "09:31".into(),
            reason: "汽车".into(),
            ..LimitPoolRow::default()
        });
        snapshot.market.limit_down.push(LimitPoolRow {
            code: "600004".into(),
            name: "跌停标的".into(),
            pct: Some(-10.0),
            price: Some(8.0),
            ..LimitPoolRow::default()
        });
        snapshot.market.sectors_error = Some("行业来源暂不可用".into());
        snapshot.market.limit_pool_summary.up = Some(61);
        let mut state = MarketState::default();
        let text = render_market(&snapshot, &mut state, 150, 42);
        for expected in [
            "大盘行情",
            "上涨",
            "平盘",
            "下跌",
            "涨停",
            "跌停",
            "家用电器",
            "上证指数",
            "科创综指",
            "布油金融主连",
        ] {
            assert!(
                text.contains(expected),
                "missing {expected:?} in rendered market: {text:?}"
            );
        }

        state.left_tab = 1;
        let distribution = render_market(&snapshot, &mut state, 150, 42);
        assert!(distribution.contains("0–3%"));
        assert!(distribution.contains("2472"));

        state.left_tab = 3;
        let down_pool = render_market(&snapshot, &mut state, 150, 42);
        assert!(down_pool.contains("跌停标的"));

        state.focus = Focus::Right;
        for (tab, expected) in [(1, "机器人"), (2, "热度标的"), (3, "日热度榜")] {
            state.right_tab = tab;
            let rendered = render_market(&snapshot, &mut state, 150, 42);
            assert!(
                rendered.contains(expected),
                "missing {expected:?} in {rendered:?}"
            );
        }

        // Independent pane navigation and the narrow layout do not panic or lose data.
        let (bridge, _commands, _publisher) = UiBridge::channel(AppSnapshot::default(), 1);
        handle_key(
            KeyCode::Char(']'),
            KeyModifiers::NONE,
            &snapshot,
            &bridge,
            &mut state,
        );
        let backend = TestBackend::new(62, 20);
        let mut terminal = Terminal::new(backend).unwrap();
        state.focus = Focus::Right;
        state.right_tab = 0;
        terminal
            .draw(|frame| {
                let area = frame.area();
                draw(frame, area, &snapshot, &mut state);
            })
            .unwrap();
        assert!(buffer_text(terminal.backend()).contains("行业来源暂不可用"));

        state.focus = Focus::Left;
        state.left_tab = 2;
        let backend = TestBackend::new(120, 32);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                draw(frame, area, &snapshot, &mut state);
            })
            .unwrap();
        assert!(buffer_text(terminal.backend()).contains("涨停标的"));
    }

    #[test]
    fn loading_errors_and_missing_market_fields_render_without_fabricated_values() {
        let mut snapshot = AppSnapshot::default();
        snapshot.market.loading = true;
        snapshot.market.error = Some("行情超时".into());
        snapshot.market.sectors_error = Some("行业加载失败".into());
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut state = MarketState {
            focus: Focus::Right,
            ..MarketState::default()
        };
        terminal
            .draw(|frame| {
                let area = frame.area();
                draw(frame, area, &snapshot, &mut state);
            })
            .unwrap();
        let text = buffer_text(terminal.backend());
        assert!(text.contains("加载中"), "rendered: {text:?}");
        assert!(text.contains("行情超时"));
        assert!(text.contains("行业加载失败"));
        assert_eq!(count(None), "—");
        assert_eq!(amount(Some(f64::NAN)), "—");
    }

    #[test]
    fn opens_board_constituents_and_constituent_stock_chart_through_bridge() {
        let mut snapshot = AppSnapshot::default();
        snapshot
            .market
            .sectors
            .push(rank("industry:abc", "半导体", Some(3.5), true));
        let (bridge, mut commands, _publisher) = UiBridge::channel(snapshot.clone(), 8);
        let mut state = MarketState {
            focus: Focus::Right,
            ..MarketState::default()
        };
        assert_eq!(
            handle_key(
                KeyCode::Enter,
                KeyModifiers::NONE,
                &snapshot,
                &bridge,
                &mut state
            ),
            Some(Navigation::Constituents)
        );
        assert!(
            matches!(commands.try_recv().unwrap(), UiCommand::OpenConstituents { code, name } if code == "industry:abc" && name == "半导体")
        );

        snapshot.constituents.code = "industry:abc".into();
        snapshot
            .constituents
            .rows
            .push(rank("600519", "贵州茅台", Some(1.2), false));
        let (bridge, mut commands, _publisher) = UiBridge::channel(snapshot.clone(), 8);
        let mut constituents = ConstituentState::default();
        assert_eq!(
            handle_constituents_key(
                KeyCode::Enter,
                KeyModifiers::NONE,
                &snapshot,
                &bridge,
                &mut constituents
            ),
            Some(Navigation::Chart)
        );
        assert!(
            matches!(commands.try_recv().unwrap(), UiCommand::OpenChart { code, period: ChartPeriod::Timeline, .. } if code == "600519")
        );
    }

    #[test]
    fn constituent_actions_add_and_remove_watch_entries() {
        let mut snapshot = AppSnapshot::default();
        snapshot.constituents.code = "industry:abc".into();
        snapshot.constituents.name = "半导体".into();
        snapshot
            .constituents
            .rows
            .push(rank("600519", "贵州茅台", Some(1.2), false));
        let (bridge, mut commands, _publisher) = UiBridge::channel(snapshot.clone(), 8);
        let mut state = ConstituentState::default();
        handle_constituents_key(
            KeyCode::Char('a'),
            KeyModifiers::NONE,
            &snapshot,
            &bridge,
            &mut state,
        );
        assert!(
            matches!(commands.try_recv().unwrap(), UiCommand::MutateWatchlist(WatchMutation::Add(entry)) if entry.code == "600519" && entry.name == "贵州茅台")
        );

        handle_constituents_key(
            KeyCode::Char('x'),
            KeyModifiers::NONE,
            &snapshot,
            &bridge,
            &mut state,
        );
        assert!(
            matches!(commands.try_recv().unwrap(), UiCommand::MutateWatchlist(WatchMutation::Remove(code)) if code == "600519")
        );
    }

    #[test]
    fn renders_constituent_rows_and_distinguishes_loading_and_failure() {
        let mut snapshot = AppSnapshot::default();
        snapshot.constituents.code = "industry:abc".into();
        snapshot.constituents.name = "半导体".into();
        snapshot
            .constituents
            .rows
            .push(rank("600519", "贵州茅台", Some(1.2), false));
        let mut state = ConstituentState::default();
        let backend = TestBackend::new(100, 16);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                draw_constituents(frame, area, &snapshot, &mut state);
            })
            .unwrap();
        let text = buffer_text(terminal.backend());
        assert!(text.contains("半导体"));
        assert!(text.contains("贵州茅台"));
        assert!(text.contains("600519"));

        snapshot.constituents.rows.clear();
        snapshot.constituents.loading = true;
        snapshot.constituents.error = Some("成分接口超时".into());
        let backend = TestBackend::new(64, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                draw_constituents(frame, area, &snapshot, &mut state);
            })
            .unwrap();
        let text = buffer_text(terminal.backend());
        assert!(text.contains("加载中"));
        assert!(text.contains("成分接口超时"));
    }

    #[test]
    fn fixed_index_slots_match_full_code_before_name() {
        let mut market = MarketView::default();
        market.indexes = vec![
            QuoteRow {
                code: "tdx:main:0:000001".into(),
                name: "wrong mainland listing".into(),
                cells: vec![],
                ..QuoteRow::default()
            },
            QuoteRow {
                code: "tdx:main:1:000001".into(),
                name: "上证指数".into(),
                cells: vec![
                    QuoteCell::default(),
                    QuoteCell::default(),
                    QuoteCell {
                        value: Some(3000.0),
                        text: "3000.00".into(),
                        ..QuoteCell::default()
                    },
                    QuoteCell {
                        value: Some(1.0),
                        text: "+1.00%".into(),
                        ..QuoteCell::default()
                    },
                ],
                ..QuoteRow::default()
            },
        ];
        assert_eq!(index_row(&market, 0).unwrap().code, "tdx:main:1:000001");
        assert!(index_row(&market, 1).is_none());
        assert_eq!(INDEXES.len(), 13);
        assert_eq!(MARKET_INDEX_COLUMNS * MARKET_INDEX_ROWS, 14);
    }
}
