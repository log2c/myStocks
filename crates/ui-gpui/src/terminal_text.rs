use mystocks_application::ui::{ColumnView, QuoteRow, TerminalStyle, Tone};
use ratatui::{
    Terminal,
    backend::TestBackend,
    buffer::{Buffer, CellWidth},
    layout::Constraint,
    style::{Color, Style},
    widgets::{Block, Cell, Row, Table},
};
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextRun {
    pub start: usize,
    pub end: usize,
    pub foreground: u32,
    pub background: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalLine {
    pub text: String,
    pub runs: Vec<TextRun>,
    pub data_row: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalTable {
    pub lines: Vec<TerminalLine>,
    pub visible_columns: Vec<usize>,
}

pub fn cycle_group_index(count: usize, current: usize, delta: isize) -> Option<usize> {
    if count < 2 {
        return None;
    }
    Some((current as isize + delta).rem_euclid(count as isize) as usize)
}

pub fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

fn color(value: u32) -> Color {
    let [r, g, b, _] = value.to_be_bytes();
    Color::Rgb(r, g, b)
}

fn color_value(color: Color, fallback: u32) -> u32 {
    match color {
        Color::Rgb(r, g, b) => u32::from_be_bytes([r, g, b, 255]),
        Color::Black => 0x000000ff,
        Color::Red => 0xcd3131ff,
        Color::Green => 0x0dbc79ff,
        Color::Yellow => 0xe5e510ff,
        Color::Blue => 0x2472c8ff,
        Color::Magenta => 0xbc3fbcff,
        Color::Cyan => 0x11a8cdff,
        Color::Gray => 0xe5e5e5ff,
        Color::DarkGray => 0x666666ff,
        Color::LightRed => 0xf14c4cff,
        Color::LightGreen => 0x23d18bff,
        Color::LightYellow => 0xf5f543ff,
        Color::LightBlue => 0x3b8eeaff,
        Color::LightMagenta => 0xd670d6ff,
        Color::LightCyan => 0x29b8dbff,
        Color::White => 0xffffffff,
        _ => fallback,
    }
}

fn row_color(style: &TerminalStyle, row: &QuoteRow, id: usize) -> u32 {
    if let Some(color) = style.column_text.get(&id) {
        return *color;
    }
    match row
        .cells
        .get(id)
        .map(|cell| cell.tone)
        .unwrap_or(Tone::Neutral)
    {
        Tone::Up => style.up,
        Tone::Down => style.down,
        _ => style.foreground,
    }
}

fn row_background(style: &TerminalStyle, id: usize) -> u32 {
    style
        .column_background
        .get(&id)
        .copied()
        .unwrap_or(style.background)
}

fn row_text(row: &QuoteRow, id: usize) -> &str {
    row.cells
        .get(id)
        .map(|cell| cell.text.as_str())
        .unwrap_or("—")
}

fn natural_width(column: &ColumnView, rows: &[QuoteRow]) -> usize {
    rows.iter()
        .map(|row| display_width(row_text(row, column.id)))
        .chain(std::iter::once(display_width(&column.title)))
        .max()
        .unwrap_or(3)
        .clamp(3, 36)
}

/// Fits the most useful quote columns to the available terminal cell width.
pub fn select_columns(
    columns: &[ColumnView],
    rows: &[QuoteRow],
    available_width: usize,
    border: bool,
) -> (Vec<ColumnView>, Vec<usize>) {
    let mut selected = columns.to_vec();
    let mut widths = selected
        .iter()
        .map(|column| natural_width(column, rows))
        .collect::<Vec<_>>();
    let separator_cells = selected.len().saturating_sub(1);
    let mut total = widths.iter().sum::<usize>()
        + selected.len() * 2
        + separator_cells
        + usize::from(border) * 2;
    const OPTIONAL_DROP_ORDER: [usize; 7] = [9, 8, 7, 6, 5, 4, 0];
    for id in OPTIONAL_DROP_ORDER {
        if total <= available_width || selected.len() <= 3 {
            break;
        }
        if let Some(index) = selected.iter().position(|column| column.id == id) {
            total = total.saturating_sub(widths[index] + 3);
            selected.remove(index);
            widths.remove(index);
        }
    }
    while total > available_width {
        let Some((index, _)) = widths
            .iter()
            .enumerate()
            .filter(|(_, width)| **width > 3)
            .max_by_key(|(_, width)| **width)
        else {
            break;
        };
        widths[index] -= 1;
        total -= 1;
    }
    (selected, widths)
}

fn ratatui_cell(value: &str, foreground: u32, background: u32) -> Cell<'static> {
    Cell::from(value.to_owned()).style(Style::default().fg(color(foreground)).bg(color(background)))
}

fn separator_cell(symbol: &str, foreground: u32, background: u32) -> Cell<'static> {
    ratatui_cell(symbol, foreground, background)
}

fn make_row(
    columns: &[ColumnView],
    widths: &[usize],
    row: Option<&QuoteRow>,
    style: &TerminalStyle,
    border: bool,
    header: bool,
) -> Row<'static> {
    let mut cells = Vec::with_capacity(columns.len() * 2 + 1);
    if border {
        cells.push(separator_cell("│", style.border_color, style.background));
    }
    for (index, (column, width)) in columns.iter().zip(widths).enumerate() {
        let raw = if header {
            column.title.as_str()
        } else {
            row.map(|row| row_text(row, column.id)).unwrap_or("—")
        };
        let text = ratatui::text::Span::from(raw.to_owned());
        let padding = width.saturating_sub(display_width(raw));
        let content = if header || column.id <= 1 {
            format!(" {}{}{}", text.content, " ".repeat(padding), " ")
        } else {
            format!(" {}{}{}", " ".repeat(padding), text.content, " ")
        };
        let (fg, bg) = if header {
            (style.header_foreground, style.header_background)
        } else if let Some(row) = row {
            (
                row_color(style, row, column.id),
                row_background(style, column.id),
            )
        } else {
            (style.foreground, style.background)
        };
        cells.push(ratatui_cell(&content, fg, bg));
        if index + 1 < columns.len() {
            cells.push(separator_cell(
                if border { "│" } else { " " },
                style.border_color,
                style.background,
            ));
        }
    }
    if border {
        cells.push(separator_cell("│", style.border_color, style.background));
    }
    Row::new(cells)
}

