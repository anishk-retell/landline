#[path = "get_global_workspace.rs"]
mod action;

use super::{Action, Tool};
use serde_json::json;

pub fn definition() -> Tool {
    Tool::new(
        "get_global_workspace",
        "Create and return a permanent directory shared by every session for reusable scripts, tools and memories.",
        json!({}),
        &[],
        Action::Run(|agent, _, _| Box::pin(async move { action::run(agent) })),
    ).describe(|_, output| output.unwrap_or_default().to_owned())
}
