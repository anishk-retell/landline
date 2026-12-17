use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent};

use super::{App, ModelDraft, Selector, edit, select_index, view};
use crate::roles::{Profile, Role};

pub(in crate::ui) struct RolePicker {
    pub(super) profiles: Vec<Profile>,
    pub(super) selected: usize,
    pub(super) page: Page,
}

pub(super) enum Page {
    Browse,
    Create(String),
    View { role: Role, scroll: usize },
    Choose(ModelDraft),
}

impl Selector {
    pub fn roles(app: &mut App, create: Option<String>) -> Result<Self> {
        let mut picker = RolePicker::new(app)?;
        if let Some(name) = create {
            if name.is_empty() {
                picker.page = Page::Create(name);
            } else {
                picker.create(app, &name)?;
            }
        }
        Ok(Self::Roles(picker))
    }
}

impl RolePicker {
    pub(super) fn new(app: &mut App) -> Result<Self> {
        let catalog = app.controller.roles()?;
        for warning in catalog.warnings {
            app.transcript.note(warning);
        }
        // Row zero creates a role in /role and clears the role in /model.
        let selected = app
            .controller
            .profile()
            .and_then(|current| catalog.profiles.iter().position(|p| p.id() == current.id()))
            .map_or(0, |index| index + 1);
        Ok(Self {
            profiles: catalog.profiles,
            selected,
            page: Page::Browse,
        })
    }

    fn create(&mut self, app: &mut App, name: &str) -> Result<()> {
        let profile = app.controller.create_role(name)?;
        let role = app.controller.view_role(&profile)?;
        let index = self.profiles.partition_point(|p| p.id() < profile.id());
        self.profiles.insert(index, profile);
        self.selected = index + 1;
        app.status = if app.controller.group().is_some() {
            "Role created    /add_participant to use it    Ctrl+G back"
        } else {
            "Role created    /model to select    Ctrl+G back"
        }
        .into();
        self.page = Page::View { role, scroll: 0 };
        Ok(())
    }

    pub(super) fn back(mut self) -> Option<Selector> {
        match self.page {
            Page::Choose(draft) => Some(Selector::Effort(draft)),
            Page::Browse => None,
            Page::Create(_) | Page::View { .. } => {
                self.page = Page::Browse;
                Some(Selector::Roles(self))
            }
        }
    }

    pub(super) fn paste(&mut self, text: &str) {
        if let Page::Create(name) = &mut self.page {
            name.push_str(text.trim());
        }
    }

    pub(super) fn key(&mut self, app: &mut App, key: KeyEvent) -> Result<bool> {
        use KeyCode::*;
        match &mut self.page {
            Page::Browse | Page::Choose(_) => {
                select_index(&mut self.selected, self.profiles.len() + 1, key.code);
                if key.code == Enter {
                    let profile = self.selected.checked_sub(1).map(|i| &self.profiles[i]);
                    if let Page::Choose(draft) = &self.page {
                        draft.apply(app, profile)?;
                        return Ok(true);
                    }
                    self.page = match profile {
                        Some(profile) => Page::View {
                            role: app.controller.view_role(profile)?,
                            scroll: 0,
                        },
                        None => Page::Create(String::new()),
                    };
                } else if matches!(key.code, Char('n' | 'N')) && matches!(self.page, Page::Browse) {
                    self.page = Page::Create(String::new());
                }
            }
            Page::Create(name) if key.code == Enter => {
                let name = name.clone();
                self.create(app, &name)?;
            }
            Page::Create(name) => edit(name, key),
            Page::View { role, scroll } => {
                let (height, end) = view::preview_bounds(app, role);
                *scroll = match key.code {
                    Up => scroll.saturating_sub(1),
                    Down => (*scroll + 1).min(end),
                    PageUp => scroll.saturating_sub(height),
                    PageDown => (*scroll + height).min(end),
                    Home => 0,
                    End => end,
                    _ => *scroll,
                };
            }
        }
        Ok(false)
    }
}
