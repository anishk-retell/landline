use anyhow::{Result, bail};

use super::{App, Command, Dispatch};
use crate::controller::{Compaction, CompactionMode};

pub(super) const COMMAND: Command =
    Command::new("compact", "Summarize now · sync (default) or async", run)
        .arguments("[sync|async]")
        .completions(&[
            ("compact sync", "Wait for the summary before the next turn"),
            ("compact async", "Keep chatting while the summary runs"),
        ]);

fn run(app: &mut App, args: &[&str]) -> Result<Dispatch> {
    let mode = match args {
        [] | ["sync"] => CompactionMode::Sync,
        ["async"] => CompactionMode::Async,
        _ => bail!(COMMAND.usage()),
    };
    match app.controller.compact(mode)? {
        Compaction::Empty => app.status = "No new context to summarize".into(),
        Compaction::Started => {}
        Compaction::Running => app.status = "A summary is already running".into(),
    }
    Ok(Dispatch::Handled)
}
