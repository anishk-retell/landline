use serde_json::{Value, json};
use tokio::process::Command;

use super::Claude;
use crate::providers::{
    Effort, Selection,
    subscription::{Bridge, Output, Subscription},
};

impl Subscription for Claude {
    fn configure(&self, cmd: &mut Command, selection: &Selection, bridge: Option<&Bridge>) {
        cmd.args([
            "-p",
            "--verbose",
            "--output-format",
            "stream-json",
            "--include-partial-messages",
            "--no-session-persistence",
            "--strict-mcp-config",
            "--setting-sources",
            "local",
            "--disable-slash-commands",
            "--tools",
            "",
        ]);
        if let Some(Bridge { exe, args }) = bridge {
            let servers = json!({"mcpServers":{"landline":{"command":exe,"args":args}}});
            cmd.args(["--allowedTools", "mcp__landline__*", "--mcp-config"])
                .arg(servers.to_string());
        }

        if !selection.model.is_empty() {
            cmd.arg("--model").arg(&selection.model);
        }
        if selection.effort != Effort::Default {
            let effort = selection.effort.name();
            cmd.args(["--effort", effort]);
        }
    }

    fn sign_in_hint(&self) -> &'static str {
        "Install Claude Code and run `claude auth login`, or set ANTHROPIC_API_KEY"
    }

    fn cli_event(&self, output: &mut Output<'_>, value: &Value) -> anyhow::Result<()> {
        match value["type"].as_str().unwrap_or_default() {
            // Claude Code stream-json
            "stream_event" => {
                if let Some(text) = value["event"]["delta"]["text"].as_str() {
                    output.reply.append(text);
                }
            }
            "result" => {
                output.done = true;
                output.failed = value["is_error"] == true;
                if output.failed {
                    output.error = Some(
                        value["result"]
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| value["errors"].to_string()),
                    );
                } else if let Some(text) = value["result"].as_str() {
                    if output.reply.text.is_empty() {
                        output.reply.append(text);
                    } else if !output.recorded && !text.is_empty() {
                        // After a tool, the streamed tail is already separated
                        // from earlier messages. Don't replace it with a recap.
                        output.reply.text = text.to_owned();
                    }
                }
                if !output.failed {
                    output.complete_message()?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
