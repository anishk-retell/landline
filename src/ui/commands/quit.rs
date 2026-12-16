use anyhow::Result;

use super::{App, Command, Dispatch};

pub(super) const COMMAND: Command =
    Command::new("quit", "Close Landline and keep the session", run).aliases(&["exit"]);

fn run(_: &mut App, _: &[&str]) -> Result<Dispatch> {
    Ok(Dispatch::Quit)
}
