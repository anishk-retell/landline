use anyhow::{Context, Result, ensure};
use serde_json::Value;
use tokio::{
    fs::File,
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
};

use crate::{agent::Agent, tools};

pub async fn run(agent: &Agent, args: &Value) -> Result<String> {
    let path = tools::path(agent, args)?;
    let offset = args["offset"].as_u64().unwrap_or(1);
    let limit = args["limit"].as_u64().unwrap_or(u64::MAX);
    ensure!(offset > 0 && limit > 0, "offset and limit must be positive");
    let file = File::open(&path)
        .await
        .with_context(|| format!("Reading {}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut line = 1;
    while line < offset {
        let data = reader.fill_buf().await?;
        if data.is_empty() {
            return Ok(String::new());
        }
        let mut consumed = data.len();
        for (i, byte) in data.iter().enumerate() {
            if *byte == b'\n' {
                line += 1;
                if line == offset {
                    consumed = i + 1;
                    break;
                }
            }
        }
        reader.consume(consumed);
    }
    let max = agent.env.config.tool_output_bytes;
    let mut bounded = reader.take(max as u64 + 1);
    let mut bytes = Vec::new();
    for _ in 0..limit {
        if bounded.read_until(b'\n', &mut bytes).await? == 0 {
            break;
        }
    }
    let truncated = bytes.len() > max;
    if truncated {
        bytes.truncate(max);
        if let Some(last) = bytes.iter().rposition(|b| *b == b'\n') {
            bytes.truncate(last + 1);
        }
    }
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if truncated {
        let lines = text.lines().count();
        if text.ends_with('\n') {
            text.push_str(&format!(
                "[Output limited. Continue at line {}.]",
                offset + lines as u64
            ));
        } else {
            text.push_str("\n[Line truncated. Use submit_command to extract a byte range.]");
        }
    }
    Ok(text)
}
