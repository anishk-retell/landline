// Subscription CLIs start this executable as a stdio MCP client bridge.
// Dispatch stays in the TUI process so shell handles and session state survive
// across CLI invocations. The socket lives in a private, per-invocation folder.
use std::{io, net::Shutdown, os::unix::net::UnixStream, path::Path, thread};

use anyhow::{Result, bail};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixListener,
};
use uuid::Uuid;

use crate::{
    agent::{Agent, Turn},
    session::{Call, Message},
    tools,
};

pub const BRIDGE_FLAG: &str = "--internal-mcp-stdio";

pub fn bridge(path: &Path) -> Result<()> {
    let mut reader = UnixStream::connect(path)?;
    let mut writer = reader.try_clone()?;
    thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut writer);
        let _ = writer.shutdown(Shutdown::Write);
    });
    io::copy(&mut reader, &mut io::stdout().lock())?;
    Ok(())
}

pub async fn serve(
    listener: &UnixListener,
    agent: Option<&Agent>,
    pending_text: impl Fn() -> String,
) -> Result<Turn> {
    let Some(agent) = agent else {
        return std::future::pending().await;
    };
    loop {
        let (socket, _) = listener.accept().await?;
        let (reader, mut writer) = socket.into_split();
        let mut lines = BufReader::new(reader).lines();
        while let Some(line) = lines.next_line().await? {
            let request: Value = serde_json::from_str(&line)?;
            let Some(id) = request.get("id") else {
                continue;
            };
            let mut response = json!({"jsonrpc":"2.0","id":id});
            let params = &request["params"];
            match request["method"].as_str() {
                Some("initialize") => {
                    let version = params["protocolVersion"]
                        .as_str()
                        .filter(|v| {
                            matches!(
                                *v,
                                "2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25"
                            )
                        })
                        .unwrap_or("2025-11-25");
                    response["result"] = json!({
                        "protocolVersion":version,
                        "capabilities":{"tools":{}},
                        "serverInfo":{"name":"landline","version":env!("CARGO_PKG_VERSION")}
                    });
                }
                Some("ping") => response["result"] = json!({}),
                Some("tools/list") => {
                    let tools: Vec<_> = tools::definitions().iter().map(|tool| json!({
                        "name":tool.name, "description":tool.description, "inputSchema":tool.schema
                    })).collect();
                    response["result"] = json!({"tools":tools});
                }
                Some("tools/call") => {
                    let name = params["name"].as_str().unwrap_or_default();
                    let call = Call {
                        id: format!("call_{}", Uuid::new_v4().simple()),
                        name: name.to_owned(),
                        arguments: params
                            .get("arguments")
                            .cloned()
                            .unwrap_or_else(|| json!({})),
                    };
                    let steps = vec![tools::Step::Text(pending_text()), tools::Step::Call(call)];
                    let results = match tools::execute(agent, steps).await? {
                        tools::Outcome::Finished(turn) => return Ok(turn),
                        tools::Outcome::Results(results) => results,
                    };
                    let Some(Message::Tool { output, failed, .. }) =
                        results.first().map(AsRef::as_ref)
                    else {
                        bail!("Tool execution did not return a result")
                    };
                    response["result"] = json!({
                        "content":[{"type":"text","text":output}],"isError":failed
                    });
                }
                _ => response["error"] = json!({"code":-32601,"message":"Method not found"}),
            }
            let mut bytes = serde_json::to_vec(&response)?;
            bytes.push(b'\n');
            writer.write_all(&bytes).await?;
        }
    }
}
