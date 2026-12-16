#[path = "get_session_workspace.rs"]
mod action;

use super::{Action, Tool};
use serde_json::json;

pub fn definition() -> Tool {
    Tool::new(
        "get_session_workspace",
        "Create and return the shared directory for this session's scripts, notes and files. It expires with this session.",
        json!({}),
        &[],
        Action::Run(|agent, _, _| Box::pin(async move { action::run(agent) })),
    ).describe(|_, output| output.unwrap_or_default().to_owned())
}
