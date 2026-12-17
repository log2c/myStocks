//! Ratatui terminal adapter for the application snapshot and command bridge.

use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use mystocks_application::ui::{
    AppSnapshot, ChartPeriod, FieldKind, FloatingStyle, QuoteRow, SettingField, Tone, UiBridge,
    UiCommand, WatchMutation,
};
use ratatui::{
    Frame, Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    symbols,
    text::{Line, Span},
    widgets::{
        Axis, Block, Borders, Chart, Dataset, GraphType, Paragraph, Row, Table,
        canvas::{Canvas, Line as CanvasLine, Rectangle},
    },
};
use serde_json::{Value, json};
use std::{io, time::Duration};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Quotes,
    Market,
    Settings,
    Watchlist,
    Indexes,
    Groups,
    Alerts,
    Sync,
    Update,
    Diagnostics,
    Chart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CandleViewport {
    start: usize,
    count: usize,
}

impl Default for CandleViewport {
    fn default() -> Self {
        Self {
            start: usize::MAX,
            count: 60,
        }
    }
}

impl CandleViewport {
    fn range(self, total: usize) -> std::ops::Range<usize> {
        let count = self.count.max(1).min(total);
        let start = self.start.min(total.saturating_sub(count));
        start..start + count
    }

    fn zoom(&mut self, total: usize, zoom_in: bool) {
        let old = self.range(total);
        let next = if zoom_in {
            self.count.saturating_mul(4) / 5
        } else {
            self.count.saturating_mul(5).div_ceil(4)
        };
        self.count = next.clamp(5, total.max(5));
        if self.start != usize::MAX {
            self.start = old.end.saturating_sub(self.count);
        }
    }
}

struct TerminalSession;

impl TerminalSession {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        if let Err(error) = execute!(io::stdout(), EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(error);
        }
        Ok(Self)
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
    }
}

