//! Ratatui terminal adapter for the application snapshot and command bridge.

use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use mystocks_application::ui::{
    AppSnapshot, ChartPeriod, FieldKind, FloatingStyle, QuoteRow, SettingField,
    TerminalDisguiseMode, Tone, UiBridge, UiCommand, WatchMutation,
};
use ratatui::{
    Frame, Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Cell, Paragraph, Row, Table, TableState},
};
use serde_json::{Value, json};
use std::{
    io,
    process::Command,
    time::{Duration, Instant},
};

mod market;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Quotes,
    Market,
    Constituents,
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

#[derive(Clone, Debug, PartialEq, Eq)]
struct EditorBuffer {
    text: String,
    cursor: usize,
    error: Option<String>,
}

impl Default for EditorBuffer {
    fn default() -> Self {
        String::new().into()
    }
}

impl From<String> for EditorBuffer {
    fn from(text: String) -> Self {
        Self {
            cursor: text.len(),
            text,
            error: None,
        }
    }
}

impl From<&str> for EditorBuffer {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl EditorBuffer {
    fn insert(&mut self, character: char) {
        self.text.insert(self.cursor, character);
        self.cursor += character.len_utf8();
        self.error = None;
    }

    fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let previous = self.text[..self.cursor]
            .char_indices()
            .last()
            .map(|(index, _)| index)
            .unwrap_or(0);
        self.text.drain(previous..self.cursor);
        self.cursor = previous;
        self.error = None;
    }

    fn delete(&mut self) {
        if self.cursor >= self.text.len() {
            return;
        }
        let next = self.text[self.cursor..]
            .char_indices()
            .nth(1)
            .map(|(index, _)| self.cursor + index)
            .unwrap_or(self.text.len());
        self.text.drain(self.cursor..next);
        self.error = None;
    }

    fn move_left(&mut self) {
        if self.cursor > 0 {
            self.cursor = self.text[..self.cursor]
                .char_indices()
                .last()
                .map(|(index, _)| index)
                .unwrap_or(0);
        }
    }

    fn move_right(&mut self) {
        if self.cursor < self.text.len() {
            self.cursor += self.text[self.cursor..]
                .chars()
                .next()
                .map(char::len_utf8)
                .unwrap_or(0);
        }
    }
}

#[derive(Clone, Copy)]
struct FunctionMenuItem {
    key: &'static str,
    label: &'static str,
}

