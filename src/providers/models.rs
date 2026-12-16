use std::collections::HashMap;

use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use serde::Deserialize;

use super::{Accounts, Auth, ProviderId, auth::Secret};
use crate::config::{Args, Config};

#[derive(Clone, Copy, Debug, serde::Serialize, Deserialize, ValueEnum, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[value(rename_all = "lower")]
pub enum Effort {
    Default,
    None,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl Effort {
    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::None => "none",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }
}

#[derive(Clone)]
pub struct Settings {
    pub model: String,
    pub effort: Effort,
}

impl Settings {
    pub fn new(model: &str, effort: Effort) -> Self {
        Self {
            model: model.trim().to_owned(),
            effort,
        }
    }

    fn restore_model(&mut self, provider: ProviderId, model: String, require_id: bool) {
        // An empty model requests the subscription CLI's default. Stale or
        // incompatible saved choices must not prevent a new session starting.
        let usable = if model.is_empty() {
            !require_id
        } else {
            provider.validate_model_id(&model).is_ok()
        };
        if !usable {
            return;
        }
        if !provider.backend().efforts(&model).contains(&self.effort) {
            self.effort = Effort::Default;
        }
        self.model = model;
    }

    fn validate(&self, provider: ProviderId) -> Result<()> {
        if !self.model.is_empty() {
            provider.validate_model_id(&self.model)?;
        }
        let levels = provider.backend().efforts(&self.model);
        ensure!(
            levels.contains(&self.effort),
            "Choose an effort for {} from {}",
            if self.model.is_empty() {
                "the CLI default"
            } else {
                &self.model
            },
            levels
                .iter()
                .map(|level| level.name())
                .collect::<Vec<_>>()
                .join(", ")
        );
        Ok(())
    }
}

impl ProviderId {
    pub fn validate_model_id(self, model: &str) -> Result<()> {
        ensure!(
            !model.is_empty()
                && !model.starts_with('-')
                && !model.contains(char::is_whitespace)
                && !model.contains(char::is_control),
            "Enter a model ID without spaces"
        );
        ensure!(
            Self::for_model(model).is_none_or(|owner| owner == self),
            "Enter a {} model ID or choose the other provider's row in /model",
            self.name()
        );
        Ok(())
    }
}

// Each turn and summary keeps its own selection. It contains only the
// credential needed by this provider and is never serialized.
#[derive(Clone)]
pub struct Selection {
    pub provider: ProviderId,
    pub auth: Auth,
    pub model: String,
    pub effort: Effort,
    pub(super) key: Option<Secret>,
}

impl Selection {
    fn new(
        provider: ProviderId,
        auth: Auth,
        settings: &Settings,
        accounts: &Accounts,
    ) -> Result<Self> {
        ensure!(
            auth == Auth::Subscription || !settings.model.is_empty(),
            "API requests need a model"
        );
        let key = if auth == Auth::ApiKey {
            accounts.key(provider)
        } else {
            None
        };
        Ok(Self {
            provider,
            auth,
            model: settings.model.clone(),
            effort: settings.effort,
            key,
        })
    }

    pub fn refresh_key(&mut self, accounts: &Accounts) {
        if self.auth == Auth::ApiKey {
            self.key = accounts.key(self.provider);
        }
    }
}

// New sessions start with the last model for each provider. Reasoning effort
// still comes from config and can be changed independently for this run.
pub struct Models(HashMap<ProviderId, Settings>);

impl Models {
    pub fn new(
        config: &Config,
        args: &Args,
        accounts: &mut Accounts,
        mut last_models: HashMap<ProviderId, String>,
    ) -> Result<(Self, Selection)> {
        let provider = args.provider.unwrap_or(config.provider);
        let auth = accounts.initial_auth(provider, args.auth.unwrap_or(config.auth));
        let mut defaults = HashMap::new();
        for id in ProviderId::all() {
            let mut settings = id.backend().defaults(config);
            if id == provider
                && let Some(model) = &args.model
            {
                settings.model = model.trim().to_owned();
            } else if let Some(model) = last_models.remove(&id) {
                settings.restore_model(id, model, id == provider && auth == Auth::ApiKey);
            }
            settings.validate(id)?;
            defaults.insert(id, settings);
        }
        let selection = Selection::new(provider, auth, &defaults[&provider], accounts)?;
        accounts.prefer(provider, auth);
        Ok((Self(defaults), selection))
    }

    pub fn get(&self, provider: ProviderId) -> &Settings {
        &self.0[&provider]
    }

    pub fn prepare_named(
        &self,
        accounts: &Accounts,
        current: ProviderId,
        provider: Option<ProviderId>,
        model: &str,
        effort: Effort,
    ) -> Result<Selection> {
        let provider = provider
            .or_else(|| ProviderId::for_model(model))
            .or_else(|| ProviderId::all().find(|&id| self.get(id).model == model))
            .unwrap_or(current);
        let auth = accounts.model_auth(provider, false)?;
        let model = match (model, auth) {
            ("default", Auth::Subscription) => "",
            ("default", Auth::ApiKey) => provider
                .backend()
                .models()
                .first()
                .copied()
                .context("Specify a model ID for this provider")?,
            _ => model,
        };
        Self::prepare(accounts, provider, auth, model, effort)
    }

    pub fn prepare(
        accounts: &Accounts,
        provider: ProviderId,
        auth: Auth,
        model: &str,
        effort: Effort,
    ) -> Result<Selection> {
        ensure!(
            accounts.connected(provider, auth),
            "Connect {} with /provider",
            provider.name()
        );
        Self::restore(accounts, provider, auth, model, effort)
    }

    // Restoring a roster does not require credentials. Account checks can still
    // be running, and a missing connection can be fixed in the group with /provider.
    pub fn restore(
        accounts: &Accounts,
        provider: ProviderId,
        auth: Auth,
        model: &str,
        effort: Effort,
    ) -> Result<Selection> {
        let settings = Settings::new(model, effort);
        settings.validate(provider)?;
        Selection::new(provider, auth, &settings, accounts)
    }

    pub fn remember(&mut self, accounts: &mut Accounts, selection: &Selection) {
        self.0.insert(
            selection.provider,
            Settings::new(&selection.model, selection.effort),
        );
        accounts.prefer(selection.provider, selection.auth);
    }
}