pub fn run(mut bridge: UiBridge, initial_page: Page) -> io::Result<()> {
    let _session = TerminalSession::enter()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    let mut snapshot = bridge.take_snapshot();
    let mut page = initial_page;
    let mut selected = 0usize;
    let mut section = 0usize;
    let mut editing: Option<String> = None;
    let mut candle_view = CandleViewport {
        start: usize::MAX,
        count: 60,
    };

    loop {
        terminal.draw(|frame| {
            draw(
                frame,
                &snapshot,
                page,
                selected,
                section,
                editing.as_deref(),
                candle_view,
            )
        })?;
        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(key)
                    if key.kind == KeyEventKind::Press
                        && handle_key(
                            key.code,
                            key.modifiers,
                            &snapshot,
                            &bridge,
                            &mut page,
                            &mut selected,
                            &mut section,
                            &mut editing,
                            &mut candle_view,
                        ) =>
                {
                    break;
                }
                _ => {}
            }
        }
        if bridge.has_changed() {
            let next = bridge.take_snapshot();
            if next.chart.code != snapshot.chart.code || next.chart.period != snapshot.chart.period
            {
                candle_view = CandleViewport {
                    count: next.chart.style.default_count.max(5),
                    ..CandleViewport::default()
                };
            }
            snapshot = next;
            selected = selected.min(page_item_count(&snapshot, page, section).saturating_sub(1));
            let section_count = snapshot.settings.sections.len();
            section = section.min(section_count.saturating_sub(1));
        }
        if snapshot.quit {
            break;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn handle_key(
    key: KeyCode,
    modifiers: KeyModifiers,
    snapshot: &AppSnapshot,
    bridge: &UiBridge,
    page: &mut Page,
    selected: &mut usize,
    section: &mut usize,
    editing: &mut Option<String>,
    candle_view: &mut CandleViewport,
) -> bool {
    if let Some(buffer) = editing.as_mut() {
        match key {
            KeyCode::Esc => *editing = None,
            KeyCode::Enter => {
                match *page {
                    Page::Settings => {
                        if let Some(field) = snapshot
                            .settings
                            .sections
                            .get(*section)
                            .and_then(|s| s.fields.get(*selected))
                            && let Ok(value) = setting_value(field, buffer)
                        {
                            let _ = bridge.send(UiCommand::SetSetting {
                                key: field.key.clone(),
                                value,
                            });
                        }
                    }
                    Page::Diagnostics => {
                        let path = buffer.trim().trim_matches('"');
                        if path.is_empty() {
                            return false;
                        }
                        if bridge
                            .send(UiCommand::ImportLegacyWatchlist { path: path.into() })
                            .is_err()
                        {
                            return false;
                        }
                    }
                    Page::Watchlist => {
                        let _ = bridge.send(UiCommand::Search(buffer.clone()));
                    }
                    Page::Groups => {
                        let mut groups = snapshot.settings.groups.clone();
                        groups.push(mystocks_application::ui::GroupView {
                            name: buffer.clone(),
                            ..Default::default()
                        });
                        let all_position =
                            groups.iter().position(|group| group.is_all).unwrap_or(0);
                        let _ =
                            bridge.send(UiCommand::MutateWatchlist(WatchMutation::SaveGroups {
                                groups,
                                all_position,
                                ungrouped_only: true,
                            }));
                    }
                    _ => {}
                }
                *editing = None;
            }
            KeyCode::Backspace => {
                buffer.pop();
            }
            KeyCode::Char(character) if !modifiers.contains(KeyModifiers::CONTROL) => {
                buffer.push(character)
            }
            _ => {}
        }
        return false;
    }
    match key {
        KeyCode::Char('q') | KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
            let _ = bridge.send(UiCommand::Quit);
            true
        }
        KeyCode::Esc if *page != Page::Quotes => {
            let current = *page;
            if current == Page::Chart {
                let _ = bridge.send(UiCommand::CloseChart { hover: false });
            }
            switch_page(bridge, current, Page::Quotes, selected);
            *page = Page::Quotes;
            false
        }
        KeyCode::Char('q') if *page != Page::Quotes => {
            let current = *page;
            if current == Page::Chart {
                let _ = bridge.send(UiCommand::CloseChart { hover: false });
            }
            switch_page(bridge, current, Page::Quotes, selected);
            *page = Page::Quotes;
            false
        }
        KeyCode::Char('q') | KeyCode::Esc => {
            let _ = bridge.send(UiCommand::Quit);
            true
        }
        KeyCode::Char('1'..='9') | KeyCode::Char('0') if *page == Page::Quotes => {
            let KeyCode::Char(character) = key else {
                unreachable!()
            };
            let index = if character == '0' {
                9
            } else {
                character.to_digit(10).unwrap_or_default() as usize - 1
            };
            if let Some(group) = snapshot.groups.get(index) {
                let _ = bridge.send(UiCommand::SelectGroup(group.name.clone()));
            }
            false
        }
        KeyCode::Char('+') | KeyCode::Char('=')
            if *page == Page::Chart && !snapshot.chart.period.is_timeline() =>
        {
            candle_view.zoom(snapshot.chart.candles.len(), true);
            false
        }
        KeyCode::Char('-') if *page == Page::Chart && !snapshot.chart.period.is_timeline() => {
            candle_view.zoom(snapshot.chart.candles.len(), false);
            false
        }
        KeyCode::Left if *page == Page::Chart && !snapshot.chart.period.is_timeline() => {
            pan_candles(candle_view, snapshot.chart.candles.len(), -1);
            false
        }
        KeyCode::Right if *page == Page::Chart && !snapshot.chart.period.is_timeline() => {
            pan_candles(candle_view, snapshot.chart.candles.len(), 1);
            false
        }
        KeyCode::Char('t') if *page == Page::Chart => set_period(bridge, ChartPeriod::Timeline),
        KeyCode::Char('5') if *page == Page::Chart => set_period(bridge, ChartPeriod::FiveDay),
        KeyCode::Char('d') if *page == Page::Chart => set_period(bridge, ChartPeriod::Day),
        KeyCode::Char('w') if *page == Page::Chart => set_period(bridge, ChartPeriod::Week),
        KeyCode::Char('m') if *page == Page::Chart => set_period(bridge, ChartPeriod::Month),
        KeyCode::F(1) => {
            switch_page(bridge, *page, Page::Quotes, selected);
            *page = Page::Quotes;
            false
        }
        KeyCode::F(2) => {
            switch_page(bridge, *page, Page::Settings, selected);
            *page = Page::Settings;
            false
        }
        KeyCode::F(3) => {
            switch_page(bridge, *page, Page::Market, selected);
            *page = Page::Market;
            false
        }
        KeyCode::F(4) => {
            switch_page(bridge, *page, Page::Watchlist, selected);
            *page = Page::Watchlist;
            false
        }
        KeyCode::F(5) => {
            switch_page(bridge, *page, Page::Groups, selected);
            *page = Page::Groups;
            false
        }
        KeyCode::F(6) => {
            switch_page(bridge, *page, Page::Alerts, selected);
            *page = Page::Alerts;
            false
        }
        KeyCode::F(7) => {
            let _ = bridge.send(UiCommand::CheckUpdates);
            switch_page(bridge, *page, Page::Update, selected);
            *page = Page::Update;
            false
        }
        KeyCode::F(8) => {
            switch_page(bridge, *page, Page::Sync, selected);
            *page = Page::Sync;
            false
        }
        KeyCode::F(9) => {
            switch_page(bridge, *page, Page::Diagnostics, selected);
            *page = Page::Diagnostics;
            false
        }
        KeyCode::F(10) => {
            switch_page(bridge, *page, Page::Indexes, selected);
            *page = Page::Indexes;
            false
        }
        KeyCode::Char(' ') if *page == Page::Indexes => {
            let mut codes: Vec<String> = snapshot
                .settings
                .indexes
                .iter()
                .map(|item| item.code.clone())
                .collect();
            if let Some(index) = snapshot.settings.available_indexes.get(*selected) {
                if codes.contains(&index.code) {
                    codes.retain(|code| code != &index.code);
                } else {
                    codes.push(index.code.clone());
                }
                let _ = bridge.send(UiCommand::MutateWatchlist(WatchMutation::SetIndexes(codes)));
            }
            false
        }
        KeyCode::Char('r') => {
            let _ = bridge.send(UiCommand::Refresh);
            false
        }
        KeyCode::Char('/') if *page == Page::Watchlist => {
            *editing = Some(String::new());
            false
        }
        KeyCode::Char('a') if *page == Page::Watchlist => {
            if let Some(item) = snapshot.settings.search_results.get(*selected) {
                let _ = bridge.send(UiCommand::MutateWatchlist(WatchMutation::Add(item.clone())));
            }
            false
        }
        KeyCode::Char('x') if *page == Page::Watchlist => {
            if let Some(item) = snapshot.settings.watchlist.get(*selected) {
                let _ = bridge.send(UiCommand::MutateWatchlist(WatchMutation::Remove(
                    item.code.clone(),
                )));
            }
            false
        }
        KeyCode::Char('n') if *page == Page::Groups => {
            *editing = Some(String::new());
            false
        }
        KeyCode::Char('x') if *page == Page::Groups => {
            let mut groups = snapshot.settings.groups.clone();
            let group_name = groups
                .get(*selected)
                .filter(|group| !group.is_all)
                .map(|group| group.name.clone());
            if let Some(group_name) = group_name {
                groups.retain(|candidate| candidate.name != group_name);
            }
            let all_position = groups.iter().position(|group| group.is_all).unwrap_or(0);
            let _ = bridge.send(UiCommand::MutateWatchlist(WatchMutation::SaveGroups {
                groups,
                all_position,
                ungrouped_only: true,
            }));
            false
        }
        KeyCode::Char(' ') if *page == Page::Alerts => {
            if let Some(rule) = snapshot.settings.alert_rules.get(*selected) {
                let _ = bridge.send(UiCommand::MutateAlert(
                    mystocks_application::ui::AlertMutation::SetEnabled {
                        id: rule.id,
                        enabled: !rule.enabled,
                    },
                ));
            }
            false
        }
        KeyCode::Char('x') if *page == Page::Alerts => {
            if let Some(rule) = snapshot.settings.alert_rules.get(*selected) {
                let _ = bridge.send(UiCommand::MutateAlert(
                    mystocks_application::ui::AlertMutation::Remove(rule.id),
                ));
            }
            false
        }
        KeyCode::Char('i') if *page == Page::Sync => {
            let _ = bridge.send(UiCommand::Sync(
                mystocks_application::ui::SyncChoice::Inspect,
            ));
            false
        }
        KeyCode::Char('u') if *page == Page::Sync => {
            let _ = bridge.send(UiCommand::Sync(
                mystocks_application::ui::SyncChoice::Upload,
            ));
            false
        }
        KeyCode::Char('p') if *page == Page::Sync => {
            let _ = bridge.send(UiCommand::Sync(
                mystocks_application::ui::SyncChoice::Download,
            ));
            false
        }
        KeyCode::Char('x') if *page == Page::Sync => {
            let _ = bridge.send(UiCommand::Sync(
                mystocks_application::ui::SyncChoice::Ignore,
            ));
            false
        }
        KeyCode::Char('i') if *page == Page::Diagnostics => {
            *editing = Some(String::new());
            false
        }
        KeyCode::Char('e') if *page == Page::Diagnostics => {
            let _ = bridge.send(UiCommand::ExportDiagnostics);
            false
        }
        KeyCode::Char('l') if *page == Page::Diagnostics => {
            let _ = bridge.send(UiCommand::OpenDirectory("logs".into()));
            false
        }
        KeyCode::Char('d') if *page == Page::Diagnostics => {
            let _ = bridge.send(UiCommand::OpenDirectory("data".into()));
            false
        }
        KeyCode::Char('c') if *page == Page::Update => {
            let _ = bridge.send(UiCommand::CheckUpdates);
            false
        }
        KeyCode::Char('d') if *page == Page::Update => {
            let _ = bridge.send(UiCommand::DownloadUpdate { accelerated: false });
            false
        }
        KeyCode::Char('x') if *page == Page::Update => {
            let _ = bridge.send(UiCommand::CancelDownload);
            false
        }
        KeyCode::Char('o') if *page == Page::Update => {
            let _ = bridge.send(UiCommand::OpenDownload);
            false
        }
        KeyCode::Tab if *page == Page::Settings => {
            *section = (*section + 1) % snapshot.settings.sections.len().max(1);
            *selected = 0;
            false
        }
        KeyCode::BackTab if *page == Page::Settings => {
            *section = section
                .checked_sub(1)
                .unwrap_or_else(|| snapshot.settings.sections.len().saturating_sub(1));
            *selected = 0;
            false
        }
        KeyCode::Char('s') if *page == Page::Watchlist => {
            let _ = bridge.send(UiCommand::SaveWatchlist);
            false
        }
        KeyCode::Char('s') if *page == Page::Groups => {
            let groups = snapshot.settings.groups.clone();
            let all_position = groups.iter().position(|group| group.is_all).unwrap_or(0);
            let persisted: Vec<_> = groups.into_iter().filter(|group| !group.is_all).collect();
            let _ = bridge.send(UiCommand::MutateWatchlist(WatchMutation::SaveGroups {
                groups: persisted,
                all_position,
                ungrouped_only: true,
            }));
            false
        }
        KeyCode::Char('c') if *page == Page::Alerts => {
            let _ = bridge.send(UiCommand::ClearAlertEvents);
            false
        }
        KeyCode::Down | KeyCode::Char('j') => {
            let count = page_item_count(snapshot, *page, *section);
            *selected = selected.saturating_add(1).min(count.saturating_sub(1));
            false
        }
        KeyCode::Up | KeyCode::Char('k') => {
            *selected = selected.saturating_sub(1);
            false
        }
        KeyCode::Char('t') if *page == Page::Chart => set_period(bridge, ChartPeriod::Timeline),
        KeyCode::Char('5') if *page == Page::Chart => set_period(bridge, ChartPeriod::FiveDay),
        KeyCode::Char('d') if *page == Page::Chart => set_period(bridge, ChartPeriod::Day),
        KeyCode::Char('w') if *page == Page::Chart => set_period(bridge, ChartPeriod::Week),
        KeyCode::Char('m') if *page == Page::Chart => set_period(bridge, ChartPeriod::Month),
        KeyCode::Enter => activate_selected(snapshot, bridge, page, selected, *section, editing),
        _ => false,
    }
}