const FUNCTION_MENU: [FunctionMenuItem; 10] = [
    FunctionMenuItem {
        key: "F1",
        label: "行情",
    },
    FunctionMenuItem {
        key: "F2",
        label: "设置",
    },
    FunctionMenuItem {
        key: "F3",
        label: "市场",
    },
    FunctionMenuItem {
        key: "F4",
        label: "自选",
    },
    FunctionMenuItem {
        key: "F5",
        label: "分组",
    },
    FunctionMenuItem {
        key: "F6",
        label: "提醒",
    },
    FunctionMenuItem {
        key: "F7",
        label: "更新",
    },
    FunctionMenuItem {
        key: "F8",
        label: "同步",
    },
    FunctionMenuItem {
        key: "F9",
        label: "诊断",
    },
    FunctionMenuItem {
        key: "F10",
        label: "指数",
    },
];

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
    let mut editing: Option<EditorBuffer> = None;
    let mut option_focus = option_focus_for(&snapshot, page, section, selected);
    let mut temporary_reveal_until: Option<Instant> = None;
    let mut process_lines = Vec::new();
    let mut next_process_refresh = Instant::now();
    let mut candle_view = CandleViewport {
        start: usize::MAX,
        count: 60,
    };
    let mut market_state = market::MarketState::default();
    let mut constituent_state = market::ConstituentState::default();
    let menu_visible_until = Instant::now() + Duration::from_secs(8);
    let shell_prompt = disguise_prompt();

    loop {
        if temporary_reveal_until.is_some_and(|until| Instant::now() >= until) {
            temporary_reveal_until = None;
        }
        if snapshot.terminal_style.disguise_enabled
            && snapshot.terminal_style.disguise_mode == TerminalDisguiseMode::Processes
            && Instant::now() >= next_process_refresh
        {
            process_lines = system_process_lines();
            next_process_refresh = Instant::now() + Duration::from_secs(2);
        }
        terminal.draw(|frame| {
            if snapshot.terminal_style.disguise_enabled && temporary_reveal_until.is_none() {
                draw_disguise(frame, &snapshot, &process_lines, &shell_prompt);
            } else {
                draw(
                    frame,
                    &snapshot,
                    page,
                    selected,
                    section,
                    editing.as_ref(),
                    option_focus,
                    candle_view,
                    Instant::now() < menu_visible_until,
                    &mut market_state,
                    &mut constituent_state,
                )
            }
        })?;
        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(key)
                    if snapshot.terminal_style.disguise_enabled
                        && key.code == KeyCode::Char(' ') =>
                {
                    match key.kind {
                        KeyEventKind::Release => temporary_reveal_until = None,
                        KeyEventKind::Press | KeyEventKind::Repeat => {
                            temporary_reveal_until = Some(Instant::now() + Duration::from_secs(10));
                        }
                    }
                }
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
                            &mut option_focus,
                            &mut candle_view,
                            &mut market_state,
                            &mut constituent_state,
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
    editing: &mut Option<EditorBuffer>,
    option_focus: &mut usize,
    candle_view: &mut CandleViewport,
    market_state: &mut market::MarketState,
    constituent_state: &mut market::ConstituentState,
) -> bool {
    if let Some(buffer) = editing.as_mut() {
        match key {
            KeyCode::Esc => *editing = None,
            KeyCode::Left => buffer.move_left(),
            KeyCode::Right => buffer.move_right(),
            KeyCode::Home => buffer.cursor = 0,
            KeyCode::End => buffer.cursor = buffer.text.len(),
            KeyCode::Delete => buffer.delete(),
            KeyCode::Backspace => buffer.backspace(),
            KeyCode::Enter => match *page {
                Page::Settings => {
                    if let Some(field) = snapshot
                        .settings
                        .sections
                        .get(*section)
                        .and_then(|s| s.fields.get(*selected))
                    {
                        match setting_value(field, &buffer.text) {
                            Ok(value) => {
                                if bridge
                                    .send(UiCommand::SetSetting {
                                        key: field.key.clone(),
                                        value,
                                    })
                                    .is_ok()
                                {
                                    *editing = None;
                                }
                            }
                            Err(error) => buffer.error = Some(error),
                        }
                    }
                }
                Page::Diagnostics => {
                    let path = buffer.text.trim().trim_matches('"');
                    if path.is_empty() {
                        return false;
                    }
                    if bridge
                        .send(UiCommand::ImportLegacyWatchlist { path: path.into() })
                        .is_err()
                    {
                        return false;
                    }
                    *editing = None;
                }
                Page::Watchlist => {
                    let _ = bridge.send(UiCommand::Search(buffer.text.clone()));
                    *editing = None;
                }
                Page::Groups => {
                    let mut groups = snapshot.settings.groups.clone();
                    groups.push(mystocks_application::ui::GroupView {
                        name: buffer.text.clone(),
                        ..Default::default()
                    });
                    let all_position = groups.iter().position(|group| group.is_all).unwrap_or(0);
                    let _ = bridge.send(UiCommand::MutateWatchlist(WatchMutation::SaveGroups {
                        groups,
                        all_position,
                        ungrouped_only: true,
                    }));
                    *editing = None;
                }
                _ => *editing = None,
            },
            KeyCode::Char(character) if !modifiers.contains(KeyModifiers::CONTROL) => {
                buffer.insert(character)
            }
            _ => {}
        }
        return false;
    }
    if *page == Page::Market {
        if let Some(navigation) = market::handle_key(key, modifiers, snapshot, bridge, market_state)
        {
            *page = match navigation {
                market::Navigation::Chart => Page::Chart,
                market::Navigation::Constituents => Page::Constituents,
            };
            *selected = 0;
            return false;
        }
        if matches!(key, KeyCode::Esc | KeyCode::Char('q')) {
            switch_page(bridge, *page, Page::Quotes, selected);
            *page = Page::Quotes;
            return false;
        }
        if matches!(key, KeyCode::F(1..=10))
            || (modifiers.contains(KeyModifiers::CONTROL)
                && matches!(key, KeyCode::Char('q' | 'c')))
        {
            // Fall through to shared page switches or the global quit shortcut.
        } else {
            return false;
        }
    }
    if *page == Page::Constituents {
        if let Some(navigation) =
            market::handle_constituents_key(key, modifiers, snapshot, bridge, constituent_state)
        {
            if navigation == market::Navigation::Chart {
                *page = Page::Chart;
                *selected = 0;
            }
            return false;
        }
        if matches!(key, KeyCode::Esc | KeyCode::Char('q')) {
            *page = Page::Market;
            *selected = 0;
            return false;
        }
        if !(matches!(key, KeyCode::F(1..=10))
            || (modifiers.contains(KeyModifiers::CONTROL)
                && matches!(key, KeyCode::Char('q' | 'c'))))
        {
            return false;
        }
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
        KeyCode::Char('i') if *page == Page::Quotes => {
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
            *editing = Some(EditorBuffer::default());
            false
        }
        KeyCode::Char('a') if *page == Page::Watchlist => {
            if *selected < snapshot.settings.search_results.len()
                && let Some(item) = snapshot.settings.search_results.get(*selected)
            {
                let _ = bridge.send(UiCommand::MutateWatchlist(WatchMutation::Add(item.clone())));
            }
            false
        }
        KeyCode::Char('x') if *page == Page::Watchlist => {
            let index = selected.saturating_sub(snapshot.settings.search_results.len());
            if *selected >= snapshot.settings.search_results.len()
                && let Some(item) = snapshot.settings.watchlist.get(index)
            {
                let _ = bridge.send(UiCommand::MutateWatchlist(WatchMutation::Remove(
                    item.code.clone(),
                )));
                *selected = snapshot.settings.search_results.len()
                    + index
                        .saturating_sub(1)
                        .min(snapshot.settings.watchlist.len().saturating_sub(2));
            }
            false
        }
        KeyCode::Char('n') if *page == Page::Groups => {
            *editing = Some(EditorBuffer::default());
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
            *editing = Some(EditorBuffer::default());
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
            *option_focus = option_focus_for(snapshot, *page, *section, *selected);
            false
        }
        KeyCode::BackTab if *page == Page::Settings => {
            *section = section
                .checked_sub(1)
                .unwrap_or_else(|| snapshot.settings.sections.len().saturating_sub(1));
            *selected = 0;
            *option_focus = option_focus_for(snapshot, *page, *section, *selected);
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
        KeyCode::Char('+') | KeyCode::Char('=') if *page == Page::Settings => {
            adjust_selected_number(snapshot, bridge, *section, *selected, 1.0);
            false
        }
        KeyCode::Char('-') if *page == Page::Settings => {
            adjust_selected_number(snapshot, bridge, *section, *selected, -1.0);
            false
        }
        KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') if *page == Page::Settings => {
            if let Some(field) = snapshot
                .settings
                .sections
                .get(*section)
                .and_then(|s| s.fields.get(*selected))
                && field.enabled
            {
                match &field.kind {
                    FieldKind::MultiChoice { options } if !options.is_empty() => {
                        if key == KeyCode::Left {
                            *option_focus = option_focus.saturating_sub(1);
                        } else if key == KeyCode::Right {
                            *option_focus = (*option_focus + 1).min(options.len() - 1);
                        } else {
                            toggle_multi_choice(field, *option_focus, bridge);
                        }
                    }
                    FieldKind::Choice { options } if !options.is_empty() => {
                        if key == KeyCode::Left {
                            *option_focus = option_focus.saturating_sub(1);
                        } else if key == KeyCode::Right {
                            *option_focus = (*option_focus + 1).min(options.len() - 1);
                        } else if let Some((value, _)) = options.get(*option_focus % options.len())
                        {
                            let _ = bridge.send(UiCommand::SetSetting {
                                key: field.key.clone(),
                                value: json!(value),
                            });
                        }
                    }
                    _ => {}
                }
            }
            false
        }
        KeyCode::Char(' ') if *page == Page::Settings => {
            if let Some(field) = snapshot
                .settings
                .sections
                .get(*section)
                .and_then(|s| s.fields.get(*selected))
                && field.enabled
                && matches!(field.kind, FieldKind::Bool)
            {
                let _ = bridge.send(UiCommand::SetSetting {
                    key: field.key.clone(),
                    value: json!(!field.value.as_bool().unwrap_or(false)),
                });
            }
            false
        }
        KeyCode::Down | KeyCode::Char('j') => {
            let count = page_item_count(snapshot, *page, *section);
            *selected = selected.saturating_add(1).min(count.saturating_sub(1));
            *option_focus = option_focus_for(snapshot, *page, *section, *selected);
            false
        }
        KeyCode::Up | KeyCode::Char('k') => {
            *selected = selected.saturating_sub(1);
            *option_focus = option_focus_for(snapshot, *page, *section, *selected);
            false
        }
        KeyCode::Char('t') if *page == Page::Chart => set_period(bridge, ChartPeriod::Timeline),
        KeyCode::Char('5') if *page == Page::Chart => set_period(bridge, ChartPeriod::FiveDay),
        KeyCode::Char('d') if *page == Page::Chart => set_period(bridge, ChartPeriod::Day),
        KeyCode::Char('w') if *page == Page::Chart => set_period(bridge, ChartPeriod::Week),
        KeyCode::Char('m') if *page == Page::Chart => set_period(bridge, ChartPeriod::Month),
        KeyCode::Enter => activate_selected(
            snapshot,
            bridge,
            page,
            selected,
            *section,
            editing,
            option_focus,
        ),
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
        Page::Watchlist => {
            snapshot.settings.search_results.len() + snapshot.settings.watchlist.len()
        }
        Page::Indexes => snapshot.settings.available_indexes.len(),
        Page::Groups => snapshot.settings.groups.len(),
        Page::Alerts => snapshot.settings.alert_rules.len(),
        Page::Market => 0,
        Page::Constituents => snapshot.constituents.rows.len(),
        Page::Update | Page::Diagnostics | Page::Sync | Page::Chart => 0,
    }
}

