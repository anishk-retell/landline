//! Group identity and mention syntax shared by the scheduler and the composer.
use std::ops::Range;

use anyhow::{Result, ensure};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};

use crate::{
    providers::{Auth, Effort, ProviderId, Selection},
    roles::Profile,
};

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum ChatKind {
    #[default]
    Normal,
    #[value(name = "gc")]
    #[serde(rename = "gc")]
    Group,
}

// Agent invitations describe a desired participant. Only the controller can
// resolve an account and commit a handle against the current roster.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Invitation {
    pub model: String,
    pub provider: Option<ProviderId>,
    #[serde(alias = "effort")]
    pub reasoning_effort: Option<Effort>,
    pub role: Option<String>,
    pub name: Option<String>,
}

// The handle is unique and immutable within the session. Store the connection
// method but never serialize the live selection, its key, or role instructions.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Participant {
    pub name: String,
    pub provider: ProviderId,
    pub auth: Auth,
    pub model: String,
    pub effort: Effort,
    pub role: Option<Profile>,
}

impl Participant {
    pub fn new(name: String, selection: &Selection, role: Option<Profile>) -> Self {
        Self {
            name,
            provider: selection.provider,
            auth: selection.auth,
            model: selection.model.clone(),
            effort: selection.effort,
            role,
        }
    }

    pub fn model_label(&self) -> &str {
        if self.model.is_empty() {
            "CLI default"
        } else {
            &self.model
        }
    }

    pub fn matches(&self, name: &str) -> bool {
        if self.name.is_ascii() && name.is_ascii() {
            self.name.eq_ignore_ascii_case(name)
        } else {
            self.name.to_lowercase() == name.to_lowercase()
        }
    }
}

pub fn handle_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '-')
}

pub fn validate_name(name: &str, roster: &[Participant]) -> Result<()> {
    ensure!(
        name.starts_with(char::is_alphanumeric)
            && name.chars().all(handle_char)
            && name.chars().count() <= 24,
        "Use 1–24 letters, digits, _ or -. Start with a letter or digit."
    );
    ensure!(
        !matches!(name.to_lowercase().as_str(), "you" | "user" | "human"),
        "That name is reserved for the human in the group"
    );
    ensure!(
        !roster.iter().any(|p| p.matches(name)),
        "@{name} is already in this chat. Choose another name."
    );
    Ok(())
}

// Shuffle once per invitation so redrawing the picker and confirming the
// name use the same order, even if another agent joins in the meantime.
pub struct NameSuggestions(Vec<&'static str>);

impl NameSuggestions {
    pub fn new() -> Self {
        let mut names = vec![
            "Pip", "Mochi", "Pickle", "Fig", "Waffle", "Nimbus", "Pepper", "Orbit", "Sprout",
            "Tofu", "Pixel", "Juniper", "Toast", "Pesto", "Miso", "Cricket",
        ];
        fastrand::shuffle(&mut names);
        Self(names)
    }

    pub fn resolve(&self, roster: &[Participant], requested: Option<&str>) -> String {
        if let Some(name) = requested.map(str::trim) {
            return name.strip_prefix('@').unwrap_or(name).to_owned();
        }
        for round in 1.. {
            for base in &self.0 {
                let name = if round == 1 {
                    base.to_string()
                } else {
                    format!("{base}{round}")
                };
                if !roster.iter().any(|p| p.matches(&name)) {
                    return name;
                }
            }
        }
        unreachable!()
    }
}

// Avoid matching email addresses, escaped handles, or the prefix of a longer
// name. Byte ranges let the editor replace a token without changing its suffix.
fn token_at(text: &str, at: usize) -> Option<Range<usize>> {
    if text[..at].ends_with(|ch| handle_char(ch) || matches!(ch, '@' | '\\')) {
        return None;
    }
    let tail = &text[at + 1..];
    let len = tail.find(|ch| !handle_char(ch)).unwrap_or(tail.len());
    Some(at..at + 1 + len)
}

pub fn mentions(text: &str) -> impl Iterator<Item = (Range<usize>, &str)> {
    text.match_indices('@').filter_map(|(at, _)| {
        let range = token_at(text, at)?;
        let name = &text[at + 1..range.end];
        (!name.is_empty()).then_some((range, name))
    })
}

pub fn query(text: &str, cursor: usize) -> Option<(Range<usize>, &str)> {
    let at = text[..cursor].rfind('@')?;
    let range = token_at(text, at)?;
    (cursor <= range.end).then_some((range, &text[at + 1..cursor]))
}

pub fn recipients(roster: &[Participant], text: &str, sender: Option<&str>) -> Vec<usize> {
    let mut found = Vec::new();
    for (_, name) in mentions(text) {
        if let Some(index) = roster.iter().position(|p| p.matches(name))
            && sender != Some(roster[index].name.as_str())
            && !found.contains(&index)
        {
            found.push(index);
        }
    }
    found
}
