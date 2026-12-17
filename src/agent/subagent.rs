use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, ensure};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinSet,
};
use uuid::Uuid;

use super::{Agent, Event, History, Invitation, Message, Trigger};
use crate::{providers::Selection, session::AssistantMessage};

pub enum ChildRequest {
    Send(String),
    Read(usize),
    Kill,
}

// One private agent and one FIFO inbox survive across assignments. The
// controller owns the sender and the lifetime of the entire worker.
pub struct Subagent {
    agent: Agent,
    events: mpsc::UnboundedReceiver<Event>,
    inbox: mpsc::UnboundedReceiver<String>,
    // Dropping the worker also aborts its pending tools.
    jobs: JoinSet<Message>,
    replies: Vec<String>,
}

impl Agent {
    pub fn is_subagent(&self) -> bool {
        self.subagent.is_some()
    }

    pub fn child_messages(&self, id: Uuid, from: usize) -> Vec<Arc<Message>> {
        self.history.lock().unwrap().child_messages(id, from)
    }

    pub fn save_child_input(&self, id: Uuid, owner: Option<String>, text: String) -> Result<()> {
        self.history.lock().unwrap().save_child_message(
            id,
            true,
            AssistantMessage {
                participant: Some(owner.unwrap_or_else(|| "Landline".into())),
                display_name: "Parent".into(),
                text,
            },
        )
    }

    pub fn read_child(&self, id: Uuid, cursor: usize, idle: bool) -> Result<String> {
        let history = self.history.lock().unwrap();
        let mut replies = history.child_replies(id);
        ensure!(
            replies.by_ref().take(cursor).count() == cursor,
            "Cursor is past the last reply"
        );
        let messages: Vec<_> = replies.collect();
        Ok(serde_json::json!({
            "status": if idle { "idle" } else { "running" },
            "next_cursor": cursor + messages.len(),
            "messages": messages,
        })
        .to_string())
    }

    pub async fn control_child(&self, id: Uuid, request: ChildRequest) -> Result<String> {
        ensure!(!self.is_subagent(), "Only parents can manage subagents");
        let (response, result) = oneshot::channel();
        self.emit(Event::ChildControl {
            id,
            owner: self.participant.clone(),
            request,
            response,
        });
        result
            .await
            .context("Session closed during subagent request")?
    }

    pub async fn spawn_subagent(&self, invitation: Invitation, prompt: String) -> Result<String> {
        ensure!(!self.is_subagent(), "Subagents cannot spawn agents");
        let (response, result) = oneshot::channel();
        let id = self.task_id.context("Missing background task")?;
        self.emit(Event::SpawnSubagent {
            id,
            provider: self.selection.provider,
            invitation,
            response,
        });
        let child = result
            .await
            .context("Session closed during subagent startup")??;
        child.run(self, id, prompt).await
    }
}

impl Subagent {
    pub fn new(
        session: &Agent,
        name: &str,
        selection: Selection,
        role: Option<&str>,
        inbox: mpsc::UnboundedReceiver<String>,
    ) -> Result<Self> {
        let (sender, events) = mpsc::unbounded_channel();
        let history = History::private(session.env.id, session.env.cwd.clone());
        let mut agent = Agent::fresh(
            session.env.clone(),
            selection,
            Arc::new(Mutex::new(history)),
            sender,
        );
        agent.subagent = Some(name.to_owned());
        agent.load_role(role)?;
        Ok(Self {
            agent,
            events,
            inbox,
            jobs: JoinSet::new(),
            replies: Vec::new(),
        })
    }

    pub fn profile(&self) -> Option<&crate::roles::Profile> {
        self.agent.profile()
    }

    fn collect(&mut self, parent: &Agent, id: Uuid, event: Event) -> Result<()> {
        match event {
            Event::Launch { task, work } => {
                self.jobs.spawn(async move { task.result(work.await) });
            }
            Event::Message { message, .. } => {
                if let Message::Assistant(reply) = message.as_ref() {
                    parent.history.lock().unwrap().save_child_message(
                        id,
                        false,
                        AssistantMessage {
                            participant: self.agent.subagent.clone(),
                            display_name: reply.display_name.clone(),
                            text: reply.text.clone(),
                        },
                    )?;
                    self.replies.push(reply.text.clone());
                }
            }
            _ => {}
        }
        Ok(())
    }

    async fn run(mut self, parent: &Agent, id: Uuid, prompt: String) -> Result<String> {
        self.agent.post(&prompt)?;
        let mut trigger = None;
        let mut processed = 1;
        loop {
            let turn = self.agent.clone().run(trigger, Vec::new());
            tokio::pin!(turn);
            let result = loop {
                tokio::select! {
                    Some(event) = self.events.recv() => self.collect(parent, id, event)?,
                    result = &mut turn => break result,
                }
            };
            while let Ok(event) = self.events.try_recv() {
                self.collect(parent, id, event)?;
            }
            // Provider diagnostics can include private tool arguments.
            result.map_err(|_| anyhow::anyhow!("Subagent turn failed"))?;
            if self.jobs.is_empty() {
                let output = if self.replies.is_empty() {
                    "Subagent finished without a reply.".into()
                } else {
                    self.replies.join("\n\n")
                };
                parent.emit(Event::ChildReport {
                    id,
                    processed,
                    output,
                });
                self.replies.clear();
                processed = 0;
            }
            // A parent message can wake a child waiting on a background tool.
            // Never start a second provider turn while the first is running.
            trigger = tokio::select! {
                next = self.inbox.recv() => {
                    self.agent.post(&next.context("Subagent inbox closed")?)?;
                    processed += 1;
                    None
                }
                Some(first) = self.jobs.join_next(), if !self.jobs.is_empty() => {
                    self.agent.append(first?)?;
                    while let Some(done) = self.jobs.try_join_next() {
                        self.agent.append(done?)?;
                    }
                    Some(Trigger::Background(self.agent.take_background()))
                }
            };
            self.agent.refresh_role()?;
        }
    }
}
