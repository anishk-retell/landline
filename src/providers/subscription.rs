use std::{
    env, fs::Permissions, os::unix::fs::PermissionsExt, path::Path, process::Stdio, sync::Mutex,
};

use anyhow::{Context, Result, bail, ensure};
use nix::{
    sys::signal::{Signal, killpg},
    unistd::Pid,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixListener,
    process::Command,
};

use super::{Reply, Selection, auth, mcp};
use crate::{
    agent::{Agent, Environment, Turn},
    config::Config,
    prompts,
    session::Snapshot,
};

pub struct Bridge {
    pub(super) exe: std::path::PathBuf,
    pub(super) args: Value,
}

pub trait Subscription {
    fn configure(&self, cmd: &mut Command, selection: &Selection, bridge: Option<&Bridge>);
    fn cli_event(&self, output: &mut Output<'_>, event: &Value) -> Result<()>;
    fn sign_in_hint(&self) -> &'static str;
}

fn command(config: &Config, selection: &Selection, socket: &Path, tools: bool) -> Result<Command> {
    let mut cmd = auth::cli(config, selection.provider);
    let bridge = if tools {
        Some(Bridge {
            exe: env::current_exe()?,
            args: json!([mcp::BRIDGE_FLAG, socket]),
        })
    } else {
        None
    };
    selection
        .provider
        .backend()
        .configure(&mut cmd, selection, bridge.as_ref());
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    Ok(cmd)
}

struct ProcessGroup(Pid);

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        let _ = killpg(self.0, Signal::SIGKILL);
    }
}

pub async fn ask(
    env: &Environment,
    selection: &Selection,
    system: &str,
    snapshot: &Snapshot,
    agent: Option<&Agent>,
) -> Result<Turn> {
    let dir = tempfile::Builder::new()
        .prefix("ll-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let path = dir.path().join("tools.sock");
    let listener = UnixListener::bind(&path)?;
    let provider = selection.provider.backend();
    let mut command = command(&env.config, selection, &path, agent.is_some())?;
    let program = command
        .as_std()
        .get_program()
        .to_string_lossy()
        .into_owned();
    let hint = provider.sign_in_hint();
    // Use stdin for the full transcript. It may exceed the OS argument limit.
    let input = prompts::subscription(system, snapshot, agent.is_some());
    let mut child = crate::process::spawn(command.current_dir(dir.path()))
        .with_context(|| format!("Could not start {program}. {hint}"))?;
    let _group = ProcessGroup(Pid::from_raw(
        child.id().context("CLI already exited")? as i32
    ));
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let send = async move {
        let result = stdin.write_all(input.as_bytes()).await;
        drop(stdin);
        result
    };
    let errors = async {
        let mut buffer = Vec::new();
        stderr.read_to_end(&mut buffer).await?;
        Ok::<_, std::io::Error>(String::from_utf8_lossy(&buffer).trim().to_owned())
    };
    // stdout carries assistant text while the MCP socket carries tool calls.
    // Drain the current segment at each call, before the tool starts running.
    let stream = Mutex::new(Output {
        reply: Reply::new(agent),
        ..Output::default()
    });
    let pending_text = || stream.lock().unwrap().take_pending();
    let read = async {
        let mut lines = BufReader::new(stdout).lines();
        while let Some(line) = lines.next_line().await? {
            let mut output = stream.lock().unwrap();
            match serde_json::from_str::<Value>(&line) {
                Ok(value) => provider.cli_event(&mut output, &value)?,
                Err(_) if !line.trim().is_empty() => output.error = Some(line),
                _ => {}
            }
        }
        Ok::<_, anyhow::Error>(())
    };
    // A failed journal append must stop the CLI, even if it is still
    // producing output or waiting for a tool.
    let wait = async { Ok::<_, anyhow::Error>(tokio::join!(send, errors, child.wait())) };
    let ((), (sent, errors, status)) = tokio::select! {
        // If both channels are ready, collect the preceding text first.
        biased;
        result = async { tokio::try_join!(read, wait) } => result?,
        // A silent turn ends the ephemeral CLI here. Returning drops the process
        // group before the CLI can request a follow-up completion.
        result = mcp::serve(&listener, agent, pending_text) => {
            return result.context("Landline tool connection failed");
        }
    };
    let status = status?;
    let output = stream.into_inner().unwrap();
    let errors = errors?;
    let no_answer = !output.recorded && output.reply.text.is_empty();
    if !status.success() || output.failed || no_answer {
        let detail = output
            .error
            .as_deref()
            .or_else(|| (!errors.is_empty()).then_some(errors.as_str()))
            .unwrap_or("No response received");
        bail!("{program} ({status}): {detail}\n{hint}");
    }
    sent.context("Could not send the transcript to the CLI")?;
    ensure!(output.done, "{program} exited without completing the turn");
    if output.recorded && output.reply.text.trim().is_empty() {
        return Ok(Turn::Recorded);
    }
    Ok(Turn::Answer(output.reply.text))
}

#[derive(Default)]
pub struct Output<'a> {
    pub(super) reply: Reply<'a>,
    pub(super) recorded: bool,
    pub(super) error: Option<String>,
    pub(super) failed: bool,
    pub(super) done: bool,
}

impl Output<'_> {
    // A CLI may stay alive after a complete message. Publish it now so a
    // peer can respond and later messages cannot overtake it during teardown.
    // Normal chats and summary requests still return their final answer.
    pub(super) fn complete_message(&mut self) -> Result<()> {
        if let Some(agent) = self.reply.recipient
            && agent.participant.is_some()
            && !self.reply.text.trim().is_empty()
        {
            agent.record_text(self.take_pending())?;
        }
        Ok(())
    }

    fn take_pending(&mut self) -> String {
        let text = std::mem::take(&mut self.reply.text);
        self.recorded |= !text.trim().is_empty();
        text
    }
}
