//! Group-only controls and presentation. The controller owns membership and routing.
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{prelude::*, widgets::Clear};
use unicode_width::UnicodeWidthStr;

use super::{App, Overlay, theme::*};
use crate::{
    controller::{Controller, Group, RunningTurn},
    group::{Participant, mentions, recipients},
};

pub fn color(roster: &[Participant], name: &str) -> Color {
    roster
        .iter()
        .position(|p| p.matches(name))
        .map_or(ACCENT, |index| MEMBERS[index % MEMBERS.len()])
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
                    .fg(MEMBERS[index % MEMBERS.len()])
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
            KeyCode::Char('g') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.palette.dismissed = true
            }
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
            KeyCode::F(3) => return,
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

pub fn roster_line(frame: &mut Frame, area: Rect, group: &Group, controller: &Controller) {
    let turns = controller.turns();
    let roster = group.roster();
    let mut people = Line::from("You".fg(IRIS));
    for (i, person) in roster.iter().enumerate() {
        let active = turns.iter().any(|turn| turn.is_for(&person.name));
        let marker = if active {
            "●"
        } else if group.pending().any(|name| name == person.name) {
            "○"
        } else if controller.member_background_count(&person.name) > 0 {
            "↗"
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
        let span = label.fg(MEMBERS[i % MEMBERS.len()]);
        people.push_span(if active {
            span.bold().underlined()
        } else {
            span
        });
    }
    if roster.is_empty() && area.width >= 24 {
        people.push_span("  ·  /add_participant".fg(MUTED));
    }
    frame.render_widget(people, area);
}

pub fn activity(group: &Group, turns: &[RunningTurn], width: usize) -> Vec<Span<'static>> {
    let mut line = Line::default();
    for turn in turns {
        let Some(name) = turn.partial.participant.as_deref() else {
            continue;
        };
        let elapsed = format!("  {}s", turn.started.elapsed().as_secs());
        let action = if turns.len() > 1 {
            turn.activity.split(" · ").next().unwrap_or_default()
        } else {
            &turn.activity
        };
        if !line.spans.is_empty() {
            line.push_span("   ");
        }
        line.push_span(format!("@{name}  ").fg(color(group.roster(), name)).bold());
        if turns.len() > 1 && line.width() + action.width() + elapsed.len() > width {
            let count = format!("{} active", turns.len());
            return if count.len() + 14 <= width {
                vec![count.fg(ACCENT), "   F3 details".fg(MUTED)]
            } else {
                vec![count.fg(ACCENT)]
            };
        }
        line.push_span(fit(action, width.saturating_sub(line.width() + elapsed.len())).fg(TEXT));
        line.push_span(elapsed.fg(MUTED));
    }
    line.spans
}

pub fn landing(rows: &mut Vec<Line<'static>>, area: Rect, group: &Group) {
    let roster = group.roster();
    let narrow = area.width < 39;
    if let Some(first) = roster.first() {
        rows.push(Line::from("Who should reply?").fg(TEXT).bold());
        if area.height > 4 {
            rows.push(Line::default());
        }
        if !narrow && first.name.width() + 31 < area.width as usize {
            rows.push(Line::from(vec![
                format!("@{}", first.name).fg(MEMBERS[0]).bold(),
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
}

pub fn composer_title(
    group: &Group,
    turns: &[RunningTurn],
    input: &str,
    width: usize,
) -> Line<'static> {
    let roster = group.roster();
    let targets = recipients(roster, input, None);
    if targets.is_empty() {
        return Line::from(" Post only ").fg(MUTED);
    }
    let busy = |index: &usize| turns.iter().any(|turn| turn.is_for(&roster[*index].name));
    let all_busy = targets.iter().all(busy);
    let mut line = Line::from(if all_busy {
        " Queue for "
    } else {
        " Reply from "
    })
    .fg(TEXT);
    for (i, &index) in targets.iter().enumerate() {
        let name = &roster[index].name;
        let remaining = targets.len() - i;
        let note = if !all_busy && busy(&index) {
            "(queued) "
        } else {
            ""
        };
        if line.width() + name.width() + 2 + note.len() + usize::from(remaining > 1) * 5 > width {
            if i == 0 {
                return Line::from(fit(&format!(" To @{name} "), width))
                    .fg(MEMBERS[index % MEMBERS.len()]);
            }
            line.push_span(format!("+{remaining} ").fg(MUTED));
            break;
        }
        line.push_span(
            format!("@{} ", roster[index].name)
                .fg(MEMBERS[index % MEMBERS.len()])
                .bold(),
        );
        if !note.is_empty() {
            line.push_span(note.fg(MUTED));
        }
    }
    line
}

fn member_row(
    group: &Group,
    controller: &Controller,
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
    let queued = group.pending().filter(|&name| name == person.name).count();
    if let Some(turn) = controller
        .turns()
        .iter()
        .find(|turn| turn.is_for(&person.name))
    {
        let action = turn.activity.split(" · ").next().unwrap_or_default();
        line.push_span(format!("   ● {action}  {}s", turn.started.elapsed().as_secs()).fg(ACCENT));
    }
    if queued > 0 {
        line.push_span(format!("   ○ {queued} queued").fg(GOLD));
    }
    let background = controller.member_background_count(&person.name);
    if background > 0 {
        line.push_span(format!("   ↗ {background} in background").fg(GOLD));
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
    if selected { line.bg(SELECTED) } else { line }
}

pub fn members(
    frame: &mut Frame,
    area: Rect,
    group: &Group,
    controller: &Controller,
    selected: usize,
) {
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
    dialog(frame, panel, &format!("Group members · {count}"));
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
                    .bg(SELECTED)
                    .bold()
            } else {
                Line::from("   + Add participant").fg(ACCENT)
            });
        } else {
            let person = &group.roster()[index - 1];
            let active = index == selected;
            rows.push(member_row(
                group,
                controller,
                person,
                active,
                list.width as usize,
                true,
            ));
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
            rows.push(if active { line.bg(SELECTED) } else { line });
        }
    }
    draw_rows(frame, list, rows);
    let action = if selected == 0 { "add" } else { "mention" };
    let keys = shortcuts(
        help.width,
        [
            Some(("Enter", action)),
            (selected > 0).then_some(("A", "add")),
            Some(("Ctrl+G", "close")),
            Some(("↑↓", "select")),
        ]
        .into_iter()
        .flatten(),
    );
    frame.render_widget(keys, help);
}

pub fn palette(frame: &mut Frame, area: Rect, app: &App) -> Option<Line<'static>> {
    let matches = app.matches()?;
    let group = app.controller.group()?;
    let count = matches.people.len();
    if count == 0 {
        let hint = if group.roster().is_empty() {
            " No agents yet · F3"
        } else {
            " No matching agent"
        };
        let panel = Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1);
        frame.render_widget(Clear, panel);
        frame.render_widget(Line::from(hint).fg(MUTED).bg(PANEL), panel);
        return Some(shortcuts(
            area.width,
            [("Enter", "post"), ("Ctrl+G", "close"), ("F3", "members")],
        ));
    }
    let action = if matches.enter_sends {
        "send"
    } else {
        "insert"
    };
    Some(completions(
        frame,
        area,
        count,
        matches.selected,
        action,
        |i, active| {
            member_row(
                group,
                &app.controller,
                matches.people[i],
                active,
                area.width as usize,
                false,
            )
        },
    ))
}
