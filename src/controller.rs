// Session orchestration lives here. The terminal is a consumer of updates,
// never the source of a partial response or a persisted message.
use std::sync::Arc;

use anyhow::{Result, ensure};
use tokio::{
    sync::mpsc::{self, UnboundedReceiver},
    task::JoinHandle,
};
use zeroize::Zeroizing;

use crate::{
    agent::{Agent, Environment, Event},
    config::Args,
    providers::{Accounts, Auth, Effort, Models, ProviderId, Selection, VerifiedKey},
    roles::{self, Catalog, Profile, Role},
    session::{AssistantMessage, History, Message},
    state::State,
    tools,
};

pub use crate::agent::Compaction;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CompactionMode {
    Sync,
    Async,
}

pub enum Submission {
    Started,
    TurnRunning,
    Summarizing,
}

pub enum Update {
    Message(Arc<Message>),
    Activity(String),
    Compacted(Result<usize>),
    Notice(String),
}

pub struct Controller {
    agent: Agent,
    accounts: Accounts,
    models: Models,
    state: Option<State>,
    state_warning: Option<String>,
    events: UnboundedReceiver<Event>,
    job: Option<JoinHandle<Result<()>>>,
    compaction: Option<CompactionMode>,
    partial: AssistantMessage,
}

impl Controller {
    pub fn new(env: Environment, history: History, args: &Args) -> Result<Self> {
        let mut accounts = Accounts::new(&env.config);
        // Check the actual session, since the resume picker can also start a new one.
        let loaded = State::open(&env.root).and_then(|state| {
            let models = if history.is_new() {
                state.last_models()?
            } else {
                Default::default()
            };
            Ok((state, models))
        });
        let (state, last_models, state_warning) = match loaded {
            Ok((state, models)) => (Some(state), models, None),
            Err(error) => (
                None,
                Default::default(),
                Some(format!(
                    "Model preferences unavailable for this run. {error:#}"
                )),
            ),
        };
        let (models, selection) = Models::new(&env.config, args, &mut accounts, last_models)?;
        let (sender, events) = mpsc::unbounded_channel();
        Ok(Self {
            agent: Agent::new(env, selection, history, sender),
            accounts,
            models,
            state,
            state_warning,
            events,
            job: None,
            compaction: None,
            partial: AssistantMessage::default(),
        })
    }

    pub fn env(&self) -> &Environment {
        &self.agent.env
    }

    pub fn accounts(&self) -> &Accounts {
        &self.accounts
    }

    pub fn models(&self) -> &Models {
        &self.models
    }

    pub fn selection(&self) -> &Selection {
        &self.agent.selection
    }

    pub fn profile(&self) -> Option<&Profile> {
        self.agent.profile()
    }

    pub fn display_name(&self) -> String {
        self.agent.display_name()
    }

    pub fn roles(&self) -> Result<Catalog> {
        roles::discover(&self.env().root)
    }

    pub fn create_role(&self, name: &str) -> Result<Profile> {
        Profile::create(&self.env().root, name)
    }

    pub fn view_role(&self, profile: &Profile) -> Result<Role> {
        Role::load(&self.env().root, profile.id())
    }

    fn apply_selection(&mut self, selection: Selection) {
        self.models.remember(&mut self.accounts, &selection);
        self.agent.selection = selection;
        self.remember_model();
    }

    fn remember_model(&mut self) {
        let selection = self.selection();
        if let Some(state) = &self.state
            && let Err(error) = state.remember_model(selection.provider, &selection.model)
        {
            self.state_warning = Some(format!("Could not save the last model. {error:#}"));
        }
    }

    pub fn select_model(
        &mut self,
        provider: ProviderId,
        auth: Auth,
        model: &str,
        effort: Effort,
        profile: Option<&Profile>,
    ) -> Result<()> {
        // Complete all fallible validation and journal work before changing
        // the model or the preferred connection for this provider.
        let selection = Models::prepare(&self.accounts, provider, auth, model, effort)?;
        self.agent.set_role(profile)?;
        self.apply_selection(selection);
        Ok(())
    }

    pub fn select_named_model(&mut self, model: &str, effort: Effort) -> Result<()> {
        let selection = self.models.prepare_named(
            &self.accounts,
            self.agent.selection.provider,
            model,
            effort,
        )?;
        self.apply_selection(selection);
        Ok(())
    }

    pub fn verify_key(
        &self,
        provider: ProviderId,
        key: Option<Zeroizing<String>>,
    ) -> impl Future<Output = Result<VerifiedKey>> + use<> {
        self.accounts.verify_key(&self.env().http, provider, key)
    }

