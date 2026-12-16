use anyhow::{Context, Result, bail};
use reqwest::{Client, RequestBuilder};
use serde_json::{Value, json};

use super::OpenAI;
use crate::{
    prompts,
    providers::{
        Effort, Reply, Selection,
        api::{Api, Decoder},
    },
    session::{Call, Message, Snapshot},
    tools::Tool,
};

impl Api for OpenAI {
    fn request(&self, http: &Client, key: &str) -> RequestBuilder {
        http.post("https://api.openai.com/v1/responses")
            .bearer_auth(key)
    }

    fn body(
        &self,
        selection: &Selection,
        max_tokens: u32,
        system: &str,
        snapshot: &Snapshot,
        tools: &[&Tool],
    ) -> Value {
        let mut input = Vec::new();
        for message in &snapshot.messages {
            match message.as_ref() {
                Message::User(text) => input.push(json!({"role":"user", "content":text})),
                Message::Assistant(message) => {
                    let (role, text) = prompts::api_speaker(snapshot, message);
                    input.push(json!({"role":role, "content":text}))
                }
                Message::Notice(_) => {
                    input.push(json!({"role":"user","content":prompts::INTERRUPTED}))
                }
                Message::Background {
                    task,
                    output,
                    status,
                } => {
                    let text = prompts::background(task, output, *status);
                    input.push(json!({"role":"user","content":text}));
                }
                Message::Tool {
                    call,
                    output,
                    failed,
                    ..
                } => {
                    input.push(json!({
                        "type":"function_call", "call_id":call.id,
                        "name":call.name, "arguments":call.arguments.to_string(),
                    }));
                    input.push(self.tool_result(call, output, *failed));
                }
            }
        }
        let tools: Vec<_> = tools
            .iter()
            .map(|tool| {
                json!({
                    "type":"function", "name":tool.name, "description":tool.description,
                    "parameters":tool.schema, "strict":false,
                })
            })
            .collect();
        let mut body = json!({
            "model":selection.model, "instructions":system, "input":input,
            "stream":true, "store":false, "max_output_tokens":max_tokens,
            "tools":tools
        });
        if selection.effort != Effort::Default {
            body["reasoning"] = json!({"effort":selection.effort.name()});
        }
        body
    }

    fn decoder(&self) -> Box<dyn Decoder> {
        Box::new(OpenAI)
    }

    fn tool_result(&self, call: &Call, output: &str, failed: bool) -> Value {
        let result = if failed {
            format!("Error: {output}")
        } else {
            output.to_owned()
        };
        json!({"type":"function_call_output","call_id":call.id,"output":result})
    }

    fn append_turn(&self, body: &mut Value, replay: Vec<Value>, results: Vec<Value>) -> Result<()> {
        let input = body["input"]
            .as_array_mut()
            .context("Invalid Responses request")?;
        input.extend(replay);
        input.extend(results);
        Ok(())
    }
}

impl Decoder for OpenAI {
    fn event(&mut self, value: &Value, reply: &mut Reply<'_>) -> Result<bool> {
        match value["type"].as_str().unwrap_or_default() {
            "error" | "response.failed" => {
                let detail = value["error"]["message"]
                    .as_str()
                    .or_else(|| value["response"]["error"]["message"].as_str())
                    .or_else(|| value["message"].as_str())
                    .unwrap_or("Model request failed");
                bail!("{detail}");
            }
            "response.output_text.delta" | "response.refusal.delta" => {
                if let Some(text) = value["delta"].as_str() {
                    reply.append(text);
                }
            }
            "response.output_item.added" if value["item"]["type"] == "function_call" => {
                // Later text belongs after the tool. The completed response
                // supplies the ordered items once the arguments are complete.
                reply.recipient = None;
            }
            "response.incomplete" => bail!(
                "Incomplete response: {}",
                value["response"]["incomplete_details"]["reason"]
            ),
            "response.completed" => {
                let items = value["response"]["output"]
                    .as_array()
                    .context("Missing response output")?;
                // Deltas are for live display. Rebuild the final segments from
                // the ordered response without streaming those deltas twice.
                if items.iter().any(|item| item["type"] == "message") {
                    reply.text.clear();
                }
                for item in items {
                    if item["type"] == "function_call" {
                        reply.call(Call {
                            id: item["call_id"]
                                .as_str()
                                .context("Missing call ID")?
                                .to_owned(),
                            name: item["name"]
                                .as_str()
                                .context("Missing tool name")?
                                .to_owned(),
                            arguments: serde_json::from_str(
                                item["arguments"].as_str().context("Missing arguments")?,
                            )?,
                        });
                    } else if item["type"] == "message"
                        && let Some(content) = item["content"].as_array()
                    {
                        for block in content {
                            if let Some(text) =
                                block["text"].as_str().or_else(|| block["refusal"].as_str())
                            {
                                reply.text.push_str(text);
                            }
                        }
                    }
                }
                // Replay every item, including encrypted reasoning and assistant phase,
                // exactly as received. These are transient and never enter the journal.
                reply.replay = items.clone();
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }
}
