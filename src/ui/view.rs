use ratatui::{
    prelude::*,
    widgets::{Block, Borders, Paragraph, Wrap},
};
use unicode_width::UnicodeWidthStr;

use super::{
    App, Overlay, commands::skill_prefix, group, matching_skills, selectors, theme::*,
    transcript::wrap,
};
use crate::controller::CompactionMode;

pub fn canvas(frame: &mut Frame) -> Rect {
    canvas_width(frame, 124)
}

fn canvas_width(frame: &mut Frame, limit: u16) -> Rect {
    let screen = frame.area();
    // Fill the fresh frame in one pass, without resolving a style per cell.
    for cell in &mut frame.buffer_mut().content {
        cell.set_bg(BASE);
    }
    let margin = if screen.width >= 72 { 3 } else { 1 };
    let area = screen.inner(Margin::new(margin, u16::from(screen.height > 20)));
    let width = area.width.min(limit);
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

fn header(frame: &mut Frame, area: Rect, app: &App) {
    let chat = app.controller.group();
    let width = usize::from(area.width);
    let mut title = if chat.is_some() && width < 52 {
        Line::default()
    } else if width < 39 {
        Line::from("▂▅▇▃".fg(ACCENT))
    } else {
        brand()
    };
    let mut info = Line::default();
    if let Some(group) = chat {
        if !title.spans.is_empty() {
            title.push_span("  /  ".fg(MUTED));
        }
        title.push_span("Group chat".fg(IRIS).bold());
        info.push_span("F3".fg(TEXT));
        let count = group.roster().len() + 1;
        info.push_span(if width < 36 {
            format!(" · {count}").fg(MUTED)
        } else {
            format!(" Members · {count}").fg(MUTED)
        });
    } else {
        let selection = app.controller.selection();
        let available = width.saturating_sub(title.width() + 2);
        let name = app.controller.display_name();
        if name.width() > available {
            let short = if selection.model.is_empty() {
                "CLI default"
            } else {
                &selection.model
            };
            info.push_span(fit(short, available).fg(TEXT));
        } else {
            info.push_span(name.fg(TEXT));
        }
        let effort = selection.effort.name();
        let auth = selection.auth.label();
        if info.width() + effort.len() + auth.len() + 24 <= available {
            info.push_span(format!("   {effort} · {auth}").fg(MUTED));
        }
    }
    let path_width = width.saturating_sub(title.width() + info.width() + 7);
    if path_width >= 5 {
        let dir = &app.controller.env().cwd;
        let name = dir.file_name().unwrap_or(dir.as_os_str()).to_string_lossy();
        title.push_span("  /  ".fg(MUTED));
        title.push_span(fit(&name, path_width).fg(MUTED));
    }
    frame.render_widget(title, area);
    frame.render_widget(info.right_aligned(), area);
    if area.height > 1 {
        let mut rule = area.y + 1;
        if let Some(group) = chat {
            group::roster_line(
                frame,
                Rect::new(area.x, rule, area.width, 1),
                group,
                &app.controller,
            );
            rule += 1;
        }
        frame.render_widget(
            Block::new().borders(Borders::TOP).border_style(EDGE),
            Rect::new(area.x, rule, area.width, 1),
        );
    }
}

fn landing(frame: &mut Frame, area: Rect, app: &App) {
    let mut lines = Vec::new();
    if area.height >= 10 && area.width >= 32 {
        // A static waveform keeps the empty screen idle between keystrokes.
        lines.push(Line::from(vec![
            "▁▁▂▃▂▁".fg(EDGE),
            "▂▄▆▄▂".fg(FIELD_EDGE),
            "▃▅▇▃▆▂".fg(ACCENT),
            "▃▆▄▂▃".fg(IRIS),
            "▂▁▂▃▂▁▁".fg(EDGE),
        ]));
        lines.push(Line::default());
    }
    if let Some(chat) = app.controller.group() {
        group::landing(&mut lines, area, chat);
    } else {
        let instructions = &app.controller.env().instructions;
        let files = instructions.files.len() + usize::from(app.controller.profile().is_some());
        let skills = instructions.skills.len();
        lines.push(
            Line::from(if area.width < 23 {
                "What’s next?"
            } else {
                "What are we building?"
            })
            .fg(TEXT)
            .bold(),
        );
        if area.height >= 5 {
            let file_label = if area.width < 34 {
                "file"
            } else {
                "instruction file"
            };
            lines.push(
                Line::from(format!(
                    "{files} {file_label}{}   ·   {skills} skill{}",
                    if files == 1 { "" } else { "s" },
                    if skills == 1 { "" } else { "s" },
                ))
                .fg(MUTED),
            );
        }
        if area.width >= 44 && area.height >= 9 {
            lines.push(Line::default());
            lines.push(Line::from(vec![
                "/".fg(ACCENT).bold(),
                "  commands     ".fg(MUTED),
                "F2".fg(ACCENT).bold(),
                "  skills     ".fg(MUTED),
                "F1".fg(ACCENT).bold(),
                "  help".fg(MUTED),
            ]));
        }
    }
    let start = area.height.saturating_sub(lines.len() as u16) / 2;
    let panel = Rect::new(area.x, area.y + start, area.width, area.height - start);
    draw_rows(frame, panel, lines.into_iter().map(Line::centered));
}

fn status(frame: &mut Frame, area: Rect, app: &App) {
    let mut spans = Vec::new();
    let turns = app.controller.turns();
    if app.send_blocked {
        let message = if app.controller.compaction() == Some(CompactionMode::Sync) {
            Some("Wait for the summary to finish")
        } else if app.controller.running() {
            Some("Wait for this turn or press Ctrl+C to stop it")
        } else {
            None
        };
        if let Some(message) = message {
            frame.render_widget(Line::from(format!("  {message}")).fg(GOLD), area);
            return;
        }
    }
    let queued = app
        .controller
        .group()
        .map_or(0, |group| group.pending().len());
    if let Some(first) = turns.first() {
        let elapsed = first.started.elapsed();
        let spinner = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        let symbol = spinner[(elapsed.as_millis() / 90) as usize % spinner.len()];
        spans.push(format!(" {symbol}  ").fg(ACCENT));
        if let Some(chat) = app.controller.group() {
            let width = usize::from(area.width).saturating_sub(4 + if queued > 0 { 12 } else { 0 });
            spans.extend(group::activity(chat, turns, width));
        } else {
            spans.push(first.activity.as_str().fg(TEXT));
            spans.push(format!("   {}s", elapsed.as_secs()).fg(MUTED));
        }
    }
    if queued > 0 {
        spans.push(format!("  {queued} queued").fg(GOLD));
    }
    let background = app.controller.background_count();
    if background > 0 {
        spans.push(format!("  ↗ {background} in background").fg(GOLD));
    }
    if app.awake.active() {
        spans.push("   ☼ Awake".fg(GOLD));
    }
    if let Some(mode) = app.controller.compaction() {
        spans.push(match mode {
            CompactionMode::Sync => "  ◌  Summarizing".fg(IRIS),
            CompactionMode::Async => "   ◌  Summarizing in background".fg(IRIS),
        });
    }
    if !app.status.is_empty() && app.overlay.is_none() {
        spans.push(
            format!(
                "  {}",
                fit(&app.status, area.width.saturating_sub(2) as usize)
            )
            .fg(GOLD),
        );
    }
    if app.transcript.scroll > 0 && app.overlay.is_none() {
        spans.push(format!("   ↑ {} lines", app.transcript.scroll).fg(GOLD));
    }
    frame.render_widget(Line::from(spans), area);
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = canvas_width(frame, 158);
    if area.width < 20 || area.height < 9 {
        return;
    }
    app.viewport = area;
    if let Some(chat) = &mut app.child_chat {
        chat.draw(frame, area, &app.controller);
        return;
    }
    // A focused dialog occupies the screen. Leave the draft and conversation
    // in place without laying them out behind the dialog on every keypress.
    if app.overlay.is_some() {
        modal(frame, area, app);
        if app.controller.active() && area.bottom() < frame.area().bottom() {
            status(frame, Rect::new(area.x, area.bottom(), area.width, 1), app);
        }
        return;
    }
    let Some(area) = app.sidebar.draw(frame, area, &app.controller) else {
        return;
    };
    app.viewport = area;
    let chat = app.controller.group();
    let roster = chat.map_or(&[][..], |chat| chat.roster());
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
    let empty = app.transcript.messages.is_empty()
        && app
            .controller
            .turns()
            .iter()
            .all(|turn| turn.partial.text.is_empty());
    if !empty {
        app.transcript
            .draw(frame, history, app.controller.turns(), roster);
    }
    let menu = group::palette(frame, history, app).or_else(|| palette(frame, history, app));
    if empty && menu.is_none() {
        landing(frame, history, app);
    }
    status(frame, state, app);

    let busy =
        app.controller.running() || app.controller.compaction() == Some(CompactionMode::Sync);
    let mut composer = field(if busy { DIALOG_EDGE } else { FIELD_EDGE });
    if let Some(chat) = chat
        && !app.editor.text.trim().is_empty()
        && !app.editor.text.starts_with('/')
    {
        composer = composer.title(group::composer_title(
            chat,
            app.controller.turns(),
            &app.editor.text,
            compose.width as usize - 2,
        ));
    }
    frame.render_widget(composer, compose);
    let first = (input.row + 1).saturating_sub(height as usize);
    let content = input.rows.iter().enumerate().skip(first).map(|(i, row)| {
        let leader = if i == 0 {
            " ❯ ".fg(if busy { IRIS } else { ACCENT })
        } else {
            "   ".into()
        };
        let mut line = Line::from(leader);
        if app.editor.text.is_empty() {
            let placeholder = if chat.is_some() && area.width < 40 {
                "Note or @name"
            } else if chat.is_some() {
                "Post a note or @mention an agent…"
            } else if busy {
                "Draft the next message…"
            } else {
                "Ask Landline…"
            };
            line.push_span(placeholder.fg(MUTED));
        } else if roster.is_empty() || !row.contains('@') {
            line.push_span((*row).fg(TEXT));
        } else {
            line.spans
                .extend(group::highlight(row, roster, Style::new().fg(TEXT)));
        }
        line
    });
    draw_rows(frame, compose.inner(Margin::new(1, 1)), content);

    if let Some(keys) = menu {
        frame.render_widget(keys, hints);
    } else {
        footer(frame, hints, app);
    }
    if !app.sidebar.focused {
        frame.set_cursor_position((
            compose.x + 4 + input.col as u16,
            compose.y + 1 + (input.row - first) as u16,
        ));
    }
}

fn footer(frame: &mut Frame, area: Rect, app: &App) {
    let group = app.controller.group().is_some();
    let action = if app.controller.running() {
        (
            "Ctrl+C",
            if group && area.width >= 28 {
                "stop group"
            } else {
                "stop"
            },
        )
    } else {
        ("Enter", if group { "post" } else { "send" })
    };
    let ready = !app.controller.active() && app.status.is_empty() && area.width >= 56;
    let mut end = Line::from(vec!["F1 ".fg(TEXT), "help ".fg(MUTED)]);
    if ready {
        end.push_span("  ● ".fg(ACCENT));
        end.push_span("Ready ".fg(MUTED));
    }
    let keys = shortcuts(
        area.width.saturating_sub(end.width() as u16 + 1),
        [
            Some(action),
            (group && app.controller.running()).then_some(("Enter", "post")),
            group.then_some(("@", "mention")),
            Some(("Shift+Enter", "newline")),
            Some((
                "Ctrl+T",
                if app.transcript.expanded {
                    "collapse"
                } else {
                    "tools"
                },
            )),
            Some(("Wheel", "scroll")),
        ]
        .into_iter()
        .flatten(),
    );
    frame.render_widget(keys, area);
    frame.render_widget(end.right_aligned(), area);
}

fn palette(frame: &mut Frame, area: Rect, app: &App) -> Option<Line<'static>> {
    let items = app.suggestions();
    if items.is_empty() {
        return None;
    }
    let selected = app.palette.selected.min(items.len() - 1);
    let width = usize::from(area.width);
    let name_width = 21.min(width.saturating_sub(3));
    let detail_width = width.saturating_sub(name_width + 6);
    Some(completions(
        frame,
        area,
        items.len(),
        selected,
        "choose",
        |i, active| {
            let item = &items[i];
            let name = fit(&format!("/{}", item.name), name_width);
            let mut line = Line::from(vec![
                if active {
                    " ▸ ".fg(ACCENT)
                } else {
                    "   ".into()
                },
                format!("{name:<name_width$}").fg(if active { ACCENT } else { TEXT }),
            ]);
            if detail_width >= 7 {
                line.push_span("  ");
                line.push_span(fit(item.description, detail_width).fg(if active {
                    TEXT
                } else {
                    MUTED
                }));
            }
            if active { line.bg(SELECTED) } else { line }
        },
    ))
}