fn activate_selected(
    snapshot: &AppSnapshot,
    bridge: &UiBridge,
    page: &mut Page,
    selected: &usize,
    section: usize,
    editing: &mut Option<EditorBuffer>,
    option_focus: &mut usize,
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
        Page::Watchlist => {
            if *selected < snapshot.settings.search_results.len()
                && let Some(item) = snapshot.settings.search_results.get(*selected)
            {
                let _ = bridge.send(UiCommand::MutateWatchlist(WatchMutation::Add(item.clone())));
            }
        }
        Page::Settings => {
            if let Some(field) = snapshot
                .settings
                .sections
                .get(section)
                .and_then(|s| s.fields.get(*selected))
                && field.enabled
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
                            let value = options
                                .get(*option_focus % options.len())
                                .map(|(value, _)| value.clone())
                                .unwrap_or_default();
                            let _ = bridge.send(UiCommand::SetSetting {
                                key: field.key.clone(),
                                value: json!(value),
                            });
                        }
                    }
                    FieldKind::MultiChoice { options } => {
                        if let Some((value, _)) = options.get(*option_focus % options.len().max(1))
                        {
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
                        let text = if matches!(field.kind, FieldKind::Color) {
                            color_hex(&field.value).unwrap_or_default()
                        } else {
                            field
                                .value
                                .as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| field.value.to_string())
                        };
                        *editing = Some(text.into());
                    }
                }
            }
        }
        Page::Market | Page::Constituents => {}
        Page::Update => {
            let _ = bridge.send(UiCommand::DownloadUpdate { accelerated: false });
        }
        _ => {}
    }
    false
}

fn option_focus_for(snapshot: &AppSnapshot, page: Page, section: usize, selected: usize) -> usize {
    if page != Page::Settings {
        return 0;
    }
    let Some(field) = snapshot
        .settings
        .sections
        .get(section)
        .and_then(|section| section.fields.get(selected))
    else {
        return 0;
    };
    if let FieldKind::Choice { options } = &field.kind {
        let current = field.value.as_str().unwrap_or_default();
        return options
            .iter()
            .position(|(value, _)| value == current)
            .unwrap_or(0);
    }
    0
}

fn adjust_selected_number(
    snapshot: &AppSnapshot,
    bridge: &UiBridge,
    section: usize,
    selected: usize,
    direction: f64,
) {
    if let Some(field) = snapshot
        .settings
        .sections
        .get(section)
        .and_then(|section| section.fields.get(selected))
        && field.enabled
        && let FieldKind::Number { min, max, step } = &field.kind
        && let Some(current) = field.value.as_f64()
    {
        let value = (current + direction * step).clamp(*min, *max);
        let value = if field.value.is_i64() || field.value.is_u64() {
            json!(value.round() as i64)
        } else {
            json!(value)
        };
        let _ = bridge.send(UiCommand::SetSetting {
            key: field.key.clone(),
            value,
        });
    }
}

