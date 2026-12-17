pub mod shell_command;
pub mod start_shell;

use std::{collections::BTreeMap, path::Path, process::Stdio, sync::Mutex, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use nix::{
    sys::signal::{Signal, killpg},
    unistd::Pid,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    time::timeout,
};
use uuid::Uuid;

#[derive(Default)]
pub struct Shells(Mutex<BTreeMap<String, Option<Shell>>>);

impl Shells {
    pub fn busy(&self) -> bool {
        self.0.lock().unwrap().values().any(Option::is_none)
    }

    pub fn activity(&self) -> Vec<(String, bool)> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .map(|(id, shell)| (id.clone(), shell.is_none()))
            .collect()
    }
}

// A command owns the process while running. Keep just its ID in the list
// until it returns, removing the reservation on error or cancellation.
struct Reservation<'a> {
    shells: &'a Shells,
    id: &'a str,
    returned: Option<Shell>,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        let mut shells = self.shells.0.lock().unwrap();
        if let Some(shell) = self.returned.take() {
            shells.insert(self.id.to_owned(), Some(shell));
        } else {
            shells.remove(self.id);
        }
    }
}

struct Output {
    code: i32,
    text: String,
}

struct Shell {
    child: Child,
    group: Pid,
}

impl Drop for Shell {
    fn drop(&mut self) {
        // Each shell owns a separate process group, including its foreground job.
        let _ = killpg(self.group, Signal::SIGKILL);
        let _ = self.child.start_kill();
    }
}

impl Shell {
    fn spawn(dir: &Path) -> Result<Self> {
        let mut command = Command::new("/bin/sh");
        command
            .current_dir(dir)
            .process_group(0)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let child = crate::process::spawn(&mut command)
            .with_context(|| format!("Starting a shell in {}", dir.display()))?;
        let group = Pid::from_raw(child.id().context("Shell exited during startup")? as i32);
        Ok(Self { child, group })
    }

    async fn execute(&mut self, command: &str, limit: usize, seconds: u64) -> Result<Output> {
        ensure!(!command.contains('\0'), "Commands cannot contain NUL bytes");
        timeout(Duration::from_secs(seconds), self.exchange(command, limit))
            .await
            .with_context(|| format!("Timed out after {seconds}s. The shell was terminated."))?
    }

    async fn exchange(&mut self, command: &str, limit: usize) -> Result<Output> {
        // eval runs in the persistent shell. Give the command its own stdin so a
        // reader cannot consume the framing command or the next request.
        let id = Uuid::new_v4();
        let marker = format!("\x1e{id}:");
        let quoted = command.replace('\'', "'\\''");
        let script = format!(
            "exec 2>&1\neval '{quoted}' </dev/null\ncommand printf '\\036%s:%s\\037' '{id}' \"$?\"\n"
        );
        self.child
            .stdin
            .as_mut()
            .context("Missing shell input")?
            .write_all(script.as_bytes())
            .await?;
        let pipe = self.child.stdout.as_mut().context("Missing shell output")?;
        let mut result = Vec::new();
        let mut pending = Vec::new();
        let mut buffer = [0u8; 8192];
        let mut truncated = false;
        loop {
            let n = pipe.read(&mut buffer).await?;
            if n == 0 {
                let status = self.child.wait().await?;
                result.extend(pending.into_iter().take(limit.saturating_sub(result.len())));
                bail!(
                    "Shell exited ({status}). Start another shell.\n{}",
                    String::from_utf8_lossy(&result)
                );
            }
            pending.extend_from_slice(&buffer[..n]);
            let delimiter = pending
                .windows(marker.len())
                .position(|s| s == marker.as_bytes());
            let count = delimiter.unwrap_or_else(|| pending.len().saturating_sub(marker.len() - 1));
            let keep = count.min(limit.saturating_sub(result.len()));
            result.extend_from_slice(&pending[..keep]);
            truncated |= keep < count;
            pending.drain(..count);
            if delimiter.is_some()
                && let Some(end) = pending.iter().position(|b| *b == 0x1f)
            {
                let code = std::str::from_utf8(&pending[marker.len()..end])?.parse::<i32>()?;
                let suffix = if truncated {
                    "\n[Output truncated]"
                } else {
                    ""
                };
                return Ok(Output {
                    code,
                    text: format!("{}{suffix}", String::from_utf8_lossy(&result)),
                });
            }
        }
    }
}

pub async fn capture(agent: &crate::agent::Agent, command: &str) -> Result<String> {
    let mut shell = Shell::spawn(&agent.env.cwd)?;
    let limit = agent.env.config.tool_output_bytes;
    let timeout = agent.env.config.command_timeout_seconds;
    let command = command.to_owned();
    // An inline skill can also be waiting on a shell when the response stops.
    let work = async move { shell.execute(&command, limit, timeout).await };
    let response = if agent.is_subagent() {
        work.await?
    } else {
        tokio::spawn(work).await??
    };
    ensure!(
        response.code == 0,
        "Skill command failed (exit {}): {}",
        response.code,
        response.text
    );
    Ok(response.text.trim_end().to_owned())
}