fn switch_page(bridge: &UiBridge, current: Page, next: Page, selected: &mut usize) {
    if current != next {
        let _ = bridge.send(UiCommand::SetWindowVisible {
            window: mystocks_application::ui::WindowKind::Settings,
            visible: next == Page::Settings,
        });
        let _ = bridge.send(UiCommand::SetWindowVisible {
            window: mystocks_application::ui::WindowKind::Market,
            visible: next == Page::Market,
        });
        *selected = 0;
    }
}

fn pan_candles(view: &mut CandleViewport, total: usize, direction: isize) {
    if total == 0 {
        view.start = 0;
        return;
    }
    let count = view.count.max(1).min(total);
    let current = view.range(total).start;
    let step = (count / 4).max(1) as isize;
    let next = (current as isize + direction * step).clamp(0, total.saturating_sub(count) as isize);
    view.start = if next as usize == total.saturating_sub(count) {
        usize::MAX
    } else {
        next as usize
    };
}

fn set_period(bridge: &UiBridge, period: ChartPeriod) -> bool {
    let _ = bridge.send(UiCommand::SetChartPeriod {
        period,
        hover: false,
    });
    false
}

fn page_item_count(snapshot: &AppSnapshot, page: Page, section: usize) -> usize {
    match page {
        Page::Quotes => snapshot.rows.len(),
        Page::Settings => snapshot
            .settings
            .sections
            .get(section)
            .map_or(0, |s| s.fields.len()),
        Page::Watchlist => snapshot.settings.watchlist.len(),
        Page::Indexes => snapshot.settings.available_indexes.len(),
        Page::Groups => snapshot.settings.groups.len(),
        Page::Alerts => snapshot.settings.alert_rules.len(),
        Page::Market => snapshot
            .market
            .sectors
            .len()
            .max(snapshot.market.concepts.len()),
        Page::Update | Page::Diagnostics | Page::Sync | Page::Chart => 0,
    }
}

fn activate_selected(
    snapshot: &AppSnapshot,
    bridge: &UiBridge,
    page: &mut Page,
    selected: &usize,
    section: usize,
    editing: &mut Option<String>,
) -> bool {
    match *page {
        Page::Quotes => {
            if let Some(row) = snapshot.rows.get(*selected) {
                let _ = bridge.send(UiCommand::OpenChart {
                    code: row.code.clone(),
                    name: row.name.clone(),
                    period: ChartPeriod::Timeline,
                    hover: false,
                });
                *page = Page::Chart;
            }
        }
        Page::Settings => {
            if let Some(field) = snapshot
                .settings
                .sections
                .get(section)
                .and_then(|s| s.fields.get(*selected))
            {
                match &field.kind {
                    FieldKind::Bool => {
                        let _ = bridge.send(UiCommand::SetSetting {
                            key: field.key.clone(),
                            value: json!(!field.value.as_bool().unwrap_or(false)),
                        });
                    }
                    FieldKind::Choice { options } => {
                        if !options.is_empty() {
                            let current = field.value.as_str().unwrap_or_default();
                            let index = options
                                .iter()
                                .position(|(value, _)| value == current)
                                .unwrap_or(0);
                            let value = &options[(index + 1) % options.len()].0;
                            let _ = bridge.send(UiCommand::SetSetting {
                                key: field.key.clone(),
                                value: json!(value),
                            });
                        }
                    }
                    FieldKind::MultiChoice { options } => {
                        if let Some((value, _)) = options.first() {
                            let mut values = field.value.as_array().cloned().unwrap_or_default();
                            let candidate = value
                                .parse::<i64>()
                                .map(|n| json!(n))
                                .unwrap_or_else(|_| json!(value));
                            if values.contains(&candidate) {
                                values.retain(|v| v != &candidate);
                            } else {
                                values.push(candidate);
                            }
                            let _ = bridge.send(UiCommand::SetSetting {
                                key: field.key.clone(),
                                value: Value::Array(values),
                            });
                        }
                    }
                    _ => {
                        *editing = Some(
                            field
                                .value
                                .as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| field.value.to_string()),
                        )
                    }
                }
            }
        }
        Page::Market => {
            *page = Page::Quotes;
        }
        Page::Update => {
            let _ = bridge.send(UiCommand::DownloadUpdate { accelerated: false });
        }
        _ => {}
    }
    false
}

fn setting_value(field: &SettingField, text: &str) -> Result<Value, String> {
    match &field.kind {
        FieldKind::Number { .. } => {
            if field.value.is_i64() || field.value.is_u64() {
                text.trim()
                    .parse::<i64>()
                    .map(|v| json!(v))
                    .map_err(|_| "请输入整数".into())
            } else {
                text.trim()
                    .parse::<f64>()
                    .map(|v| json!(v))
                    .map_err(|_| "请输入数字".into())
            }
        }
        FieldKind::Secret | FieldKind::Text => Ok(json!(text)),
        FieldKind::Color => Ok(json!(text)),
        _ => Err("此设置类型不能文本编辑".into()),
    }
}

fn draw(
    frame: &mut Frame<'_>,
    snapshot: &AppSnapshot,
    page: Page,
    selected: usize,
    section: usize,
    editing: Option<&str>,
    candle_view: CandleViewport,
) {
    let area = frame.area();
    match page {
        Page::Quotes => draw_quotes(frame, area, snapshot, selected),
        Page::Chart => draw_chart(frame, area, snapshot, candle_view),
        Page::Settings => draw_settings(frame, area, snapshot, selected, section, editing),
        Page::Market => draw_market(frame, area, snapshot, selected),
        Page::Watchlist => draw_watchlist(frame, area, snapshot, selected),
        Page::Indexes => draw_indexes(frame, area, snapshot, selected),
        Page::Groups => draw_groups(frame, area, snapshot, selected),
        Page::Alerts => draw_alerts(frame, area, snapshot, selected),
        Page::Sync => draw_sync(frame, area, snapshot),
        Page::Update => draw_update(frame, area, snapshot),
        Page::Diagnostics => draw_diagnostics(frame, area, snapshot, editing),
    }
}

