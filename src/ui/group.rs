//! Group-only controls and presentation. The controller owns membership and routing.
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    prelude::*,
    widgets::{Block, BorderType, Clear, Paragraph},
};
use unicode_width::UnicodeWidthStr;

use super::{App, Overlay, view::*};
use crate::{
    controller::Group,
    group::{Participant, mentions, recipients},
};

const COLORS: &[Color] = &[
    ACCENT,
    Color::Rgb(123, 193, 255),
    GOLD,
    Color::Rgb(244, 158, 212),
    Color::Rgb(178, 222, 126),
    Color::Rgb(255, 164, 112),
];

pub fn color(roster: &[Participant], name: &str) -> Color {
    roster
        .iter()
        .position(|p| p.matches(name))
        .map_or(ACCENT, |index| COLORS[index % COLORS.len()])
}

pub fn highlight(text: &str, roster: &[Participant], style: Style) -> Vec<Span<'static>> {
    if roster.is_empty() || !text.contains('@') {
        return vec![Span::styled(text.to_owned(), style)];
    }
    let mut spans = Vec::new();
    let mut start = 0;
    for (range, name) in mentions(text) {
        if let Some(index) = roster.iter().position(|p| p.matches(name)) {
            if start < range.start {
                spans.push(Span::styled(text[start..range.start].to_owned(), style));
            }
            start = range.end;
            spans.push(
                text[range]
                    .to_owned()
                    .fg(COLORS[index % COLORS.len()])
                    .bold(),
            );
        }
    }
    if start < text.len() {
        spans.push(Span::styled(text[start..].to_owned(), style));
    }
    spans
}

struct Matches<'a> {
    people: Vec<&'a Participant>,
    selected: usize,
    enter_sends: bool,
}

impl App {
    fn matches(&self) -> Option<Matches<'_>> {
        if self.palette.dismissed || self.overlay.is_some() {
            return None;
        }
        let group = self.controller.group()?;
        let query = self.editor.mention_query()?;
        let lower = query.to_lowercase();
        let mut people: Vec<_> = group
            .roster()
            .iter()
            .filter(|person| person.name.to_lowercase().starts_with(&lower))
            .collect();
        if let Some(index) = people.iter().position(|p| p.matches(query)) {
            people[..=index].rotate_right(1);
        }
        let selected = self.palette.selected.min(people.len().saturating_sub(1));
        // While editing @Pippin, a cursor after @Pip is still a completion,
        // even if @Pip is another participant.
        let enter_sends =
            self.editor.at_end() && people.get(selected).is_some_and(|p| p.matches(query));
        Some(Matches {
            people,
            selected,
            enter_sends,
        })
    }

    pub(super) fn mention_key(&mut self, key: KeyEvent) -> bool {
        let Some(matches) = self.matches() else {
            return false;
        };
        let count = matches.people.len();
        match key.code {
            KeyCode::Esc => self.palette.dismissed = true,
            _ if count == 0 => return false,
            KeyCode::Up => self.palette.selected = (self.palette.selected + count - 1) % count,
            KeyCode::Down => self.palette.selected = (self.palette.selected + 1) % count,
            KeyCode::Tab | KeyCode::Enter if key.modifiers == KeyModifiers::NONE => {
                if key.code == KeyCode::Enter && matches.enter_sends {
                    return false;
                }
                let name = matches.people[matches.selected].name.clone();
                self.editor.insert_mention(&name);
                self.palette.dismissed = true;
            }
            _ => return false,
        }
        true
    }

    pub(super) fn open_members(&mut self) {
        let Some(group) = self.controller.group() else {
            return;
        };
        self.overlay = Some(Overlay::Members {
            selected: usize::from(!group.roster().is_empty()),
        });
    }

    pub(super) fn members_key(&mut self, mut selected: usize, key: KeyEvent) {
        let Some(group) = self.controller.group() else {
            return;
        };
        let people = group.roster();
        let count = people.len() + 1;
        match key.code {
            KeyCode::Esc | KeyCode::F(3) => return,
            KeyCode::Up | KeyCode::BackTab => selected = (selected + count - 1) % count,
            KeyCode::Down | KeyCode::Tab => selected = (selected + 1) % count,
            KeyCode::Home => selected = 0,
            KeyCode::End => selected = count - 1,
            KeyCode::Enter if selected > 0 => {
                self.editor.insert_mention(&people[selected - 1].name);
                self.palette.dismissed = true;
                return;
            }
            KeyCode::Enter | KeyCode::Char('a' | 'A') => {
                self.choose_model();
                return;
            }
            _ => {}
        }
        self.overlay = Some(Overlay::Members { selected });
    }
}

