use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use tokio::sync::oneshot;

use super::{Controller, RunningTurn};
use crate::{
    agent::{Agent, Subagent, Trigger, TurnEnd},
    context::Invocation,
    group::{Invitation, NameSuggestions, Participant, recipients, validate_name},
    providers::{Accounts, Auth, Effort, Models, ProviderId, Selection},
    roles::{self, Profile},
    session::Message,
};

struct Request {
    index: usize,
    mention: Option<Arc<Message>>,
}

pub(super) struct Ready {
    pub agent: Agent,
    pub trigger: Trigger,
    pub skills: Vec<Invocation>,
}

// Roster order is stable for the life of the chat. Live mentions and job
// completions enter the queue. Replaying a journal never schedules a turn.
pub struct Group {
    roster: Vec<Participant>,
    agents: HashMap<String, Agent>,
    queue: VecDeque<Request>,
    waiters: HashMap<String, Vec<oneshot::Sender<TurnEnd>>>,
}

impl Controller {
    // Serialize invitations with the human picker and other running turns.
    // An agent's choice leaves the human's model and account preferences alone.
    pub(super) fn invite(
        &mut self,
        inviter: &str,
        invitation: Invitation,
        task_id: Option<uuid::Uuid>,
    ) -> Result<Participant> {
        ensure!(
            match task_id {
                Some(id) => self.background.owns(id, inviter),
                None => self
                    .turns
                    .iter()
                    .any(|turn| turn.is_for(inviter) && !turn.stopping),
            },
            "The inviting turn has stopped"
        );
        let group = self
            .group
            .as_ref()
            .context("Only available in group chats")?;
        let agent = group.agents.get(inviter).context("Unknown participant")?;
        let (selection, role) = self.resolve_invitation(agent.selection.provider, &invitation)?;
        let name = NameSuggestions::new().resolve(group.roster(), invitation.name.as_deref());
        self.group
            .as_mut()
            .unwrap()
            .add(&self.agent, name, selection, role.as_deref())
    }

    pub(super) fn prepare_subagent(
        &mut self,
        id: uuid::Uuid,
        provider: ProviderId,
        invitation: Invitation,
    ) -> Result<Subagent> {
        let (selection, role) = self.resolve_invitation(provider, &invitation)?;
        let inbox = self.background.take_inbox(id)?;
        let tasks = &mut self.background.tasks;
        let mut roster = self
            .group
            .as_ref()
            .map(|g| g.roster.clone())
            .unwrap_or_default();
        roster.extend(tasks.values().filter_map(|task| task.subagent.clone()));
        let name = NameSuggestions::new().resolve(&roster, invitation.name.as_deref());
        validate_name(&name, &roster)?;
        let task = tasks
            .values_mut()
            .find(|task| task.id == id)
            .context("Subagent cancelled")?;
        let child = Subagent::new(
            &self.agent,
            &name,
            selection.clone(),
            role.as_deref(),
            inbox,
        )?;
        task.subagent = Some(Participant::new(name, &selection, child.profile().cloned()));
        Ok(child)
    }

    fn resolve_invitation(
        &self,
        provider: ProviderId,
        invitation: &Invitation,
    ) -> Result<(Selection, Option<String>)> {
        let model = invitation.model.trim();
        ensure!(!model.is_empty(), "Specify a model ID or default");
        let selection = self.models.prepare_named(
            &self.accounts,
            provider,
            invitation.provider,
            model,
            invitation.reasoning_effort.unwrap_or(Effort::Default),
        )?;
        let role = invitation
            .role
            .as_deref()
            .map(roles::normalize)
            .transpose()?;
        Ok((selection, role))
    }
}

impl Group {
    pub(super) fn restore(
        session: &Agent,
        roster: Vec<Participant>,
        accounts: &Accounts,
    ) -> Result<Self> {
        let mut agents = HashMap::new();
        for person in &roster {
            let selection = Models::restore(
                accounts,
                person.provider,
                person.auth,
                &person.model,
                person.effort,
            )
            .with_context(|| format!("Restoring @{}", person.name))?;
            agents.insert(
                person.name.clone(),
                session.for_participant(&person.name, selection),
            );
        }
        Ok(Self {
            roster,
            agents,
            queue: VecDeque::new(),
            waiters: HashMap::new(),
        })
    }

    pub fn roster(&self) -> &[Participant] {
        &self.roster
    }

    pub fn pending(&self) -> impl ExactSizeIterator<Item = &str> {
        self.queue
            .iter()
            .map(|request| self.roster[request.index].name.as_str())
    }

    pub(super) fn wait_for_turn(
        &mut self,
        name: String,
        done: oneshot::Sender<TurnEnd>,
        turns: &[RunningTurn],
    ) {
        // A preceding mention may already be queued in this same event batch.
        if turns.iter().any(|turn| turn.is_for(&name))
            || self.pending().any(|target| target == name)
        {
            self.waiters.entry(name).or_default().push(done);
        } else {
            let _ = done.send(TurnEnd::Idle);
        }
    }

