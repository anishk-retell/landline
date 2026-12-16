use std::time::Duration;

use anyhow::{Context, Result, bail};
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use reqwest::{Client, RequestBuilder};
use serde_json::Value;

use super::{Provider, Reply, Selection};
use crate::{
    agent::{Agent, Environment, Turn},
    prompts,
    session::{Call, Message, Snapshot},
    tools::{self, Tool},
};

pub trait Api {
    fn request(&self, http: &Client, key: &str) -> RequestBuilder;
    fn body(
        &self,
        selection: &Selection,
        max_tokens: u32,
        system: &str,
        snapshot: &Snapshot,
        tools: &[Tool],
    ) -> Value;
    fn decoder(&self) -> Box<dyn Decoder>;
    fn tool_result(&self, call: &Call, output: &str, failed: bool) -> Value;
    fn append_turn(&self, body: &mut Value, replay: Vec<Value>, results: Vec<Value>) -> Result<()>;
}

pub trait Decoder: Send {
    fn event(&mut self, value: &Value, reply: &mut Reply<'_>) -> Result<bool>;
}

pub async fn ask(
    env: &Environment,
    selection: &Selection,
    system: &str,
    snapshot: &Snapshot,
    agent: Option<&Agent>,
) -> Result<Turn> {
    let provider = selection.provider.backend();
    let key = selection
        .key
        .as_ref()
        .with_context(|| format!("Use /provider to sign in or set {}", provider.key_var()))?;
    let tools = if agent.is_some() {
        tools::definitions()
    } else {
        &[]
    };
    let build = |context: &Snapshot| {
        let instructions = prompts::with_summary(system, &context.summary);
        provider.body(
            selection,
            env.config.max_output_tokens,
            &instructions,
            context,
            tools,
        )
    };
    let mut through = snapshot.through;
    let mut body = build(snapshot);
    loop {
        let mut reply = exchange(&env.http, provider, key.trim(), &body, agent).await?;
        if reply.steps.is_empty() {
            return Ok(Turn::Answer(reply.text));
        }
        let agent = agent.context("Unexpected tool call during summary")?;
        // Rebase only at a response boundary, before recording the new batch.
        if let Some(context) = agent.updated_context(through) {
            body = build(&context);
            through = context.through;
        }
        reply.flush_text();
        let messages = match tools::execute(agent, reply.steps).await? {
            tools::Outcome::Finished(turn) => return Ok(turn),
            tools::Outcome::Results(messages) => messages,
        };
        let mut results = Vec::with_capacity(messages.len());
        for message in messages {
            let Message::Tool {
                call,
                output,
                failed,
                ..
            } = message.as_ref()
            else {
                bail!("Expected tool result");
            };
            results.push(provider.tool_result(call, output, *failed));
        }
        provider.append_turn(&mut body, reply.replay, results)?;
        agent.activity("Thinking");
    }
}

async fn exchange<'a>(
    http: &Client,
    provider: &dyn Provider,
    key: &str,
    body: &Value,
    agent: Option<&'a Agent>,
) -> Result<Reply<'a>> {
    let request = provider.request(http, key).json(body);
    let response = request
        .send()
        .await
        .with_context(|| format!("Connecting to {}", provider.name()))?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await?;
        let message = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|v| v["error"]["message"].as_str().map(str::to_owned))
            .unwrap_or_else(|| body.chars().take(1000).collect());
        let message = message.replace(key, "[redacted]");
        bail!("{} {status}: {message}", provider.name());
    }
    let mut events = response.bytes_stream().eventsource();
    let mut reply = Reply::new(agent);
    let mut stream = provider.decoder();
    while let Some(event) = tokio::time::timeout(Duration::from_secs(300), events.next())
        .await
        .context("Provider stopped streaming")?
    {
        let event = event?;
        if event.data == "[DONE]" {
            break;
        }
        let value: Value = serde_json::from_str(&event.data).context("Invalid provider event")?;
        let done = stream.event(&value, &mut reply).map_err(|error| {
            anyhow::anyhow!(
                "{}: {}",
                provider.name(),
                format!("{error:#}").replace(key, "[redacted]")
            )
        })?;
        if done {
            return Ok(reply);
        }
    }
    bail!("{} stream ended before completion", provider.name())
}