fn draw_settings(
    frame: &mut Frame<'_>,
    area: Rect,
    snapshot: &AppSnapshot,
    selected: usize,
    section_index: usize,
    editing: Option<&str>,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(2),
            Constraint::Length(2),
        ])
        .split(area);
    let section = snapshot.settings.sections.get(section_index);
    let title = section.map_or("设置", |s| s.title.as_str());
    let tabs = snapshot
        .settings
        .sections
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let style = if index == section_index {
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Gray)
            };
            Span::styled(format!(" {}:{} ", index + 1, item.title), style)
        });
    frame.render_widget(
        Paragraph::new(Line::from_iter(tabs))
            .block(Block::default().title(title).borders(Borders::BOTTOM)),
        chunks[0],
    );
    let fields = section.map(|s| s.fields.as_slice()).unwrap_or_default();
    let rows = fields.iter().enumerate().map(|(index, field)| {
        let marker = if index == selected { "›" } else { " " };
        let value = editing
            .filter(|_| index == selected)
            .map(|text| format!("{text}_"))
            .unwrap_or_else(|| setting_display_value(field));
        let style = if index == selected {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
        };
        Row::new(vec![format!("{marker} {}", field.label), value]).style(style)
    });
    let table = Table::new(
        rows,
        [Constraint::Percentage(36), Constraint::Percentage(64)],
    )
    .header(Row::new(vec!["设置项", "当前值"]).style(Style::default().add_modifier(Modifier::BOLD)))
    .block(Block::default().borders(Borders::ALL));
    frame.render_widget(table, chunks[1]);
    let hint = if let Some(field) = fields.get(selected) {
        format!(
            "Enter 编辑/切换 · Tab/Shift-Tab 切换分类 · {} · {}",
            field.help, snapshot.settings.status
        )
    } else {
        "Enter 编辑  Tab 切换分类  Esc 返回".into()
    };
    frame.render_widget(
        Paragraph::new(hint).wrap(ratatui::widgets::Wrap { trim: true }),
        chunks[2],
    );
}

fn setting_display_value(field: &SettingField) -> String {
    match &field.kind {
        FieldKind::Secret => {
            if field.value.as_str().is_some_and(|s| !s.is_empty()) {
                "••••••••".into()
            } else {
                "(空)".into()
            }
        }
        FieldKind::Bool => {
            if field.value.as_bool().unwrap_or(false) {
                "开启".into()
            } else {
                "关闭".into()
            }
        }
        FieldKind::MultiChoice { options } => {
            let values = field.value.as_array().cloned().unwrap_or_default();
            options
                .iter()
                .filter(|(value, _)| {
                    value
                        .parse::<i64>()
                        .map(|n| values.contains(&json!(n)))
                        .unwrap_or_else(|_| values.contains(&json!(value)))
                })
                .map(|(_, label)| label.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        }
        _ => field
            .value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| field.value.to_string()),
    }
}

fn draw_market(frame: &mut Frame<'_>, area: Rect, snapshot: &AppSnapshot, selected: usize) {
    let rows = snapshot.market.sectors.iter().take(40).map(|row| {
        Row::new(vec![
            row.name.clone(),
            row.pct
                .map(|v| format!("{v:+.2}%"))
                .unwrap_or_else(|| "--".into()),
            row.net_inflow
                .map(|v| format!("{v:.0}"))
                .unwrap_or_else(|| "--".into()),
        ])
    });
    let table = Table::new(
        rows,
        [
            Constraint::Percentage(45),
            Constraint::Percentage(20),
            Constraint::Percentage(35),
        ],
    )
    .header(
        Row::new(vec!["行业", "涨跌幅", "主力流入"])
            .style(Style::default().add_modifier(Modifier::BOLD)),
    )
    .block(
        Block::default()
            .title("市场概览 · m 返回行情 · r 刷新")
            .borders(Borders::ALL),
    )
    .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED));
    let mut state = ratatui::widgets::TableState::default();
    if !snapshot.market.sectors.is_empty() {
        state.select(Some(selected.min(snapshot.market.sectors.len() - 1)));
    }
    frame.render_stateful_widget(table, area, &mut state);
}

fn draw_watchlist(frame: &mut Frame<'_>, area: Rect, snapshot: &AppSnapshot, selected: usize) {
    let rows = snapshot.settings.watchlist.iter().map(|item| {
        Row::new(vec![
            item.name.clone(),
            item.code.clone(),
            item.cost.map(|v| format!("{v:.3}")).unwrap_or_default(),
        ])
    });
    let table = Table::new(
        rows,
        [
            Constraint::Percentage(35),
            Constraint::Percentage(40),
            Constraint::Percentage(25),
        ],
    )
    .header(Row::new(vec!["名称", "代码", "成本"]))
    .block(
        Block::default()
            .title("自选 · / 搜索 · a 添加 · x 删除 · s 保存 · Esc 返回")
            .borders(Borders::ALL),
    )
    .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED));
    let mut state = ratatui::widgets::TableState::default();
    if !snapshot.settings.watchlist.is_empty() {
        state.select(Some(selected.min(snapshot.settings.watchlist.len() - 1)));
    }
    frame.render_stateful_widget(table, area, &mut state);
}

fn draw_indexes(frame: &mut Frame<'_>, area: Rect, snapshot: &AppSnapshot, selected: usize) {
    let selected_codes: std::collections::BTreeSet<_> = snapshot
        .settings
        .indexes
        .iter()
        .map(|item| item.code.as_str())
        .collect();
    let rows = snapshot.settings.available_indexes.iter().map(|item| {
        let checked = if selected_codes.contains(item.code.as_str()) {
            "[x]"
        } else {
            "[ ]"
        };
        Row::new(vec![
            checked.to_owned(),
            item.name.clone(),
            item.code.clone(),
        ])
    });
    let table = Table::new(
        rows,
        [
            Constraint::Length(5),
            Constraint::Percentage(35),
            Constraint::Percentage(60),
        ],
    )
    .header(Row::new(vec!["选中", "指数", "代码"]))
    .block(
        Block::default()
            .title("指数 · Space 切换 · Esc 返回")
            .borders(Borders::ALL),
    )
    .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED));
    let mut state = ratatui::widgets::TableState::default();
    if !snapshot.settings.available_indexes.is_empty() {
        state.select(Some(
            selected.min(snapshot.settings.available_indexes.len() - 1),
        ));
    }
    frame.render_stateful_widget(table, area, &mut state);
}

fn draw_groups(frame: &mut Frame<'_>, area: Rect, snapshot: &AppSnapshot, selected: usize) {
    let rows = snapshot
        .settings
        .groups
        .iter()
        .map(|group| Row::new(vec![group.name.clone(), group.codes.join(", ")]));
    let table = Table::new(
        rows,
        [Constraint::Percentage(30), Constraint::Percentage(70)],
    )
    .header(Row::new(vec!["分组", "成员代码"]))
    .block(
        Block::default()
            .title("分组 · n 新建 · e 重命名 · x 删除 · s 保存 · Esc 返回")
            .borders(Borders::ALL),
    )
    .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED));
    let mut state = ratatui::widgets::TableState::default();
    if !snapshot.settings.groups.is_empty() {
        state.select(Some(selected.min(snapshot.settings.groups.len() - 1)));
    }
    frame.render_stateful_widget(table, area, &mut state);
}

