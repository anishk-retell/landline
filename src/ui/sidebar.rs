use std::collections::HashSet;

use crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    prelude::*,
    widgets::{Block, Borders},
};
use uuid::Uuid;

use super::theme::*;
use crate::{
    controller::{ChildStatus, Controller},
    session::BackgroundStatus,
};

pub(super) enum Click {
    Chat,
    Sidebar,
    Child(Uuid, String),
}

#[derive(Default)]
pub(super) struct Sidebar {
    pub focused: bool,
    // Roster positions are stable and append-only, including the solo slot.
    collapsed: HashSet<usize>,
    selected: usize,
    scroll: usize,
    area: Rect,
    list: Rect,
    headings: Vec<usize>,
    children: Vec<(usize, Uuid, String)>,
}

impl Sidebar {
    fn toggle(&mut self, index: usize) {
        if !self.collapsed.remove(&index) {
            self.collapsed.insert(index);
        }
    }

    pub fn key(&mut self, key: KeyCode) -> bool {
        use KeyCode::*;
        if key == F(4) {
            self.focused = !self.focused;
            self.scroll = 0;
            self.selected = 0;
            return true;
        }
        if !self.focused {
            return false;
        }
        let last = self.headings.len().saturating_sub(1);
        let page = usize::from(self.list.height).max(1);
        match key {
            Up => self.selected = self.selected.saturating_sub(1),
            Down => self.selected = (self.selected + 1).min(last),
            Home => self.selected = 0,
            End => self.selected = last,
            PageUp => {
                self.scroll = self.scroll.saturating_sub(page);
                return true;
            }
            PageDown => {
                self.scroll = self.scroll.saturating_add(page);
                return true;
            }
            Enter | Char(' ') if !self.headings.is_empty() => self.toggle(self.selected),
            _ => return true,
        }
        if let Some(&row) = self.headings.get(self.selected) {
            self.scroll = self.scroll.min(row).max((row + 1).saturating_sub(page));
        }
        true
    }

    pub fn mouse(&mut self, event: MouseEvent) -> Click {
        let point = Position::new(event.column, event.row);
        if !self.area.contains(point) {
            if event.kind == MouseEventKind::Down(MouseButton::Left) {
                self.focused = false;
            }
            return Click::Chat;
        }
        match event.kind {
            MouseEventKind::ScrollUp => self.scroll = self.scroll.saturating_sub(3),
            MouseEventKind::ScrollDown => self.scroll = self.scroll.saturating_add(3),
            MouseEventKind::Down(MouseButton::Left) if self.list.contains(point) => {
                let row = self.scroll + usize::from(event.row - self.list.y);
                if let Some(index) = self.headings.iter().position(|&heading| heading == row) {
                    self.selected = index;
                    self.toggle(index);
                } else if let Some((_, id, name)) = self.children.iter().find(|(r, ..)| *r == row) {
                    self.focused = false;
                    return Click::Child(*id, name.clone());
                }
            }
            _ => {}
        }
        Click::Sidebar
    }

    // Return the space left for chat. On small terminals F4 temporarily
    // gives the list the whole viewport, leaving the draft untouched.
    pub fn draw(&mut self, frame: &mut Frame, area: Rect, controller: &Controller) -> Option<Rect> {
        let chat = if area.width < 64 {
            if !self.focused {
                self.area = Rect::default();
                return Some(area);
            }
            self.area = area;
            None
        } else {
            let width = (area.width / 4).clamp(24, 34);
            let [chat, panel] =
                Layout::horizontal([Constraint::Fill(1), Constraint::Length(width)]).areas(area);
            self.area = panel;
            Some(chat)
        };
        let edge = if self.focused { ACCENT } else { EDGE };
        frame.render_widget(
            Block::new().borders(Borders::LEFT).border_style(edge),
            self.area,
        );
        let inner = self.area.inner(Margin::new(2, 0));
        let [title, _, list, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(inner);
        self.list = list;
        let agents = controller.activity();
        frame.render_widget(
            Line::from(format!("Agents  {}", agents.len()))
                .fg(TEXT)
                .bold(),
            title,
        );
        frame.render_widget(Line::from("F4").fg(ACCENT).right_aligned(), title);
        self.headings.clear();
        self.children.clear();
        let mut rows = Vec::new();
        let cols = usize::from(list.width);
        for (i, agent) in agents.into_iter().enumerate() {
            if i != 0 {
                rows.push(Line::default());
            }
            self.headings.push(rows.len());
            let collapsed = self.collapsed.contains(&i);
            let color = MEMBERS[i % MEMBERS.len()];
            let mut heading = Line::from(vec![
                if collapsed { "▸ " } else { "▾ " }.fg(MUTED),
                fit(agent.name, cols.saturating_sub(4)).fg(color).bold(),
                if agent.busy {
                    " ●".fg(ACCENT)
                } else {
                    " ○".fg(MUTED)
                },
            ]);
            if self.focused && i == self.selected {
                heading = heading.bg(SELECTED);
            }
            rows.push(heading);
            if collapsed {
                continue;
            }
            if agent.shells.is_empty() && agent.tasks.is_empty() && agent.children.is_empty() {
                rows.push(Line::from("  No resources").fg(MUTED));
            }
            for (id, busy) in agent.shells {
                rows.push(Line::from(vec![
                    "  shell ".fg(MUTED),
                    format!("{id:.8}").fg(TEXT),
                    if busy {
                        " ●".fg(ACCENT)
                    } else {
                        " ○".fg(MUTED)
                    },
                ]));
            }
            if !agent.tasks.is_empty() {
                rows.push(Line::from("  Async tools").fg(MUTED));
            }
            for (id, tool) in agent.tasks {
                rows.push(Line::from(vec![
                    format!("  {:.5} ", id.to_string()).fg(GOLD),
                    fit(tool, cols.saturating_sub(8)).fg(TEXT),
                ]));
            }
            if !agent.children.is_empty() {
                rows.push(Line::from("  Subagents").fg(MUTED));
            }
            for (id, name, status) in agent.children {
                self.children.push((rows.len(), id, name.to_owned()));
                let state = match status {
                    ChildStatus::Running => "●".fg(ACCENT),
                    ChildStatus::Idle => "○".fg(MUTED),
                    ChildStatus::Finished(BackgroundStatus::Completed) => "✓".fg(ACCENT),
                    ChildStatus::Finished(BackgroundStatus::Failed) => "×".fg(CORAL),
                    ChildStatus::Finished(BackgroundStatus::Cancelled) => "–".fg(MUTED),
                };
                rows.push(Line::from(vec![
                    "  ↳ ".fg(IRIS),
                    state,
                    " ".into(),
                    fit(name, cols.saturating_sub(6)).fg(IRIS),
                ]));
            }
        }
        if rows.is_empty() {
            rows.push(Line::from("F3 to invite").fg(MUTED));
        }
        let max = rows.len().saturating_sub(usize::from(list.height));
        self.scroll = self.scroll.min(max);
        draw_rows(frame, list, rows.into_iter().skip(self.scroll));
        let hint = if self.focused {
            "↑↓ Enter · F4"
        } else {
            "Click agent or child"
        };
        frame.render_widget(Line::from(hint).fg(MUTED), footer);
        if max > 0 {
            let more = if self.scroll == 0 {
                "↓"
            } else if self.scroll == max {
                "↑"
            } else {
                "↕"
            };
            frame.render_widget(Line::from(more).fg(ACCENT).right_aligned(), footer);
        }
        chat
    }
}
