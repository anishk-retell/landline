mod api;
mod auth;
mod subscription;

use super::{Effort, Provider, Settings};
use crate::config::Config;

pub(super) struct OpenAI;

impl Provider for OpenAI {
    fn name(&self) -> &'static str {
        "OpenAI"
    }

    fn models(&self) -> &'static [&'static str] {
        &[
            "gpt-5.4",
            "gpt-6.3-astra",
            "gpt-6.2-sol",
            "gpt-5.5",
            "gpt-5.4-mini",
            "gpt-5.3-codex",
        ]
    }

    fn owns(&self, model: &str) -> bool {
        model.starts_with("gpt-")
    }

    fn defaults(&self, config: &Config) -> Settings {
        Settings::new(&config.openai_model, config.openai_reasoning_effort)
    }

    fn efforts(&self, model: &str) -> &'static [Effort] {
        use Effort::*;
        if model.starts_with("gpt-5.3-codex") {
            &[Default, Low, Medium, High, Xhigh]
        } else if model.starts_with("gpt-6") {
            &[Default, Low, Medium, High, Xhigh, Max]
        } else {
            &[Default, None, Low, Medium, High, Xhigh]
        }
    }
}