fn toggle_multi_choice(field: &SettingField, focus: usize, bridge: &UiBridge) {
    if let FieldKind::MultiChoice { options } = &field.kind
        && let Some((value, _)) = options.get(focus)
    {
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

fn color_hex(value: &Value) -> Option<String> {
    let r = value.get("r")?.as_u64()?;
    let g = value.get("g")?.as_u64()?;
    let b = value.get("b")?.as_u64()?;
    Some(format!("#{r:02X}{g:02X}{b:02X}"))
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
        FieldKind::Text | FieldKind::Secret => Ok(json!(text)),
        FieldKind::Color => Ok(json!(text)),
        _ => Err("此设置类型不能文本编辑".into()),
    }
}

#[allow(clippy::too_many_arguments)]
fn draw(
    frame: &mut Frame<'_>,
    snapshot: &AppSnapshot,
    page: Page,
    selected: usize,
    section: usize,
    editing: Option<&EditorBuffer>,
    option_focus: usize,
    candle_view: CandleViewport,
    show_function_menu: bool,
    market_state: &mut market::MarketState,
    constituent_state: &mut market::ConstituentState,
) {
    let area = frame.area();
    let show_function_menu = show_function_menu && area.height > 0;
    let content = Rect {
        height: area.height.saturating_sub(u16::from(show_function_menu)),
        ..area
    };
    match page {
        Page::Quotes => draw_quotes(frame, content, snapshot, selected),
        Page::Chart => draw_chart(frame, content, snapshot, candle_view),
        Page::Settings => draw_settings(
            frame,
            content,
            snapshot,
            selected,
            section,
            editing,
            option_focus,
        ),
        Page::Market => market::draw_with_styles(
            frame,
            content,
            snapshot,
            market_state,
            market_styles(snapshot),
        ),
        Page::Constituents => market::draw_constituents_with_styles(
            frame,
            content,
            snapshot,
            constituent_state,
            market_styles(snapshot),
        ),
        Page::Watchlist => draw_watchlist(frame, content, snapshot, selected, editing),
        Page::Indexes => draw_indexes(frame, content, snapshot, selected),
        Page::Groups => draw_groups(frame, content, snapshot, selected),
        Page::Alerts => draw_alerts(frame, content, snapshot, selected),
        Page::Sync => draw_sync(frame, content, snapshot),
        Page::Update => draw_update(frame, content, snapshot),
        Page::Diagnostics => draw_diagnostics(frame, content, snapshot, editing),
    }
    if show_function_menu {
        draw_function_menu(frame, area, page);
    }
    if !snapshot.terminal_style.show_borders {
        remove_border_glyphs(frame);
    }
}

fn remove_border_glyphs(frame: &mut Frame<'_>) {
    let border_symbols = ["┌", "┐", "└", "┘", "├", "┤", "┬", "┴", "┼", "│", "─"];
    for cell in &mut frame.buffer_mut().content {
        if border_symbols.contains(&cell.symbol()) {
            cell.set_symbol(" ");
        }
    }
}

fn draw_settings(
    frame: &mut Frame<'_>,
    area: Rect,
    snapshot: &AppSnapshot,
    selected: usize,
    section_index: usize,
    editing: Option<&EditorBuffer>,
    option_focus: usize,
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
        let value = if index == selected {
            editing
                .map(|editor| editor_display(editor, field))
                .unwrap_or_else(|| setting_display_value(field, option_focus))
        } else {
            setting_display_value(field, 0)
        };
        let state = if index == selected {
            Style::default().add_modifier(Modifier::REVERSED)
        } else if !field.enabled {
            Style::default().fg(Color::DarkGray)
        } else {
            Style::default()
        };
        Row::new(vec![format!("{marker} {}", field.label), value]).style(state)
    });
    let table = Table::new(
        rows,
        [Constraint::Percentage(38), Constraint::Percentage(62)],
    )
    .header(Row::new(vec!["设置项", "当前值"]).style(Style::default().add_modifier(Modifier::BOLD)))
    .block(Block::default().borders(Borders::ALL));
    let mut table_state = TableState::default();
    if !fields.is_empty() {
        table_state.select(Some(selected.min(fields.len() - 1)));
    }
    if let Some(field) = fields.get(selected)
        && matches!(
            field.kind,
            FieldKind::MultiChoice { .. } | FieldKind::Choice { .. }
        )
    {
        let panes = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(48), Constraint::Percentage(52)])
            .split(chunks[1]);
        frame.render_stateful_widget(table, panes[0], &mut table_state);
        draw_choice_options(frame, panes[1], field, option_focus);
    } else {
        frame.render_stateful_widget(table, chunks[1], &mut table_state);
    }
    let hint = if let Some(field) = fields.get(selected) {
        let control = match &field.kind {
            FieldKind::Bool => "Enter/Space 勾选",
            FieldKind::MultiChoice { .. } | FieldKind::Choice { .. } => {
                "←/→ 选择选项  Space/Enter 勾选"
            }
            _ => "Enter 编辑  ←/→ 移动光标",
        };
        format!(
            "{control} · ↑/↓ 切换项目 · Tab/Shift-Tab 切换分类 · {} · {}",
            field.help, snapshot.settings.status
        )
    } else {
        "↑/↓ 选择  Tab 切换分类  Esc 返回".into()
    };
    let footer_text = editing
        .and_then(|editor| editor.error.as_deref())
        .unwrap_or(&hint);
    frame.render_widget(
        Paragraph::new(footer_text).wrap(ratatui::widgets::Wrap { trim: true }),
        chunks[2],
    );
}

