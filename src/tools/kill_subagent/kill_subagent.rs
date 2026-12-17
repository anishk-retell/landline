use anyhow::Result;
use serde_json::Value;

use crate::{
    agent::{Agent, ChildRequest},
    tools,
};

pub async fn run(agent: &Agent, args: &Value) -> Result<String> {
    agent
        .control_child(tools::child_id(args)?, ChildRequest::Kill)
        .await
}