fn draw_alerts(frame: &mut Frame<'_>, area: Rect, snapshot: &AppSnapshot, selected: usize) {
    let rows = snapshot.settings.alert_rules.iter().map(|rule| {
        Row::new(vec![
            rule.id.to_string(),
            rule.security.symbol().to_owned(),
            format!("{:?}", rule.condition),
            rule.threshold.to_string(),
            if rule.enabled {
                "启用".into()
            } else {
                "暂停".into()
            },
        ])
    });
    let table = Table::new(
        rows,
        [
            Constraint::Length(6),
            Constraint::Length(12),
            Constraint::Percentage(30),
            Constraint::Length(12),
            Constraint::Length(8),
        ],
    )
    .header(Row::new(vec!["ID", "代码", "条件", "阈值", "状态"]))
    .block(
        Block::default()
            .title("提醒 · n 新建 · space 启停 · x 删除 · c 清历史 · Esc 返回")
            .borders(Borders::ALL),
    )
    .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED));
    let mut state = ratatui::widgets::TableState::default();
    if !snapshot.settings.alert_rules.is_empty() {
        state.select(Some(selected.min(snapshot.settings.alert_rules.len() - 1)));
    }
    frame.render_stateful_widget(table, area, &mut state);
}

fn draw_sync(frame: &mut Frame<'_>, area: Rect, snapshot: &AppSnapshot) {
    let lines = vec![
        Line::from("检查远端状态 (i)"),
        Line::from("上传本地 watchlist.yaml (u)"),
        Line::from("下载并替换本地 watchlist.yaml (p)"),
        Line::from("忽略当前远端变化 (x)"),
        Line::from(snapshot.settings.status.as_str()),
        Line::from("Esc 返回"),
    ];
    frame.render_widget(
        Paragraph::new(lines).block(Block::default().title("同步").borders(Borders::ALL)),
        area,
    );
}

fn draw_diagnostics(
    frame: &mut Frame<'_>,
    area: Rect,
    snapshot: &AppSnapshot,
    editing: Option<&str>,
) {
    let notice = snapshot
        .settings
        .notice
        .as_ref()
        .map(|notice| notice.message.as_str())
        .unwrap_or_default();
    let lines = vec![
        Line::from("导入旧版 data.yaml (i) · 合并到当前自选，源文件保持不变"),
        Line::from(
            editing
                .map(|path| format!("文件路径: {path}_  [Enter 导入 / Esc 取消]"))
                .unwrap_or_default(),
        ),
        Line::from("导出诊断信息 (e)"),
        Line::from("打开日志目录 (l)"),
        Line::from("打开数据目录 (d)"),
        Line::from(snapshot.settings.status.as_str()),
        Line::from(notice),
        Line::from(snapshot.error.as_deref().unwrap_or("")),
        Line::from("Esc 返回"),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .block(
                Block::default()
                    .title("导入、诊断与目录")
                    .borders(Borders::ALL),
            )
            .wrap(ratatui::widgets::Wrap { trim: false }),
        area,
    );
}

fn draw_update(frame: &mut Frame<'_>, area: Rect, snapshot: &AppSnapshot) {
    let update = &snapshot.update;
    let lines = vec![
        Line::from(format!("版本: {}", update.version)),
        Line::from(if update.checking {
            "正在检查更新…"
        } else if update.available {
            "发现新版本"
        } else {
            "无可用更新"
        }),
        Line::from(update.notes.clone()),
        Line::from(format!(
            "下载: {} / {} bytes · {:.1} KB/s",
            update.downloaded,
            update.total.unwrap_or(0),
            update.speed_bytes_per_second as f64 / 1024.0
        )),
        Line::from(if update.installing {
            "正在安装"
        } else if update.downloading {
            "正在下载"
        } else {
            ""
        }),
        Line::from(update.error.as_deref().unwrap_or("")),
        Line::from("c 检查  d 下载  x 取消  o 打开下载 · Esc 返回"),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .block(Block::default().title("更新").borders(Borders::ALL))
            .wrap(ratatui::widgets::Wrap { trim: true }),
        area,
    );
}

fn draw_quotes(frame: &mut Frame<'_>, area: Rect, snapshot: &AppSnapshot, selected: usize) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(3),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(area);
    let groups = snapshot
        .groups
        .iter()
        .take(10)
        .enumerate()
        .map(|(index, group)| {
            let number = if index == 9 {
                '0'
            } else {
                char::from_digit((index + 1) as u32, 10).unwrap_or('?')
            };
            let active = if group.is_all {
                matches!(snapshot.active_group.as_str(), "所有" | "All")
            } else {
                group.name == snapshot.active_group
            };
            let style = if active {
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
            } else {
                Style::default().fg(Color::Gray)
            };
            Span::styled(format!(" {number}:{} ", group.name), style)
        });
    let visible: Vec<_> = snapshot
        .terminal_columns
        .iter()
        .filter(|column| column.visible)
        .collect();
    let header = Row::new(visible.iter().map(|column| column.title.clone()))
        .style(Style::default().add_modifier(Modifier::BOLD));
    let rows = snapshot
        .rows
        .iter()
        .map(|row| quote_table_row(row, &visible, &snapshot.floating_style));
    let widths: Vec<_> = visible
        .iter()
        .map(|column| {
            let preferred = if column.max_width > 0.0 {
                column.max_width.round() as u16
            } else {
                default_column_width(column.id)
            };
            Constraint::Length(preferred.clamp(4, 60))
        })
        .collect();
    let table = Table::new(rows, widths)
        .header(header)
        .block(Block::default().borders(Borders::ALL))
        .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("› ");
    let mut state = ratatui::widgets::TableState::default();
    if !snapshot.rows.is_empty() {
        state.select(Some(selected.min(snapshot.rows.len() - 1)));
    }
    frame.render_stateful_widget(table, chunks[0], &mut state);
    frame.render_widget(Paragraph::new(Line::from_iter(groups)), chunks[1]);
    let status = if snapshot.status.is_empty() {
        "↑/↓ 选择  Enter 分时图  r 刷新  q 退出"
    } else {
        &snapshot.status
    };
    frame.render_widget(Paragraph::new(status), chunks[2]);
}

fn default_column_width(id: usize) -> u16 {
    match id {
        0 => 10,
        1 => 16,
        2 => 12,
        3 => 10,
        _ => 12,
    }
}

fn quote_table_row<'a>(
    row: &'a QuoteRow,
    columns: &[&mystocks_application::ui::ColumnView],
    style: &FloatingStyle,
) -> Row<'a> {
    Row::new(columns.iter().map(|column| {
        row.cells
            .get(column.id)
            .map(|cell| {
                let cell_style = column_style(column, cell.tone, style);
                Span::styled(cell.text.clone(), cell_style)
            })
            .unwrap_or_else(|| Span::raw("—".to_owned()))
    }))
}

fn column_style(
    column: &mystocks_application::ui::ColumnView,
    tone: Tone,
    style: &FloatingStyle,
) -> Style {
    if column.tone_enabled {
        tone_style(tone, style)
    } else {
        Style::default().fg(packed_color(style.foreground))
    }
}

