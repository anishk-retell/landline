use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;

use crate::{
    agent::{Agent, TurnEnd},
    tools::{self, BackgroundWork},
};

pub fn prepare(agent: &Agent, args: &Value) -> Result<BackgroundWork> {
    let name = tools::string(args, "name")?.trim();
    let name = name.strip_prefix('@').unwrap_or(name);
    ensure!(!name.is_empty(), "Specify a participant name");
    let done = agent.wait_for_turn(name)?;
    let name = name.to_owned();
    Ok(Box::pin(async move {
        match done.await.context("The group closed during the wait")? {
            TurnEnd::Idle => Ok(format!("@{name} is already idle.")),
            TurnEnd::Finished => Ok(format!("@{name} finished their turn.")),
            TurnEnd::CouldNotStart => bail!("@{name} could not start their turn."),
        }
    }))
}
