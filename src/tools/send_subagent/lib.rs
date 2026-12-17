#[path = "send_subagent.rs"]
mod action;

use serde_json::json;

use super::{Action, Tool};

pub const NAME: &str = "send_subagent";

pub fn definition() -> Tool {
    Tool::new(
        NAME,
        "Queue a private follow-up for your running or idle subagent. It keeps its context and shells. Replies arrive automatically.",
        json!({"task_id":{"type":"string", "description":"Task UUID from spawn_subagent"}, "message":{"type":"string"}}),
        &["task_id", "message"],
        Action::Immediate(|agent, args, _| Box::pin(action::run(agent, args))),
    )
    .top_level()
}
