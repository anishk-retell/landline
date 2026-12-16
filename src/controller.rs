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
    session::{History, Message},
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
    events: UnboundedReceiver<Event>,
    job: Option<JoinHandle<Result<()>>>,
    compaction: Option<CompactionMode>,
    partial: String,
}

impl Controller {
    pub fn new(env: Environment, history: History, args: &Args) -> Result<Self> {
        let mut accounts = Accounts::new(&env.config);
        let (models, selection) = Models::new(&env.config, args, &mut accounts)?;
        let (sender, events) = mpsc::unbounded_channel();
        Ok(Self {
            agent: Agent::new(env, selection, history, sender),
            accounts,
            models,
            events,
            job: None,
            compaction: None,
            partial: String::new(),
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

    pub fn select_model(
        &mut self,
        provider: ProviderId,
        auth: Auth,
        model: &str,
        effort: Effort,
    ) -> Result<()> {
        self.agent.selection =
            self.models
                .select(&mut self.accounts, provider, auth, model, effort)?;
        Ok(())
    }

    pub fn select_named_model(&mut self, model: &str, effort: Effort) -> Result<()> {
        self.agent.selection = self.models.select_named(
            &mut self.accounts,
            self.agent.selection.provider,
            model,
            effort,
        )?;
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

    pub fn partial(&self) -> &str {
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
        self.agent.record(Message::User(input.to_owned()))?;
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
                Event::Delta(text) => self.partial.push_str(&text),
                Event::Message(message) => {
                    if matches!(message.as_ref(), Message::Assistant(_)) {
                        self.partial.clear();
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
                self.partial.clear();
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