fn draw_chart(
    frame: &mut Frame<'_>,
    area: Rect,
    snapshot: &AppSnapshot,
    candle_view: CandleViewport,
) {
    let chart = &snapshot.chart;
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(8),
            Constraint::Length(1),
        ])
        .split(area);
    let period_name = period_name(chart.period);
    let quote = snapshot.rows.iter().find(|row| row.code == chart.code);
    let change = quote
        .and_then(|row| row.cells.get(3))
        .map(|cell| cell.text.as_str())
        .unwrap_or("--");
    let last_price = if chart.period.is_timeline() {
        chart.timeline.last().map(|point| point.price)
    } else {
        chart.candles.last().map(|candle| candle.close)
    };
    let title = format!(
        "{} ({})  {}  最新 {}  涨跌 {}",
        chart.name,
        chart.code,
        period_name,
        last_price
            .map(|price| format!("{price:.2}"))
            .unwrap_or_else(|| "--".into()),
        change,
    );
    frame.render_widget(
        Paragraph::new(title).style(Style::default().add_modifier(Modifier::BOLD)),
        chunks[0],
    );
    if chart.loading {
        frame.render_widget(Paragraph::new("正在加载图表数据…"), chunks[1]);
    } else if let Some(error) = &chart.error {
        frame.render_widget(Paragraph::new(error.as_str()), chunks[1]);
    } else if chart.period.is_timeline() {
        if chart.timeline.is_empty() {
            frame.render_widget(Paragraph::new("暂无分时数据"), chunks[1]);
        } else {
            draw_timeline(frame, chunks[1], chart);
        }
    } else if chart.candles.is_empty() {
        frame.render_widget(Paragraph::new("暂无 K 线数据"), chunks[1]);
    } else {
        draw_candles(frame, chunks[1], chart, candle_view);
    }
    frame.render_widget(
        Paragraph::new("t 分时 5 五日 d 日K w 周K m 月K  + 放大 - 缩小 ←/→ 平移 Esc 返回"),
        chunks[2],
    );
}

fn period_name(period: ChartPeriod) -> &'static str {
    match period {
        ChartPeriod::Timeline => "分时",
        ChartPeriod::FiveDay => "五日分时",
        ChartPeriod::Day => "日K",
        ChartPeriod::Week => "周K",
        ChartPeriod::Month => "月K",
    }
}

fn trade_axis_length(periods: &[mystocks_application::ui::ChartTradePeriod]) -> f64 {
    let total = periods
        .iter()
        .map(|period| period.end_ms.saturating_sub(period.begin_ms).max(0) as f64 / 60_000.0)
        .sum::<f64>();
    if total > 0.0 { total } else { 240.0 }
}

fn timeline_x(timestamp: i64, periods: &[mystocks_application::ui::ChartTradePeriod]) -> f64 {
    let mut offset = 0.0;
    for period in periods {
        let duration = period.end_ms.saturating_sub(period.begin_ms).max(0) as f64 / 60_000.0;
        if timestamp <= period.end_ms {
            let elapsed = timestamp.saturating_sub(period.begin_ms).max(0) as f64 / 60_000.0;
            return offset + elapsed.min(duration);
        }
        offset += duration;
    }
    offset
}

fn dense_line(points: &[(f64, f64)], subdivisions: usize) -> Vec<(f64, f64)> {
    if points.len() < 2 || subdivisions <= 1 {
        return points.to_vec();
    }
    let mut dense = Vec::with_capacity((points.len() - 1) * subdivisions + 1);
    dense.push(points[0]);
    for pair in points.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        for step in 1..subdivisions {
            let ratio = step as f64 / subdivisions as f64;
            dense.push((x0 + (x1 - x0) * ratio, y0 + (y1 - y0) * ratio));
        }
        dense.push((x1, y1));
    }
    dense
}

fn timeline_axis_labels() -> Vec<Span<'static>> {
    ["09:30", "10:30", "11:30 / 13:00", "14:00", "15:00"]
        .into_iter()
        .map(Span::from)
        .collect()
}

fn draw_timeline(frame: &mut Frame<'_>, area: Rect, chart: &mystocks_application::ui::ChartView) {
    let raw_points: Vec<(f64, f64)> = chart
        .timeline
        .iter()
        .map(|point| {
            (
                timeline_x(point.timestamp, &chart.trade_periods),
                point.price,
            )
        })
        .collect();
    let points = dense_line(&raw_points, 4);
    let mut average_points = Vec::new();
    for pair in chart.timeline.windows(2) {
        if let (Some(a0), Some(a1)) = (pair[0].average, pair[1].average) {
            let x0 = timeline_x(pair[0].timestamp, &chart.trade_periods);
            let x1 = timeline_x(pair[1].timestamp, &chart.trade_periods);
            average_points.extend(dense_line(&[(x0, a0), (x1, a1)], 4).into_iter().take(4));
        }
    }
    if let Some(last) = chart
        .timeline
        .last()
        .filter(|point| point.average.is_some())
    {
        average_points.push((
            timeline_x(last.timestamp, &chart.trade_periods),
            last.average.unwrap_or_default(),
        ));
    }
    let averages = average_points;
    let end_x =
        trade_axis_length(&chart.trade_periods).max(raw_points.last().map(|p| p.0).unwrap_or(1.0));
    let (low, high) = chart
        .timeline_low
        .zip(chart.timeline_high)
        .unwrap_or_else(|| {
            let low = chart
                .timeline
                .iter()
                .map(|point| point.price)
                .reduce(f64::min)
                .unwrap_or(0.0);
            let high = chart
                .timeline
                .iter()
                .map(|point| point.price)
                .reduce(f64::max)
                .unwrap_or(1.0);
            (low, high)
        });
    let (min_y, max_y) = padded_range(low, high);
    let reference = chart
        .pre_close
        .map(|close| vec![(0.0, close), (end_x, close)])
        .unwrap_or_default();
    let datasets = vec![
        Dataset::default()
            .name("价格")
            .marker(symbols::Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(packed_color(chart.style.price)))
            .data(&points),
        Dataset::default()
            .name("均价")
            .marker(symbols::Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(packed_color(chart.style.average)))
            .data(&averages),
        Dataset::default()
            .name("昨收")
            .marker(symbols::Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(Color::DarkGray))
            .data(&reference),
    ];
    let labels = timeline_axis_labels();
    let y_labels: Vec<Span<'_>> = vec![format!("{min_y:.2}").into(), format!("{max_y:.2}").into()];
    let chart_areas = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(72), Constraint::Percentage(28)])
        .split(area);
    frame.render_widget(
        Chart::new(datasets)
            .block(
                Block::default()
                    .title("价格 / 均价 / 昨收")
                    .borders(Borders::ALL),
            )
            .x_axis(Axis::default().bounds([0.0, end_x]).labels(labels))
            .y_axis(Axis::default().bounds([min_y, max_y]).labels(y_labels)),
        chart_areas[0],
    );
    let max_volume = chart
        .timeline
        .iter()
        .map(|point| point.volume)
        .fold(0.0_f64, f64::max)
        .max(1.0);
    let bars: Vec<_> = chart
        .timeline
        .iter()
        .map(|point| {
            let x = timeline_x(point.timestamp, &chart.trade_periods);
            Rectangle {
                x: x - 0.35,
                y: 0.0,
                width: 0.7,
                height: point.volume.max(0.0),
                color: Color::Magenta,
            }
        })
        .collect();
    frame.render_widget(
        Canvas::default()
            .block(Block::default().title("成交量").borders(Borders::ALL))
            .x_bounds([0.0, end_x])
            .y_bounds([0.0, max_volume])
            .paint(|context| {
                for bar in &bars {
                    context.draw(bar);
                }
            }),
        chart_areas[1],
    );
}

