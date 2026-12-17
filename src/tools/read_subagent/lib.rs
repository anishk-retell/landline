#[path = "read_subagent.rs"]
mod action;

use serde_json::json;

use super::{Action, Tool};

pub const NAME: &str = "read_subagent";

pub fn definition() -> Tool {
    Tool::new(
        NAME,
        "Read committed replies from your subagent immediately, even while busy. Pass the previous next_cursor to read only newer replies. This does not consume automatic follow-ups.",
        json!({"task_id":{"type":"string", "description":"Task UUID from spawn_subagent"}, "cursor":{"type":"integer","minimum":0,"default":0}}),
        &["task_id"],
        Action::Immediate(|agent, args, _| Box::pin(action::run(agent, args))),
    )
    .top_level()
}
