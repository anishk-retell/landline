use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;

use crate::{agent::Agent, group::Invitation};

pub async fn run(agent: &Agent, args: &Value) -> Result<String> {
    ensure!(args.is_object(), "Expected an invitation object");
    let invitation = Invitation::deserialize(args).context("Invalid invitation")?;
    let person = agent.invite(invitation).await?;
    let role = person.role.as_ref().map_or("No role", |role| &role.name);
    Ok(format!(
        "@{} joined · {} · {} · {} effort · {role}",
        person.name,
        person.provider.name(),
        person.model_label(),
        person.effort.name(),
    ))
}
