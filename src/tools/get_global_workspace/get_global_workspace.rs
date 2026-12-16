use anyhow::Result;

use crate::{agent::Agent, config::private_dir};

pub fn run(agent: &Agent) -> Result<String> {
    Ok(private_dir(&agent.env.root.join("global_workspace"))?
        .display()
        .to_string())
}
