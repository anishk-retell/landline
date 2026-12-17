//! Shared colors and small rendering helpers for the terminal.
use ratatui::{
    prelude::*,
    widgets::{Block, BorderType, Clear},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

// Keep the broad surfaces and outlines quiet. Reserve the brighter colors
// for text, small markers and the current selection.
pub const BASE: Color = Color::Rgb(25, 29, 38);
pub const PANEL: Color = Color::Rgb(34, 40, 53);
pub const USER_BG: Color = Color::Rgb(45, 44, 65);
pub const AGENT_BG: Color = Color::Rgb(46, 46, 46);
pub const TOOL_BG: Color = Color::Rgb(36, 36, 36);
pub const SELECTED: Color = Color::Rgb(47, 62, 78);
pub const EDGE: Color = Color::Rgb(60, 69, 86);
pub const FIELD_EDGE: Color = Color::Rgb(78, 104, 116);
pub const DIALOG_EDGE: Color = Color::Rgb(100, 99, 134);
pub const TEXT: Color = Color::Rgb(213, 220, 231);
pub const MUTED: Color = Color::Rgb(155, 169, 190);
pub const ACCENT: Color = Color::Rgb(134, 211, 194);
pub const IRIS: Color = Color::Rgb(192, 175, 238);
pub const BLUE: Color = Color::Rgb(162, 196, 233);
pub const GOLD: Color = Color::Rgb(230, 193, 136);
pub const CORAL: Color = Color::Rgb(241, 156, 157);

pub const MEMBERS: &[Color] = &[
    ACCENT,
    BLUE,
    GOLD,
    Color::Rgb(226, 164, 202),
    Color::Rgb(179, 209, 148),
    Color::Rgb(235, 171, 138),
];

pub fn brand() -> Line<'static> {
    Line::from(vec!["▂▅▇▃".fg(ACCENT), "  Landline".fg(TEXT).bold()])
}

pub fn field(edge: Color) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(edge)
        .bg(PANEL)
}

pub fn dialog(frame: &mut Frame, area: Rect, title: &str) {
    frame.render_widget(Clear, area);
    let title = fit(title, area.width.saturating_sub(4) as usize);
    frame.render_widget(
        field(DIALOG_EDGE).title(format!(" {title} ").fg(IRIS).bold()),
        area,
    );
}

// A Line styles every cell in its row. A Paragraph styles only the text.
// Menus and the transcript use this to fill a selection without padding it.
pub fn draw_rows<'a>(frame: &mut Frame, area: Rect, lines: impl IntoIterator<Item = Line<'a>>) {
    for (row, line) in area.rows().zip(lines) {
        frame.render_widget(line, row);
    }
}

pub fn shortcuts<'a>(width: u16, items: impl IntoIterator<Item = (&'a str, &'a str)>) -> Line<'a> {
    let mut line = Line::default();
    let mut remaining = usize::from(width);
    for (key, action) in items {
        let gap = if line.spans.is_empty() { " " } else { "   " };
        let size = gap.len() + key.width() + 1 + action.width();
        if size <= remaining {
            line.push_span(gap);
            line.push_span(key.fg(TEXT));
            line.push_span(" ");
            line.push_span(action.fg(MUTED));
            remaining -= size;
        }
    }
    line
}

// Terminal widths are display cells, not byte or character counts.
pub(super) fn fit(text: &str, columns: usize) -> String {
    if text.width() <= columns {
        return text.to_owned();
    }
    let mut left = columns.saturating_sub(1);
    let mut result = String::new();
    for glyph in text.graphemes(true) {
        let Some(remaining) = left.checked_sub(glyph.width()) else {
            break;
        };
        result.push_str(glyph);
        left = remaining;
    }
    if columns > 0 {
        result.push('…');
    }
    result
}

// The cursor in single-line filters and name fields is always at the end.
pub(super) fn fit_tail(text: &str, columns: usize) -> String {
    if text.width() <= columns {
        return text.to_owned();
    }
    if columns == 0 {
        return String::new();
    }
    let mut left = columns - 1;
    let mut start = text.len();
    for (i, glyph) in text.grapheme_indices(true).rev() {
        let Some(remaining) = left.checked_sub(glyph.width()) else {
            break;
        };
        left = remaining;
        start = i;
    }
    format!("…{}", &text[start..])
}

// Both slash commands and mentions open above the draft. Their controls
// replace the ordinary send shortcuts while the menu owns those keys.
pub fn completions<'a>(
    frame: &mut Frame,
    area: Rect,
    count: usize,
    selected: usize,
    enter: &'static str,
    row: impl Fn(usize, bool) -> Line<'a>,
) -> Line<'static> {
    let visible = count.min(7).min(usize::from(area.height));
    let start = selected.saturating_sub(visible / 2).min(count - visible);
    let panel = Rect::new(
        area.x,
        area.bottom() - visible as u16,
        area.width,
        visible as u16,
    );
    frame.render_widget(Clear, panel);
    frame.render_widget(Block::new().bg(PANEL), panel);
    draw_rows(
        frame,
        panel,
        (start..start + visible).map(|i| row(i, i == selected)),
    );

    let mut keys = shortcuts(
        area.width,
        [
            ("Enter", enter),
            ("↑↓", "select"),
            ("Tab", "complete"),
            ("Ctrl+G", "close"),
        ],
    );
    let counter = format!("   {}/{count}", selected + 1);
    if keys.width() + counter.len() <= area.width as usize {
        keys.push_span(counter.fg(MUTED));
    }
    keys
}
