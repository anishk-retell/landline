use anyhow::{Result, bail};

use super::{App, Command, Dispatch, Overlay, Selector};

pub(super) const COMMAND: Command = Command::new("role", "View or create roles", run)
    .arguments("[create [name]]")
    .completions(&[("role create", "Create a role by name")]);

fn run(app: &mut App, args: &[&str]) -> Result<Dispatch> {
    let create = match args {
        [] => None,
        ["create", name @ ..] => Some(name.join(" ")),
        _ => bail!(COMMAND.usage()),
    };
    app.overlay = Some(Overlay::Selector(Selector::roles(app, create)?));
    Ok(Dispatch::Handled)
}
