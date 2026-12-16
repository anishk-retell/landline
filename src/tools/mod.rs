use std::{
    path::PathBuf,
    sync::{Arc, LazyLock},
};

use anyhow::{Context, Result, bail};
use futures_util::future::BoxFuture;
use serde_json::{Value, json};

use crate::{
    agent::{Agent, Turn},
    context::Invocation,
    session::{Call, Message},
};

#[path = "decline_to_respond/lib.rs"]
mod decline_to_respond;
#[path = "get_global_workspace/lib.rs"]
mod get_global_workspace;
#[path = "get_role_workspace/lib.rs"]
mod get_role_workspace;
#[path = "get_session_workspace/lib.rs"]
mod get_session_workspace;
#[path = "load_skill/lib.rs"]
mod load_skill;
#[path = "read_file/lib.rs"]
mod read_file;
#[path = "terminal/lib.rs"]
mod terminal;
#[path = "write_file/lib.rs"]
mod write_file;

pub use terminal::{Shells, shell_command::NAME as SHELL_COMMAND};

#[derive(Clone, Copy)]
enum Source {
    User,
    Model,
}

type Handler = for<'a> fn(&'a Agent, &'a Value, Source) -> BoxFuture<'a, Result<String>>;

enum Action {
    Run(Handler),
    Finish(fn() -> Turn),
}

pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: Value,
    action: Action,
    describe: fn(&Call, Option<&str>) -> String,
}

impl Tool {
    fn new(
        name: &'static str,
        description: &'static str,
        properties: Value,
        required: &[&str],
        action: Action,
    ) -> Self {
        let schema = json!({
            "type": "object", "properties": properties, "required": required,
            "additionalProperties": false,
        });
        Self {
            name,
            description,
            schema,
            action,
            describe: default_detail,
        }
    }

    fn describe(mut self, describe: fn(&Call, Option<&str>) -> String) -> Self {
        self.describe = describe;
        self
    }
}

static TOOLS: LazyLock<Vec<Tool>> = LazyLock::new(|| {
    vec![
        terminal::start_shell::definition(),
        terminal::shell_command::definition(),
        read_file::definition(),
        write_file::definition(),
        get_session_workspace::definition(),
        get_role_workspace::definition(),
        get_global_workspace::definition(),
        load_skill::definition(),
        decline_to_respond::definition(),
    ]
});

pub fn definitions() -> &'static [Tool] {
    &TOOLS
}

fn lookup(name: &str) -> Option<&'static Tool> {
    definitions().iter().find(|tool| tool.name == name)
}

fn string<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key]
        .as_str()
        .with_context(|| format!("Expected a string for {key}"))
}

fn path(agent: &Agent, args: &Value) -> Result<PathBuf> {
    let path = string(args, "path")?;
    Ok(if let Some(relative) = path.strip_prefix("~/") {
        agent.env.home.join(relative)
    } else {
        agent.env.cwd.join(path)
    })
}

enum Request<'a> {
    Tool(&'a Call, Source),
    SkillCommand(&'a str),
}

// Every action goes through this boundary, including shell snippets embedded
// in skills. A snippet's output belongs to the enclosing skill's tool result.
async fn dispatch(agent: &Agent, request: Request<'_>) -> Result<String> {
    match request {
        Request::SkillCommand(command) => terminal::capture(agent, command).await,
        Request::Tool(call, source) => {
            let tool =
                lookup(&call.name).with_context(|| format!("Unknown tool: {}", call.name))?;
            let Action::Run(run) = tool.action else {
                bail!("Turn control cannot run as an ordinary tool");
            };
            run(agent, &call.arguments, source).await
        }
    }
}

fn default_detail(call: &Call, _: Option<&str>) -> String {
    ["command", "path", "name", "cwd"]
        .iter()
        .find_map(|key| call.arguments[*key].as_str())
        .unwrap_or_default()
        .to_owned()
}

pub fn detail(call: &Call, output: Option<&str>) -> String {
    match lookup(&call.name) {
        Some(tool) => (tool.describe)(call, output),
        None => default_detail(call, output),
    }
}

async fn run_one(agent: &Agent, call: Call, source: Source) -> Result<Arc<Message>> {
    let detail = detail(&call, None);
    if detail.is_empty() {
        agent.activity(&call.name);
    } else {
        agent.activity(&format!("{} · {detail}", call.name));
    }
    let (output, failed) = match dispatch(agent, Request::Tool(&call, source)).await {
        Ok(output) => (output, false),
        Err(error) if matches!(source, Source::User) => return Err(error),
        Err(error) => (format!("{error:#}"), true),
    };
    agent.record(Message::Tool {
        participant: agent.participant.clone(),
        call,
        output,
        failed,
    })
}

pub async fn explicit(agent: &Agent, invocation: Invocation) -> Result<()> {
    run_one(agent, load_skill::explicit_call(invocation), Source::User).await?;
    Ok(())
}

pub enum Outcome {
    Finished(Turn),
    Results(Vec<Arc<Message>>),
}

pub enum Step {
    Text(String),
    Call(Call),
}

// Inspect the whole batch before recording text or running sibling calls.
// Both direct APIs and the subscription bridge use the same turn semantics.
pub async fn execute(agent: &Agent, steps: Vec<Step>) -> Result<Outcome> {
    for step in &steps {
        if let Step::Call(call) = step
            && let Some(tool) = lookup(&call.name)
            && let Action::Finish(finish) = tool.action
        {
            return Ok(Outcome::Finished(finish()));
        }
    }
    let mut results = Vec::new();
    for step in steps {
        match step {
            Step::Text(text) => {
                if !text.is_empty() {
                    agent.record(Message::Assistant(agent.assistant_message(text)))?;
                }
            }
            Step::Call(call) => results.push(run_one(agent, call, Source::Model).await?),
        }
    }
    Ok(Outcome::Results(results))
}
