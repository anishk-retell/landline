#[path = "write_file.rs"]
mod action;

use super::{Action, Tool};
use serde_json::json;

pub fn definition() -> Tool {
    Tool::new(
        "write_file",
        "Create or replace a UTF-8 file, creating missing parent directories. Set append to true to add to the end.",
        json!({
            "path":{"type":"string"},
            "content":{"type":"string"},
            "append":{"type":"boolean"}
        }),
        &["path", "content"],
        Action::Run(|agent, args, _| Box::pin(action::run(agent, args))),
    )
}