pub fn header(frame: &mut Frame, area: Rect, app: &App, group: &Group) {
    let roster = group.roster();
    let dir = app
        .controller
        .env()
        .cwd
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let count = roster.len() + 1;
    let badge = if area.width >= 44 {
        format!("F3  Members  {count}")
    } else {
        format!("F3 · {count}")
    };
    let [left, right] = Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Length(badge.width() as u16),
    ])
    .areas(area);
    let mut title = vec![];
    if area.width >= 62 {
        title.extend([brand(), "   /   ".fg(EDGE)]);
    }
    title.push("GROUP CHAT".fg(IRIS).bold());
    if area.width >= 40 {
        title.extend(["   /   ".fg(EDGE), dir.into_owned().fg(TEXT)]);
    }
    frame.render_widget(Line::from(title), left);
    frame.render_widget(Line::from(badge).fg(MUTED), right);
    if area.height < 3 {
        return;
    }

    let mut people = Line::from(vec!["You".fg(IRIS).bold()]);
    for (i, person) in roster.iter().enumerate() {
        let active = group.active() == Some(person.name.as_str());
        let marker = if active {
            "●"
        } else if group.pending().any(|name| name == person.name) {
            "○"
        } else {
            "·"
        };
        let label = format!("  {marker}  @{}", person.name);
        let remaining = roster.len() - i;
        let reserve = if remaining > 1 { 7 } else { 0 };
        if people.width() + label.width() + reserve > area.width as usize {
            people.push_span(format!("   +{remaining}").fg(MUTED));
            break;
        }
        let span = label.fg(COLORS[i % COLORS.len()]);
        people.push_span(if active {
            span.bold().underlined()
        } else {
            span
        });
    }
    if roster.is_empty() && area.width >= 24 {
        people.push_span("  ·  /add_participant".fg(MUTED));
    }
    frame.render_widget(people, Rect::new(area.x, area.y + 1, area.width, 1));
    frame.render_widget(
        Line::from("─".repeat(area.width as usize)).fg(EDGE),
        Rect::new(area.x, area.y + 2, area.width, 1),
    );
}

pub fn landing(frame: &mut Frame, area: Rect, group: &Group) {
    let roster = group.roster();
    let mut rows = Vec::new();
    let narrow = area.width < 39;
    if let Some(first) = roster.first() {
        rows.push(Line::from("Who should reply?").fg(TEXT).bold());
        if area.height > 4 {
            rows.push(Line::default());
        }
        if !narrow && first.name.width() + 31 < area.width as usize {
            rows.push(Line::from(vec![
                format!("@{}", first.name).fg(COLORS[0]).bold(),
                "  What should we build first?".fg(TEXT),
            ]));
        }
        rows.push(
            Line::from(if narrow {
                "Type @ to choose."
            } else {
                "Type @ to choose one or more agents."
            })
            .fg(MUTED),
        );
    } else {
        rows.push(Line::from("It’s just you here.").fg(TEXT).bold());
        if area.height > 4 {
            rows.push(Line::default());
        }
        rows.push(Line::from(vec![
            "/add_participant".fg(ACCENT).bold(),
            (if narrow { "" } else { "  Invite an agent" }).fg(TEXT),
        ]));
        rows.push(Line::from(vec![
            "/provider".fg(IRIS),
            (if narrow { "" } else { "  Connect an account" }).fg(MUTED),
        ]));
    }
    if area.height >= 7 && area.width >= 54 {
        rows.push(Line::default());
        rows.push(Line::from("Messages without @mentions stay in the chat as notes.").fg(MUTED));
    }
    let y = area.y + area.height.saturating_sub(rows.len() as u16) / 2;
    frame.render_widget(
        Paragraph::new(rows).centered(),
        Rect::new(area.x, y, area.width, area.bottom() - y),
    );
}

pub fn composer_title(group: &Group, input: &str, width: usize) -> Line<'static> {
    let roster = group.roster();
    let targets = recipients(roster, input, None);
    if targets.is_empty() {
        return Line::from(" Post only ").fg(MUTED);
    }
    let mut line = Line::from(if group.active().is_some() {
        " Queue "
    } else {
        " Reply from "
    })
    .fg(TEXT);
    for (i, &index) in targets.iter().enumerate() {
        let name = &roster[index].name;
        let remaining = targets.len() - i;
        if line.width() + name.width() + 2 + usize::from(remaining > 1) * 5 > width {
            if i == 0 {
                return Line::from(fit(&format!(" To @{name} "), width))
                    .fg(COLORS[index % COLORS.len()]);
            }
            line.push_span(format!("+{remaining} ").fg(MUTED));
            break;
        }
        line.push_span(
            format!("@{} ", roster[index].name)
                .fg(COLORS[index % COLORS.len()])
                .bold(),
        );
    }
    line
}

