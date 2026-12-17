use std::sync::Arc;

use crossterm::event::KeyCode;
use ratatui::prelude::*;
use uuid::Uuid;

use super::{theme::*, transcript::Transcript};
use crate::{
    controller::{ChildStatus, Controller},
    session::{AssistantMessage, BackgroundStatus, Message},
    tools::SPAWN_SUBAGENT,
};

// Keep the draft and main transcript (including its scroll position) untouched.
pub(super) struct ChildChat {
    id: Uuid,
    name: String,
    transcript: Transcript,
}

impl ChildChat {
    pub fn open(id: Uuid, name: String, messages: &[Arc<Message>]) -> Option<Self> {
        let assignment = messages.iter().rev().find_map(|message| {
            let Message::Tool {
                participant,
                call,
                task_id: Some(task),
                ..
            } = message.as_ref()
            else {
                return None;
            };
            if *task != id || call.name != SPAWN_SUBAGENT {
                return None;
            }
            let prompt = call
                .arguments
                .get("prompt")
                .or_else(|| call.arguments.get("task"))?;
            Some(Arc::new(Message::Assistant(AssistantMessage {
                participant: Some(participant.clone().unwrap_or_else(|| "Landline".into())),
                display_name: "Parent".into(),
                text: prompt.as_str()?.to_owned(),
            })))
        })?;
        Some(Self {
            id,
            name,
            transcript: Transcript::new(vec![assignment], false),
        })
    }

    pub fn key(&mut self, code: KeyCode, height: u16) {
        let page = usize::from(height.saturating_sub(2));
        let scroll = &mut self.transcript.scroll;
        *scroll = match code {
            KeyCode::Up => scroll.saturating_add(1),
            KeyCode::Down => scroll.saturating_sub(1),
            KeyCode::PageUp => scroll.saturating_add(page),
            KeyCode::PageDown => scroll.saturating_sub(page),
            KeyCode::Home => usize::MAX,
            KeyCode::End => 0,
            _ => *scroll,
        };
    }

    pub fn draw(&mut self, frame: &mut Frame, area: Rect, controller: &Controller) {
        let [title, body, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(area);
        let state = match controller.child_status(self.id) {
            ChildStatus::Running => "Running".fg(ACCENT),
            ChildStatus::Idle => "Idle".fg(MUTED),
            ChildStatus::Finished(BackgroundStatus::Completed) => "Completed".fg(ACCENT),
            ChildStatus::Finished(BackgroundStatus::Failed) => "Failed".fg(CORAL),
            ChildStatus::Finished(BackgroundStatus::Cancelled) => "Cancelled".fg(MUTED),
        };
        let mut heading = Line::from(vec![
            "Read-only  ".fg(MUTED),
            fit(&self.name, usize::from(area.width).saturating_sub(11))
                .fg(IRIS)
                .bold(),
        ]);
        if heading.width() + state.width() + 2 <= usize::from(area.width) {
            heading.push_span("  ");
            heading.push_span(state);
        }
        frame.render_widget(heading, title);
        let messages = &mut self.transcript.messages;
        messages.extend(controller.child_messages(self.id, messages.len() - 1));
        self.transcript.draw(frame, body, &[], &[]);
        frame.render_widget(
            shortcuts(
                footer.width,
                [
                    ("Esc", "back to chat"),
                    ("↑↓ / wheel", "scroll"),
                    ("PgUp/PgDn", "page"),
                ],
            ),
            footer,
        );
    }
}
