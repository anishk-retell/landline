use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};

use crate::{
    agent::Agent,
    context::Invocation,
    group::{Participant, recipients},
    providers::{Accounts, Auth, Models, Selection},
    session::Message,
};

struct Request {
    index: usize,
    trigger: Arc<Message>,
}

pub(super) struct Ready {
    pub agent: Agent,
    pub trigger: Arc<Message>,
    pub skills: Vec<Invocation>,
}

// Roster order is stable for the life of the chat. Only new, committed
// messages enter the queue. Replaying a journal never schedules a turn.
pub struct Group {
    roster: Vec<Participant>,
    agents: HashMap<String, Agent>,
    queue: VecDeque<Request>,
    active: Option<usize>,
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
            active: None,
        })
    }

    pub fn roster(&self) -> &[Participant] {
        &self.roster
    }

    pub fn active(&self) -> Option<&str> {
        self.active.map(|index| self.roster[index].name.as_str())
    }

    pub fn pending(&self) -> impl ExactSizeIterator<Item = &str> {
        self.queue
            .iter()
            .map(|request| self.roster[request.index].name.as_str())
    }

    pub(super) fn agents(&self) -> impl Iterator<Item = &Agent> {
        self.agents.values()
    }

    pub(super) fn refresh_keys(&mut self, accounts: &Accounts) {
        for agent in self.agents.values_mut() {
            agent.selection.refresh_key(accounts);
        }
    }

    pub(super) fn add(
        &mut self,
        session: &Agent,
        person: Participant,
        selection: Selection,
    ) -> Result<()> {
        let mut agent = session.for_participant(&person.name, selection);
        agent.load_profile(person.role.as_ref())?;
        session.register(&person)?;
        self.agents.insert(person.name.clone(), agent);
        self.roster.push(person);
        Ok(())
    }

    pub(super) fn observe(&mut self, message: &Arc<Message>) {
        let (text, sender) = match message.as_ref() {
            Message::User(input) => (input.as_str(), None),
            // Interrupted partial replies are saved after the active turn
            // has ended. They must never cause a handoff.
            Message::Assistant(answer)
                if self
                    .active()
                    .is_some_and(|name| Some(name) == answer.participant.as_deref()) =>
            {
                (answer.text.as_str(), answer.participant.as_deref())
            }
            _ => return,
        };
        for index in recipients(&self.roster, text, sender) {
            self.queue.push_back(Request {
                index,
                trigger: message.clone(),
            });
        }
    }

    pub(super) fn next(&mut self, accounts: &Accounts) -> Option<Result<Ready>> {
        let request = self.queue.front()?;
        let person = &self.roster[request.index];
        if person.auth == Auth::Subscription && accounts.checking(person.provider) {
            return None;
        }
        let request = self.queue.pop_front().unwrap();
        let agent = self.agents.get_mut(&person.name).unwrap();
        let prepared = prepare(agent, person, accounts, request.trigger)
            .with_context(|| format!("Could not start @{}", person.name));
        if prepared.is_ok() {
            self.active = Some(request.index);
        }
        Some(prepared)
    }

    pub(super) fn finish(&mut self) {
        self.active = None;
    }

    pub(super) fn cancel(&mut self) {
        self.queue.clear();
        self.finish();
    }
}

fn prepare(
    agent: &mut Agent,
    person: &Participant,
    accounts: &Accounts,
    trigger: Arc<Message>,
) -> Result<Ready> {
    ensure!(
        accounts.connected(person.provider, person.auth),
        "Connect {} ({}) with /provider, then mention @{} again",
        person.provider.name(),
        person.auth.label(),
        person.name
    );
    agent.load_profile(person.role.as_ref())?;
    // Only human messages can invoke a skill directly. Each recipient loads
    // it into its own tool history.
    let skills = match trigger.as_ref() {
        Message::User(text) => agent.env.instructions.invocations(text)?,
        _ => Vec::new(),
    };
    Ok(Ready {
        agent: agent.clone(),
        trigger,
        skills,
    })
}
