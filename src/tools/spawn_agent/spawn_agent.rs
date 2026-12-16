use anyhow::{Result, ensure};
use futures_util::future::join_all;
use serde_json::Value;

use crate::{
    agent::{Agent, Turn},
    session::Message,
};

pub async fn run(agent: &Agent, args: &Value) -> Result<String> {
    let tasks: Vec<String> = serde_json::from_value(args["tasks"].clone())?;
    let max = agent.env.config.max_subagents;
    ensure!(
        (1..=max).contains(&tasks.len()),
        "Supply 1 to {max} tasks per call"
    );
    ensure!(
        tasks.iter().all(|s| !s.trim().is_empty()),
        "Empty subagent task"
    );
    let workers = tasks
        .into_iter()
        .enumerate()
        .map(|(index, text)| async move {
            let id = index + 1;
            let worker = agent.worker(id);
            worker.activity(&text);
            let result = async {
                worker.record(Message::User(text))?;
                worker.run().await
            }
            .await;
            worker.activity(if result.is_ok() { "finished" } else { "failed" });
            match result {
                Ok(Turn::Answer(answer)) => Some(format!("Worker {id}\n{answer}")),
                Ok(Turn::Declined) => None,
                Err(e) => Some(format!("Worker {id} failed: {e:#}")),
            }
        });
    Ok(join_all(workers)
        .await
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n\n"))
}
