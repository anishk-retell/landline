use anyhow::{Result, bail, ensure};
use clap::ValueEnum;

use super::{App, Command, Dispatch, Overlay, Selector};
use crate::providers::{Auth, ProviderId};

pub(super) const COMMAND: Command = Command::new("provider", "Connect a provider", run)
    .arguments("[provider] [subscription|api-key]");

fn run(app: &mut App, args: &[&str]) -> Result<Dispatch> {
    ensure!(
        !app.controller.active(),
        "Wait for active work to finish before signing in"
    );
    let current = app.controller.selection();
    let provider = match args.first() {
        Some(name) => ProviderId::from_str(name, true).map_err(|_| {
            anyhow::anyhow!("Unknown provider. Use /provider to see available providers.")
        })?,
        None => current.provider,
    };
    match args {
        [] | [_] => {
            app.overlay = Some(Overlay::Selector(Selector::providers(
                provider,
                current.auth,
            )))
        }
        [_, method] => match Auth::from_str(method, true) {
            Ok(Auth::Subscription) => app.subscription(provider, false),
            Ok(Auth::ApiKey) => app.overlay = Some(Overlay::Selector(Selector::api_key(provider))),
            Err(_) => bail!(COMMAND.usage()),
        },
        _ => bail!("{}. Enter keys only in the masked field.", COMMAND.usage()),
    }
    Ok(Dispatch::Handled)
}