fn draw_candles(
    frame: &mut Frame<'_>,
    area: Rect,
    chart: &mystocks_application::ui::ChartView,
    candle_view: CandleViewport,
) {
    let valid: Vec<_> = chart
        .candles
        .iter()
        .filter(|candle| {
            candle.low <= candle.high
                && candle.open >= candle.low
                && candle.open <= candle.high
                && candle.close >= candle.low
                && candle.close <= candle.high
        })
        .collect();
    if valid.is_empty() {
        frame.render_widget(Paragraph::new("暂无有效 OHLC 数据"), area);
        return;
    }
    let range = candle_view.range(valid.len());
    let visible = &valid[range.clone()];
    let low = visible
        .iter()
        .map(|candle| candle.low)
        .fold(f64::INFINITY, f64::min);
    let high = visible
        .iter()
        .map(|candle| candle.high)
        .fold(f64::NEG_INFINITY, f64::max);
    let (min_y, max_y) = padded_range(low, high);
    let volume_max = visible
        .iter()
        .map(|candle| candle.volume.max(0.0))
        .fold(0.0_f64, f64::max)
        .max(1.0);
    let areas = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(72), Constraint::Percentage(28)])
        .split(area);
    let candles: Vec<_> = visible
        .iter()
        .enumerate()
        .map(|(index, candle)| {
            let x = index as f64;
            let color = if candle.close >= candle.open {
                packed_color(chart.style.up)
            } else {
                packed_color(chart.style.down)
            };
            let wick = CanvasLine {
                x1: x,
                y1: candle.low,
                x2: x,
                y2: candle.high,
                color,
            };
            let body = Rectangle {
                x: x - 0.3,
                y: candle.open.min(candle.close),
                width: 0.6,
                height: (candle.close - candle.open)
                    .abs()
                    .max((max_y - min_y) / 240.0),
                color,
            };
            (wick, body)
        })
        .collect();
    let last_index = visible.len().saturating_sub(1) as f64;
    frame.render_widget(
        Canvas::default()
            .block(
                Block::default()
                    .title(format!(
                        "OHLC  {} — {}  ({}/{})",
                        visible[0].label,
                        visible[visible.len() - 1].label,
                        visible.len(),
                        valid.len()
                    ))
                    .borders(Borders::ALL),
            )
            .x_bounds([-0.5, last_index + 0.5])
            .y_bounds([min_y, max_y])
            .paint(|context| {
                for (wick, body) in &candles {
                    context.draw(wick);
                    context.draw(body);
                }
            }),
        areas[0],
    );
    let volumes: Vec<_> = visible
        .iter()
        .enumerate()
        .map(|(index, candle)| {
            let color = if candle.close >= candle.open {
                packed_color(chart.style.up)
            } else {
                packed_color(chart.style.down)
            };
            Rectangle {
                x: index as f64 - 0.3,
                y: 0.0,
                width: 0.6,
                height: candle.volume.max(0.0),
                color,
            }
        })
        .collect();
    frame.render_widget(
        Canvas::default()
            .block(Block::default().title("成交量").borders(Borders::ALL))
            .x_bounds([-0.5, last_index + 0.5])
            .y_bounds([0.0, volume_max])
            .paint(|context| {
                for volume in &volumes {
                    context.draw(volume);
                }
            }),
        areas[1],
    );
}

fn padded_range(low: f64, high: f64) -> (f64, f64) {
    let span = (high - low).abs();
    let padding = if span == 0.0 {
        low.abs().max(1.0) * 0.01
    } else {
        span * 0.05
    };
    (low - padding, high + padding)
}

fn tone_style(tone: Tone, style: &FloatingStyle) -> Style {
    let color = match tone {
        Tone::Up => packed_color(style.up),
        Tone::Down => packed_color(style.down),
        Tone::Muted => Color::DarkGray,
        Tone::Warning => Color::Yellow,
        Tone::Neutral => packed_color(style.foreground),
    };
    Style::default().fg(color)
}

