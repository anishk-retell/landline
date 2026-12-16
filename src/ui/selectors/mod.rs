mod roles;
mod view;

pub(super) use view::draw;

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use zeroize::Zeroizing;

use super::{App, Overlay, signin::Login};
use crate::group::{suggested_name, validate_name};
use crate::providers::{Auth, Effort, Models, ProviderId};
use crate::roles::Profile;
use roles::{Page, RolePicker};

pub(super) struct ModelChoice {
    provider: ProviderId,
    // None opens the custom ID field. An empty ID delegates to the CLI.
    model: Option<String>,
}

impl ModelChoice {
    fn cli_default(&self) -> bool {
        self.model.as_deref() == Some("")
    }
}

#[derive(Clone)]
pub(super) struct ModelDraft {
    provider: ProviderId,
    auth: Auth,
    model: String,
    selected: usize,
}

impl ModelDraft {
    fn effort(&self) -> Effort {
        self.provider.backend().efforts(&self.model)[self.selected]
    }

    fn apply(&self, app: &mut App, profile: Option<&Profile>) -> Result<()> {
        if let Some(group) = app.controller.group() {
            app.overlay = Some(Overlay::Selector(Selector::Name {
                draft: self.clone(),
                profile: profile.cloned(),
                value: String::new(),
                suggestion: suggested_name(group.roster()),
            }));
            return Ok(());
        }
        app.controller.select_model(
            self.provider,
            self.auth,
            &self.model,
            self.effort(),
            profile,
        )?;
        app.show_selection();
        Ok(())
    }
}

pub(super) enum Selector {
    Providers {
        choices: Vec<(ProviderId, Auth)>,
        selected: usize,
    },
    ApiKey {
        provider: ProviderId,
        value: Zeroizing<String>,
    },
    Models {
        choices: Vec<ModelChoice>,
        selected: usize,
    },
    Custom {
        provider: ProviderId,
        value: String,
    },
    Effort(ModelDraft),
    Roles(RolePicker),
    Name {
        draft: ModelDraft,
        profile: Option<Profile>,
        value: String,
        suggestion: String,
    },
}

fn model_label(model: &str) -> &str {
    if model.is_empty() {
        "CLI default"
    } else {
        model
    }
}

impl App {
    pub(super) fn choose_model(&mut self) {
        let current = self.controller.selection();
        self.overlay = Some(Overlay::Selector(Selector::models(
            self.controller.models(),
            current.provider,
            Some(&current.model),
        )));
    }

    pub(super) fn show_selection(&mut self) {
        let current = self.controller.selection();
        self.status = format!(
            "{}  /  {} effort · {}",
            self.controller.display_name(),
            current.effort.name(),
            current.auth.label()
        );
    }
}

impl Selector {
    pub fn providers(provider: ProviderId, auth: Auth) -> Self {
        let choices: Vec<_> = ProviderId::all()
            .flat_map(|id| Auth::ALL.map(|auth| (id, auth)))
            .collect();
        let selected = choices
            .iter()
            .position(|pair| *pair == (provider, auth))
            .unwrap_or(0);
        Self::Providers { choices, selected }
    }

    pub fn api_key(provider: ProviderId) -> Self {
        Self::ApiKey {
            provider,
            value: Zeroizing::new(String::new()),
        }
    }

    pub fn models(
        models: &Models,
        selected_provider: ProviderId,
        selected_model: Option<&str>,
    ) -> Self {
        let mut choices = Vec::new();
        for provider in ProviderId::all() {
            let mut ids = provider.backend().models().to_vec();
            ids.push("");
            let configured = models.get(provider).model.as_str();
            if !ids.contains(&configured) {
                ids.push(configured);
            }
            choices.extend(ids.into_iter().map(|model| ModelChoice {
                provider,
                model: Some(model.to_owned()),
            }));
            choices.push(ModelChoice {
                provider,
                model: None,
            });
        }
        let selected = choices
            .iter()
            .position(|choice| {
                choice.provider == selected_provider && choice.model.as_deref() == selected_model
            })
            .or_else(|| {
                choices.iter().position(|choice| {
                    choice.provider == selected_provider && choice.model.is_none()
                })
            })
            .unwrap_or(0);
        Self::Models { choices, selected }
    }

    fn efforts(models: &Models, provider: ProviderId, auth: Auth, model: &str) -> Self {
        let selected = if model == models.get(provider).model {
            provider
                .backend()
                .efforts(model)
                .iter()
                .position(|effort| *effort == models.get(provider).effort)
                .unwrap_or(0)
        } else {
            0
        };
        Self::Effort(ModelDraft {
            provider,
            auth,
            model: model.to_owned(),
            selected,
        })
    }

    pub fn paste(&mut self, text: String) {
        let text = Zeroizing::new(text);
        match self {
            Self::ApiKey { value, .. } => value.push_str(text.trim()),
            Self::Custom { value, .. } | Self::Name { value, .. } => value.push_str(text.trim()),
            Self::Roles(picker) => picker.paste(&text),
            _ => {}
        }
    }

