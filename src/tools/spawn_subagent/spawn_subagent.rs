use anyhow::{Context, Result, ensure};
use serde_json::Value;

use crate::{agent::Agent, group::Invitation, tools::BackgroundWork};

pub fn prepare(agent: &Agent, args: &Value) -> Result<BackgroundWork> {
    let mut args = args
        .as_object()
        .context("Expected a subagent request")?
        .clone();
    let prompt = args.remove("prompt").or_else(|| args.remove("task"));
    let Some(Value::String(prompt)) = prompt else {
        anyhow::bail!("Specify a prompt for the subagent");
    };
    ensure!(
        !prompt.trim().is_empty(),
        "Specify a prompt for the subagent"
    );
    let invitation: Invitation =
        serde_json::from_value(Value::Object(args)).context("Invalid subagent options")?;
    let worker = agent.clone();
    Ok(Box::pin(async move {
        worker.spawn_subagent(invitation, prompt).await
    }))
}
