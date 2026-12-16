use anyhow::Result;

use super::{App, Command, Dispatch};

pub(super) const COMMAND: Command = Command::new(
    "add_participant",
    "Invite an agent · model, effort, role and name",
    run,
);

fn run(app: &mut App, _: &[&str]) -> Result<Dispatch> {
    app.choose_model();
    Ok(Dispatch::Handled)
}
