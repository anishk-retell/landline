use std::{
    borrow::Cow,
    path::PathBuf,
    sync::{Arc, LazyLock},
};

use anyhow::{Context, Result, bail};
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    agent::{Agent, Turn},
    context::Invocation,
    session::{BackgroundTask, Call, Message},
};

#[path = "add_participant/lib.rs"]
mod add_participant;
#[path = "decline_to_respond/lib.rs"]
mod decline_to_respond;
#[path = "get_global_workspace/lib.rs"]
mod get_global_workspace;
#[path = "get_role_workspace/lib.rs"]
mod get_role_workspace;
#[path = "get_session_workspace/lib.rs"]
mod get_session_workspace;
#[path = "kill_subagent/lib.rs"]
mod kill_subagent;
#[path = "load_skill/lib.rs"]
mod load_skill;
#[path = "read_file/lib.rs"]
mod read_file;
#[path = "read_subagent/lib.rs"]
mod read_subagent;
#[path = "send_subagent/lib.rs"]
mod send_subagent;
#[path = "spawn_subagent/lib.rs"]
mod spawn_subagent;
#[path = "terminal/lib.rs"]
mod terminal;
#[path = "wait_for_agent/lib.rs"]
mod wait_for_agent;
#[path = "write_file/lib.rs"]
mod write_file;

pub use read_subagent::NAME as READ_SUBAGENT;
pub use send_subagent::NAME as SEND_SUBAGENT;
pub use spawn_subagent::NAME as SPAWN_SUBAGENT;
pub use terminal::{Shells, shell_command::NAME as SHELL_COMMAND};

#[derive(Clone, Copy)]
enum Source {
    User,
    Model,
}

type Handler = for<'a> fn(&'a Agent, &'a Value, Source) -> BoxFuture<'a, Result<String>>;

type BackgroundWork = BoxFuture<'static, Result<String>>;

enum Action {
    Run(Handler),
    Immediate(Handler),
    // Prepare before acknowledging the task. The work always runs in the background.
    Background(fn(&Agent, &Value) -> Result<BackgroundWork>),
    Finish(fn() -> Turn),
}

enum Scope {
    All,
    Group,
    TopLevel,
}

pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: Value,
    action: Action,
    scope: Scope,
    describe: fn(&Call, Option<&str>) -> String,
}

impl Tool {
    fn new(
        name: &'static str,
        description: &'static str,
        mut properties: Value,
        required: &[&str],
        action: Action,
    ) -> Self {
        if matches!(action, Action::Run(_)) {
            properties["async"] = json!({
                "type": "boolean",
                "default": false,
                "description": "Run in the background. Returns a task ID now and delivers success or failure in a new turn."
            });
        }
        let schema = json!({
            "type": "object", "properties": properties, "required": required,
            "additionalProperties": false,
        });
        Self {
            name,
            description,
            schema,
            action,
            scope: Scope::All,
            describe: default_detail,
        }
    }

    fn group_only(mut self) -> Self {
        self.scope = Scope::Group;
        self
    }

    fn top_level(mut self) -> Self {
        self.scope = Scope::TopLevel;
        self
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
        add_participant::definition(),
        spawn_subagent::definition(),
        send_subagent::definition(),
        read_subagent::definition(),
        kill_subagent::definition(),
        wait_for_agent::definition(),
        decline_to_respond::definition(),
    ]
});

// Discovery and execution use the same scope, including calls made directly
// by a provider without a preceding tools/list request.
pub fn definitions(agent: &Agent) -> impl Iterator<Item = &'static Tool> {
    TOOLS.iter().filter(move |tool| match tool.scope {
        Scope::All => true,
        Scope::Group => agent.participant.is_some(),
        Scope::TopLevel => !agent.is_subagent(),
    })
}

fn lookup(agent: &Agent, name: &str) -> Option<&'static Tool> {
    definitions(agent).find(|tool| tool.name == name)
}

fn string<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key]
        .as_str()
        .with_context(|| format!("Expected a string for {key}"))
}

