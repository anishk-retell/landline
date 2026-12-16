use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result, ensure};
use tokio::{sync::mpsc::UnboundedSender, task::JoinHandle};
use uuid::Uuid;

use crate::{
    config::Config,
    context::Instructions,
    prompts, providers,
    roles::{Profile, Role},
    session::{AssistantMessage, History, Message, Snapshot},
    tools::Shells,
};

pub struct Environment {
    pub root: PathBuf,
    pub home: PathBuf,
    pub cwd: PathBuf,
    pub id: Uuid,
    pub config: Config,
    pub instructions: Instructions,
    pub http: reqwest::Client,
}

pub enum Event {
    Message(Arc<Message>),
    Delta(String),
    Activity(String),
    Compacting,
    Compacted(Result<usize>),
}

pub enum Turn {
    Answer(String),
    // A CLI can complete immediately after its last tool. All of its text
    // has already been recorded in the transcript.
    Recorded,
    Declined,
}

pub enum Compaction {
    Started,
    Running,
    Empty,
}

// Dropping the session cancels its summary. The task holds only a weak
// reference to this handle so it cannot keep itself alive.
#[derive(Default)]
struct SummaryJob(Mutex<Option<JoinHandle<()>>>);

impl Drop for SummaryJob {
    fn drop(&mut self) {
        if let Ok(Some(handle)) = self.0.get_mut() {
            handle.abort();
        }
    }
}

#[derive(Clone)]
pub struct Agent {
    pub env: Arc<Environment>,
    pub selection: providers::Selection,
    pub shells: Arc<Shells>,
    role: Option<Arc<Role>>,
    history: Arc<Mutex<History>>,
    events: UnboundedSender<Event>,
    summary: Arc<SummaryJob>,
}

impl Agent {
    pub fn new(
        mut env: Environment,
        selection: providers::Selection,
        history: History,
        events: UnboundedSender<Event>,
    ) -> Self {
        let role = history
            .role()
            .and_then(|id| match Role::load(&env.root, id) {
                Ok(role) => Some(Arc::new(role)),
                Err(error) => {
                    env.instructions.warnings.push(format!(
                        "Resumed without role {id}. {error:#}. Use /model to choose a role."
                    ));
                    None
                }
            });
        Self {
            env: Arc::new(env),
            selection,
            history: Arc::new(Mutex::new(history)),
            shells: Arc::default(),
            role,
            summary: Arc::default(),
            events,
        }
    }

    pub fn profile(&self) -> Option<&Profile> {
        self.role.as_ref().map(|role| &role.profile)
    }

    pub fn set_role(&mut self, profile: Option<&Profile>) -> Result<()> {
        let id = profile.map(Profile::id);
        let role = id.map(|id| Role::load(&self.env.root, id)).transpose()?;
        self.history.lock().unwrap().set_role(id)?;
        self.role = role.map(Arc::new);
        Ok(())
    }

    // Pick up direct edits before recording the next user message. An already
    // running turn keeps the role and instructions it started with.
    pub fn refresh_role(&mut self) -> Result<()> {
        if let Some(profile) = self.profile() {
            let role = Role::load(&self.env.root, profile.id()).with_context(|| {
                format!(
                    "Could not reload {}. Check its files or choose No role in /model",
                    profile.name
                )
            })?;
            self.role = Some(Arc::new(role));
        }
        Ok(())
    }

    pub fn display_name(&self) -> String {
        let model = if self.selection.model.is_empty() {
            "CLI default"
        } else {
            &self.selection.model
        };
        let provider = self.selection.provider.name();
        match self.profile() {
            Some(profile) => format!("{} · {provider} · {model}", profile.name),
            None => format!("{provider} · {model}"),
        }
    }

    pub fn assistant_message(&self, text: String) -> AssistantMessage {
        AssistantMessage {
            display_name: self.display_name(),
            text,
        }
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    pub fn activity(&self, text: &str) {
        self.emit(Event::Activity(text.to_owned()));
    }

    pub fn delta(&self, text: &str) {
        self.emit(Event::Delta(text.to_owned()));
    }

    pub fn record(&self, message: Message) -> Result<Arc<Message>> {
        let message = self.append(message)?;
        self.compact(false);
        Ok(message)
    }

    fn append(&self, message: Message) -> Result<Arc<Message>> {
        let message = self.history.lock().unwrap().append(message)?;
        self.emit(Event::Message(message.clone()));
        Ok(message)
    }

    pub fn interrupted(&self, partial: AssistantMessage, error: &str) -> Result<()> {
        if !partial.text.is_empty() {
            self.append(Message::Assistant(partial))?;
        }
        self.append(Message::Notice(error.to_owned()))?;
        Ok(())
    }

    pub fn compact(&self, force: bool) -> Compaction {
        let mut job = self.summary.0.lock().unwrap();
        if job.as_ref().is_some_and(|job| !job.is_finished()) {
            return Compaction::Running;
        }
        let threshold = self.env.config.compact_after_bytes;
        let Some((through, snapshot)) =
            self.history.lock().unwrap().begin_summary(threshold, force)
        else {
            return Compaction::Empty;
        };
        self.emit(Event::Compacting);
        let events = self.events.clone();
        let history = self.history.clone();
        let env = self.env.clone();
        let selection = self.selection.clone();
        let summary = Arc::downgrade(&self.summary);
        *job = Some(tokio::spawn(async move {
            let (system, request) = prompts::summary_request(&snapshot);
            let response = providers::ask(&env, &selection, system, &request, None).await;
            // Cancellation and committing a summary share the same lock.
            // A cancelled task can finish its last poll after a new job starts.
            let Some(summary) = summary.upgrade() else {
                return;
            };
            let mut current = summary.0.lock().unwrap();
            if current.as_ref().map(JoinHandle::id) != Some(tokio::task::id()) {
                return;
            }
            let outcome = response.and_then(|turn| match turn {
                Turn::Answer(text) => history.lock().unwrap().finish_summary(through, text),
                Turn::Recorded | Turn::Declined => anyhow::bail!("Expected a summary"),
            });
            *current = None;
            let _ = events.send(Event::Compacted(outcome.map(|_| through)));
        }));
        Compaction::Started
    }

    pub fn compacting(&self) -> bool {
        self.summary.0.lock().unwrap().is_some()
    }

    pub fn cancel_compaction(&self) -> bool {
        let Some(job) = self.summary.0.lock().unwrap().take() else {
            return false;
        };
        job.abort();
        true
    }

    pub fn updated_context(&self, through: usize) -> Option<Snapshot> {
        self.history.lock().unwrap().updated_context(through)
    }

    pub async fn run(&self) -> Result<()> {
        let system = prompts::system(&self.env.cwd, &self.env.instructions, self.role.as_deref());
        self.activity("Thinking");
        let context = self.history.lock().unwrap().snapshot();
        let turn =
            providers::ask(&self.env, &self.selection, &system, &context, Some(self)).await?;
        if let Turn::Answer(text) = turn {
            ensure!(
                !text.trim().is_empty(),
                "The provider returned an empty answer"
            );
            self.record(Message::Assistant(self.assistant_message(text)))?;
        }
        Ok(())
    }
}