fn packed_color(rgba: u32) -> Color {
    let [red, green, blue, _] = rgba.to_be_bytes();
    Color::Rgb(red, green, blue)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn draws_intraday_price_and_volume_chart() {
        let mut snapshot = AppSnapshot::default();
        snapshot.chart.code = "600000".into();
        snapshot.chart.name = "浦发银行".into();
        snapshot.chart.pre_close = Some(10.0);
        snapshot.chart.timeline = vec![
            mystocks_application::ui::TimelinePoint {
                label: "09:30".into(),
                price: 10.1,
                average: Some(10.05),
                volume: 1200.0,
                ..Default::default()
            },
            mystocks_application::ui::TimelinePoint {
                label: "09:31".into(),
                price: 10.2,
                average: Some(10.1),
                volume: 2400.0,
                ..Default::default()
            },
        ];
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &snapshot,
                    Page::Chart,
                    0,
                    0,
                    None,
                    CandleViewport::default(),
                )
            })
            .unwrap();
    }

    #[test]
    fn enter_opens_selected_stock_chart() {
        let mut snapshot = AppSnapshot::default();
        snapshot.rows.push(QuoteRow {
            code: "600000".into(),
            name: "浦发银行".into(),
            ..Default::default()
        });
        let (bridge, mut commands, _) = UiBridge::channel(snapshot.clone(), 4);
        let mut page = Page::Quotes;
        let mut selected = 0;
        let mut section = 0;
        let mut editing = None;

        assert!(!handle_key(
            KeyCode::Enter,
            KeyModifiers::NONE,
            &snapshot,
            &bridge,
            &mut page,
            &mut selected,
            &mut section,
            &mut editing,
            &mut CandleViewport::default(),
        ));
        assert_eq!(page, Page::Chart);
        assert!(matches!(
            commands.try_recv(),
            Ok(UiCommand::OpenChart { code, period: ChartPeriod::Timeline, .. }) if code == "600000"
        ));
    }

    #[test]
    fn quote_row_uses_foreground_or_tone_color_per_column() {
        let columns = [
            mystocks_application::ui::ColumnView {
                id: 0,
                tone_enabled: false,
                ..Default::default()
            },
            mystocks_application::ui::ColumnView {
                id: 1,
                tone_enabled: true,
                ..Default::default()
            },
        ];
        let style = FloatingStyle {
            foreground: 0x112233ff,
            up: 0xff0000ff,
            down: 0x00ff00ff,
            ..Default::default()
        };
        let foreground = column_style(&columns[0], Tone::Up, &style);
        let tone = column_style(&columns[1], Tone::Down, &style);
        assert_eq!(foreground.fg, Some(Color::Rgb(0x11, 0x22, 0x33)));
        assert_eq!(tone.fg, Some(Color::Rgb(0x00, 0xff, 0x00)));
    }

    #[test]
    fn quote_page_has_no_brand_title_and_places_groups_below_table() {
        let snapshot = AppSnapshot {
            groups: vec![mystocks_application::ui::GroupView {
                name: "科技".into(),
                ..Default::default()
            }],
            rows: vec![QuoteRow {
                code: "600000".into(),
                name: "浦发银行".into(),
                ..Default::default()
            }],
            terminal_columns: vec![mystocks_application::ui::ColumnView {
                id: 1,
                title: "名称".into(),
                visible: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &snapshot,
                    Page::Quotes,
                    0,
                    0,
                    None,
                    CandleViewport::default(),
                )
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let lines: Vec<String> = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect()
            })
            .collect();
        let title = lines.join("\n");
        assert!(!title.contains("myStocks 行情"));
        let compact_lines: Vec<String> = lines
            .iter()
            .map(|line| {
                line.chars()
                    .filter(|character| !character.is_whitespace())
                    .collect()
            })
            .collect();
        let table_line = compact_lines
            .iter()
            .position(|line| line.contains("┌"))
            .unwrap();
        let group_line = compact_lines
            .iter()
            .position(|line| line.contains("1:科技"))
            .unwrap();
        assert!(group_line > table_line);
    }

    #[test]
    fn diagnostics_import_submits_path_and_supports_cancel() {
        let snapshot = AppSnapshot::default();
        let (bridge, mut commands, _) = UiBridge::channel(snapshot.clone(), 4);
        let mut page = Page::Diagnostics;
        let mut selected = 0;
        let mut section = 0;
        let mut editing = None;
        let mut view = CandleViewport::default();
        for key in [KeyCode::Char('i'), KeyCode::Esc] {
            handle_key(
                key,
                KeyModifiers::NONE,
                &snapshot,
                &bridge,
                &mut page,
                &mut selected,
                &mut section,
                &mut editing,
                &mut view,
            );
        }
        assert!(commands.try_recv().is_err());
        editing = Some("\"C:\\old files\\data.yaml\"".into());
        handle_key(
            KeyCode::Enter,
            KeyModifiers::NONE,
            &snapshot,
            &bridge,
            &mut page,
            &mut selected,
            &mut section,
            &mut editing,
            &mut view,
        );
        assert!(
            matches!(commands.try_recv(), Ok(UiCommand::ImportLegacyWatchlist { path }) if path == "C:\\old files\\data.yaml")
        );
        assert!(editing.is_none());
    }

    #[test]
    fn group_digit_selects_group_by_snapshot_order() {
        let snapshot = AppSnapshot {
            groups: vec![
                mystocks_application::ui::GroupView {
                    name: "所有".into(),
                    is_all: true,
                    ..Default::default()
                },
                mystocks_application::ui::GroupView {
                    name: "科技".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let (bridge, mut commands, _) = UiBridge::channel(snapshot.clone(), 4);
        let mut page = Page::Quotes;
        let mut selected = 0;
        let mut section = 0;
        let mut editing = None;
        handle_key(
            KeyCode::Char('2'),
            KeyModifiers::NONE,
            &snapshot,
            &bridge,
            &mut page,
            &mut selected,
            &mut section,
            &mut editing,
            &mut CandleViewport::default(),
        );
        assert!(matches!(commands.try_recv(), Ok(UiCommand::SelectGroup(name)) if name == "科技"));
    }

    #[test]
    fn chart_period_shortcut_sends_weekly_period() {
        let snapshot = AppSnapshot::default();
        let (bridge, mut commands, _) = UiBridge::channel(snapshot.clone(), 4);
        let mut page = Page::Chart;
        let mut selected = 0;
        let mut section = 0;
        let mut editing = None;
        handle_key(
            KeyCode::Char('w'),
            KeyModifiers::NONE,
            &snapshot,
            &bridge,
            &mut page,
            &mut selected,
            &mut section,
            &mut editing,
            &mut CandleViewport::default(),
        );
        assert!(matches!(
            commands.try_recv(),
            Ok(UiCommand::SetChartPeriod {
                period: ChartPeriod::Week,
                hover: false
            })
        ));
    }

    #[test]
    fn timeline_axis_covers_close_and_skips_lunch_break() {
        let first = mystocks_application::ui::ChartTradePeriod {
            begin_ms: 0,
            end_ms: 120 * 60_000,
        };
        let second = mystocks_application::ui::ChartTradePeriod {
            begin_ms: 210 * 60_000,
            end_ms: 330 * 60_000,
        };
        let periods = [first, second];
        assert_eq!(trade_axis_length(&periods), 240.0);
        assert_eq!(timeline_x(240 * 60_000, &periods), 150.0);
        assert_eq!(timeline_x(330 * 60_000, &periods), 240.0);
    }

    #[test]
    fn draws_daily_ohlc_candles_and_volume() {
        let mut snapshot = AppSnapshot::default();
        snapshot.chart.period = ChartPeriod::Day;
        snapshot.chart.candles = vec![
            mystocks_application::ui::Candle {
                label: "2026-12-16".into(),
                open: 10.0,
                high: 11.0,
                low: 9.5,
                close: 10.8,
                volume: 1200.0,
                ..Default::default()
            },
            mystocks_application::ui::Candle {
                label: "2026-12-17".into(),
                open: 10.8,
                high: 11.2,
                low: 10.1,
                close: 10.3,
                volume: 1800.0,
                ..Default::default()
            },
        ];
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &snapshot,
                    Page::Chart,
                    0,
                    0,
                    None,
                    CandleViewport::default(),
                )
            })
            .unwrap();
    }

    #[test]
    fn candle_zoom_pan_clamps_and_preserves_right_edge() {
        let mut view = CandleViewport::default();
        assert_eq!(view.range(200), 140..200);
        view.zoom(200, true);
        assert_eq!(view.range(200), 152..200);
        pan_candles(&mut view, 200, -1);
        assert_eq!(view.range(200), 140..188);
        view.zoom(200, false);
        assert_eq!(view.range(200), 128..188);
        for _ in 0..200 {
            pan_candles(&mut view, 200, -1);
        }
        assert_eq!(view.range(200).start, 0);
        for _ in 0..200 {
            pan_candles(&mut view, 200, 1);
        }
        assert_eq!(view.range(200).end, 200);
        assert_eq!(view.range(0), 0..0);
        assert_eq!(view.range(2), 0..2);
    }

    #[test]
    fn candle_keys_zoom_and_pan_without_application_commands() {
        let mut snapshot = AppSnapshot::default();
        snapshot.chart.period = ChartPeriod::Day;
        snapshot.chart.candles = vec![mystocks_application::ui::Candle::default(); 200];
        let (bridge, mut commands, _) = UiBridge::channel(snapshot.clone(), 4);
        let mut page = Page::Chart;
        let mut selected = 0;
        let mut section = 0;
        let mut editing = None;
        let mut view = CandleViewport::default();
        for key in [
            KeyCode::Char('+'),
            KeyCode::Left,
            KeyCode::Char('-'),
            KeyCode::Right,
        ] {
            assert!(!handle_key(
                key,
                KeyModifiers::NONE,
                &snapshot,
                &bridge,
                &mut page,
                &mut selected,
                &mut section,
                &mut editing,
                &mut view
            ));
        }
        assert_eq!(view.range(200), 140..200);
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn intraday_interpolation_refines_only_between_actual_samples() {
        let actual = [(0.0, 10.0), (3.0, 13.0)];
        let refined = dense_line(&actual, 4);
        assert_eq!(refined.len(), 5);
        assert_eq!(refined.first(), Some(&actual[0]));
        assert_eq!(refined.last(), Some(&actual[1]));
        assert_eq!(refined[1], (0.75, 10.75));
        assert_eq!(refined[3], (2.25, 12.25));
        assert_eq!(dense_line(&actual[..1], 4), vec![actual[0]]);
    }

    #[test]
    fn intraday_axis_labels_cover_full_session_and_lunch_boundary() {
        let labels: Vec<_> = timeline_axis_labels()
            .into_iter()
            .map(|span| span.content.to_string())
            .collect();
        assert_eq!(
            labels,
            ["09:30", "10:30", "11:30 / 13:00", "14:00", "15:00"]
        );
    }

    #[test]
    fn chart_range_has_room_for_flat_series() {
        let (low, high) = padded_range(10.0, 10.0);
        assert!(low < 10.0 && high > 10.0);
    }

    #[test]
    fn draws_empty_quote_snapshot() {
        let backend = TestBackend::new(60, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &AppSnapshot::default(),
                    Page::Quotes,
                    0,
                    0,
                    None,
                    CandleViewport::default(),
                )
            })
            .unwrap();
    }
}