    pub(super) fn end_turn(&mut self, name: &str, outcome: TurnEnd) {
        if let Some(waiters) = self.waiters.remove(name) {
            for done in waiters {
                let _ = done.send(outcome);
            }
        }
    }

    pub(super) fn agents(&self) -> impl Iterator<Item = &Agent> {
        self.roster.iter().map(|p| &self.agents[&p.name])
    }

    pub(super) fn refresh_keys(&mut self, accounts: &Accounts) {
        for agent in self.agents.values_mut() {
            agent.selection.refresh_key(accounts);
        }
    }

    pub(super) fn add(
        &mut self,
        session: &Agent,
        name: String,
        selection: Selection,
        role: Option<&str>,
    ) -> Result<Participant> {
        let mut agent = session.for_participant(&name, selection);
        agent.load_role(role)?;
        let person = Participant::new(name, &agent.selection, agent.profile().cloned());
        session.register(&person)?;
        self.agents.insert(person.name.clone(), agent);
        self.roster.push(person.clone());
        Ok(person)
    }

    pub(super) fn observe(
        &mut self,
        message: &Arc<Message>,
        roster_len: usize,
        turns: &[RunningTurn],
    ) {
        let (text, sender) = match message.as_ref() {
            Message::User(input) => (input.as_str(), None),
            Message::Assistant(answer) => {
                let Some(name) = answer.participant.as_deref() else {
                    return;
                };
                // Ignore handoffs from aborted jobs and saved interrupted text.
                if !turns.iter().any(|turn| turn.is_for(name) && !turn.stopping) {
                    return;
                }
                (answer.text.as_str(), Some(name))
            }
            _ => return,
        };
        // An invitation may have been processed since this message was
        // committed. Only members already present then can receive the mention.
        for index in recipients(&self.roster[..roster_len], text, sender) {
            self.queue.push_back(Request {
                index,
                mention: Some(message.clone()),
            });
        }
    }

    // Reserve one FIFO position at the first result. Later completions join
    // the same batch until the participant is free to take it.
    pub(super) fn background_ready(&mut self, name: &str) {
        let index = self
            .roster
            .iter()
            .position(|person| person.name == name)
            .unwrap();
        if !self
            .queue
            .iter()
            .any(|request| request.index == index && request.mention.is_none())
        {
            self.queue.push_back(Request {
                index,
                mention: None,
            });
        }
    }

    pub(super) fn next(
        &mut self,
        accounts: &Accounts,
        turns: &[RunningTurn],
    ) -> Option<Result<Ready>> {
        // Requests for a busy participant stay in FIFO order. They must
        // never hold up another participant, even during sign-in checks.
        let position = self.queue.iter().position(|request| {
            let person = &self.roster[request.index];
            !turns.iter().any(|turn| turn.is_for(&person.name))
                && !(person.auth == Auth::Subscription && accounts.checking(person.provider))
        })?;
        let request = self.queue.remove(position)?;
        let person = &self.roster[request.index];
        let agent = self.agents.get_mut(&person.name).unwrap();
        let ready = prepare(agent, person, accounts, request.mention)
            .with_context(|| format!("Could not start @{}", person.name));
        if ready.is_err() {
            let name = person.name.clone();
            self.end_turn(&name, TurnEnd::CouldNotStart);
        }
        Some(ready)
    }

    pub(super) fn cancel_mentions(&mut self, turns: &[RunningTurn]) {
        // Completed jobs still get their follow-up. Release waits for mentions
        // that will no longer start, leaving actual running turns to finish.
        self.queue.retain(|request| request.mention.is_none());
        let skipped = self
            .waiters
            .keys()
            .filter(|name| {
                !turns.iter().any(|turn| turn.is_for(name))
                    && !self.pending().any(|target| target == *name)
            })
            .cloned()
            .collect::<Vec<_>>();
        for name in skipped {
            self.end_turn(&name, TurnEnd::CouldNotStart);
        }
    }
}

fn prepare(
    agent: &mut Agent,
    person: &Participant,
    accounts: &Accounts,
    mention: Option<Arc<Message>>,
) -> Result<Ready> {
    let trigger = match mention {
        Some(message) => Trigger::Mention(message),
        None => Trigger::Background(agent.take_background()),
    };
    ensure!(
        accounts.connected(person.provider, person.auth),
        "Connect {} ({}) with /provider, then mention @{} again",
        person.provider.name(),
        person.auth.label(),
        person.name
    );
    agent.load_role(person.role.as_ref().map(Profile::id))?;
    // Only human messages can invoke a skill directly. Each recipient loads
    // it into its own tool history.
    let skills = if let Trigger::Mention(message) = &trigger
        && let Message::User(text) = message.as_ref()
    {
        agent.env.instructions.invocations(text)?
    } else {
        Vec::new()
    };
    Ok(Ready {
        agent: agent.clone(),
        trigger,
        skills,
    })
}
