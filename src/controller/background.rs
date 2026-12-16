// The controller owns the jobs, so a provider or CLI can exit independently.
// Only live job completions request turns. Journal replay never does.
use std::collections::HashMap;

use anyhow::Result;
use tokio::task::{Id, JoinSet};
use uuid::Uuid;

use super::{Controller, Update};
use crate::session::{BackgroundStatus, BackgroundTask, Message};

#[derive(Default)]
pub(super) struct Background {
    jobs: JoinSet<Result<String>>,
    tasks: HashMap<Id, BackgroundTask>,
}

impl Background {
    pub fn start(
        &mut self,
        task: BackgroundTask,
        work: impl Future<Output = Result<String>> + Send + 'static,
    ) {
        let handle = self.jobs.spawn(work);
        self.tasks.insert(handle.id(), task);
    }

    pub fn owns(&self, id: Uuid, name: &str) -> bool {
        self.tasks
            .values()
            .any(|task| task.id == id && task.participant.as_deref() == Some(name))
    }

    pub async fn shutdown(&mut self) {
        self.jobs.shutdown().await;
    }
}

impl Controller {
    pub fn background_count(&self) -> usize {
        self.background.tasks.len()
    }

    pub(super) fn cancel_background(&mut self) {
        self.background.jobs.abort_all();
        for task in std::mem::take(&mut self.background.tasks).into_values() {
            self.record_cancellation(task);
        }
    }

    pub(super) fn record_cancellation(&mut self, task: BackgroundTask) {
        if let Err(error) = self.agent.append(Message::Background {
            task,
            status: BackgroundStatus::Cancelled,
            output: "Stopped before delivery. Check for side effects before retrying.".into(),
        }) {
            self.warning = Some(format!("Could not save cancellation: {error:#}"));
        }
    }

    pub(super) fn collect_background(&mut self, updates: &mut Vec<Update>) {
        while let Some(joined) = self.background.jobs.try_join_next_with_id() {
            let (id, result) = match joined {
                Ok(pair) => pair,
                Err(error) => (error.id(), Err(error.into())),
            };
            // Esc invalidates even a completed job whose result was in flight.
            let Some(task) = self.background.tasks.remove(&id) else {
                continue;
            };
            let owner = task.participant.clone();
            let (output, status) = match result {
                Ok(output) => (output, BackgroundStatus::Completed),
                Err(error) => (format!("{error:#}"), BackgroundStatus::Failed),
            };
            match self.agent.append(Message::Background {
                task,
                output,
                status,
            }) {
                Ok(_) => {
                    if let (Some(group), Some(name)) = (&mut self.group, owner) {
                        group.background_ready(&name);
                    }
                }
                Err(error) => updates.push(Update::Notice(format!(
                    "Could not save background result: {error:#}"
                ))),
            }
        }
    }
}
