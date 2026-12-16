mod add_participant;
mod compact;
mod context;
mod help;
mod model;
mod provider;
mod quit;
mod rename;
mod role;
mod skills;

use anyhow::{Result, bail};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{App, Overlay, selectors::Selector};
use crate::group::ChatKind;

pub(super) enum Dispatch {
    Chat,
    Handled,
    Quit,
}

pub(super) struct Command {
    pub name: &'static str,
    pub description: &'static str,
    aliases: &'static [&'static str],
    arguments: &'static str,
    completions: &'static [(&'static str, &'static str)],
    scope: Option<ChatKind>,
    run: fn(&mut App, &[&str]) -> Result<Dispatch>,
}

impl Command {
    const fn new(
        name: &'static str,
        description: &'static str,
        run: fn(&mut App, &[&str]) -> Result<Dispatch>,
    ) -> Self {
        Self {
            name,
            description,
            aliases: &[],
            arguments: "",
            completions: &[],
            scope: None,
            run,
        }
    }

    const fn only(mut self, kind: ChatKind) -> Self {
        self.scope = Some(kind);
        self
    }

    fn available(&self, app: &App) -> bool {
        self.scope
            .is_none_or(|kind| (kind == ChatKind::Group) == app.controller.group().is_some())
    }

    const fn arguments(mut self, arguments: &'static str) -> Self {
        self.arguments = arguments;
        self
    }

    const fn aliases(mut self, aliases: &'static [&'static str]) -> Self {
        self.aliases = aliases;
        self
    }

    const fn completions(mut self, items: &'static [(&'static str, &'static str)]) -> Self {
        self.completions = items;
        self
    }

    fn usage(&self) -> String {
        format!("Usage: /{} {}", self.name, self.arguments)
    }
}

const COMMANDS: &[Command] = &[
    add_participant::COMMAND.only(ChatKind::Group),
    provider::COMMAND,
    model::COMMAND.only(ChatKind::Normal),
    role::COMMAND,
    rename::COMMAND,
    compact::COMMAND,
    skills::COMMAND,
    context::COMMAND,
    help::COMMAND,
    quit::COMMAND,
];

fn lookup(name: &str) -> Option<&'static Command> {
    COMMANDS
        .iter()
        .find(|spec| spec.name == name || spec.aliases.contains(&name))
}

// The skills picker must still be able to invoke a skill called e.g. "model".
pub(super) fn skill_prefix(name: &str) -> char {
    if lookup(name).is_some() { '$' } else { '/' }
}

pub(super) struct Suggestion<'a> {
    pub name: &'a str,
    pub description: &'a str,
    skill: bool,
}

#[derive(Default)]
pub(super) struct Palette {
    pub selected: usize,
    pub dismissed: bool,
}

impl App {
    pub(super) fn commands(&self) -> impl Iterator<Item = &'static Command> {
        COMMANDS.iter().filter(|command| command.available(self))
    }

    pub(super) fn suggestions(&self) -> Vec<Suggestion<'_>> {
        if self.palette.dismissed || self.overlay.is_some() {
            return Vec::new();
        }
        let Some(prefix) = self.editor.text.strip_prefix('/') else {
            return Vec::new();
        };
        if let Some((name, _)) = prefix.split_once(char::is_whitespace) {
            return lookup(name)
                .into_iter()
                .filter(|command| command.available(self))
                .flat_map(|spec| spec.completions)
                .filter(|(name, _)| name.starts_with(prefix))
                .map(|(name, description)| Suggestion {
                    name,
                    description,
                    skill: false,
                })
                .collect();
        }
        if prefix.contains('/') || lookup(prefix).is_some_and(|spec| spec.name != prefix) {
            return Vec::new();
        }
        let builtins = self
            .commands()
            .filter(|s| s.name.starts_with(prefix))
            .map(|s| Suggestion {
                name: s.name,
                description: s.description,
                skill: false,
            });
        let skills = self
            .controller
            .env()
            .instructions
            .skills
            .values()
            .filter(|s| s.visible && s.name.starts_with(prefix) && lookup(&s.name).is_none())
            .map(|s| Suggestion {
                name: &s.name,
                description: &s.description,
                skill: true,
            });
        let mut suggestions: Vec<_> = builtins.chain(skills).collect();
        if let Some(index) = suggestions.iter().position(|s| s.name == prefix) {
            suggestions[..=index].rotate_right(1);
        }
        suggestions
    }

    /// Return true when the palette consumed the key. An exact command on Enter
    /// falls through to submit, just like a command pasted into the composer.
    pub(super) fn palette_key(&mut self, key: KeyEvent) -> bool {
        if !self.editor.text.starts_with('/') {
            return false;
        }
        let suggestions = self.suggestions();
        let count = suggestions.len();
        if count == 0 {
            return false;
        }
        match key.code {
            KeyCode::Esc => self.palette.dismissed = true,
            KeyCode::Up => self.palette.selected = (self.palette.selected + count - 1) % count,
            KeyCode::Down => self.palette.selected = (self.palette.selected + 1) % count,
            KeyCode::Tab | KeyCode::Enter if key.modifiers == KeyModifiers::NONE => {
                let item = &suggestions[self.palette.selected.min(count - 1)];
                let command = format!("/{}", item.name);
                if key.code == KeyCode::Tab || (item.skill && command != self.editor.text) {
                    self.editor.set(format!("{command} "));
                    self.palette = Palette::default();
                } else {
                    if command != self.editor.text {
                        self.editor.set(command);
                    }
                    return false;
                }
            }
            _ => return false,
        }
        true
    }

    // Only an explicitly matched skill or ordinary prompt reaches the model.
    // Paths like /src/main.rs must still work as the first word of a prompt.
    pub(super) fn command(&mut self, input: &str) -> Result<Dispatch> {
        let Some(text) = input.strip_prefix('/') else {
            return Ok(Dispatch::Chat);
        };
        let mut words = text.split_whitespace();
        let name = words.next().unwrap_or_default();
        let Some(command) = lookup(name) else {
            if name.contains('/') || self.controller.env().instructions.skills.contains_key(name) {
                return Ok(Dispatch::Chat);
            }
            bail!("Unknown command. Type / to list commands or use /skills.");
        };
        if !command.available(self) {
            if self.controller.group().is_some() {
                bail!(
                    "Each participant has its own model. Use /add_participant to invite an agent."
                );
            }
            bail!(
                "/{name} is available in group chats. Start one with {} gc.",
                env!("CARGO_BIN_NAME")
            );
        }
        let args: Vec<_> = words.collect();
        if command.arguments.is_empty() && !args.is_empty() {
            bail!("/{name} takes no arguments");
        }
        (command.run)(self, &args)
    }
}
