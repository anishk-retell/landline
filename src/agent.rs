use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use anyhow::{Result, ensure};
use futures_util::future::BoxFuture;
use tokio::{sync::mpsc::UnboundedSender, task::JoinHandle};
use uuid::Uuid;

use crate::{
    config::Config,
    context::Instructions,
    prompts, providers,
    session::{History, Message, Snapshot},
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
    Declined,
}

pub enum Compaction {
    Started,
    Running,
    Empty,
}

// A dropped worker must not leave a summary request or its provider running.
// Only agents own this handle. The task itself never keeps its owner alive.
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
    history: Arc<Mutex<History>>,
    events: UnboundedSender<Event>,
    worker: Option<usize>,
    summary: Arc<SummaryJob>,
}

impl Agent {
    pub fn new(
        env: Environment,
        selection: providers::Selection,
        history: History,
        events: UnboundedSender<Event>,
    ) -> Self {
        Self {
            env: Arc::new(env),
            selection,
            history: Arc::new(Mutex::new(history)),
            shells: Arc::default(),
            summary: Arc::default(),
            events,
            worker: None,
        }
    }

    pub fn worker(&self, id: usize) -> Self {
        Self {
            history: Arc::default(),
            shells: Arc::default(),
            summary: Arc::default(),
            worker: Some(id),
            ..self.clone()
        }
    }

    pub fn is_worker(&self) -> bool {
        self.worker.is_some()
    }

    fn emit(&self, event: Event) {
        if !self.is_worker() {
            let _ = self.events.send(event);
        }
    }

    pub fn activity(&self, text: &str) {
        let message = match self.worker {
            Some(id) => format!("Worker {id} · {text}"),
            None => text.to_owned(),
        };
        let _ = self.events.send(Event::Activity(message));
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

    pub fn interrupted(&self, partial: String, error: &str) -> Result<()> {
        if !partial.is_empty() {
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
        let events = (!self.is_worker()).then(|| self.events.clone());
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
                Turn::Declined => anyhow::bail!("Expected a summary"),
            });
            *current = None;
            if let Some(events) = events {
                let _ = events.send(Event::Compacted(outcome.map(|_| through)));
            }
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

    // Box the recursive edge: a tool call can drive a new worker conversation.
    pub fn run(&self) -> BoxFuture<'_, Result<Turn>> {
        Box::pin(async move {
            let system = prompts::system(&self.env.cwd, &self.env.instructions, self.is_worker());
            self.activity("Thinking");
            let context = self.history.lock().unwrap().snapshot();
            let turn =
                providers::ask(&self.env, &self.selection, &system, &context, Some(self)).await?;
            if let Turn::Answer(text) = &turn {
                ensure!(
                    !text.trim().is_empty(),
                    "The provider returned an empty answer"
                );
                self.record(Message::Assistant(text.clone()))?;
            }
            Ok(turn)
        })
    }
}
