use mystocks_application::ui::{Cell, ColumnView, QuoteRow, TerminalStyle};
use mystocks_ui_gpui::terminal_text::{
    TerminalTable, cycle_group_index, display_width, render_table, select_columns,
};

fn column(id: usize, title: &str) -> ColumnView {
    ColumnView {
        id,
        title: title.into(),
        visible: true,
        max_width: 0.,
    }
}

fn fixture() -> (Vec<ColumnView>, Vec<QuoteRow>) {
    (
        vec![column(1, "名称"), column(2, "价格"), column(3, "涨跌幅")],
        vec![
            QuoteRow {
                code: "index".into(),
                name: "上证指数".into(),
                cells: vec![
                    Cell::default(),
                    Cell {
                        text: "上证指数".into(),
                        ..Default::default()
                    },
                    Cell {
                        text: "3387.23".into(),
                        ..Default::default()
                    },
                    Cell {
                        text: "+0.42%".into(),
                        tone: mystocks_application::ui::Tone::Up,
                        ..Default::default()
                    },
                ],
                is_index: true,
                ..Default::default()
            },
            QuoteRow {
                code: "600519".into(),
                name: "贵州茅台".into(),
                cells: vec![
                    Cell::default(),
                    Cell {
                        text: "贵州茅台".into(),
                        ..Default::default()
                    },
                    Cell {
                        text: "1432.50".into(),
                        ..Default::default()
                    },
                    Cell {
                        text: "-0.83%".into(),
                        tone: mystocks_application::ui::Tone::Down,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
        ],
    )
}

fn positions(line: &str, separator: char) -> Vec<usize> {
    line.match_indices(separator)
        .map(|(byte, _)| display_width(&line[..byte]))
        .collect()
}

#[test]
fn ratatui_buffer_rows_have_consistent_box_border_columns() {
    let (columns, rows) = fixture();
    let table = render_table(&columns, &rows, 48, 8, &TerminalStyle::default());
    let top = table
        .lines
        .iter()
        .find(|line| line.text.starts_with('┌'))
        .unwrap();
    let bottom = table
        .lines
        .iter()
        .find(|line| line.text.starts_with('└'))
        .unwrap();
    let data = table
        .lines
        .iter()
        .find(|line| line.data_row == Some(0))
        .unwrap();
    let data_verticals = positions(&data.text, '│');
    assert_eq!(
        positions(&top.text, '┬'),
        data_verticals[1..data_verticals.len() - 1],
        "top={} data={}",
        top.text,
        data.text
    );
    assert_eq!(positions(&top.text, '┬'), positions(&bottom.text, '┴'));
    assert!(table.visible_columns.contains(&1));
}

#[test]
fn ratatui_buffer_keeps_wide_cells_and_style_runs_on_terminal_grid() {
    let (columns, rows) = fixture();
    let table = render_table(&columns, &rows, 48, 8, &TerminalStyle::default());
    assert!(
        table
            .lines
            .iter()
            .any(|line| line.text.contains("贵州茅台"))
    );
    for line in table.lines.iter().filter(|line| !line.text.is_empty()) {
        assert_eq!(line.runs.last().map(|run| run.end), Some(line.text.len()));
    }
}

#[test]
fn narrow_terminal_selects_essential_quote_columns_and_keeps_grid_bounded() {
    let (columns, rows) = fixture();
    let (selected, widths) = select_columns(&columns, &rows, 22, true);
    assert!(selected.iter().any(|column| column.id == 1));
    assert!(selected.iter().any(|column| column.id == 2));
    assert!(selected.iter().any(|column| column.id == 3));
    assert!(widths.iter().sum::<usize>() + widths.len() * 2 + 1 + 2 <= 22);
    let rendered = render_table(&columns, &rows, 22, 8, &TerminalStyle::default());
    assert!(
        rendered
            .lines
            .iter()
            .all(|line| display_width(&line.text) <= 22)
    );
}

#[test]
fn terminal_grid_switch_controls_character_separators() {
    let (columns, rows) = fixture();
    let style = TerminalStyle {
        grid_enabled: false,
        ..TerminalStyle::default()
    };
    let rendered = render_table(&columns, &rows, 48, 8, &style);
    assert!(!rendered.lines.iter().any(|line| line.text.contains('┼')));
    assert!(rendered.lines.iter().any(|line| line.text.contains('│')));
    let plain = render_table(
        &columns,
        &rows,
        48,
        8,
        &TerminalStyle {
            grid_enabled: false,
            border_enabled: false,
            ..TerminalStyle::default()
        },
    );
    assert!(!plain.lines.iter().any(|line| line.text.contains('│')));
}

#[test]
fn terminal_group_cycle_wraps_in_both_directions_and_ignores_small_groups() {
    assert_eq!(cycle_group_index(4, 0, -1), Some(3));
    assert_eq!(cycle_group_index(4, 3, 1), Some(0));
    assert_eq!(cycle_group_index(4, 1, -1), Some(0));
    assert_eq!(cycle_group_index(0, 0, 1), None);
    assert_eq!(cycle_group_index(1, 0, -1), None);
}

#[test]
fn empty_terminal_table_is_safe() {
    let empty: TerminalTable = render_table(&[], &[], 0, 0, &TerminalStyle::default());
    assert!(empty.lines.is_empty());
}
