use anyhow::{Result, ensure};

use super::{App, Command, Dispatch};

pub(super) const COMMAND: Command =
    Command::new("rename", "Rename the current session", run).arguments("<name>");

fn run(app: &mut App, args: &[&str]) -> Result<Dispatch> {
    ensure!(!args.is_empty(), COMMAND.usage());
    let name = args.join(" ");
    app.controller.rename_session(&name)?;
    app.status = format!("Renamed session to {name}");
    Ok(Dispatch::Handled)
}