    // The API-key field is deliberately separate from the message editor, its
    // history and the command palette. No key is accepted as a slash argument.
    pub fn key(mut self, app: &mut App, key: KeyEvent) -> Result<()> {
        use KeyCode::*;
        let models = app.controller.models();
        let accounts = app.controller.accounts();
        if key.code == Esc {
            app.overlay = match self {
                Self::Effort(ModelDraft {
                    provider, model, ..
                }) => Some(Overlay::Selector(Self::models(
                    models,
                    provider,
                    Some(&model),
                ))),
                Self::Custom { provider, .. } => {
                    Some(Overlay::Selector(Self::models(models, provider, None)))
                }
                Self::ApiKey { provider, .. } => {
                    Some(Overlay::Selector(Self::providers(provider, Auth::ApiKey)))
                }
                Self::Roles(picker) => picker.back().map(Overlay::Selector),
                Self::Name { draft, profile, .. } => {
                    let mut picker = RolePicker::new(app)?;
                    if picker.profiles.is_empty() {
                        Some(Overlay::Selector(Self::Effort(draft)))
                    } else {
                        picker.selected = profile
                            .and_then(|old| picker.profiles.iter().position(|p| p.id() == old.id()))
                            .map_or(0, |i| i + 1);
                        picker.page = Page::Choose(draft);
                        Some(Overlay::Selector(Self::Roles(picker)))
                    }
                }
                _ => None,
            };
            return Ok(());
        }
        match &mut self {
            Self::Providers { choices, selected } => {
                select_index(selected, choices.len(), key.code);
                let (provider, auth) = choices[*selected];
                if key.code == Enter {
                    if auth == Auth::Subscription {
                        app.subscription(provider, false);
                        return Ok(());
                    }
                    self = Self::api_key(provider);
                } else if matches!(key.code, Char('l' | 'L')) && auth == Auth::Subscription {
                    app.subscription(provider, true);
                    return Ok(());
                }
            }
            Self::ApiKey { provider, value } => {
                if key.code == Enter {
                    if value.is_empty() && !accounts.connected(*provider, Auth::ApiKey) {
                        app.status = "Enter an API key or press Esc to go back".into();
                    } else if value.chars().any(char::is_whitespace) {
                        app.status = "Use a single key without whitespace".into();
                    } else {
                        let key = (!value.is_empty()).then(|| std::mem::take(value));
                        app.login = Some(Login::ApiKey {
                            provider: *provider,
                            key,
                        });
                        return Ok(());
                    }
                } else {
                    edit(value, key);
                }
            }
            Self::Models { choices, selected } => {
                select_index(selected, choices.len(), key.code);
                if key.code == Enter {
                    let choice = &choices[*selected];
                    let provider = choice.provider;
                    match accounts.model_auth(provider, choice.cli_default()) {
                        Ok(auth) => {
                            self = match &choice.model {
                                Some(model) => Self::efforts(models, provider, auth, model),
                                None => Self::Custom {
                                    provider,
                                    value: String::new(),
                                },
                            }
                        }
                        Err(error) => app.status = error.to_string(),
                    }
                }
            }
            Self::Custom { provider, value } => {
                if key.code == Enter {
                    match provider.validate_model_id(value) {
                        Ok(()) => {
                            self = Self::efforts(
                                models,
                                *provider,
                                accounts.model_auth(*provider, false)?,
                                value,
                            )
                        }
                        Err(error) => app.status = error.to_string(),
                    }
                } else {
                    edit(value, key);
                }
            }
            Self::Effort(draft) => {
                let ModelDraft {
                    provider,
                    auth,
                    model,
                    selected,
                } = draft;
                let efforts = provider.backend().efforts(model);
                select_index(selected, efforts.len(), key.code);
                if matches!(key.code, Left | Right) && accounts.can_change_auth(*provider, model) {
                    *auth = if *auth == Auth::ApiKey {
                        Auth::Subscription
                    } else {
                        Auth::ApiKey
                    };
                }
                if key.code == Enter {
                    let mut picker = RolePicker::new(app)?;
                    if picker.profiles.is_empty() && app.controller.profile().is_none() {
                        draft.apply(app, None)?;
                    } else {
                        picker.page = Page::Choose(draft.clone());
                        app.overlay = Some(Overlay::Selector(Self::Roles(picker)));
                    }
                    return Ok(());
                }
            }
            Self::Roles(picker) => match picker.key(app, key) {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(error) => app.status = error.to_string(),
            },
            Self::Name {
                draft,
                profile,
                value,
                suggestion,
            } => {
                if key.code == Enter {
                    let entered = value.trim();
                    let name = if entered.is_empty() {
                        suggestion.as_str()
                    } else {
                        entered.strip_prefix('@').unwrap_or(entered)
                    };
                    let added = validate_name(name, app.controller.group().unwrap().roster())
                        .and_then(|()| {
                            app.controller.add_participant(
                                name.to_owned(),
                                draft.provider,
                                draft.auth,
                                &draft.model,
                                draft.effort(),
                                profile.clone(),
                            )
                        });
                    match added {
                        Ok(()) => {
                            app.status = if app.viewport.width < 60 {
                                format!("@{name} joined")
                            } else {
                                format!("@{name} joined   ·   Type @ to request a reply")
                            };
                            return Ok(());
                        }
                        Err(error) => app.status = format!("{error:#}"),
                    }
                } else {
                    edit(value, key);
                }
            }
        }
        app.overlay = Some(Overlay::Selector(self));
        Ok(())
    }
}

fn edit(value: &mut String, key: KeyEvent) {
    match key.code {
        KeyCode::Backspace => {
            value.pop();
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => value.clear(),
        KeyCode::Char(ch)
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            value.push(ch)
        }
        _ => {}
    }
}

fn select_index(index: &mut usize, count: usize, code: KeyCode) {
    match code {
        KeyCode::Up | KeyCode::BackTab => *index = (*index + count - 1) % count,
        KeyCode::Down | KeyCode::Tab => *index = (*index + 1) % count,
        KeyCode::Home => *index = 0,
        KeyCode::End => *index = count - 1,
        _ => {}
    }
}
