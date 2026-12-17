#[path = "kill_subagent.rs"]
mod action;

use serde_json::json;

use super::{Action, Tool};

pub const NAME: &str = "kill_subagent";

pub fn definition() -> Tool {
    Tool::new(
        NAME,
        "Stop your running or idle subagent, including its queued messages, shells and background work. This cannot undo side effects.",
        json!({"task_id":{"type":"string", "description":"Task UUID from spawn_subagent"}}),
        &["task_id"],
        Action::Immediate(|agent, args, _| Box::pin(action::run(agent, args))),
    )
    .top_level()
}
