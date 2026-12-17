// Session orchestration lives here. The terminal is a consumer of updates,
// never the source of a partial response or a persisted message.
mod activity;
mod background;
mod group;

pub use activity::ChildStatus;
use background::Background;
pub use group::Group;

use std::{sync::Arc, time::Instant};

use anyhow::{Context, Result, ensure};
use tokio::{
    sync::mpsc::{self, UnboundedReceiver},
    task::JoinHandle,
};
use zeroize::Zeroizing;

use crate::{
    agent::{Agent, Environment, Event, Trigger, TurnEnd},
    config::Args,
    context::Invocation,
    group::ChatKind,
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
    Accepted,
    TurnRunning,
    Summarizing,
}

pub enum Update {
    Message(Arc<Message>),
    Compacted(Result<usize>),
    Notice(String),
}

// There is at most one live turn per participant (or one unnamed turn in
// a normal chat). Only this turn's own events can change its partial reply.
pub struct RunningTurn {
    job: JoinHandle<Result<()>>,
    stopping: bool,
    pub started: Instant,
    pub activity: String,
    pub partial: AssistantMessage,
    // Identifies a single streamed message, including multiple segments
    // separated by tool calls during the same turn.
    pub stream_id: u64,
}

impl RunningTurn {
    fn find_mut<'a>(turns: &'a mut [Self], name: &Option<String>) -> Option<&'a mut Self> {
        turns
            .iter_mut()
            .find(|turn| &turn.partial.participant == name)
    }

    pub fn is_for(&self, name: &str) -> bool {
        self.partial.participant.as_deref() == Some(name)
    }
}

pub struct Controller {
    agent: Agent,
    group: Option<Group>,
    accounts: Accounts,
    models: Models,
    state: Option<State>,
    warning: Option<String>,
    events: UnboundedReceiver<Event>,
    turns: Vec<RunningTurn>,
    background: Background,
    completed_children: Vec<activity::CompletedChild>,
    next_stream: u64,
    compaction: Option<CompactionMode>,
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
        let (state, last_models, warning) = match loaded {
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
        let roster = (history.kind() == ChatKind::Group).then(|| history.participants().to_vec());
        let completed_children = activity::CompletedChild::restore(history.all());
        let agent = Agent::new(env, selection, history, sender);
        let group = roster
            .map(|roster| Group::restore(&agent, roster, &accounts))
            .transpose()?;
        Ok(Self {
            agent,
            group,
            accounts,
            models,
            state,
            warning,
            events,
            turns: Vec::new(),
            background: Background::default(),
            completed_children,
            next_stream: 0,
            compaction: None,
        })
    }

    pub fn env(&self) -> &Environment {
        &self.agent.env
    }

    pub fn rename_session(&self, name: &str) -> Result<()> {
        self.agent.rename_session(name)
    }

    pub fn group(&self) -> Option<&Group> {
        self.group.as_ref()
    }

    fn agents(&self) -> impl Iterator<Item = &Agent> {
        self.group
            .is_none()
            .then_some(&self.agent)
            .into_iter()
            .chain(self.group.iter().flat_map(Group::agents))
    }

    pub fn add_participant(
        &mut self,
        name: String,
        provider: ProviderId,
        auth: Auth,
        model: &str,
        effort: Effort,
        profile: Option<&Profile>,
    ) -> Result<()> {
        let group = self.group.as_mut().context(concat!(
            "Open a group chat with ",
            env!("CARGO_BIN_NAME"),
            " gc"
        ))?;
        let selection = Models::prepare(&self.accounts, provider, auth, model, effort)?;
        group.add(
            &self.agent,
            name,
            selection.clone(),
            profile.map(Profile::id),
        )?;
        // This is the starting point for the next picker. Existing members
        // retain their own independent selection.
        self.apply_selection(selection);
        Ok(())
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
        self.remember_model(&selection);
        self.agent.selection = selection;
    }