    pub fn connect_key(&mut self, key: VerifiedKey) {
        let provider = self.accounts.connect_key(key);
        if self.selection().provider == provider {
            self.agent.selection.refresh_key(&self.accounts);
        }
    }

    pub fn connect_subscription(&mut self, provider: ProviderId) {
        self.accounts.connect_subscription(provider);
    }

    pub fn partial(&self) -> &AssistantMessage {
        &self.partial
    }

    pub fn running(&self) -> bool {
        self.job.is_some()
    }

    pub fn compaction(&self) -> Option<CompactionMode> {
        self.compaction
    }

    pub fn active(&self) -> bool {
        self.running() || self.compaction.is_some()
    }

    pub fn submit(&mut self, input: &str) -> Result<Submission> {
        if self.compaction == Some(CompactionMode::Sync) {
            return Ok(Submission::Summarizing);
        }
        if self.running() {
            return Ok(Submission::TurnRunning);
        }
        let skills = self.env().instructions.invocations(input)?;
        self.agent.refresh_role()?;
        self.agent.record(Message::User(input.to_owned()))?;
        // Includes models chosen by --model or config. A later completion of
        // this turn must not overwrite a more recent selection.
        self.remember_model();
        self.partial = self.agent.assistant_message(String::new());
        let agent = self.agent.clone();
        self.job = Some(tokio::spawn(async move {
            for invocation in skills {
                tools::explicit(&agent, invocation).await?;
            }
            agent.run().await
        }));
        Ok(Submission::Started)
    }

    pub fn compact(&mut self, mode: CompactionMode) -> Result<Compaction> {
        ensure!(
            !self.running() || mode == CompactionMode::Async,
            "A turn is running. Use /compact async or wait for it to finish."
        );
        let outcome = self.agent.compact(true);
        match outcome {
            Compaction::Started => self.compaction = Some(mode),
            // Join an automatic summary without starting a duplicate request.
            Compaction::Running if mode == CompactionMode::Sync => self.compaction = Some(mode),
            _ => {}
        }
        Ok(outcome)
    }

    pub fn interrupt(&mut self) {
        if let Some(job) = &self.job {
            job.abort();
        } else if self.agent.cancel_compaction() {
            self.compaction = None;
        }
    }

    fn drain(&mut self, updates: &mut Vec<Update>) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Delta(text) => self.partial.text.push_str(&text),
                Event::Message(message) => {
                    if matches!(message.as_ref(), Message::Assistant(_)) {
                        self.partial.text.clear();
                    }
                    updates.push(Update::Message(message));
                }
                Event::Activity(text) => updates.push(Update::Activity(text)),
                Event::Compacting => {
                    self.compaction.get_or_insert(CompactionMode::Async);
                }
                Event::Compacted(result) => {
                    if !self.agent.compacting() {
                        self.compaction = None;
                    }
                    updates.push(Update::Compacted(result));
                }
            }
        }
    }

    async fn finish(&mut self, updates: &mut Vec<Update>) {
        let Some(job) = self.job.take() else { return };
        let result = job.await;
        // A completed turn may still have deltas queued ahead of its final message.
        self.drain(updates);
        let error = match result {
            Ok(Ok(())) => {
                // A silent turn can end without a final assistant message.
                self.partial.text.clear();
                return;
            }
            Ok(Err(e)) => format!("{e:#}"),
            Err(e) if e.is_cancelled() => "Turn interrupted".to_owned(),
            Err(e) => format!("Turn failed: {e}"),
        };
        if let Err(e) = self
            .agent
            .interrupted(std::mem::take(&mut self.partial), &error)
        {
            updates.push(Update::Notice(format!(
                "{error}\nCould not save the session: {e:#}"
            )));
        }
        self.drain(updates);
    }

    pub async fn updates(&mut self) -> Vec<Update> {
        let mut updates = Vec::new();
        if let Some(warning) = self.state_warning.take() {
            updates.push(Update::Notice(warning));
        }
        self.drain(&mut updates);
        if self.job.as_ref().is_some_and(JoinHandle::is_finished) {
            self.finish(&mut updates).await;
        }
        updates
    }

    pub async fn wait_for_account(&mut self) {
        self.accounts.next_check().await;
    }

    pub async fn close(&mut self) {
        if let Some(job) = &self.job {
            job.abort();
            self.finish(&mut Vec::new()).await;
        }
        self.agent.cancel_compaction();
    }
}