const SHORTCUTS: &[(&str, &str)] = &[
    ("Enter", "Send the message"),
    ("Shift+Enter", "Insert a newline (also Alt+Enter)"),
    ("↑ / ↓", "Move between lines or recall a prompt"),
    ("Ctrl+A / E", "Move to the beginning or end"),
    (
        "Ctrl+U / K / W",
        "Delete before cursor, after cursor or word",
    ),
    ("Wheel / trackpad", "Scroll conversation"),
    (
        "Ctrl+T",
        "Toggle between the last four tool rows and full tool history",
    ),
    ("F2", "Find a skill and insert it"),
    (
        "F4",
        "Toggle sidebar focus. ↑↓ select, Enter folds or expands, PgUp/PgDn scroll. Click a subagent to read its chat.",
    ),
    ("$name / /name", "Invoke a skill with optional arguments"),
    ("/ · Tab", "Browse and complete commands"),
    ("Esc", "Return from a read-only subagent chat"),
    ("Ctrl+G", "Go back or close a menu"),
    (
        "Ctrl+C",
        "Stop the response. Shells and background tasks keep running.",
    ),
    ("Ctrl+D", "Quit Landline"),
    (
        concat!(env!("CARGO_BIN_NAME"), " --resume[-all]"),
        "Reopen a session here or across projects",
    ),
];