fn draw_choice_options(
    frame: &mut Frame<'_>,
    area: Rect,
    field: &SettingField,
    option_focus: usize,
) {
    let options: &[(String, String)] = match &field.kind {
        FieldKind::MultiChoice { options } | FieldKind::Choice { options } => options,
        _ => return,
    };
    let rows = options.iter().map(|(value, label)| {
        let checked = match &field.kind {
            FieldKind::MultiChoice { .. } => {
                let values = field.value.as_array().cloned().unwrap_or_default();
                let candidate = value
                    .parse::<i64>()
                    .map(|number| json!(number))
                    .unwrap_or_else(|_| json!(value));
                values.contains(&candidate)
            }
            FieldKind::Choice { .. } => field.value.as_str() == Some(value.as_str()),
            _ => false,
        };
        let marker = if checked { "[x]" } else { "[ ]" };
        Row::new(vec![marker, label.as_str()])
    });
    let table = Table::new(rows, [Constraint::Length(5), Constraint::Percentage(95)])
        .header(Row::new(vec!["", "选项"]).style(Style::default().add_modifier(Modifier::BOLD)))
        .block(
            Block::default()
                .title(field.label.as_str())
                .borders(Borders::ALL),
        )
        .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED));
    let mut state = TableState::default();
    if !options.is_empty() {
        state.select(Some(option_focus.min(options.len() - 1)));
    }
    frame.render_stateful_widget(table, area, &mut state);
}

fn editor_display(editor: &EditorBuffer, field: &SettingField) -> String {
    if matches!(field.kind, FieldKind::Secret) {
        return format!("{}|", "•".repeat(editor.text.chars().count()));
    }
    let before = &editor.text[..editor.cursor];
    let after = &editor.text[editor.cursor..];
    format!("{before}|{after}")
}

fn setting_display_value(field: &SettingField, _option_focus: usize) -> String {
    match &field.kind {
        FieldKind::Secret => {
            if field.value.as_str().is_some_and(|s| !s.is_empty()) {
                "••••••••".into()
            } else {
                "(空)".into()
            }
        }
        FieldKind::Bool => if field.value.as_bool().unwrap_or(false) {
            "[x]"
        } else {
            "[ ]"
        }
        .into(),
        FieldKind::MultiChoice { .. } => {
            let count = field.value.as_array().map_or(0, Vec::len);
            format!("{count} 项已勾选")
        }
        FieldKind::Choice { options } => {
            let current = field.value.as_str().unwrap_or_default();
            options
                .iter()
                .find(|(value, _)| value == current)
                .map(|(_, label)| label.clone())
                .unwrap_or_else(|| current.to_owned())
        }
        FieldKind::Color => color_hex(&field.value).unwrap_or_else(|| field.value.to_string()),
        _ => field
            .value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| field.value.to_string()),
    }
}

fn market_styles(snapshot: &AppSnapshot) -> market::MarketStyles {
    let accent = if snapshot.terminal_style.bold {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default()
    };
    let selected = Style::default().add_modifier(Modifier::REVERSED);
    if !snapshot.terminal_style.color_enabled {
        let base = Style::default();
        return market::MarketStyles {
            base,
            muted: base,
            up: base,
            down: base,
            flat: base,
            limit_up: base,
            limit_down: base,
            accent,
            error: base,
            selected,
        };
    }
    let style = &snapshot.floating_style;
    market::MarketStyles {
        base: Style::default(),
        muted: Style::default().fg(Color::DarkGray),
        up: Style::default().fg(packed_color(style.up)),
        down: Style::default().fg(packed_color(style.down)),
        flat: Style::default().fg(packed_color(style.flat)),
        limit_up: Style::default()
            .fg(packed_color(style.up))
            .add_modifier(Modifier::BOLD),
        limit_down: Style::default()
            .fg(packed_color(style.down))
            .add_modifier(Modifier::BOLD),
        accent,
        error: Style::default().fg(Color::Yellow),
        selected,
    }
}

fn draw_watchlist(
    frame: &mut Frame<'_>,
    area: Rect,
    snapshot: &AppSnapshot,
    selected: usize,
    editing: Option<&EditorBuffer>,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Length(1),
            Constraint::Min(3),
        ])
        .split(area);
    let query = editing
        .map(|editor| format!("搜索: {}|  Enter 搜索  Esc 取消", editor.text))
        .unwrap_or_else(|| "按 / 输入代码或名称，Enter 搜索".into());
    frame.render_widget(
        Paragraph::new(query).block(Block::default().title("自选管理").borders(Borders::BOTTOM)),
        chunks[0],
    );
    let status = snapshot
        .settings
        .search_error
        .as_deref()
        .or_else(|| {
            (!snapshot.settings.status.is_empty()).then_some(snapshot.settings.status.as_str())
        })
        .unwrap_or("a/Enter 添加搜索结果  x 删除自选  s 保存");
    frame.render_widget(Paragraph::new(status), chunks[1]);
    let panes = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(chunks[2]);
    let results = snapshot
        .settings
        .search_results
        .iter()
        .map(|item| Row::new(vec![item.name.clone(), item.code.clone()]));
    let results_table = Table::new(
        results,
        [Constraint::Percentage(55), Constraint::Percentage(45)],
    )
    .header(Row::new(vec!["搜索结果", "代码"]))
    .block(Block::default().title("搜索结果").borders(Borders::ALL))
    .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED));
    let mut results_state = TableState::default();
    if !snapshot.settings.search_results.is_empty()
        && selected < snapshot.settings.search_results.len()
    {
        results_state.select(Some(selected));
    }
    frame.render_stateful_widget(results_table, panes[0], &mut results_state);

    let entries = snapshot.settings.watchlist.iter().map(|item| {
        Row::new(vec![
            item.name.clone(),
            item.code.clone(),
            item.cost
                .map(|value| format!("{value:.3}"))
                .unwrap_or_default(),
        ])
    });
    let watchlist_table = Table::new(
        entries,
        [
            Constraint::Percentage(40),
            Constraint::Percentage(40),
            Constraint::Percentage(20),
        ],
    )
    .header(Row::new(vec!["自选", "代码", "成本"]))
    .block(Block::default().title("已添加").borders(Borders::ALL))
    .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED));
    let watchlist_index = selected.saturating_sub(snapshot.settings.search_results.len());
    let mut watchlist_state = TableState::default();
    if selected >= snapshot.settings.search_results.len() && !snapshot.settings.watchlist.is_empty()
    {
        watchlist_state.select(Some(
            watchlist_index.min(snapshot.settings.watchlist.len() - 1),
        ));
    }
    frame.render_stateful_widget(watchlist_table, panes[1], &mut watchlist_state);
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
            .title("指数显示选择 · Space 勾选/取消 · Esc 返回")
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
    editing: Option<&EditorBuffer>,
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
                .map(|editor| format!("文件路径: {}|  [Enter 导入 / Esc 取消]", editor.text))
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