fn border_row(widths: &[usize], top: bool, color_value: u32, background: u32) -> Row<'static> {
    let mut cells = Vec::with_capacity(widths.len() * 2 + 1);
    let (left, join, right) = if top {
        ("┌", "┬", "┐")
    } else {
        ("└", "┴", "┘")
    };
    cells.push(ratatui_cell(left, color_value, background));
    for (index, width) in widths.iter().enumerate() {
        cells.push(ratatui_cell(
            &"─".repeat(width + 2),
            color_value,
            background,
        ));
        if index + 1 < widths.len() {
            cells.push(ratatui_cell(join, color_value, background));
        }
    }
    cells.push(ratatui_cell(right, color_value, background));
    Row::new(cells)
}

fn separator_row(
    widths: &[usize],
    vertical: bool,
    color_value: u32,
    background: u32,
) -> Row<'static> {
    let mut cells = Vec::with_capacity(widths.len() * 2 + 1);
    if vertical {
        cells.push(ratatui_cell("├", color_value, background));
    }
    for (index, width) in widths.iter().enumerate() {
        cells.push(ratatui_cell(
            &"─".repeat(width + 2),
            color_value,
            background,
        ));
        if index + 1 < widths.len() {
            cells.push(ratatui_cell(
                if vertical { "┼" } else { "─" },
                color_value,
                background,
            ));
        }
    }
    if vertical {
        cells.push(ratatui_cell("┤", color_value, background));
    }
    Row::new(cells)
}

fn buffer_line(
    buffer: &Buffer,
    y: u16,
    data_row: Option<usize>,
    default_fg: u32,
    default_bg: u32,
) -> TerminalLine {
    let mut line = TerminalLine {
        data_row,
        ..Default::default()
    };
    let mut current_style = None;
    let mut x = 0;
    while x < buffer.area.width {
        let cell = &buffer[(x, y)];
        let symbol = cell.symbol();
        let cell_width = cell.cell_width();
        if cell_width == 0 {
            x += 1;
            continue;
        }
        let fg = color_value(cell.fg, default_fg);
        let bg = color_value(cell.bg, default_bg);
        if current_style != Some((fg, bg)) {
            line.runs.push(TextRun {
                start: line.text.len(),
                end: line.text.len(),
                foreground: fg,
                background: bg,
            });
            current_style = Some((fg, bg));
        }
        line.text.push_str(symbol);
        if let Some(run) = line.runs.last_mut() {
            run.end = line.text.len();
        }
        x += cell_width.max(1);
    }
    line
}

pub fn render_table(
    columns: &[ColumnView],
    rows: &[QuoteRow],
    width: u16,
    height: u16,
    style: &TerminalStyle,
) -> TerminalTable {
    if columns.is_empty() || width == 0 || height == 0 {
        return TerminalTable::default();
    }
    let border = style.border_enabled;
    let (columns, widths) = select_columns(columns, rows, usize::from(width), border);
    let mut table_rows: Vec<Row<'static>> = Vec::new();
    let mut row_map = Vec::new();
    let grid = style.grid_enabled;
    if border {
        table_rows.push(border_row(
            &widths,
            true,
            style.border_color,
            style.background,
        ));
        row_map.push(None);
    }
    table_rows.push(make_row(&columns, &widths, None, style, border, true));
    row_map.push(None);
    if grid {
        table_rows.push(separator_row(
            &widths,
            border,
            style.border_color,
            style.background,
        ));
        row_map.push(None);
    }
    for (index, row) in rows.iter().enumerate() {
        table_rows.push(make_row(&columns, &widths, Some(row), style, border, false));
        row_map.push(Some(index));
        if grid && index + 1 < rows.len() {
            table_rows.push(separator_row(
                &widths,
                border,
                style.border_color,
                style.background,
            ));
            row_map.push(None);
        }
    }
    if border {
        table_rows.push(border_row(
            &widths,
            false,
            style.border_color,
            style.background,
        ));
        row_map.push(None);
    }
    let mut constraints = Vec::with_capacity(columns.len() * 2 + 1);
    if border {
        constraints.push(Constraint::Length(1));
    }
    for (index, width) in widths.iter().enumerate() {
        constraints.push(Constraint::Length(
            (*width + 2).min(u16::MAX as usize) as u16
        ));
        if index + 1 < widths.len() {
            constraints.push(Constraint::Length(1));
        }
    }
    if border {
        constraints.push(Constraint::Length(1));
    }
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("TestBackend initialization cannot fail");
    let table = Table::new(table_rows, constraints)
        .column_spacing(0)
        .style(
            Style::default()
                .fg(color(style.foreground))
                .bg(color(style.background)),
        )
        .block(Block::default());
    let _ = terminal.draw(|frame| frame.render_widget(table, frame.area()));
    let buffer = terminal.backend().buffer();
    let lines = (0..height)
        .map(|y| {
            buffer_line(
                buffer,
                y,
                row_map.get(usize::from(y)).copied().flatten(),
                style.foreground,
                style.background,
            )
        })
        .collect();
    TerminalTable {
        lines,
        visible_columns: columns.iter().map(|column| column.id).collect(),
    }
}