fn modal(frame: &mut Frame, area: Rect, app: &mut App) {
    match app.overlay.as_ref().unwrap() {
        Overlay::Selector(selector) => selectors::draw(frame, area, app, selector),
        Overlay::Members { selected } => group::members(
            frame,
            area,
            app.controller.group().unwrap(),
            &app.controller,
            *selected,
        ),
        Overlay::Help(offset) => {
            // Allow a complete shortcuts list on a 24-row terminal, but
            // leave the bottom margin for live activity during a turn.
            let area = if app.controller.active() {
                area
            } else {
                Rect {
                    x: area.x,
                    width: area.width,
                    ..frame.area()
                }
            };
            let offset = help(frame, area, app, *offset);
            app.overlay = Some(Overlay::Help(offset));
        }
        Overlay::Skills { search, selected } => skills(frame, area, app, search, *selected),
    }
}

fn help(frame: &mut Frame, area: Rect, app: &App, offset: usize) -> usize {
    let width = area.width.min(78);
    let cols = width as usize - 4;
    let mut lines = Vec::new();
    let mut entry = |key: &str, description: &str| {
        let stacked = cols < 46;
        let indent = if stacked { 2 } else { 21 };
        if stacked {
            for line in wrap(key, cols) {
                lines.push(Line::from(line).fg(ACCENT));
            }
        }
        for (i, part) in wrap(description, cols - indent).into_iter().enumerate() {
            let label = if i == 0 && !stacked { key } else { "" };
            lines.push(Line::from(vec![
                format!("{label:<indent$}").fg(ACCENT),
                part.fg(TEXT),
            ]));
        }
    };
    if app.controller.group().is_some() {
        entry("@ · F3", "Mention agents · group members and invitations");
    }
    for &(key, description) in SHORTCUTS {
        entry(key, description);
    }
    for command in app.commands() {
        entry(&format!("/{}", command.name), command.description);
    }
    let warning = "Tools run without approval. Use trusted projects.";
    lines.extend(
        wrap(warning, cols)
            .into_iter()
            .map(|line| Line::from(line).fg(GOLD)),
    );

    let height = area.height.min(lines.len() as u16 + 4);
    let panel = area.centered(Constraint::Length(width), Constraint::Length(height));
    dialog(frame, panel, "Shortcuts");
    let inner = panel.inner(Margin::new(2, 1));
    let [list, keys] = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(inner);
    let max_offset = lines.len().saturating_sub(list.height as usize);
    let offset = offset.min(max_offset);
    draw_rows(frame, list, lines.into_iter().skip(offset));
    let hint = shortcuts(
        keys.width,
        [
            (max_offset > 0).then_some(("↑↓", "scroll")),
            Some(("Ctrl+G", "close")),
        ]
        .into_iter()
        .flatten(),
    );
    frame.render_widget(hint, keys);
    offset
}

