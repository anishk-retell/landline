use anyhow::{Context, Result};
use reqwest::{Client, RequestBuilder};
use serde_json::Value;
use std::process::Output;
use tokio::process::Command;

use super::Claude;
use crate::{config::Config, providers::auth::Authentication};

impl Authentication for Claude {
    fn key_var(&self) -> &'static str {
        "ANTHROPIC_API_KEY"
    }

    fn key_check(&self, http: &Client, key: &str) -> RequestBuilder {
        http.get("https://api.anthropic.com/v1/models?limit=1")
            .header("x-api-key", key)
            .header("anthropic-version", "2023-06-01")
    }

    fn cli_label(&self) -> &'static str {
        "Claude Code CLI"
    }

    fn cli(&self, config: &Config) -> Command {
        let mut cmd = Command::new(&config.claude_command);
        cmd.env_remove("ANTHROPIC_AUTH_TOKEN");
        cmd
    }

    fn status_args(&self) -> &'static [&'static str] {
        &["auth", "status", "--json"]
    }

    fn login_args(&self) -> &'static [&'static str] {
        &["auth", "login", "--claudeai"]
    }

    fn signed_in(&self, output: &Output) -> Result<bool> {
        let data: Value =
            serde_json::from_slice(&output.stdout).context("Invalid Claude sign-in status")?;
        Ok(data["loggedIn"] == true
            && !matches!(
                data["authMethod"].as_str(),
                Some("api_key" | "apiKey" | "console" | "thirdParty")
            ))
    }
}
