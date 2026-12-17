#[path = "spawn_subagent.rs"]
mod action;

use serde_json::json;

use super::{Action, Tool, add_participant};

pub const NAME: &str = "spawn_subagent";

pub fn definition() -> Tool {
    let mut properties = add_participant::properties();
    properties["prompt"] = json!({
        "type": "string",
        "description": "Self-contained assignment, including relevant context, limits and expected result."
    });
    Tool::new(
        NAME,
        "Start a private subagent in the background. Use the returned task ID with send_subagent, read_subagent or kill_subagent. It stays available after each private follow-up. The human can read the exchange in the sidebar. It has fresh context and shells, shares project files, and cannot spawn agents. Do not mention it to start it.",
        properties,
        &["model", "prompt"],
        Action::Background(action::prepare),
    )
    .top_level()
}
