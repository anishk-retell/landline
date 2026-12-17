mod subagent;
pub use subagent::{ChildRequest, Subagent};

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result, ensure};
use futures_util::future::BoxFuture;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, mpsc::UnboundedSender, oneshot},
    task::JoinHandle,
};
use uuid::Uuid;

use crate::{
    config::Config,
    context::Instructions,
    group::{Invitation, Participant},
    prompts, providers,
    roles::{self, Profile, Role},
    session::{AssistantMessage, BackgroundTask, History, Message, Snapshot},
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

const BACKGROUND_LIMIT: usize = 64;

#[derive(Clone)]
pub enum Trigger {
    Mention(Arc<Message>),
    Background(Vec<Arc<Message>>),
}

#[derive(Clone, Copy)]
pub enum TurnEnd {
    Idle,
    Finished,
    CouldNotStart,
}

pub enum Event {
    Message {
        message: Arc<Message>,
        roster_len: usize,
    },
    Launch {
        task: BackgroundTask,
        work: BoxFuture<'static, Result<String>>,
    },
    WaitForTurn {
        name: String,
        done: oneshot::Sender<TurnEnd>,
    },
    SpawnSubagent {
        id: Uuid,
        provider: providers::ProviderId,
        invitation: Invitation,
        response: oneshot::Sender<Result<Subagent>>,
    },
    ChildControl {
        id: Uuid,
        owner: Option<String>,
        request: ChildRequest,
        response: oneshot::Sender<Result<String>>,
    },
    ChildReport {
        id: Uuid,
        processed: usize,
        output: String,
    },
    AddParticipant {
        task_id: Option<Uuid>,
        inviter: String,
        invitation: Invitation,
        response: oneshot::Sender<Result<Participant>>,
    },
    Delta {
        participant: Option<String>,
        text: String,
    },
    Activity {
        participant: Option<String>,
        text: String,
    },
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
    pub participant: Option<String>,
    subagent: Option<String>,
    trigger: Option<Trigger>,
    background_slots: Arc<Semaphore>,
    task_id: Option<Uuid>,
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
            role,
            ..Self::fresh(
                Arc::new(env),
                selection,
                Arc::new(Mutex::new(history)),
                events,
            )
        }
    }

    fn fresh(
        env: Arc<Environment>,
        selection: providers::Selection,
        history: Arc<Mutex<History>>,
        events: UnboundedSender<Event>,
    ) -> Self {
        Self {
            env,
            selection,
            history,
            shells: Arc::default(),
            participant: None,
            subagent: None,
            trigger: None,
            background_slots: Arc::new(Semaphore::new(BACKGROUND_LIMIT)),
            task_id: None,
            role: None,
            summary: Arc::default(),
            events,
        }
    }

    // The journal and environment are shared. Each member gets its own shell
    // handles, model selection, role instructions and summary job.
    pub fn for_participant(&self, name: &str, selection: providers::Selection) -> Self {
        Self {
            participant: Some(name.to_owned()),
            ..Self::fresh(
                self.env.clone(),
                selection,
                self.history.clone(),
                self.events.clone(),
            )
        }
    }

    pub fn rename_session(&self, name: &str) -> Result<()> {
        self.history.lock().unwrap().rename(name)
    }

    pub fn register(&self, person: &Participant) -> Result<()> {
        self.history.lock().unwrap().add_participant(person)
    }

    pub fn wait_for_turn(&self, name: &str) -> Result<oneshot::Receiver<TurnEnd>> {
        // Resolve against the live roster before acknowledging a background task.
        let history = self.history.lock().unwrap();
        let person = history
            .participants()
            .iter()
            .find(|person| person.matches(name))
            .with_context(|| format!("Unknown participant: @{name}"))?;
        let (done, result) = oneshot::channel();
        self.emit(Event::WaitForTurn {
            name: person.name.clone(),
            done,
        });
        Ok(result)
    }

    pub async fn invite(&self, invitation: Invitation) -> Result<Participant> {
        let inviter = self
            .participant
            .clone()
            .context("Only available in group chats")?;
        let (response, result) = oneshot::channel();
        self.emit(Event::AddParticipant {
            task_id: self.task_id,
            inviter,
            invitation,
            response,
        });
        result
            .await
            .context("The group closed during the invitation")?
    }

    pub fn load_role(&mut self, id: Option<&str>) -> Result<()> {
        self.role = id
            .map(|id| {
                Role::load(&self.env.root, id)
                    .with_context(|| format!("Could not load role {id}"))
                    .map(Arc::new)
            })
            .transpose()?;
        Ok(())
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
            participant: self.participant.clone(),
            display_name: self.display_name(),
            text,
        }
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    pub fn reserve_background(&self) -> Result<OwnedSemaphorePermit> {
        self.background_slots
            .clone()
            .try_acquire_owned()
            .with_context(|| {
                format!("Limit of {BACKGROUND_LIMIT} background tasks reached. Wait for a tool to finish or stop an unused subagent.")
            })
    }

    pub fn background_worker(&self, id: Uuid) -> Self {
        Self {
            task_id: Some(id),
            trigger: None,
            ..self.clone()
        }
    }

    pub fn launch(&self, task: BackgroundTask, work: BoxFuture<'static, Result<String>>) {
        self.emit(Event::Launch { task, work });
    }

    pub fn take_background(&self) -> Vec<Arc<Message>> {
        self.history
            .lock()
            .unwrap()
            .take_background(&self.participant)
    }

    pub fn activity(&self, text: &str) {
        if self.task_id.is_some() {
            return;
        }
        self.emit(Event::Activity {
            participant: self.participant.clone(),
            text: text.to_owned(),
        });
    }

    pub fn delta(&self, text: &str) {
        self.emit(Event::Delta {
            participant: self.participant.clone(),
            text: text.to_owned(),
        });
    }

    pub fn record(&self, message: Message) -> Result<Arc<Message>> {
        let message = self.append(message)?;
        self.compact(false);
        Ok(message)
    }

    pub fn record_text(&self, text: String) -> Result<()> {
        self.record(Message::Assistant(self.assistant_message(text)))?;
        Ok(())
    }

    pub fn post(&self, text: &str) -> Result<()> {
        // Posting in a group must never start a model, even for compaction.
        self.append(Message::User(text.to_owned()))?;
        Ok(())
    }

    pub(crate) fn append(&self, message: Message) -> Result<Arc<Message>> {
        // Concurrent turns and human posts share this one commit point.
        // Publish under the same lock so the TUI sees journal order.
        let mut history = self.history.lock().unwrap();
        let message = history.append(message)?;
        self.emit(Event::Message {
            message: message.clone(),
            roster_len: history.participants().len(),
        });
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
            self.history
                .lock()
                .unwrap()
                .begin_summary(&self.participant, threshold, force)
        else {
            return Compaction::Empty;
        };
        self.emit(Event::Compacting);
        let events = self.events.clone();
        let history = self.history.clone();
        let env = self.env.clone();
        let selection = self.selection.clone();
        let viewer = self.participant.clone();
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
                Turn::Answer(text) => history
                    .lock()
                    .unwrap()
                    .finish_summary(&viewer, through, text),
                Turn::Recorded | Turn::Declined => anyhow::bail!("Expected a summary"),
            });
            *current = None;
            let outcome = match viewer {
                Some(name) => outcome.with_context(|| format!("Summary for @{name}")),
                None => outcome,
            };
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
        let mut context = self
            .history
            .lock()
            .unwrap()
            .updated_context(&self.participant, through)?;
        if let Some(trigger) = &self.trigger {
            prompts::focus(&mut context, trigger);
        }
        Some(context)
    }

    pub async fn run(
        mut self,
        trigger: Option<Trigger>,
        providers: Vec<providers::ProviderId>,
    ) -> Result<()> {
        let mut system =
            prompts::system(&self.env.cwd, &self.env.instructions, self.role.as_deref());
        self.activity("Thinking");
        if trigger.is_some() {
            self.compact(false);
        }
        let mut context = {
            let history = self.history.lock().unwrap();
            if let Some(name) = &self.participant {
                prompts::group(&mut system, name, history.participants());
            }
            history.snapshot(&self.participant)
        };
        if let Some(name) = &self.subagent {
            prompts::subagent(&mut system, name);
        } else {
            let roles = roles::discover(&self.env.root).unwrap_or_default();
            prompts::invitation_options(&mut system, &providers, &roles.profiles);
        }
        if let Some(trigger) = trigger {
            prompts::focus(&mut context, &trigger);
            self.trigger = Some(trigger);
        }
        let turn =
            providers::ask(&self.env, &self.selection, &system, &context, Some(&self)).await?;
        if let Turn::Answer(text) = turn {
            ensure!(
                !text.trim().is_empty(),
                "The provider returned an empty answer"
            );
            self.record_text(text)?;
        }
        Ok(())
    }
}