    fn remember_model(&mut self, selection: &Selection) {
        if let Some(state) = &self.state
            && let Err(error) = state.remember_model(selection.provider, &selection.model)
        {
            self.warning = Some(format!("Could not save the last model. {error:#}"));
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
            None,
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
        if let Some(group) = &mut self.group {
            group.refresh_keys(&self.accounts);
        }
    }

    pub fn connect_subscription(&mut self, provider: ProviderId) {
        self.accounts.connect_subscription(provider);
    }

    pub fn turns(&self) -> &[RunningTurn] {
        &self.turns
    }

    pub fn running(&self) -> bool {
        !self.turns.is_empty() || self.group.as_ref().is_some_and(|g| g.pending().len() > 0)
    }

    pub fn compaction(&self) -> Option<CompactionMode> {
        self.compaction
    }

    pub fn active(&self) -> bool {
        self.running()
            || self.background_count() > 0
            || self.compaction.is_some()
            || self.agents().any(|agent| agent.shells.busy())
    }

    pub fn submit(&mut self, input: &str) -> Result<Submission> {
        if self.compaction == Some(CompactionMode::Sync) {
            return Ok(Submission::Summarizing);
        }
        if self.group.is_some() {
            self.agent.post(input)?;
            return Ok(Submission::Accepted);
        }
        if self.running() {
            return Ok(Submission::TurnRunning);
        }
        let skills = self.env().instructions.invocations(input)?;
        self.agent.refresh_role()?;
        self.agent.record(Message::User(input.to_owned()))?;
        self.start(self.agent.clone(), skills, None);
        Ok(Submission::Accepted)
    }

    fn start(&mut self, agent: Agent, skills: Vec<Invocation>, trigger: Option<Trigger>) {
        self.remember_model(&agent.selection);
        let partial = agent.assistant_message(String::new());
        let providers = ProviderId::all()
            .filter(|&id| self.accounts.available_auth(id, false).is_some())
            .collect();
        let job = tokio::spawn(async move {
            for invocation in skills {
                tools::explicit(&agent, invocation).await?;
            }
            agent.run(trigger, providers).await
        });
        self.turns.push(RunningTurn {
            job,
            stopping: false,
            started: Instant::now(),
            activity: "Thinking".into(),
            partial,
            stream_id: 0,
        });
    }

    fn start_ready(&mut self, updates: &mut Vec<Update>) {
        if self.group.is_none() && self.turns.is_empty() {
            let results = self.agent.take_background();
            if !results.is_empty() {
                match self.agent.refresh_role() {
                    Ok(()) => self.start(
                        self.agent.clone(),
                        Vec::new(),
                        Some(Trigger::Background(results)),
                    ),
                    Err(error) => updates.push(Update::Notice(format!("{error:#}"))),
                }
            }
        }
        while let Some(group) = &mut self.group
            && let Some(next) = group.next(&self.accounts, &self.turns)
        {
            match next {
                Ok(ready) => self.start(ready.agent, ready.skills, Some(ready.trigger)),
                Err(error) => updates.push(Update::Notice(format!("{error:#}"))),
            }
        }
    }

    pub fn compact(&mut self, mode: CompactionMode) -> Result<Compaction> {
        ensure!(
            !self.running() || mode == CompactionMode::Async,
            "A turn is running. Use /compact async or wait for it to finish."
        );
        let mut outcome = Compaction::Empty;
        for agent in self.agents() {
            match agent.compact(true) {
                Compaction::Started => outcome = Compaction::Started,
                Compaction::Running if matches!(outcome, Compaction::Empty) => {
                    outcome = Compaction::Running
                }
                _ => {}
            }
        }
        match outcome {
            Compaction::Started => self.compaction = Some(mode),
            // Join an automatic summary without starting a duplicate request.
            Compaction::Running if mode == CompactionMode::Sync => self.compaction = Some(mode),
            _ => {}
        }
        Ok(outcome)
    }

    pub fn interrupt(&mut self) {
        for turn in &mut self.turns {
            turn.stopping = true;
            turn.job.abort();
        }
        if let Some(group) = &mut self.group {
            group.cancel_mentions(&self.turns);
        }
    }

    fn drain(&mut self, updates: &mut Vec<Update>) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Launch { task, work } => {
                    // An acknowledged task outlives the response that launched it.
                    if !self.events.is_closed() {
                        self.background.start(task, work);
                    } else {
                        self.record_cancellation(task);
                    }
                }
                Event::WaitForTurn { name, done } => {
                    if let Some(group) = &mut self.group {
                        group.wait_for_turn(name, done, &self.turns);
                    }
                }
                Event::SpawnSubagent {
                    id,
                    provider,
                    invitation,
                    response,
                } => {
                    if !response.is_closed() {
                        let _ = response.send(self.prepare_subagent(id, provider, invitation));
                    }
                }
                Event::ChildControl {
                    id,
                    owner,
                    request,
                    response,
                } => {
                    if !response.is_closed() {
                        let _ = response.send(self.control_child(id, owner, request));
                    }
                }
                Event::ChildReport {
                    id,
                    processed,
                    output,
                } => {
                    self.child_report(id, processed, output, updates);
                }
                Event::AddParticipant {
                    task_id,
                    inviter,
                    invitation,
                    response,
                } => {
                    if !response.is_closed() {
                        let _ = response.send(self.invite(&inviter, invitation, task_id));
                    }
                }
                Event::Delta { participant, text } => {
                    if let Some(turn) = RunningTurn::find_mut(&mut self.turns, &participant) {
                        if turn.partial.text.is_empty() {
                            self.next_stream += 1;
                            turn.stream_id = self.next_stream;
                            turn.activity = "Replying".into();
                        }
                        turn.partial.text.push_str(&text);
                    }
                }
                Event::Message {
                    message,
                    roster_len,
                } => {
                    if let Some(group) = &mut self.group {
                        group.observe(&message, roster_len, &self.turns);
                    }
                    match message.as_ref() {
                        Message::Assistant(answer) => {
                            if let Some(turn) =
                                RunningTurn::find_mut(&mut self.turns, &answer.participant)
                            {
                                turn.partial.text.clear();
                            }
                        }
                        Message::Tool { participant, .. } => {
                            if let Some(turn) = RunningTurn::find_mut(&mut self.turns, participant)
                            {
                                turn.activity = "Thinking".into();
                            }
                        }
                        _ => {}
                    }
                    if message.in_transcript() {
                        updates.push(Update::Message(message));
                    } else if let Some(child) = activity::CompletedChild::from_message(&message)
                        && self.background.child_idle(child.id).is_none()
                    {
                        // A report and a stop can arrive in the same event batch.
                        self.completed_children
                            .retain(|previous| previous.id != child.id);
                        self.completed_children.push(child);
                    }
                }
                Event::Activity { participant, text } => {
                    if let Some(turn) = RunningTurn::find_mut(&mut self.turns, &participant) {
                        turn.activity = text.lines().next().unwrap_or_default().to_owned();
                    }
                }
                Event::Compacting => {
                    self.compaction.get_or_insert(CompactionMode::Async);
                }
                Event::Compacted(result) => {
                    if !self.agents().any(Agent::compacting) {
                        self.compaction = None;
                    }
                    updates.push(Update::Compacted(result));
                }
            }
        }
    }

    async fn finish(&mut self, index: usize, updates: &mut Vec<Update>) {
        let result = (&mut self.turns[index].job).await;
        // Route every last event before removing the participant or starting
        // its next turn. Other participants keep streaming independently.
        self.drain(updates);
        let turn = self.turns.remove(index);
        if let (Some(group), Some(name)) = (&mut self.group, &turn.partial.participant) {
            group.end_turn(name, TurnEnd::Finished);
        }
        let error = match result {
            Ok(Ok(())) => return,
            Ok(Err(e)) => format!("{e:#}"),
            Err(e) if e.is_cancelled() => "Turn interrupted".to_owned(),
            Err(e) => format!("Turn failed: {e}"),
        };
        let error = match &turn.partial.participant {
            Some(name) => format!("@{name} · {error}"),
            None => error,
        };
        if let Err(e) = self.agent.interrupted(turn.partial, &error) {
            updates.push(Update::Notice(format!(
                "{error}\nCould not save the session: {e:#}"
            )));
        }
        self.drain(updates);
    }

    pub async fn updates(&mut self) -> Vec<Update> {
        let mut updates = Vec::new();
        if let Some(warning) = self.warning.take() {
            updates.push(Update::Notice(warning));
        }
        self.drain(&mut updates);
        while let Some(index) = self.turns.iter().position(|turn| turn.job.is_finished()) {
            self.finish(index, &mut updates).await;
        }
        self.collect_background(&mut updates);
        self.drain(&mut updates);
        if self.compaction != Some(CompactionMode::Sync) {
            self.start_ready(&mut updates);
        }
        updates
    }

    pub async fn wait_for_account(&mut self) {
        self.accounts.next_check().await;
    }

    pub async fn close(&mut self) {
        self.events.close();
        self.interrupt();
        self.cancel_background();
        self.background.shutdown().await;
        while !self.turns.is_empty() {
            self.finish(0, &mut Vec::new()).await;
        }
        for agent in self.agents() {
            agent.cancel_compaction();
        }
    }
}
