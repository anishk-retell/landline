mod api;
mod auth;
mod subscription;

use super::{Effort, Provider, Settings};
use crate::config::Config;

pub(super) struct Claude;

impl Provider for Claude {
    fn name(&self) -> &'static str {
        "Claude"
    }

    fn models(&self) -> &'static [&'static str] {
        &[
            "claude-sonnet-5-5",
            "claude-opus-5-5",
            "claude-haiku-5-5",
            "claude-fable-5-2",
        ]
    }

    fn owns(&self, model: &str) -> bool {
        model.starts_with("claude-")
    }

    fn defaults(&self, config: &Config) -> Settings {
        Settings::new(&config.claude_model, config.claude_reasoning_effort)
    }

    fn efforts(&self, model: &str) -> &'static [Effort] {
        use Effort::*;
        if model.starts_with("claude-haiku-4") {
            &[Default]
        } else if model.starts_with("claude-sonnet-4-6") || model.starts_with("claude-opus-4-6") {
            &[Default, Low, Medium, High, Max]
        } else {
            &[Default, Low, Medium, High, Xhigh, Max]
        }
    }
}
