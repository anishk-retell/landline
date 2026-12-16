use anyhow::Result;

use super::{App, Command, Dispatch, Overlay};

pub(super) const COMMAND: Command = Command::new("skills", "Search installed skills", run);

fn run(app: &mut App, _: &[&str]) -> Result<Dispatch> {
    app.overlay = Some(Overlay::skills());
    Ok(Dispatch::Handled)
}
