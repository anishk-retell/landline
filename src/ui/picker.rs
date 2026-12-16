use std::{path::Path, time::SystemTime};

use anyhow::Result;
use crossterm::event::{Event, EventStream, KeyCode, KeyEventKind, KeyModifiers};
use futures_util::StreamExt;
use ratatui::{
    DefaultTerminal, Frame,
    prelude::*,
    widgets::{Block, Borders, Paragraph},
};

use super::view::*;
use crate::{
    group::ChatKind,
    session::{History, Listing},
};

pub enum Choice {
    Resume(usize, Box<History>),
    New,
    Quit,
}

pub async fn pick(
    terminal: &mut DefaultTerminal,
    events: &mut EventStream,
    root: &Path,
    listings: &[Listing],
    all: bool,
) -> Result<Choice> {
    let mut query = String::new();
    let mut selected: usize = 0;
    let mut error = None;
    loop {
        let filter = query.to_lowercase();
        let matches: Vec<_> = listings
            .iter()
            .enumerate()
            .filter(|(_, listing)| {
                let header = &listing.header;
                filter.is_empty()
                    || header.title.to_lowercase().contains(&filter)
                    || (header.kind == ChatKind::Group
                        && ("group chat".starts_with(&filter) || filter == "gc"))
                    || header
                        .cwd
                        .to_string_lossy()
                        .to_lowercase()
                        .contains(&filter)
            })
            .collect();
        selected = selected.min(matches.len().saturating_sub(1));
        terminal.draw(|frame| draw(frame, &matches, &query, selected, all, error.as_deref()))?;
        let Some(event) = events.next().await else {
            return Ok(Choice::Quit);
        };
        error = None;
        match event? {
            Event::Key(key) if key.kind != KeyEventKind::Release => match key.code {
                KeyCode::Esc => return Ok(Choice::Quit),
                KeyCode::Char('c' | 'd') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Ok(Choice::Quit);
                }
                KeyCode::Char('n') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Ok(Choice::New);
                }
                KeyCode::Enter if !matches.is_empty() => {
                    let (index, listing) = matches[selected];
                    match History::resume(root, &listing.header) {
                        Ok(history) => return Ok(Choice::Resume(index, Box::new(history))),
                        Err(e) => error = Some(format!("{e:#}")),
                    }
                }
                KeyCode::Up => selected = selected.saturating_sub(1),
                KeyCode::Down => selected += 1,
                KeyCode::PageUp => selected = selected.saturating_sub(8),
                KeyCode::PageDown => selected += 8,
                KeyCode::Home => selected = 0,
                KeyCode::End => selected = matches.len().saturating_sub(1),
                KeyCode::Backspace => {
                    query.pop();
                    selected = 0;
                }
                KeyCode::Char(ch) => {
                    query.push(ch);
                    selected = 0;
                }
                _ => {}
            },
            Event::Paste(text) => {
                query.push_str(text.trim());
                selected = 0;
            }
            _ => {}
        }
    }
}

fn age(modified: SystemTime) -> String {
    let seconds = modified.elapsed().unwrap_or_default().as_secs();
    match seconds {
        0..60 => "now".into(),
        60..3600 => format!("{}m ago", seconds / 60),
        3600..86400 => format!("{}h ago", seconds / 3600),
        _ => format!("{}d ago", seconds / 86400),
    }
}

fn draw(
    frame: &mut Frame,
    listings: &[(usize, &Listing)],
    query: &str,
    selected: usize,
    all: bool,
    error: Option<&str>,
) {
    let area = canvas(frame);
    if area.height < 9 || area.width < 20 {
        return;
    }
    let [title, search, list, keys] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(3),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .areas(area);
    let label = if all { "All sessions" } else { "Sessions here" };
    frame.render_widget(
        Line::from(vec![
            brand(),
            format!("   {label}  ").fg(TEXT),
            listings.len().to_string().fg(MUTED),
        ]),
        title,
    );
    let input = if query.is_empty() {
        " Filter by title or directory".fg(MUTED)
    } else {
        format!(" {query}").fg(TEXT)
    };
    frame.render_widget(
        Paragraph::new(Line::from(input)).block(
            Block::new()
                .borders(Borders::ALL)
                .border_type(ratatui::widgets::BorderType::Rounded)
                .border_style(ACCENT),
        ),
        search,
    );
    let count = (list.height as usize / 2).max(1);
    let start = selected
        .saturating_sub(count / 2)
        .min(listings.len().saturating_sub(count));
    if listings.is_empty() {
        frame.render_widget(
            Line::from("  No matching sessions. Ctrl+N starts a new conversation.").fg(MUTED),
            list,
        );
    }
    for (i, (_, listing)) in listings.iter().enumerate().skip(start).take(count) {
        let rect = Rect::new(list.x, list.y + ((i - start) * 2) as u16, list.width, 2);
        let [body, time] =
            Layout::horizontal([Constraint::Fill(1), Constraint::Length(10)]).areas(rect);
        let active = i == selected;
        let mut heading = Line::from(vec![if active {
            " ▸ ".fg(ACCENT)
        } else {
            "   ".fg(MUTED)
        }]);
        if listing.header.kind == ChatKind::Group {
            heading.push_span("GC  ".fg(IRIS).bold());
        }
        heading.push_span(
            listing
                .header
                .title
                .clone()
                .fg(if active { ACCENT } else { TEXT })
                .bold(),
        );
        let path = Line::from(format!("   {}", listing.header.cwd.display())).fg(MUTED);
        if active {
            frame.render_widget(Block::new().bg(PANEL), rect);
        }
        frame.render_widget(Paragraph::new(vec![heading, path]), body);
        frame.render_widget(Line::from(age(listing.modified)).fg(MUTED), time);
    }
    frame.render_widget(
        match error {
            Some(message) => Line::from(message).fg(CORAL),
            None => Line::from(" ↑↓ select    Enter resume    Ctrl+N new    Esc quit").fg(MUTED),
        },
        keys,
    );
}
