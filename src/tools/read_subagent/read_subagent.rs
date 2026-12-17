use anyhow::Result;
use serde_json::Value;

use crate::{
    agent::{Agent, ChildRequest},
    tools,
};

pub async fn run(agent: &Agent, args: &Value) -> Result<String> {
    let cursor = match args.get("cursor") {
        None => 0,
        Some(value) => serde_json::from_value(value.clone())?,
    };
    agent
        .control_child(tools::child_id(args)?, ChildRequest::Read(cursor))
        .await
}
