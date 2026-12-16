#[path = "decline_to_respond.rs"]
mod action;

use super::{Action, Tool};
use serde_json::json;

pub fn definition() -> Tool {
    Tool::new(
        "decline_to_respond",
        "End this turn silently. Use only when explicitly instructed to skip a reply. Call alone, without text or other tools.",
        json!({}),
        &[],
        Action::Finish(action::decline),
    )
}
