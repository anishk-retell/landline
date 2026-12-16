#[path = "load_skill.rs"]
mod action;
pub(super) use action::explicit_call;

use super::{Action, Tool};
use serde_json::json;

const NAME: &str = "load_skill";

pub fn definition() -> Tool {
    Tool::new(
        NAME,
        "Load the named skill's instructions and base directory. Supply optional arguments as a string.",
        json!({
            "name":{"type":"string"}, "arguments":{"type":"string"}
        }),
        &["name"],
        Action::Run(|agent, args, source| Box::pin(action::run(agent, args, source))),
    )
}
