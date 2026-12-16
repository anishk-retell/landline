use std::process::Stdio;

use anyhow::{Context, Result, bail};
use tokio::process::{Child, Command};

/// Own one OS sleep assertion for the whole TUI, including parallel workers.
/// The OS releases it on process exit even if the terminal is closed abruptly.
#[derive(Default)]
pub struct Awake {
    helper: Option<Child>,
    requested: bool,
}

impl Awake {
    pub fn update(&mut self, active: bool) -> Result<()> {
        if !active {
            self.requested = false;
            self.helper = None;
        } else if !self.requested {
            self.requested = true;
            let mut command = if cfg!(target_os = "macos") {
                let mut cmd = Command::new("/usr/bin/caffeinate");
                cmd.args(["-i", "-w"]).arg(std::process::id().to_string());
                cmd
            } else {
                // cat exits on EOF when the TUI drops the input pipe.
                let mut cmd = Command::new("systemd-inhibit");
                cmd.args([
                    "--what=idle:sleep",
                    "--mode=block",
                    "--who=Landline",
                    "--why=Agent is working",
                    "cat",
                ]);
                cmd
            };
            self.helper = Some(
                command
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .spawn()
                    .context("Starting the sleep inhibitor")?,
            );
        } else if let Some(helper) = &mut self.helper
            && let Some(status) = helper.try_wait()?
        {
            self.helper = None;
            bail!("Sleep inhibitor stopped ({status})");
        }
        Ok(())
    }

    pub fn active(&self) -> bool {
        self.helper.is_some()
    }
}
