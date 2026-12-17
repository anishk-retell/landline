#[path = "wait_for_agent.rs"]
mod action;

use serde_json::json;

use super::{Action, Tool};

pub fn definition() -> Tool {
    Tool::new(
        "wait_for_agent",
        "Always runs in the background. Get a private follow-up when a teammate's current or first pending turn ends. An idle teammate completes the wait immediately. Unknown names fail before launch. Waiting does not prompt the teammate.",
        json!({
            "name": {"type": "string", "description": "Participant handle, with or without @. Matching ignores case."}
        }),
        &["name"],
        Action::Background(action::prepare),
    )
    .group_only()
}
