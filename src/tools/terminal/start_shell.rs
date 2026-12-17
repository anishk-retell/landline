use anyhow::Result;
use serde_json::{Value, json};
use uuid::Uuid;

use super::Shell;
use crate::{
    agent::Agent,
    tools::{Action, Tool},
};

pub const NAME: &str = "start_shell";

pub fn definition() -> Tool {
    Tool::new(
        NAME,
        "Start a persistent non-interactive POSIX shell. Optional cwd is relative to the project. Returns a shell_id for shell_command.",
        json!({
            "cwd":{"type":"string"}
        }),
        &[],
        Action::Run(|agent, args, _| Box::pin(run(agent, args))),
    )
}

pub async fn run(agent: &Agent, args: &Value) -> Result<String> {
    let dir = agent.env.cwd.join(args["cwd"].as_str().unwrap_or("."));
    let mut shell = Shell::spawn(&dir)?;
    shell.execute(":", 256, 10).await?;
    let id = Uuid::new_v4().simple().to_string();
    agent
        .shells
        .0
        .lock()
        .unwrap()
        .insert(id.clone(), Some(shell));
    Ok(json!({"shell_id":id,"cwd":dir}).to_string())
}
