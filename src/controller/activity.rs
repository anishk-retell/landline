use std::{collections::HashSet, sync::Arc};

use uuid::Uuid;

use super::Controller;
use crate::session::{BackgroundStatus, Message};

pub(super) struct CompletedChild {
    pub(super) id: Uuid,
    owner: Option<String>,
    name: String,
    status: BackgroundStatus,
}

#[derive(Clone, Copy)]
pub enum ChildStatus {
    Running,
    Idle,
    Finished(BackgroundStatus),
}

impl CompletedChild {
    pub(super) fn restore(messages: &[Arc<Message>]) -> Vec<Self> {
        // Each completed assignment shares its worker's ID. Show only its last state.
        let mut seen = HashSet::new();
        let mut children: Vec<_> = messages
            .iter()
            .rev()
            .filter_map(|message| Self::from_message(message))
            .filter(|child| seen.insert(child.id))
            .collect();
        children.reverse();
        children
    }

    pub(super) fn from_message(message: &Message) -> Option<Self> {
        let Message::Background { task, status, .. } = message else {
            return None;
        };
        Some(Self {
            id: task.id,
            owner: task.participant.clone(),
            name: task.subagent.as_ref()?.name.clone(),
            status: *status,
        })
    }
}

// The sidebar receives only resource metadata. Child tools, prompts and
// reports are deliberately absent, even when full tool history is enabled.
pub struct Activity<'a> {
    pub name: &'a str,
    pub busy: bool,
    pub shells: Vec<(String, bool)>,
    pub tasks: Vec<(Uuid, &'a str)>,
    pub children: Vec<(Uuid, &'a str, ChildStatus)>,
}

impl Controller {
    pub fn child_messages(&self, id: Uuid, from: usize) -> Vec<Arc<Message>> {
        self.agent.child_messages(id, from)
    }

    pub fn child_status(&self, id: Uuid) -> ChildStatus {
        if let Some(idle) = self.background.child_idle(id) {
            return if idle {
                ChildStatus::Idle
            } else {
                ChildStatus::Running
            };
        }
        self.completed_children
            .iter()
            .rev()
            .find(|c| c.id == id)
            .map_or(ChildStatus::Running, |c| ChildStatus::Finished(c.status))
    }

    pub fn activity(&self) -> Vec<Activity<'_>> {
        self.agents()
            .map(|agent| {
                let mut tasks = Vec::new();
                let mut children = Vec::new();
                for task in self
                    .background
                    .tasks
                    .values()
                    .filter(|t| t.participant == agent.participant)
                {
                    if let Some(child) = &task.subagent {
                        children.push((task.id, child.name.as_str(), self.child_status(task.id)));
                    } else {
                        tasks.push((task.id, task.tool.as_str()));
                    }
                }
                tasks.sort_unstable();
                children.sort_unstable_by_key(|(_, name, _)| *name);
                children.extend(
                    self.completed_children
                        .iter()
                        .rev()
                        .filter(|c| c.owner == agent.participant)
                        .map(|c| (c.id, c.name.as_str(), ChildStatus::Finished(c.status))),
                );
                Activity {
                    name: agent
                        .participant
                        .as_deref()
                        .unwrap_or_else(|| agent.profile().map_or("Landline", |p| p.name.as_str())),
                    busy: self
                        .turns
                        .iter()
                        .any(|t| t.partial.participant == agent.participant)
                        || !tasks.is_empty()
                        || children
                            .iter()
                            .any(|(_, _, state)| matches!(state, ChildStatus::Running)),
                    shells: agent.shells.activity(),
                    tasks,
                    children,
                }
            })
            .collect()
    }
}
