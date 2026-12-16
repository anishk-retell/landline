use ratatui::{
    prelude::*,
    widgets::{Block, BorderType, Clear, Paragraph, Wrap},
};
use unicode_width::UnicodeWidthStr;

use super::{
    App, Overlay,
    commands::{COMMANDS, skill_prefix},
    matching_skills, selectors,
};
use crate::controller::CompactionMode;

const BASE: Color = Color::Rgb(13, 17, 26);
pub const PANEL: Color = Color::Rgb(23, 30, 44);
pub const EDGE: Color = Color::Rgb(55, 70, 91);
pub const ACCENT: Color = Color::Rgb(99, 227, 194);
pub const TEXT: Color = Color::Rgb(224, 231, 243);
pub const MUTED: Color = Color::Rgb(144, 160, 185);
pub const IRIS: Color = Color::Rgb(181, 163, 255);
pub const GOLD: Color = Color::Rgb(244, 197, 120);
pub const CORAL: Color = Color::Rgb(255, 144, 141);

pub fn canvas(frame: &mut Frame) -> Rect {
    let screen = frame.area();
    frame.render_widget(Block::new().bg(BASE), screen);
    let margin = if screen.width >= 72 { 3 } else { 1 };
    let area = screen.inner(Margin::new(margin, u16::from(screen.height > 20)));
    let width = area.width.min(124);
    let area = Rect::new(
        area.x + (area.width - width) / 2,
        area.y,
        width,
        area.height,
    );
    if area.height < 9 || area.width < 20 {
        frame.render_widget(
            Paragraph::new("Enlarge the terminal to use Landline.")
                .wrap(Wrap { trim: true })
                .fg(TEXT),
            screen,
        );
    }
    area
}

pub fn brand() -> Span<'static> {
    "▂▅▇▃  LANDLINE".fg(ACCENT).bold()
}

fn header(frame: &mut Frame, area: Rect, app: &App) {
    let env = app.controller.env();
    let selection = app.controller.selection();
    let mut meta = app.controller.display_name();
    let details = format!(
        "   /   {} · {}",
        selection.effort.name(),
        selection.auth.label()
    );
    if meta.width() + details.width() + 32 <= usize::from(area.width) {
        meta.push_str(&details);
    }
    let [left, right] = Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Length(meta.width().min(usize::from(area.width.saturating_sub(17))) as u16),
    ])
    .areas(area);
    let dir = env.cwd.file_name().unwrap_or_default().to_string_lossy();
    frame.render_widget(
        Line::from(vec![brand(), "   /   ".fg(EDGE), dir.into_owned().fg(TEXT)]),
        left,
    );
    frame.render_widget(Line::from(meta).right_aligned().fg(MUTED), right);
    if area.height > 1 {
        frame.render_widget(
            Line::from("─".repeat(area.width as usize)).fg(EDGE),
            Rect::new(area.x, area.y + 1, area.width, 1),
        );
    }
}

fn landing(frame: &mut Frame, area: Rect, app: &App) {
    let instructions = &app.controller.env().instructions;
    let mut lines = vec![
        Line::from(vec![
            "▁▂▂▃▂▁▁▃▅".fg(EDGE),
            "▄▅▇▆▄▃▁▃▇▅".fg(ACCENT),
            "▃▂▂▃▂▁▁".fg(EDGE),
        ]),
        Line::default(),
        Line::from("What are we building?").fg(TEXT).bold(),
        Line::default(),
        Line::from(format!(
            "{} instruction files   ·   {} skills",
            instructions.files.len() + usize::from(app.controller.profile().is_some()),
            instructions.skills.len()
        ))
        .fg(MUTED),
    ];
    if area.width >= 45 && area.height >= 11 {
        lines.extend([
            Line::default(),
            Line::from(vec![
                "/".fg(IRIS),
                "  commands    ".fg(MUTED),
                "/help".fg(IRIS),
                "  shortcuts".fg(MUTED),
            ]),
        ]);
    }
    let start = area.y + area.height.saturating_sub(lines.len() as u16) / 2;
    frame.render_widget(
        Paragraph::new(lines).centered(),
        Rect::new(area.x, start, area.width, area.bottom() - start),
    );
}