fn skills(frame: &mut Frame, area: Rect, app: &App, search: &str, selected: usize) {
    let entries = matching_skills(&app.controller.env().instructions, search);
    let width = area.width.min(78);
    // Filtering should not move the search field under the user's eyes.
    let capacity = app.controller.env().instructions.skills.len().clamp(1, 8);
    let height = area.height.min((capacity * 2 + 6) as u16);
    let panel = area.centered(Constraint::Length(width), Constraint::Length(height));
    dialog(frame, panel, "Skills");
    let inner = panel.inner(Margin::new(2, 1));
    let [query, _, list, _, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    let input = if search.is_empty() {
        "Type to filter…".fg(MUTED)
    } else {
        fit_tail(search, query.width.saturating_sub(3) as usize).fg(TEXT)
    };
    frame.render_widget(Line::from(vec![" ❯ ".fg(ACCENT), input]), query);
    let visible = (list.height as usize / 2).max(1);
    let first = selected
        .saturating_sub(visible / 2)
        .min(entries.len().saturating_sub(visible));
    if entries.is_empty() {
        let message = if list.width < 21 {
            "   No matches"
        } else {
            "   No matching skills"
        };
        frame.render_widget(Line::from(message).fg(MUTED), list);
        frame.render_widget(shortcuts(keys.width, [("Ctrl+G", "close")]), keys);
        return;
    }
    let lines = entries
        .iter()
        .enumerate()
        .skip(first)
        .take(visible)
        .flat_map(|(index, skill)| {
            let prefix = skill_prefix(&skill.name);
            let active = selected == index;
            let label = if active { " ▸ " } else { "   " };
            let name = format!("{label}{prefix}{}", skill.name);
            let detail = fit(&skill.description, list.width.saturating_sub(4) as usize);
            let mut heading = Line::from(name).fg(if active { ACCENT } else { TEXT });
            let mut detail = Line::from(format!("   {detail}")).fg(MUTED);
            if active {
                heading = heading.bg(SELECTED).bold();
                detail = detail.bg(SELECTED);
            }
            [heading, detail]
        });
    draw_rows(frame, list, lines);
    let hint = shortcuts(
        keys.width,
        [("Enter", "insert"), ("↑↓", "select"), ("Ctrl+G", "close")],
    );
    frame.render_widget(hint, keys);
}
