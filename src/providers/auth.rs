use std::{
    collections::HashMap,
    env,
    process::{Output, Stdio},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use reqwest::{Client, RequestBuilder};
use tokio::{process::Command, task::JoinSet};
use zeroize::Zeroizing;

use super::ProviderId;
use crate::config::{AuthSetting, Config};

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Auth {
    ApiKey,
    Subscription,
}

impl Auth {
    pub const ALL: [Self; 2] = [Self::Subscription, Self::ApiKey];

    pub fn label(self) -> &'static str {
        match self {
            Self::ApiKey => "API key",
            Self::Subscription => "subscription",
        }
    }
}

pub trait Authentication {
    fn key_var(&self) -> &'static str;
    fn key_check(&self, http: &Client, key: &str) -> RequestBuilder;
    fn cli_label(&self) -> &'static str;
    fn cli(&self, config: &Config) -> Command;
    fn status_args(&self) -> &'static [&'static str];
    fn login_args(&self) -> &'static [&'static str];
    fn signed_in(&self, output: &Output) -> Result<bool>;
}

// User-entered keys never enter the process environment, journal or config.
pub(super) type Secret = Arc<Zeroizing<String>>;

// Only the provider check can produce a credential suitable for installation.
// Reusing an existing key does not expose its bytes to the terminal.
pub struct VerifiedKey {
    provider: ProviderId,
    key: Secret,
}

pub struct Accounts {
    keys: HashMap<ProviderId, Secret>,
    subscriptions: HashMap<ProviderId, bool>,
    preferred: HashMap<ProviderId, Auth>,
    checks: JoinSet<(ProviderId, bool)>,
}

impl Accounts {
    pub fn new(config: &Config) -> Self {
        let mut keys = HashMap::new();
        let mut checks = JoinSet::new();
        for provider in ProviderId::all() {
            if let Ok(key) = env::var(provider.backend().key_var())
                && !key.trim().is_empty()
            {
                keys.insert(provider, Arc::new(Zeroizing::new(key)));
            }
            let cmd = status_command(config, provider);
            checks.spawn(async move {
                let connected = check_status(cmd, provider).await.unwrap_or(false);
                (provider, connected)
            });
        }
        Self {
            keys,
            subscriptions: HashMap::new(),
            preferred: HashMap::new(),
            checks,
        }
    }

    // Only mutate state after join_next returns so the event loop can cancel
    // this wait whenever a key or an agent update arrives.
    pub async fn next_check(&mut self) {
        match self.checks.join_next().await {
            Some(Ok((provider, connected))) => {
                // An explicit sign-in may already have completed.
                self.subscriptions.entry(provider).or_insert(connected);
            }
            Some(Err(_)) => {}
            None => std::future::pending().await,
        }
    }

    pub fn checking(&self, provider: ProviderId) -> bool {
        !self.subscriptions.contains_key(&provider) && !self.checks.is_empty()
    }

    pub fn connected(&self, provider: ProviderId, auth: Auth) -> bool {
        match auth {
            Auth::ApiKey => self.keys.contains_key(&provider),
            Auth::Subscription => self.subscriptions.get(&provider) == Some(&true),
        }
    }

    pub(super) fn key(&self, provider: ProviderId) -> Option<Secret> {
        self.keys.get(&provider).cloned()
    }

    pub(super) fn prefer(&mut self, provider: ProviderId, auth: Auth) {
        self.preferred.insert(provider, auth);
    }

    pub fn connect_key(&mut self, verified: VerifiedKey) -> ProviderId {
        self.keys.insert(verified.provider, verified.key);
        self.prefer(verified.provider, Auth::ApiKey);
        verified.provider
    }

    pub fn connect_subscription(&mut self, provider: ProviderId) {
        self.subscriptions.insert(provider, true);
        self.prefer(provider, Auth::Subscription);
    }

    pub(super) fn initial_auth(&self, provider: ProviderId, setting: AuthSetting) -> Auth {
        match setting {
            AuthSetting::ApiKey => Auth::ApiKey,
            AuthSetting::Subscription => Auth::Subscription,
            AuthSetting::Auto if self.keys.contains_key(&provider) => Auth::ApiKey,
            AuthSetting::Auto => Auth::Subscription,
        }
    }

    pub fn can_change_auth(&self, provider: ProviderId, model: &str) -> bool {
        !model.is_empty() && Auth::ALL.iter().all(|&auth| self.connected(provider, auth))
    }

    pub fn available_auth(&self, provider: ProviderId, cli_default: bool) -> Option<Auth> {
        let preferred = self
            .preferred
            .get(&provider)
            .copied()
            .unwrap_or(Auth::ApiKey);
        // Pending subscription discovery must never route a subscription user
        // to a billable key just because the environment was read first.
        if preferred == Auth::Subscription && self.checking(provider) {
            return None;
        }
        let usable = |&method: &Auth| {
            (!cli_default || method == Auth::Subscription) && self.connected(provider, method)
        };
        std::iter::once(preferred).chain(Auth::ALL).find(usable)
    }

    pub fn model_auth(&self, provider: ProviderId, cli_default: bool) -> Result<Auth> {
        self.available_auth(provider, cli_default).with_context(|| {
            if self.checking(provider) {
                format!("Checking {} sign-in…", provider.name())
            } else if cli_default {
                format!("Connect a {} subscription with /provider", provider.name())
            } else {
                format!("Connect {} with /provider", provider.name())
            }
        })
    }

    pub fn verify_key(
        &self,
        http: &Client,
        provider: ProviderId,
        key: Option<Zeroizing<String>>,
    ) -> impl Future<Output = Result<VerifiedKey>> + use<> {
        let http = http.clone();
        let key = key.map(Arc::new).or_else(|| self.key(provider));
        async move {
            let key = key.context("No API key available")?;
            let status = provider
                .backend()
                .key_check(&http, key.trim())
                .timeout(Duration::from_secs(15))
                .send()
                .await
                .context("Could not reach the provider to check the API key")?
                .status();
            // Authentication error bodies may echo credentials.
            ensure!(
                status.is_success(),
                "{} key check returned {status}. Check the key and its model-list permissions.",
                provider.name()
            );
            Ok(VerifiedKey { provider, key })
        }
    }
}

pub(super) fn cli(config: &Config, provider: ProviderId) -> Command {
    let mut cmd = provider.backend().cli(config);
    cmd.env_remove(provider.backend().key_var())
        .kill_on_drop(true);
    cmd
}

fn status_command(config: &Config, provider: ProviderId) -> Command {
    let mut cmd = cli(config, provider);
    cmd.args(provider.backend().status_args())
        .stdin(Stdio::null());
    cmd
}

async fn check_status(mut cmd: Command, provider: ProviderId) -> Result<bool> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = crate::process::spawn(&mut cmd)
        .with_context(|| format!("Cannot start the {} CLI", provider.name()))?;
    let result = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output())
        .await
        .context("Sign-in check timed out")?
        .with_context(|| format!("Checking {} sign-in", provider.name()))?;
    if !result.status.success() {
        return Ok(false);
    }
    provider.backend().signed_in(&result)
}

pub async fn signed_in(config: &Config, provider: ProviderId) -> Result<bool> {
    check_status(status_command(config, provider), provider).await
}

pub fn login_command(config: &Config, provider: ProviderId) -> Command {
    let mut cmd = cli(config, provider);
    cmd.args(provider.backend().login_args());
    cmd
}
