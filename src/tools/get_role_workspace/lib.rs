#[path = "get_role_workspace.rs"]
mod action;

use super::{Action, Tool};
use serde_json::json;

pub fn definition() -> Tool {
    Tool::new(
        "get_role_workspace",
        "Create and return the active role's persistent directory for files shared across sessions using that role. Requires an active role.",
        json!({}),
        &[],
        Action::Run(|agent, _, _| Box::pin(async move { action::run(agent) })),
    )
    .describe(|_, output| output.unwrap_or_default().to_owned())
}
