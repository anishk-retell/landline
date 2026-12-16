use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, RequestBuilder};
use serde_json::{Value, json};

use super::Claude;
use crate::{
    prompts,
    providers::{
        Effort, Reply, Selection,
        api::{Api, Decoder},
    },
    session::{Call, Message, Snapshot},
    tools::{Step, Tool},
};

fn push(messages: &mut Vec<Value>, role: &str, block: Value) {
    if let Some(last) = messages.last_mut()
        && last["role"] == role
    {
        last["content"].as_array_mut().unwrap().push(block);
    } else {
        messages.push(json!({"role":role,"content":[block]}));
    }
}

impl Api for Claude {
    fn request(&self, http: &Client, key: &str) -> RequestBuilder {
        http.post("https://api.anthropic.com/v1/messages")
            .header("x-api-key", key)
            .header("anthropic-version", "2023-06-01")
    }

    fn body(
        &self,
        selection: &Selection,
        max_tokens: u32,
        system: &str,
        snapshot: &Snapshot,
        tools: &[&Tool],
    ) -> Value {
        let mut messages = Vec::new();
        for message in &snapshot.messages {
            match message.as_ref() {
                Message::User(text) => {
                    push(&mut messages, "user", json!({"type":"text","text":text}));
                }
                Message::Assistant(message) => {
                    let (role, text) = prompts::api_speaker(snapshot, message);
                    push(&mut messages, role, json!({"type":"text","text":text}));
                }
                Message::Notice(_) => push(
                    &mut messages,
                    "user",
                    json!({"type":"text","text":prompts::INTERRUPTED}),
                ),
                Message::Background {
                    task,
                    output,
                    status,
                } => {
                    let text = prompts::background(task, output, *status);
                    push(&mut messages, "user", json!({"type":"text","text":text}));
                }
                Message::Tool {
                    call,
                    output,
                    failed,
                    ..
                } => {
                    push(&mut messages, "assistant", tool_use(call));
                    push(
                        &mut messages,
                        "user",
                        self.tool_result(call, output, *failed),
                    );
                }
            }
        }
        if messages.first().is_none_or(|v| v["role"] == "assistant") {
            messages.insert(0, json!({"role":"user","content":prompts::CONTINUATION}));
        }
        let tools: Vec<_> = tools
            .iter()
            .map(|tool| {
                json!({
                    "name":tool.name,"description":tool.description,"input_schema":tool.schema
                })
            })
            .collect();
        let mut body = json!({
            "model":selection.model, "system":system, "messages":messages, "stream":true,
            "max_tokens":max_tokens,
        });
        if selection.effort != Effort::Default {
            body["output_config"] = json!({"effort":selection.effort.name()});
        }
        if !tools.is_empty() {
            body["tools"] = Value::Array(tools);
        }
        body
    }

    fn decoder(&self) -> Box<dyn Decoder> {
        Box::new(Stream::default())
    }

    fn tool_result(&self, call: &Call, output: &str, failed: bool) -> Value {
        json!({"type":"tool_result","tool_use_id":call.id,"content":output,"is_error":failed})
    }

    fn append_turn(&self, body: &mut Value, replay: Vec<Value>, results: Vec<Value>) -> Result<()> {
        let messages = body["messages"]
            .as_array_mut()
            .context("Invalid Messages request")?;
        messages.push(json!({"role":"assistant","content":replay}));
        messages.push(json!({"role":"user","content":results}));
        Ok(())
    }
}

#[derive(Default)]
struct Stream {
    call: Option<Call>,
    arguments: String,
}

impl Decoder for Stream {
    fn event(&mut self, value: &Value, reply: &mut Reply<'_>) -> Result<bool> {
        match value["type"].as_str().unwrap_or_default() {
            "error" => {
                let detail = value["error"]["message"]
                    .as_str()
                    .or_else(|| value["message"].as_str())
                    .unwrap_or("Model request failed");
                bail!("{detail}");
            }
            "content_block_start" => {
                let block = &value["content_block"];
                if block["type"] == "tool_use" {
                    self.call = Some(Call {
                        id: block["id"].as_str().context("Missing tool ID")?.to_owned(),
                        name: block["name"]
                            .as_str()
                            .context("Missing tool name")?
                            .to_owned(),
                        arguments: block["input"].clone(),
                    });
                    self.arguments.clear();
                } else if let Some(text) = block["text"].as_str() {
                    reply.append(text);
                }
            }
            "content_block_delta" => {
                let delta = &value["delta"];
                if let Some(text) = delta["text"].as_str() {
                    reply.append(text);
                } else if let Some(part) = delta["partial_json"].as_str() {
                    self.arguments.push_str(part);
                }
            }
            "content_block_stop" => {
                if let Some(mut call) = self.call.take() {
                    if !self.arguments.is_empty() {
                        call.arguments = serde_json::from_str(&self.arguments)
                            .context("Invalid tool arguments")?;
                    }
                    reply.call(call);
                }
            }
            "message_delta" => {
                if let Some(reason @ ("max_tokens" | "model_context_window_exceeded")) =
                    value["delta"]["stop_reason"].as_str()
                {
                    bail!("Incomplete Claude response: {reason}");
                }
            }
            "message_stop" => {
                ensure!(self.call.is_none(), "Incomplete Claude tool call");
                if !reply.steps.is_empty() {
                    reply.flush_text();
                    reply
                        .replay
                        .extend(reply.steps.iter().map(|step| match step {
                            Step::Text(text) => json!({"type":"text","text":text}),
                            Step::Call(call) => tool_use(call),
                        }));
                }
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }
}

fn tool_use(call: &Call) -> Value {
    json!({"type":"tool_use","id":call.id,"name":call.name,"input":call.arguments})
}
