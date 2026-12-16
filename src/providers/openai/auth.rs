use anyhow::Result;
use reqwest::{Client, RequestBuilder};
use std::process::Output;
use tokio::process::Command;

use super::OpenAI;
use crate::{config::Config, providers::auth::Authentication};

impl Authentication for OpenAI {
    fn key_var(&self) -> &'static str {
        "OPENAI_API_KEY"
    }

    fn key_check(&self, http: &Client, key: &str) -> RequestBuilder {
        http.get("https://api.openai.com/v1/models")
            .bearer_auth(key)
    }

    fn cli_label(&self) -> &'static str {
        "ChatGPT · Codex CLI"
    }

    fn cli(&self, config: &Config) -> Command {
        let mut cmd = Command::new(&config.codex_command);
        cmd.env_remove("CODEX_API_KEY");
        cmd
    }

    fn status_args(&self) -> &'static [&'static str] {
        &["login", "status"]
    }

    fn login_args(&self) -> &'static [&'static str] {
        &["login"]
    }

    fn signed_in(&self, output: &Output) -> Result<bool> {
        Ok(![&output.stdout, &output.stderr].iter().any(|bytes| {
            String::from_utf8_lossy(bytes)
                .to_ascii_lowercase()
                .contains("api key")
        }))
    }
}
