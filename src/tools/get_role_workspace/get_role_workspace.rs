use anyhow::{Context, Result};

use crate::agent::Agent;

pub fn run(agent: &Agent) -> Result<String> {
    let profile = agent.profile().context(if agent.participant.is_some() {
        "This participant has no role workspace. A role is chosen when inviting an agent."
    } else {
        "No active role. Choose a role with /model."
    })?;
    Ok(profile.workspace(&agent.env.root)?.display().to_string())
}