fn draw_disguise(
    frame: &mut Frame<'_>,
    snapshot: &AppSnapshot,
    process_lines: &[String],
    prompt: &str,
) {
    let area = frame.area();
    match snapshot.terminal_style.disguise_mode {
        TerminalDisguiseMode::Blank => {
            frame.render_widget(Paragraph::new(prompt.to_owned()), area);
        }
        TerminalDisguiseMode::Processes => {
            let lines = process_lines
                .iter()
                .take(area.height as usize)
                .map(|line| Line::from(line.as_str()))
                .collect::<Vec<_>>();
            frame.render_widget(Paragraph::new(lines), area);
        }
        TerminalDisguiseMode::Simple => draw_plain_quotes(frame, area, snapshot),
    }
}

fn disguise_prompt() -> String {
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "user".into());
    let host = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .or_else(|| {
            #[cfg(target_os = "macos")]
            {
                Command::new("scutil")
                    .args(["--get", "ComputerName"])
                    .output()
                    .ok()
                    .filter(|output| output.status.success())
                    .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
                    .filter(|name| !name.is_empty())
            }
            #[cfg(not(target_os = "macos"))]
            {
                None
            }
        })
        .unwrap_or_else(|| "localhost".into());
    format!("{user}@{host}:~$ ")
}

fn system_process_lines() -> Vec<String> {
    #[cfg(unix)]
    let output = Command::new("ps")
        .args(["-axo", "pid,ppid,stat,%cpu,%mem,comm"])
        .output();
    #[cfg(windows)]
    let output = Command::new("tasklist")
        .args(["/FO", "TABLE", "/NH"])
        .output();
    #[cfg(not(any(unix, windows)))]
    let output: io::Result<std::process::Output> = Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "process listing is unsupported",
    ));

    output
        .ok()
        .filter(|output| output.status.success())
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .take(40)
                .map(str::to_owned)
                .collect()
        })
        .filter(|lines: &Vec<String>| !lines.is_empty())
        .unwrap_or_else(|| {
            vec![
                "PID  PPID STAT %CPU %MEM COMMAND".into(),
                "  1     0 S     0.0  0.1 /sbin/launchd".into(),
                " 42     1 S     0.0  0.2 /usr/libexec/UserEventAgent".into(),
                "108     1 S     0.1  0.3 /System/Library/CoreServices".into(),
            ]
        })
}

fn draw_plain_quotes(frame: &mut Frame<'_>, area: Rect, snapshot: &AppSnapshot) {
    let visible: Vec<_> = snapshot
        .terminal_columns
        .iter()
        .filter(|column| column.visible)
        .collect();
    let header = visible
        .iter()
        .map(|column| column.title.clone())
        .collect::<Vec<_>>()
        .join("  ");
    let mut lines = vec![Line::from(header)];
    lines.extend(
        snapshot
            .rows
            .iter()
            .take(area.height.saturating_sub(1) as usize)
            .map(|row| {
                Line::from(
                    visible
                        .iter()
                        .map(|column| {
                            row.cells
                                .get(column.id)
                                .map_or("—", |cell| cell.text.as_str())
                        })
                        .collect::<Vec<_>>()
                        .join("  "),
                )
            }),
    );
    frame.render_widget(Paragraph::new(lines), area);
}

