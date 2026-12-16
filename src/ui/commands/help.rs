use anyhow::Result;

use super::{App, Command, Dispatch, Overlay};

pub(super) const COMMAND: Command = Command::new("help", "Show keyboard shortcuts", run);

fn run(app: &mut App, _: &[&str]) -> Result<Dispatch> {
    app.overlay = Some(Overlay::Help(0));
    Ok(Dispatch::Handled)
}
