use anyhow::{Context, Result};
use serde_json::{Value, json};

use crate::{
    agent::Agent,
    tools::{Action, Tool, string},
};

pub const NAME: &str = "shell_command";

pub fn definition() -> Tool {
    Tool::new(
        NAME,
        "Run a command in a previously started shell. Working directory and environment persist. Returns the exit code and combined stdout/stderr. Use non-interactive commands.",
        json!({
            "shell_id":{"type":"string"},
            "command":{"type":"string"}
        }),
        &["shell_id", "command"],
        Action::Run(|agent, args, _| Box::pin(run(agent, args))),
    )
    .describe(|call, _| {
        // A script often starts with just "(" or a variable assignment.
        // Keep line breaks visible without inventing new shell operators.
        call.arguments["command"]
            .as_str()
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join(" ↵ ")
    })
}

pub async fn run(agent: &Agent, args: &Value) -> Result<String> {
    let id = string(args, "shell_id")?;
    let command = string(args, "command")?;
    let mut shell = agent
        .shells
        .0
        .lock()
        .unwrap()
        .get_mut(id)
        .and_then(Option::take)
        .context("Shell is busy or no longer exists. Start a new one if needed.")?;
    let mut reservation = super::Reservation {
        shells: &agent.shells,
        id,
        returned: None,
    };
    let config = &agent.env.config;
    let output = shell
        .execute(
            command,
            config.tool_output_bytes,
            config.command_timeout_seconds,
        )
        .await?;
    reservation.returned = Some(shell);
    drop(reservation);
    let result = format!("Exit code: {}\n{}", output.code, output.text);
    anyhow::ensure!(output.code == 0, "{result}");
    Ok(result)
}