fn draw_function_menu(frame: &mut Frame<'_>, area: Rect, page: Page) {
    if area.height == 0 {
        return;
    }
    let compact = area.width < 112;
    let active_key = match page {
        Page::Quotes | Page::Chart => "F1",
        Page::Settings => "F2",
        Page::Market | Page::Constituents => "F3",
        Page::Watchlist => "F4",
        Page::Groups => "F5",
        Page::Alerts => "F6",
        Page::Update => "F7",
        Page::Sync => "F8",
        Page::Diagnostics => "F9",
        Page::Indexes => "F10",
    };
    let menu = FUNCTION_MENU.iter().map(|item| {
        let label = if compact {
            match item.key {
                "F1" => "行",
                "F2" => "设",
                "F3" => "市",
                "F4" => "自",
                "F5" => "组",
                "F6" => "提",
                "F7" => "更",
                "F8" => "同",
                "F9" => "诊",
                _ => "指",
            }
        } else {
            item.label
        };
        let style = if item.key == active_key {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };
        Span::styled(format!("{}:{} ", item.key, label), style)
    });
    frame.render_widget(
        Paragraph::new(Line::from_iter(menu)),
        Rect {
            y: area.y + area.height - 1,
            height: 1,
            ..area
        },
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
    let widths = terminal_column_widths(&visible, chunks[0].width);
    let header = Row::new(
        visible
            .iter()
            .map(|column| Cell::from(column.title.clone())),
    )
    .style(if snapshot.terminal_style.bold {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default()
    });
    let rows = snapshot.rows.iter().flat_map(|row| {
        let rendered = quote_table_row_with_colors(
            row,
            &visible,
            &snapshot.floating_style,
            snapshot.terminal_style.color_enabled,
        );
        let separator = snapshot.terminal_style.show_grid.then(|| {
            Row::new(std::iter::repeat_n("─", visible.len()))
                .style(Style::default().fg(Color::DarkGray))
        });
        std::iter::once(rendered).chain(separator)
    });
    let table = Table::new(rows, widths)
        .block(
            Block::default().borders(if snapshot.terminal_style.show_borders {
                Borders::ALL
            } else {
                Borders::NONE
            }),
        )
        .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("› ");
    let table = if snapshot.terminal_style.show_header {
        table.header(header)
    } else {
        table
    };
    let mut state = ratatui::widgets::TableState::default();
    if !snapshot.rows.is_empty() {
        let row_index = if snapshot.terminal_style.show_grid {
            selected.saturating_mul(2)
        } else {
            selected
        };
        state.select(Some(
            row_index.min(snapshot.rows.len().saturating_mul(2).saturating_sub(1)),
        ));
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
        4 => 10,
        5 => 10,
        6 => 10,
        7 => 12,
        8 => 12,
        9 => 10,
        _ => 10,
    }
}

fn terminal_column_widths(
    columns: &[&mystocks_application::ui::ColumnView],
    area_width: u16,
) -> Vec<Constraint> {
    if columns.is_empty() {
        return Vec::new();
    }
    let mut widths: Vec<u16> = columns
        .iter()
        .map(|column| {
            let preferred = if column.max_width > 0.0 {
                column.max_width.round() as u16
            } else {
                default_column_width(column.id)
            };
            preferred.clamp(4, 60)
        })
        .collect();
    let cell_overhead = 4u16.saturating_add((columns.len() as u16).saturating_mul(2));
    let budget = area_width.saturating_sub(cell_overhead);
    while widths.iter().map(|width| u32::from(*width)).sum::<u32>() > u32::from(budget) {
        let Some((index, _)) = widths
            .iter()
            .enumerate()
            .filter(|(_, width)| **width > 4)
            .max_by_key(|(_, width)| **width)
        else {
            break;
        };
        widths[index] -= 1;
    }
    widths.into_iter().map(Constraint::Length).collect()
}

fn quote_table_row_with_colors<'a>(
    row: &'a QuoteRow,
    columns: &[&mystocks_application::ui::ColumnView],
    style: &FloatingStyle,
    color_enabled: bool,
) -> Row<'a> {
    Row::new(columns.iter().map(|column| {
        row.cells
            .get(column.id)
            .map(|cell| {
                let cell_style = if color_enabled {
                    column_style(column, cell.tone, style)
                } else {
                    Style::default()
                };
                Cell::from(cell.text.clone()).style(cell_style)
            })
            .unwrap_or_else(|| Cell::from("—"))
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

#[path = "charts.rs"]
mod charts;
use charts::draw_chart;
#[cfg(test)]
use charts::{dense_line, padded_range, timeline_axis_labels, timeline_x, trade_axis_length};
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
    fn editor_buffer_moves_and_edits_utf8_at_the_cursor() {
        let mut editor: EditorBuffer = "甲乙".into();
        editor.move_left();
        editor.insert('中');
        assert_eq!(editor.text, "甲中乙");
        editor.backspace();
        assert_eq!(editor.text, "甲乙");
        editor.cursor = 0;
        editor.delete();
        assert_eq!(editor.text, "乙");
    }

    #[test]
    fn terminal_widths_shrink_to_fit_narrow_areas() {
        let columns: Vec<_> = (0..5)
            .map(|id| mystocks_application::ui::ColumnView {
                id,
                visible: true,
                max_width: 16.0,
                ..Default::default()
            })
            .collect();
        let refs: Vec<_> = columns.iter().collect();
        let widths = terminal_column_widths(&refs, 40);
        let total: u16 = widths
            .iter()
            .map(|constraint| match constraint {
                Constraint::Length(width) => *width,
                _ => 0,
            })
            .sum();
        assert!(total + 4 + refs.len() as u16 * 2 <= 40);
        assert!(
            widths
                .iter()
                .all(|constraint| matches!(constraint, Constraint::Length(width) if *width >= 4))
        );
    }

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
                    0,
                    CandleViewport::default(),
                    true,
                    &mut market::MarketState::default(),
                    &mut market::ConstituentState::default(),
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
            &mut 0usize,
            &mut CandleViewport::default(),
            &mut market::MarketState::default(),
            &mut market::ConstituentState::default(),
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
                    0,
                    CandleViewport::default(),
                    true,
                    &mut market::MarketState::default(),
                    &mut market::ConstituentState::default(),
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
        assert!(title.contains("F1:行"));
        assert!(title.contains("F10:指"));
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
                &mut 0usize,
                &mut view,
                &mut market::MarketState::default(),
                &mut market::ConstituentState::default(),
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
            &mut 0usize,
            &mut view,
            &mut market::MarketState::default(),
            &mut market::ConstituentState::default(),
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
            &mut 0usize,
            &mut CandleViewport::default(),
            &mut market::MarketState::default(),
            &mut market::ConstituentState::default(),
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
            &mut 0usize,
            &mut CandleViewport::default(),
            &mut market::MarketState::default(),
            &mut market::ConstituentState::default(),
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
                    0,
                    CandleViewport::default(),
                    true,
                    &mut market::MarketState::default(),
                    &mut market::ConstituentState::default(),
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
                &mut 0usize,
                &mut view,
                &mut market::MarketState::default(),
                &mut market::ConstituentState::default(),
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
    fn settings_choice_options_are_selected_not_typed() {
        let snapshot = AppSnapshot {
            settings: mystocks_application::ui::SettingsView {
                sections: vec![mystocks_application::ui::SettingsSection {
                    id: "network".into(),
                    title: "网络".into(),
                    fields: vec![SettingField {
                        key: "network.network_interface".into(),
                        label: "绑定网卡".into(),
                        help: String::new(),
                        value: json!("en0"),
                        kind: FieldKind::Choice {
                            options: vec![
                                (String::new(), "系统默认".into()),
                                ("en0".into(), "en0".into()),
                                ("en1".into(), "en1".into()),
                            ],
                        },
                        enabled: true,
                    }],
                }],
                ..Default::default()
            },
            ..Default::default()
        };
        let (bridge, mut commands, _) = UiBridge::channel(snapshot.clone(), 4);
        let mut page = Page::Settings;
        let mut selected = 0;
        let mut section = 0;
        let mut editing = None;
        let mut option_focus = 0;
        for key in [KeyCode::Right, KeyCode::Right, KeyCode::Enter] {
            handle_key(
                key,
                KeyModifiers::NONE,
                &snapshot,
                &bridge,
                &mut page,
                &mut selected,
                &mut section,
                &mut editing,
                &mut option_focus,
                &mut CandleViewport::default(),
                &mut market::MarketState::default(),
                &mut market::ConstituentState::default(),
            );
        }
        assert!(matches!(
            commands.try_recv(),
            Ok(UiCommand::SetSetting { key, value }) if key == "network.network_interface" && value == json!("en1")
        ));
    }

    #[test]
    fn watchlist_page_separates_search_results_and_watchlist_actions() {
        let snapshot = AppSnapshot {
            settings: mystocks_application::ui::SettingsView {
                search_results: vec![mystocks_application::ui::WatchEntry {
                    code: "tdx:main:1:600519".into(),
                    name: "贵州茅台".into(),
                    cost: None,
                }],
                watchlist: vec![mystocks_application::ui::WatchEntry {
                    code: "tdx:main:1:600000".into(),
                    name: "浦发银行".into(),
                    cost: None,
                }],
                ..Default::default()
            },
            ..Default::default()
        };
        let (bridge, mut commands, _) = UiBridge::channel(snapshot.clone(), 4);
        let mut page = Page::Watchlist;
        let mut selected = 0;
        let mut section = 0;
        let mut editing = None;
        let mut option_focus = 0;
        let mut market = market::MarketState::default();
        let mut constituents = market::ConstituentState::default();
        let mut press = |key| {
            handle_key(
                key,
                KeyModifiers::NONE,
                &snapshot,
                &bridge,
                &mut page,
                &mut selected,
                &mut section,
                &mut editing,
                &mut option_focus,
                &mut CandleViewport::default(),
                &mut market,
                &mut constituents,
            )
        };
        press(KeyCode::Char('a'));
        assert!(matches!(
            commands.try_recv(),
            Ok(UiCommand::MutateWatchlist(WatchMutation::Add(entry))) if entry.code == "tdx:main:1:600519"
        ));
        press(KeyCode::Down);
        press(KeyCode::Char('x'));
        assert!(matches!(
            commands.try_recv(),
            Ok(UiCommand::MutateWatchlist(WatchMutation::Remove(code))) if code == "tdx:main:1:600000"
        ));
    }

    #[test]
    fn indexes_page_toggles_selected_index_codes() {
        let snapshot = AppSnapshot {
            settings: mystocks_application::ui::SettingsView {
                available_indexes: vec![
                    mystocks_application::ui::WatchEntry {
                        code: "tdx:main:1:000001".into(),
                        name: "上证指数".into(),
                        cost: None,
                    },
                    mystocks_application::ui::WatchEntry {
                        code: "tdx:main:0:399006".into(),
                        name: "创业板指".into(),
                        cost: None,
                    },
                ],
                indexes: vec![mystocks_application::ui::WatchEntry {
                    code: "tdx:main:1:000001".into(),
                    name: "上证指数".into(),
                    cost: None,
                }],
                ..Default::default()
            },
            ..Default::default()
        };
        let (bridge, mut commands, _) = UiBridge::channel(snapshot.clone(), 4);
        let mut page = Page::Indexes;
        let mut selected = 1;
        let mut section = 0;
        let mut editing = None;
        let mut option_focus = 0;
        handle_key(
            KeyCode::Char(' '),
            KeyModifiers::NONE,
            &snapshot,
            &bridge,
            &mut page,
            &mut selected,
            &mut section,
            &mut editing,
            &mut option_focus,
            &mut CandleViewport::default(),
            &mut market::MarketState::default(),
            &mut market::ConstituentState::default(),
        );
        assert!(matches!(
            commands.try_recv(),
            Ok(UiCommand::MutateWatchlist(WatchMutation::SetIndexes(codes)))
                if codes == vec!["tdx:main:1:000001".to_owned(), "tdx:main:0:399006".to_owned()]
        ));
    }

    #[test]
    fn disguise_modes_render_plain_content_and_menu_can_be_hidden() {
        let mut snapshot = AppSnapshot::default();
        snapshot.terminal_style.disguise_mode = TerminalDisguiseMode::Blank;
        let mut terminal = Terminal::new(TestBackend::new(60, 8)).unwrap();
        terminal
            .draw(|frame| draw_disguise(frame, &snapshot, &[], "chenshu@host:~$ "))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("chenshu@host"));

        snapshot.terminal_style.disguise_mode = TerminalDisguiseMode::Simple;
        snapshot.terminal_columns = vec![mystocks_application::ui::ColumnView {
            id: 1,
            title: "名称".into(),
            visible: true,
            ..Default::default()
        }];
        snapshot.rows = vec![QuoteRow {
            name: "浦发银行".into(),
            cells: vec![
                mystocks_application::ui::Cell::default(),
                mystocks_application::ui::Cell {
                    text: "浦发银行".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }];
        terminal
            .draw(|frame| draw_disguise(frame, &snapshot, &[], "chenshu@host:~$ "))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .filter(|symbol| !symbol.chars().all(char::is_whitespace))
            .collect();
        assert!(text.contains("浦发银行"));
        assert!(!text.contains('┌'));

        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &snapshot,
                    Page::Quotes,
                    0,
                    0,
                    None,
                    0,
                    CandleViewport::default(),
                    false,
                    &mut market::MarketState::default(),
                    &mut market::ConstituentState::default(),
                )
            })
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(!text.contains("F1:"));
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
                    0,
                    CandleViewport::default(),
                    true,
                    &mut market::MarketState::default(),
                    &mut market::ConstituentState::default(),
                )
            })
            .unwrap();
    }
}
