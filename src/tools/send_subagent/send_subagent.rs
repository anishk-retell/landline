use anyhow::Result;
use serde_json::Value;

use crate::{
    agent::{Agent, ChildRequest},
    tools,
};

pub async fn run(agent: &Agent, args: &Value) -> Result<String> {
    let message = tools::string(args, "message")?;
    anyhow::ensure!(!message.trim().is_empty(), "Specify a nonempty message");
    agent
        .control_child(
            tools::child_id(args)?,
            ChildRequest::Send(message.to_owned()),
        )
        .await
}
