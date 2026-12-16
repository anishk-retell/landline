use anyhow::Result;

use crate::{agent::Agent, config::private_dir, session};

pub fn run(agent: &Agent) -> Result<String> {
    let dir = session::workspace(&agent.env.root, agent.env.id);
    Ok(private_dir(&dir)?.display().to_string())
}
