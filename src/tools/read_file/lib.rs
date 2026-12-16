#[path = "read_file.rs"]
mod action;

use super::{Action, Tool};
use serde_json::json;

pub fn definition() -> Tool {
    Tool::new(
        "read_file",
        "Read a UTF-8 file. Lines start at 1. Use offset and limit to read a range.",
        json!({
            "path": {"type":"string"},
            "offset": {"type":"integer","minimum":1},
            "limit": {"type":"integer","minimum":1}
        }),
        &["path"],
        Action::Run(|agent, args, _| Box::pin(action::run(agent, args))),
    )
}
