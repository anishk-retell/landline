use std::{
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use clap::{Parser, ValueEnum};
use serde::Deserialize;

use crate::{
    group::ChatKind,
    providers::{Effort, ProviderId},
};

#[derive(Parser)]
#[command(name = env!("CARGO_BIN_NAME"), version, about = "Landline · a terminal coding agent")]
pub struct Args {
    /// Start a group chat with gc, or filter the session picker by chat type
    #[arg(value_enum)]
    pub kind: Option<ChatKind>,
    /// Choose a previous session in this directory
    #[arg(long, conflicts_with = "resume_all")]
    pub resume: bool,
    /// Choose a previous session from any directory
    #[arg(long)]
    pub resume_all: bool,
    /// Override the configured provider
    #[arg(long, value_enum)]
    pub provider: Option<ProviderId>,
    /// Override the configured authentication method
    #[arg(long, value_enum)]
    pub auth: Option<AuthSetting>,
    /// Override the selected provider's model
    #[arg(long)]
    pub model: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum AuthSetting {
    Auto,
    ApiKey,
    Subscription,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub provider: ProviderId,
    pub auth: AuthSetting,
    pub openai_model: String,
    pub claude_model: String,
    pub openai_reasoning_effort: Effort,
    pub claude_reasoning_effort: Effort,
    pub codex_command: String,
    pub claude_command: String,
    pub compact_after_bytes: usize,
    pub max_output_tokens: u32,
    pub tool_output_bytes: usize,
    pub command_timeout_seconds: u64,
    pub expand_tools: bool,
    pub keep_computer_active_while_agent_running: bool,
}

pub fn private_dir(path: &Path) -> Result<PathBuf> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .with_context(|| format!("Creating {}", path.display()))?;
    Ok(path.to_owned())
}

pub fn new_file(path: &Path) -> std::io::Result<fs::File> {
    fs::OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(path)
}

impl Config {
    pub fn load(root: &Path) -> Result<Self> {
        const DEFAULTS: &str = include_str!("defaults.toml");
        let path = root.join("config.toml");
        match new_file(&path) {
            Ok(mut file) => file.write_all(DEFAULTS.as_bytes())?,
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err.into()),
        }
        let mut values: toml::Table = toml::from_str(DEFAULTS)?;
        let overrides: toml::Table = toml::from_str(&fs::read_to_string(&path)?)?;
        values.extend(overrides);
        // Older releases wrote this retired setting into every generated config.
        values.remove("max_subagents");
        let config: Self = values.try_into()?;
        ensure!(
            config.compact_after_bytes > 0,
            "compact_after_bytes must be positive"
        );
        ensure!(
            config.max_output_tokens > 0,
            "max_output_tokens must be positive"
        );
        ensure!(
            config.tool_output_bytes >= 256,
            "tool_output_bytes must be at least 256"
        );
        ensure!(
            config.command_timeout_seconds > 0,
            "command_timeout_seconds must be positive"
        );
        Ok(config)
    }
}