fn status(frame: &mut Frame, area: Rect, app: &App) {
    let mut spans = Vec::new();
    if app.controller.running() {
        let elapsed = app.started.elapsed();
        let spinner = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        let symbol = spinner[(elapsed.as_millis() / 90) as usize % spinner.len()];
        spans.push(format!(" {symbol}  ").fg(ACCENT));
        spans.push(app.activity.clone().fg(TEXT));
        spans.push(format!("   {}s", elapsed.as_secs()).fg(MUTED));
    } else if app.status.is_empty() && app.controller.compaction() != Some(CompactionMode::Sync) {
        spans.push(" ●  ".fg(ACCENT));
        spans.push("Ready".fg(MUTED));
    }
    if app.awake.active() {
        spans.push("   ☼ Awake".fg(GOLD));
    }
    if let Some(mode) = app.controller.compaction() {
        spans.push(match mode {
            CompactionMode::Sync => "  ◌  Summarizing · Esc cancels".fg(IRIS),
            CompactionMode::Async => "   ◌  Summarizing in background".fg(IRIS),
        });
    }
    if !app.status.is_empty() {
        spans.push(format!("  {}", app.status).fg(GOLD));
    }
    if app.transcript.scroll > 0 {
        spans.push(format!("   ↑ {} lines", app.transcript.scroll).fg(GOLD));
    }
    frame.render_widget(Line::from(spans), area);
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = canvas(frame);
    if area.width < 20 || area.height < 9 {
        return;
    }
    app.viewport = area;
    let input = app.editor.layout(app.editor_width());
    let height = (input.rows.len().min(8) as u16).min(area.height / 3);
    let [top, history, state, compose, hints] = Layout::vertical([
        Constraint::Length(if area.height < 14 { 1 } else { 3 }),
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(height + 2),
        Constraint::Length(1),
    ])
    .areas(area);
    header(frame, top, app);
    if app.transcript.messages.is_empty() && app.controller.partial().text.is_empty() {
        landing(frame, history, app);
    } else {
        app.transcript
            .draw(frame, history, app.controller.partial());
    }
    palette(frame, history, app);
    status(frame, state, app);

    let busy =
        app.controller.running() || app.controller.compaction() == Some(CompactionMode::Sync);
    let border = if busy { IRIS } else { ACCENT };
    frame.render_widget(
        Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(border)
            .bg(PANEL),
        compose,
    );
    let first = (input.row + 1).saturating_sub(height as usize);
    let rows: Vec<_> = input
        .rows
        .iter()
        .enumerate()
        .skip(first)
        .take(height as usize)
        .map(|(i, row)| {
            let leader = if i == 0 {
                " ❯ ".fg(border)
            } else {
                "   ".fg(border)
            };
            let body = if app.editor.text.is_empty() {
                (if busy {
                    "Draft the next message…"
                } else {
                    "Ask Landline…"
                })
                .fg(MUTED)
            } else {
                (*row).fg(TEXT)
            };
            Line::from(vec![leader, body])
        })
        .collect();
    frame.render_widget(Paragraph::new(rows), compose.inner(Margin::new(1, 1)));
    let action = if busy { "Esc stop" } else { "Enter send" };
    let mut controls = vec![format!(" {action}").fg(TEXT)];
    if area.width >= 38 {
        controls.push("    Ctrl+J newline".fg(MUTED));
    }
    if area.width >= 64 {
        controls.push("    PgUp/Dn scroll".fg(MUTED));
    }
    if area.width >= 88 {
        controls.push(
            (if app.transcript.expanded {
                "    Ctrl+T collapse"
            } else {
                "    Ctrl+T tools"
            })
            .fg(MUTED),
        );
    }
    let [keys, help] =
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(9)]).areas(hints);
    frame.render_widget(Line::from(controls), keys);
    frame.render_widget(Line::from("F1 help ").fg(MUTED).right_aligned(), help);
    if let Some(overlay) = &app.overlay {
        modal(frame, area, app, overlay);
    } else {
        frame.set_cursor_position((
            compose.x + 4 + input.col as u16,
            compose.y + 1 + (input.row - first) as u16,
        ));
    }
}