fn child_id(args: &Value) -> Result<Uuid> {
    string(args, "task_id")?
        .parse()
        .context("Expected the task UUID from spawn_subagent")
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

enum Dispatch {
    Output(String),
    Background { id: Uuid, work: BackgroundWork },
}

// Every action goes through this boundary, including shell snippets embedded
// in skills. A snippet's output belongs to the enclosing skill's tool result.
async fn dispatch(agent: &Agent, request: Request<'_>) -> Result<Dispatch> {
    let (call, source) = match request {
        Request::SkillCommand(command) => {
            return terminal::capture(agent, command)
                .await
                .map(Dispatch::Output);
        }
        Request::Tool(call, source) => (call, source),
    };
    let tool = lookup(agent, &call.name).with_context(|| format!("Unknown tool: {}", call.name))?;
    // Keep scheduling metadata out of strict handler inputs (e.g. invitations),
    // while preserving the provider's original arguments.
    let mut args = Cow::Borrowed(&call.arguments);
    let background = match call.arguments.get("async") {
        None => false,
        Some(Value::Bool(background)) => {
            args.to_mut().as_object_mut().unwrap().remove("async");
            *background
        }
        _ => bail!("async must be a boolean"),
    };
    if let Action::Immediate(run) = tool.action {
        if background {
            bail!("{} always runs immediately", call.name);
        }
        return run(agent, &args, source).await.map(Dispatch::Output);
    }
    if let Action::Run(run) = tool.action
        && !background
    {
        return run(agent, &args, source).await.map(Dispatch::Output);
    }

    let slot = agent.reserve_background()?;
    let id = Uuid::new_v4();
    let work: BackgroundWork = match tool.action {
        Action::Run(run) => {
            let worker = agent.background_worker(id);
            let args = args.into_owned();
            Box::pin(async move { run(&worker, &args, source).await })
        }
        Action::Background(prepare) => prepare(&agent.background_worker(id), &args)?,
        Action::Immediate(_) => unreachable!(),
        Action::Finish(_) => bail!("Turn control cannot run as an ordinary tool"),
    };
    Ok(Dispatch::Background {
        id,
        work: Box::pin(async move {
            let _slot = slot;
            work.await
        }),
    })
}

fn default_detail(call: &Call, _: Option<&str>) -> String {
    ["command", "path", "name", "cwd"]
        .iter()
        .find_map(|key| call.arguments[*key].as_str())
        .unwrap_or_default()
        .to_owned()
}

pub fn detail(call: &Call, output: Option<&str>) -> String {
    match TOOLS.iter().find(|tool| tool.name == call.name) {
        Some(tool) => (tool.describe)(call, output),
        None => default_detail(call, output),
    }
}

async fn run_one(agent: &Agent, call: Call, source: Source) -> Result<Arc<Message>> {
    // A foreground command normally blocks the model. If Ctrl+C drops the
    // waiter, finish the command, return the shell and record its result.
    if !agent.is_subagent()
        && matches!(
            call.name.as_str(),
            SHELL_COMMAND | terminal::start_shell::NAME
        )
        && call.arguments.get("async") != Some(&Value::Bool(true))
    {
        let owner = agent.clone();
        return tokio::spawn(async move { run_and_record(&owner, call, source).await }).await?;
    }
    run_and_record(agent, call, source).await
}

async fn run_and_record(agent: &Agent, call: Call, source: Source) -> Result<Arc<Message>> {
    let detail = detail(&call, None);
    if detail.is_empty() {
        agent.activity(&call.name);
    } else {
        agent.activity(&format!("{} · {detail}", call.name));
    }
    let (output, failed) = match dispatch(agent, Request::Tool(&call, source)).await {
        Ok(Dispatch::Output(output)) => (output, false),
        Ok(Dispatch::Background { id, work }) => return launch(agent, call, detail, id, work),
        Err(error) if matches!(source, Source::User) => return Err(error),
        Err(error) => (format!("{error:#}"), true),
    };
    agent.record(Message::Tool {
        participant: agent.participant.clone(),
        call,
        task_id: None,
        output,
        failed,
    })
}

fn launch(
    agent: &Agent,
    call: Call,
    detail: String,
    id: Uuid,
    work: BackgroundWork,
) -> Result<Arc<Message>> {
    let task = BackgroundTask {
        id,
        participant: agent.participant.clone(),
        tool: call.name.clone(),
        subagent: None,
        detail,
    };
    // Commit before launch. This acknowledgement is the only result for
    // the provider's call ID, even when the tool completes immediately.
    let ack = agent.record(Message::Tool {
        participant: task.participant.clone(),
        call,
        task_id: Some(task.id),
        output: format!("Started background task {}", task.id),
        failed: false,
    })?;
    agent.launch(task, work);
    Ok(ack)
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
            && let Some(tool) = lookup(agent, &call.name)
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
                    agent.record_text(text)?;
                }
            }
            Step::Call(call) => results.push(run_one(agent, call, Source::Model).await?),
        }
    }
    Ok(Outcome::Results(results))
}
