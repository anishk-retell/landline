#[path = "spawn_agent.rs"]
mod action;

use super::{Action, Tool};
use serde_json::json;

pub fn definition() -> Tool {
    Tool::new(
        "spawn_agent",
        "Delegate one or more independent tasks to parallel subagents and wait for their answers. Each gets the same project, instructions and workspaces but its own conversation and shells. Include all task-specific context.",
        json!({
            "tasks":{"type":"array","items":{"type":"string"},"minItems":1}
        }),
        &["tasks"],
        Action::Run(|agent, args, _| Box::pin(action::run(agent, args))),
    ).main_only()
    .describe(|call, _| {
        let count = call.arguments["tasks"].as_array().map_or(0, Vec::len);
        format!("{count} tasks")
    })
}
