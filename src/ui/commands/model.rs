use anyhow::{Result, bail};
use clap::ValueEnum;

use super::{App, Command, Dispatch, Overlay, Selector};
use crate::providers::Effort;

pub(super) const COMMAND: Command =
    Command::new("model", "Choose a model, reasoning effort and role", run)
        .arguments("[model-id] [effort]");

fn run(app: &mut App, args: &[&str]) -> Result<Dispatch> {
    match args {
        [] => {
            let current = app.controller.selection();
            app.overlay = Some(Overlay::Selector(Selector::models(
                app.controller.models(),
                current.provider,
                Some(&current.model),
            )));
        }
        [model] | [model, _] => {
            let effort = match args.get(1) {
                Some(value) => Effort::from_str(value, true).map_err(|_| {
                    anyhow::anyhow!("Unknown effort. Use /model to see available levels.")
                })?,
                None => Effort::Default,
            };
            app.controller.select_named_model(model, effort)?;
            app.show_selection();
        }
        _ => bail!(COMMAND.usage()),
    }
    Ok(Dispatch::Handled)
}
