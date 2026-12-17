#[path = "add_participant.rs"]
mod action;

use clap::ValueEnum;
use serde_json::json;

use super::{Action, Tool, default_detail};
use crate::providers::{Effort, ProviderId};

pub fn definition() -> Tool {
    Tool::new(
        "add_participant",
        "Add a participant to this group using a connected account. After success, mention the returned @handle in a new message to request a turn.",
        json!({
            "model": {
                "type": "string",
                "description": "Model ID for a connected provider, or 'default' for its default model."
            },
            "provider": {
                "type": "string",
                "enum": ProviderId::all().collect::<Vec<_>>(),
                "description": "Inferred from the model ID. Specify for custom IDs or to choose another provider's default."
            },
            "reasoning_effort": {
                "type": "string",
                "enum": Effort::value_variants(),
                "description": "Choose a level supported by the model. Omit for its default."
            },
            "role": {
                "type": "string",
                "description": "Existing role name or ID. Omit for no role."
            },
            "name": {
                "type": "string",
                "description": "Unique handle of 1–24 letters, digits, underscores or hyphens, starting with a letter or digit. Omit to pick an unused name at random."
            }
        }),
        &["model"],
        Action::Run(|agent, args, _| Box::pin(action::run(agent, args))),
    )
    .group_only()
    .describe(|call, output| output.map_or_else(|| default_detail(call, None), str::to_owned))
}
