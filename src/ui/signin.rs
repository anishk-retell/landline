use std::io;

use anyhow::{Context, Result, bail, ensure};
use crossterm::{
    cursor::{Hide, Show},
    event::{
        DisableBracketedPaste, EnableBracketedPaste, Event, EventStream, KeyCode, KeyEventKind,
        KeyModifiers,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use futures_util::StreamExt;
use ratatui::DefaultTerminal;
use zeroize::Zeroizing;

use super::{App, view};
use crate::{
    config::Config,
    providers::{self, Auth, ProviderId, VerifiedKey},
};

pub(super) enum Login {
    Subscription {
        provider: ProviderId,
        force: bool,
    },
    ApiKey {
        provider: ProviderId,
        key: Option<Zeroizing<String>>,
    },
}

impl App {
    pub(super) fn subscription(&mut self, provider: ProviderId, force: bool) {
        self.login = Some(Login::Subscription { provider, force });
    }

    pub(super) async fn sign_in(
        &mut self,
        terminal: &mut DefaultTerminal,
        events: &mut EventStream,
        login: Login,
    ) -> Result<()> {
        self.status = match login {
            Login::Subscription { .. } => "Checking sign-in…",
            Login::ApiKey { .. } => "Checking API key…  Esc cancels",
        }
        .into();
        terminal.draw(|frame| view::draw(frame, self))?;
        let (provider, auth) = match login {
            Login::Subscription { provider, force } => {
                let config = &self.controller.env().config;
                if force || !providers::signed_in(config, provider).await? {
                    interactive_login(terminal, config, provider).await?;
                    ensure!(
                        providers::signed_in(config, provider).await?,
                        "The CLI did not report an active subscription login"
                    );
                }
                self.controller.connect_subscription(provider);
                (provider, Auth::Subscription)
            }
            Login::ApiKey { provider, key } => {
                let Some(key) = self.check_key(terminal, events, provider, key).await? else {
                    self.status = "Sign-in cancelled".into();
                    return Ok(());
                };
                self.controller.connect_key(key);
                (provider, Auth::ApiKey)
            }
        };
        let next = if self.controller.group().is_some() {
            "/add_participant to invite an agent"
        } else {
            "/model to choose a model"
        };
        self.status = format!("Connected {} · {}    {next}", provider.name(), auth.label());
        Ok(())
    }

    // Keep input out of the chat editor while verifying credentials.
    async fn check_key(
        &mut self,
        terminal: &mut DefaultTerminal,
        events: &mut EventStream,
        provider: ProviderId,
        key: Option<Zeroizing<String>>,
    ) -> Result<Option<VerifiedKey>> {
        let check = self.controller.verify_key(provider, key);
        tokio::pin!(check);
        loop {
            let event = tokio::select! {
                result = &mut check => return result.map(Some),
                event = events.next() => event.context("Terminal closed")??,
            };
            match event {
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                    if key.code == KeyCode::Esc || ctrl && key.code == KeyCode::Char('c') {
                        return Ok(None);
                    }
                }
                Event::Resize(..) => {
                    terminal.draw(|frame| view::draw(frame, self))?;
                }
                _ => {}
            }
        }
    }
}

// Do not poll the TUI's EventStream while the provider owns the terminal. This
// lets the official login flow prompt for codes without putting them in chat.
async fn interactive_login(
    terminal: &mut DefaultTerminal,
    config: &Config,
    provider: ProviderId,
) -> Result<()> {
    disable_raw_mode()?;
    execute!(
        io::stdout(),
        DisableBracketedPaste,
        Show,
        LeaveAlternateScreen
    )?;
    let result = async {
        let mut login = crate::process::spawn(&mut providers::login_command(config, provider))
            .context("Unable to launch sign-in")?;
        tokio::select! {
            status = login.wait() => {
                let status = status.context("Waiting for sign-in")?;
                ensure!(status.success(), "{} sign-in ended with {status}", provider.name());
                Ok(())
            }
            _ = tokio::signal::ctrl_c() => bail!("Sign-in cancelled"),
        }
    }
    .await;
    enable_raw_mode()?;
    execute!(
        io::stdout(),
        EnterAlternateScreen,
        Hide,
        EnableBracketedPaste
    )?;
    terminal.clear()?;
    result
}
