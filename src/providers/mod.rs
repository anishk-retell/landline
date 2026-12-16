mod api;
mod auth;
mod claude;
mod mcp;
mod models;
mod openai;
mod subscription;

use anyhow::Result;
use clap::ValueEnum;
use serde::Deserialize;

use crate::{
    agent::{Agent, Environment, Turn},
    config::Config,
    prompts,
    session::{Call, Snapshot},
    tools::Step,
};

pub use auth::{Accounts, Auth, VerifiedKey, login_command, signed_in};
pub use mcp::{BRIDGE_FLAG, bridge};
pub use models::{Effort, Models, Selection, Settings};

#[derive(Clone, Copy, Debug, serde::Serialize, Deserialize, ValueEnum, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderId {
    #[value(name = "openai")]
    #[serde(rename = "openai")]
    OpenAI,
    Claude,
}

impl ProviderId {
    pub fn all() -> impl Iterator<Item = Self> {
        Self::value_variants().iter().copied()
    }

    pub fn backend(self) -> &'static dyn Provider {
        match self {
            Self::OpenAI => &openai::OpenAI,
            Self::Claude => &claude::Claude,
        }
    }

    pub fn name(self) -> &'static str {
        self.backend().name()
    }

    pub fn for_model(model: &str) -> Option<Self> {
        Self::all().find(|id| id.backend().owns(model))
    }
}

// The provider owns the wire formats and account-specific commands. Transport,
// session history, tool dispatch and process lifetime stay shared.
pub trait Provider: auth::Authentication + api::Api + subscription::Subscription + Sync {
    fn name(&self) -> &'static str;
    fn models(&self) -> &'static [&'static str];
    fn owns(&self, model: &str) -> bool;
    fn defaults(&self, config: &Config) -> Settings;
    fn efforts(&self, model: &str) -> &'static [Effort];
}

#[derive(Default)]
pub struct Reply<'a> {
    recipient: Option<&'a Agent>,
    pub text: String,
    // Completed text and calls in provider order. Only the current text
    // segment is pending, including the final answer after the last tool.
    steps: Vec<Step>,
    // Provider wire items replayed only within the current tool loop.
    replay: Vec<serde_json::Value>,
}

impl<'a> Reply<'a> {
    fn new(recipient: Option<&'a Agent>) -> Self {
        Self {
            recipient,
            ..Self::default()
        }
    }

    fn append(&mut self, delta: &str) {
        self.text.push_str(delta);
        // Don't display text from beyond a tool before its result is visible.
        if self.steps.is_empty()
            && let Some(agent) = self.recipient
        {
            agent.delta(delta);
        }
    }

    fn flush_text(&mut self) {
        if !self.text.is_empty() {
            self.steps.push(Step::Text(std::mem::take(&mut self.text)));
        }
    }

    fn call(&mut self, call: Call) {
        self.flush_text();
        self.steps.push(Step::Call(call));
    }
}

pub async fn ask(
    env: &Environment,
    selection: &Selection,
    system: &str,
    snapshot: &Snapshot,
    agent: Option<&Agent>,
) -> Result<Turn> {
    if selection.auth == Auth::Subscription {
        let system = prompts::with_summary(system, &snapshot.summary);
        subscription::ask(env, selection, &system, snapshot, agent).await
    } else {
        api::ask(env, selection, system, snapshot, agent).await
    }
}
