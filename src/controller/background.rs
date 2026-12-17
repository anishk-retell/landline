// The controller owns the jobs, so a provider or CLI can exit independently.
// Only live job completions request turns. Journal replay never does.
use std::collections::HashMap;

use anyhow::{Context, Result, ensure};
use tokio::{
    sync::mpsc,
    task::{AbortHandle, Id, JoinSet},
};
use uuid::Uuid;

use super::{Controller, Update};
use crate::{
    agent::ChildRequest,
    session::{BackgroundStatus, BackgroundTask, Message},
    tools::SPAWN_SUBAGENT,
};

struct Child {
    handle: AbortHandle,
    sender: mpsc::UnboundedSender<String>,
    inbox: Option<mpsc::UnboundedReceiver<String>>,
    // Includes the initial assignment. A report may cross a newly queued send.
    pending: usize,
}

#[derive(Default)]
pub(super) struct Background {
    jobs: JoinSet<Result<String>>,
    pub(super) tasks: HashMap<Id, BackgroundTask>,
    children: HashMap<Uuid, Child>,
}

impl Background {
    pub fn start(
        &mut self,
        task: BackgroundTask,
        work: impl Future<Output = Result<String>> + Send + 'static,
    ) {
        let handle = self.jobs.spawn(work);
        let key = handle.id();
        if task.tool == SPAWN_SUBAGENT {
            // Register before processing another event, even if startup is pending.
            let (sender, inbox) = mpsc::unbounded_channel();
            self.children.insert(
                task.id,
                Child {
                    handle,
                    sender,
                    inbox: Some(inbox),
                    pending: 1,
                },
            );
        }
        self.tasks.insert(key, task);
    }

    pub fn take_inbox(&mut self, id: Uuid) -> Result<mpsc::UnboundedReceiver<String>> {
        self.children
            .get_mut(&id)
            .and_then(|child| child.inbox.take())
            .context("Subagent cancelled")
    }

    pub fn child_idle(&self, id: Uuid) -> Option<bool> {
        self.children.get(&id).map(|child| child.pending == 0)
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
            - self
                .background
                .children
                .values()
                .filter(|child| child.pending == 0)
                .count()
    }

    pub fn member_background_count(&self, name: &str) -> usize {
        self.background
            .tasks
            .values()
            .filter(|task| {
                task.participant.as_deref() == Some(name)
                    && self.background.child_idle(task.id) != Some(true)
            })
            .count()
    }

    pub(super) fn control_child(
        &mut self,
        id: Uuid,
        owner: Option<String>,
        request: ChildRequest,
    ) -> Result<String> {
        let child = self
            .background
            .children
            .get_mut(&id)
            .filter(|child| self.background.tasks[&child.handle.id()].participant == owner)
            .context("No live subagent with that task ID belongs to you")?;
        ensure!(!child.handle.is_finished(), "Subagent has stopped");
        match request {
            ChildRequest::Send(message) => {
                self.agent.save_child_input(id, owner, message.clone())?;
                child
                    .sender
                    .send(message)
                    .map_err(|_| anyhow::anyhow!("Subagent has stopped"))?;
                child.pending += 1;
                Ok(format!("Queued message for subagent {id}"))
            }
            ChildRequest::Read(cursor) => self.agent.read_child(id, cursor, child.pending == 0),
            ChildRequest::Kill => {
                child.handle.abort();
                let task = self.background.tasks.remove(&child.handle.id()).unwrap();
                self.background.children.remove(&id);
                self.record_cancellation(task);
                Ok(format!("Stopped subagent {id}"))
            }
        }
    }

    pub(super) fn child_report(
        &mut self,
        id: Uuid,
        processed: usize,
        output: String,
        updates: &mut Vec<Update>,
    ) {
        let Some(child) = self.background.children.get_mut(&id) else {
            return;
        };
        child.pending -= processed;
        let task = self.background.tasks[&child.handle.id()].clone();
        self.deliver(task, Ok(output), updates);
    }

    pub(super) fn cancel_background(&mut self) {
        self.background.jobs.abort_all();
        for task in std::mem::take(&mut self.background.tasks).into_values() {
            if self.background.child_idle(task.id) != Some(true) {
                self.record_cancellation(task);
            }
        }
        self.background.children.clear();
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
            let Some(task) = self.background.tasks.remove(&id) else {
                continue;
            };
            self.background.children.remove(&task.id);
            self.deliver(task, result, updates);
        }
    }

    fn deliver(&mut self, task: BackgroundTask, result: Result<String>, updates: &mut Vec<Update>) {
        let owner = task.participant.clone();
        match self.agent.append(task.result(result)) {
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