fn member_row(
    group: &Group,
    person: &Participant,
    selected: bool,
    width: usize,
    full: bool,
) -> Line<'static> {
    let mut line = Line::from(vec![
        if selected {
            " ▸ ".fg(ACCENT)
        } else {
            "   ".fg(MUTED)
        },
        fit(&format!("@{}", person.name), width.saturating_sub(3))
            .fg(color(group.roster(), &person.name))
            .bold(),
    ]);
    if group.active() == Some(person.name.as_str()) {
        line.push_span("   ● speaking".fg(ACCENT));
    } else if let Some(pos) = group.pending().position(|name| name == person.name) {
        line.push_span(format!("   ○ queued {}", pos + 1).fg(GOLD));
    }
    let mut details = Vec::new();
    if let Some(role) = &person.role {
        details.push(role.name.as_str());
    }
    if !full {
        if width >= 60 {
            details.push(person.provider.name());
        }
        details.push(person.model_label());
        details.push(person.effort.name());
    }
    let available = width.saturating_sub(line.width() + 3);
    if available >= 5 && !details.is_empty() {
        let detail = fit(&details.join(" · "), available);
        line.push_span(format!("   {detail}").fg(if selected { TEXT } else { MUTED }));
    }
    if selected { line.bg(EDGE) } else { line }
}

pub fn members(frame: &mut Frame, area: Rect, group: &Group, selected: usize) {
    let count = group.roster().len() + 1;
    let width = area.width.min(94);
    let height = area
        .height
        .min((count * 2 + 5).min(u16::MAX as usize) as u16);
    let panel = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, panel);
    frame.render_widget(
        Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(IRIS)
            .bg(PANEL)
            .title(format!(" Group members · {count} ").fg(IRIS).bold()),
        panel,
    );
    let inner = panel.inner(Margin::new(2, 2));
    let [list, _, help] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    let visible = (list.height as usize).div_ceil(2);
    let start = selected
        .saturating_sub(visible / 2)
        .min(count.saturating_sub(visible));
    let mut rows = Vec::new();
    for index in start..(start + visible).min(count) {
        if index == 0 {
            rows.push(if selected == 0 {
                Line::from(" ▸ + Add participant")
                    .fg(ACCENT)
                    .bg(EDGE)
                    .bold()
            } else {
                Line::from("   + Add participant").fg(ACCENT)
            });
        } else {
            let person = &group.roster()[index - 1];
            let active = index == selected;
            rows.push(member_row(group, person, active, list.width as usize, true));
            let mut details = Vec::new();
            if list.width >= 42 {
                details.push(person.provider.name());
            }
            details.extend([person.model_label(), person.effort.name()]);
            if list.width >= 36 {
                details.push(person.auth.label());
            }
            let detail = fit(&details.join(" · "), list.width.saturating_sub(3) as usize);
            let line = Line::from(format!("   {detail}")).fg(MUTED);
            rows.push(if active { line.bg(EDGE) } else { line });
        }
    }
    frame.render_widget(Paragraph::new(rows), list);
    let hint = if help.width < 32 {
        if selected == 0 {
            "Enter add"
        } else {
            "Enter mention  A add"
        }
    } else if selected == 0 {
        "Enter add participant    Esc close"
    } else if help.width < 60 {
        "Enter mention   A add   Esc close"
    } else {
        "Enter mention    A add participant    ↑↓ select    Esc close"
    };
    frame.render_widget(Line::from(hint).fg(MUTED), help);
}

pub fn palette(frame: &mut Frame, area: Rect, app: &App) -> bool {
    let Some(matches) = app.matches() else {
        return false;
    };
    let group = app.controller.group().unwrap();
    let count = matches.people.len();
    let visible = count.min(7).min(area.height.saturating_sub(1) as usize);
    let selected = matches.selected;
    let start = selected
        .saturating_sub(visible / 2)
        .min(count.saturating_sub(visible));
    let height = visible as u16 + 1;
    let panel = Rect::new(area.x, area.bottom() - height, area.width, height);
    let mut rows = Vec::new();
    for (i, person) in matches.people.iter().enumerate().skip(start).take(visible) {
        rows.push(member_row(
            group,
            person,
            selected == i,
            area.width as usize,
            false,
        ));
    }
    let hint = if group.roster().is_empty() {
        " No agents yet · F3".to_owned()
    } else if count == 0 {
        " No matching agent".to_owned()
    } else {
        let action = if matches.enter_sends {
            "send"
        } else {
            "insert"
        };
        if area.width < 38 {
            format!(" ↑↓  Enter {action}")
        } else if area.width < 64 {
            format!(" ↑↓   Tab insert   Enter {action}   Esc")
        } else {
            format!(
                "   {}/{}    ↑↓ select    Tab insert    Enter {action}    Esc close",
                selected + 1,
                count
            )
        }
    };
    rows.push(Line::from(hint).fg(MUTED));
    frame.render_widget(Clear, panel);
    frame.render_widget(Paragraph::new(rows).bg(PANEL), panel);
    true
}