fn palette(frame: &mut Frame, area: Rect, app: &App) {
    let items = app.suggestions();
    if items.is_empty() || area.height < 2 {
        return;
    }
    let count = items.len().min(area.height as usize - 1).min(7);
    let selected = app.palette.selected.min(items.len() - 1);
    let start = selected.saturating_sub(count / 2).min(items.len() - count);
    let panel = Rect::new(
        area.x,
        area.bottom() - count as u16 - 1,
        area.width,
        count as u16 + 1,
    );
    frame.render_widget(Clear, panel);
    let mut rows = Vec::new();
    for (i, item) in items.iter().enumerate().skip(start).take(count) {
        let active = i == selected;
        let name = format!("/{:<20}", item.name);
        let line = Line::from(vec![
            if active {
                " ▸ ".fg(ACCENT)
            } else {
                "   ".fg(MUTED)
            },
            name.fg(if active { ACCENT } else { TEXT }).bold(),
            format!("  {}", item.description).fg(if active { TEXT } else { MUTED }),
        ]);
        rows.push(if active { line.bg(EDGE) } else { line });
    }
    rows.push(
        Line::from(format!(
            "   {}/{}    ↑↓ select    Tab complete    Enter choose    Esc close",
            selected + 1,
            items.len()
        ))
        .fg(MUTED),
    );
    frame.render_widget(Paragraph::new(rows).bg(PANEL), panel);
}

const SHORTCUTS: &[(&str, &str)] = &[
    ("Enter", "Send the message"),
    ("Ctrl+J / Alt+Enter", "Insert a newline"),
    ("↑ / ↓", "Move between lines or recall a prompt"),
    ("Ctrl+A / E", "Move to the beginning or end"),
    (
        "Ctrl+U / K / W",
        "Delete before cursor, after cursor or word",
    ),
    ("PgUp / PgDn", "Scroll conversation"),
    ("Ctrl+T", "Expand or collapse tool arguments and results"),
    ("F2", "Find a skill and insert it"),
    ("$name / /name", "Invoke a skill with optional arguments"),
    ("/ · Tab", "Browse and complete commands or skills"),
    ("Esc / Ctrl+D", "Interrupt or return to latest reply / quit"),
    (
        "ll --resume[-all]",
        "Reopen a session here or across projects",
    ),
];

fn modal(frame: &mut Frame, area: Rect, app: &App, overlay: &Overlay) {
    // Help can use the outer vertical margins on a 24-row terminal.
    let area = if matches!(overlay, Overlay::Help) {
        Rect {
            x: area.x,
            width: area.width,
            ..frame.area()
        }
    } else {
        area
    };
    let width = area.width.min(78);
    let height = match overlay {
        Overlay::Help => area
            .height
            .min((SHORTCUTS.len() + COMMANDS.len() + 4) as u16),
        _ => area.height.min(22),
    };
    let panel = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    let inner = panel.inner(Margin::new(2, 1));
    let mut lines = Vec::new();
    let title = match overlay {
        Overlay::Selector(selector) => return selectors::draw(frame, area, app, selector),
        Overlay::Help => {
            for &(key, detail) in SHORTCUTS {
                lines.push(Line::from(vec![
                    format!("{key:<21}").fg(ACCENT),
                    detail.fg(TEXT),
                ]));
            }
            for command in COMMANDS {
                lines.push(Line::from(vec![
                    format!("/{:<20}", command.name).fg(ACCENT),
                    command.description.fg(TEXT),
                ]));
            }
            if lines.len() + 1 < inner.height as usize {
                lines.push(Line::default());
            }
            lines.push(Line::from("Tools run without approval. Use trusted projects.").fg(GOLD));
            " Shortcuts ".to_owned()
        }
        Overlay::Skills { search, selected } => {
            let title = format!(" Skills  /  {search} ");
            let skills = matching_skills(&app.controller.env().instructions, search);
            lines.push(
                Line::from("Type to filter   ↑↓ select   Enter insert   Esc close").fg(MUTED),
            );
            lines.push(Line::default());
            if skills.is_empty() {
                lines.push(Line::from("No matching skills").fg(MUTED));
            }
            let count = (inner.height.saturating_sub(2) as usize / 2).max(1);
            let first = selected
                .saturating_sub(count / 2)
                .min(skills.len().saturating_sub(count));
            for (index, skill) in skills.iter().enumerate().skip(first).take(count) {
                let prefix = skill_prefix(&skill.name);
                let name = if *selected == index {
                    format!("▸ {prefix}{}", skill.name).fg(ACCENT).bold()
                } else {
                    format!("  {prefix}{}", skill.name).fg(TEXT)
                };
                lines.push(Line::from(name));
                lines.push(Line::from(format!("  {}", skill.description)).fg(MUTED));
            }
            title
        }
    };
    frame.render_widget(Clear, panel);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(IRIS)
        .title(title.fg(IRIS).bold())
        .bg(PANEL);
    frame.render_widget(block, panel);
    frame.render_widget(Paragraph::new(lines), inner);
}
