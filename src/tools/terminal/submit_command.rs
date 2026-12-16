use anyhow::{Context, Result};
use serde_json::{Value, json};

use crate::{
    agent::Agent,
    tools::{Action, Tool, string},
};

pub fn definition() -> Tool {
    Tool::new(
        "submit_command",
        "Run a command in a previously started shell. Working directory and environment persist. Returns the exit code and combined stdout/stderr. Use non-interactive commands.",
        json!({
            "shell_id":{"type":"string"},
            "command":{"type":"string"}
        }),
        &["shell_id", "command"],
        Action::Run(|agent, args, _| Box::pin(run(agent, args))),
    )
}

pub async fn run(agent: &Agent, args: &Value) -> Result<String> {
    let id = string(args, "shell_id")?;
    let command = string(args, "command")?;
    // Removing it while busy also makes cancellation drop the process group.
    let mut shell = agent
        .shells
        .0
        .lock()
        .unwrap()
        .remove(id)
        .context("Shell is busy or no longer exists. Start a new one if needed.")?;
    let config = &agent.env.config;
    let output = shell
        .execute(
            command,
            config.tool_output_bytes,
            config.command_timeout_seconds,
        )
        .await?;
    agent.shells.0.lock().unwrap().insert(id.to_owned(), shell);
    let result = format!("Exit code: {}\n{}", output.code, output.text);
    anyhow::ensure!(output.code == 0, "{result}");
    Ok(result)
}
