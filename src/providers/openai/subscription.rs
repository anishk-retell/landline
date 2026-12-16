use serde_json::{Value, json};
use tokio::process::Command;

use super::OpenAI;
use crate::providers::{
    Effort, Selection,
    subscription::{Bridge, Output, Subscription},
};

impl Subscription for OpenAI {
    fn configure(&self, cmd: &mut Command, selection: &Selection, bridge: Option<&Bridge>) {
        cmd.args([
            "exec",
            "--json",
            "--ephemeral",
            "--skip-git-repo-check",
            "--ignore-user-config",
            "-c",
            "project_doc_max_bytes=0",
            "-c",
            "features.shell_tool=false",
            "-c",
            "features.multi_agent=false",
            "-c",
            "features.multi_agent_v2=false",
            "-c",
            "approval_policy=\"never\"",
        ]);
        if let Some(Bridge { exe, args }) = bridge {
            for option in [
                format!("command={}", json!(exe)),
                format!("args={args}"),
                "required=true".into(),
                "default_tools_approval_mode=\"approve\"".into(),
                "tool_timeout_sec=3600".into(),
            ] {
                cmd.arg("-c").arg(format!("mcp_servers.landline.{option}"));
            }
        }

        if !selection.model.is_empty() {
            cmd.arg("--model").arg(&selection.model);
        }
        if selection.effort != Effort::Default {
            let effort = selection.effort.name();
            cmd.arg("-c")
                .arg(format!("model_reasoning_effort=\"{effort}\""));
        }
        cmd.arg("-");
    }

    fn sign_in_hint(&self) -> &'static str {
        "Install Codex and run `codex login` with ChatGPT, or set OPENAI_API_KEY"
    }

    fn cli_event(&self, output: &mut Output<'_>, value: &Value) -> anyhow::Result<()> {
        match value["type"].as_str().unwrap_or_default() {
            // Codex JSONL
            "item.completed" if value["item"]["type"] == "agent_message" => {
                if let Some(text) = value["item"]["text"].as_str() {
                    if !output.reply.text.is_empty() {
                        output.reply.append("\n\n");
                    }
                    output.reply.append(text);
                    output.complete_message()?;
                }
            }
            "turn.completed" => output.done = true,
            "error" | "turn.failed" => {
                output.failed = value["type"] == "turn.failed";
                output.error = value["error"]["message"]
                    .as_str()
                    .or_else(|| value["message"].as_str())
                    .map(str::to_owned);
            }
            _ => {}
        }
        Ok(())
    }
}
