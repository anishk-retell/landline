use ratatui::{
    prelude::*,
    widgets::{Block, BorderType, Clear, Paragraph},
};
use unicode_width::UnicodeWidthStr;

use super::{ModelDraft, Page, Selector, model_label};
use crate::{
    providers::{Auth, Effort},
    roles::Role,
    ui::{App, transcript::wrap, view::*},
};

const WIDTH: u16 = 74;
// Four rows of margins, one spacer and one line of controls.
const PANEL_ROWS: u16 = 6;

fn preview_lines(app: &App, role: &Role) -> Vec<Line<'static>> {
    let width = app.viewport.width.min(WIDTH).saturating_sub(4).max(2) as usize;
    let path = role.profile.soul_path(&app.controller.env().root);
    let mut lines: Vec<_> = wrap(&path.to_string_lossy(), width)
        .into_iter()
        .map(|text| Line::from(text).fg(ACCENT))
        .collect();
    lines.push(Line::default());
    lines.extend(
        wrap(&role.soul, width)
            .into_iter()
            .map(|text| Line::from(text).fg(TEXT)),
    );
    lines
}

pub(super) fn preview_bounds(app: &App, role: &Role) -> (usize, usize) {
    let height = app.viewport.height.saturating_sub(PANEL_ROWS) as usize;
    (
        height,
        preview_lines(app, role).len().saturating_sub(height),
    )
}

fn row(width: usize, name: &str, detail: &str, selected: bool, active: bool) -> Line<'static> {
    let primary = if selected { ACCENT } else { TEXT };
    let mut spans = vec![
        if selected {
            " ▸ ".fg(primary)
        } else {
            "   ".fg(primary)
        },
        fit(name, width.saturating_sub(if active { 6 } else { 3 }))
            .fg(primary)
            .bold(),
    ];
    if active {
        spans.push("  ✓".fg(ACCENT));
    }
    let available = width.saturating_sub(name.width() + if active { 9 } else { 6 });
    if !detail.is_empty() && available >= 3 {
        spans.push(format!("   {}", fit(detail, available)).fg(MUTED));
    }
    let line = Line::from(spans);
    if selected { line.bg(EDGE) } else { line }
}

pub(in crate::ui) fn draw(frame: &mut Frame, area: Rect, app: &App, selector: &Selector) {
    let w = area.width.min(WIDTH);
    let columns = usize::from(w.saturating_sub(4));
    let current = app.controller.selection();
    let group = app.controller.group().is_some();
    let accounts = app.controller.accounts();
    let mut lines = Vec::new();
    let mut index = 0;
    let mut scroll = None;
    let mut help = "↑↓ select    Enter choose    Esc back";
    let title = match selector {
        Selector::Providers { choices, selected } => {
            index = *selected;
            for (i, &(provider, auth)) in choices.iter().enumerate() {
                let detail = match auth {
                    Auth::Subscription if accounts.checking(provider) => "checking sign-in…",
                    Auth::Subscription => provider.backend().cli_label(),
                    _ if accounts.connected(provider, Auth::ApiKey) => "key available",
                    _ => provider.backend().key_var(),
                };
                lines.push(row(
                    columns,
                    &format!("{} / {}", provider.name(), auth.label()),
                    detail,
                    i == index,
                    accounts.connected(provider, auth),
                ));
            }
            if choices[index].1 == Auth::Subscription {
                help = "Enter connect    L sign in again    Esc back";
            }
            "Connect a provider · ✓ connected".to_owned()
        }
        Selector::ApiKey { provider, value } => {
            let available = accounts.connected(*provider, Auth::ApiKey);
            let text = if !value.is_empty() {
                "•".repeat(value.chars().count().min(48))
            } else if available {
                "Enter to reuse the available key, or paste a new key".into()
            } else {
                "Paste an API key".into()
            };
            lines.push(Line::from(text).fg(ACCENT));
            lines.push(Line::from("New keys stay in memory for this run only.").fg(MUTED));
            help = "Enter verify key    Ctrl+U clear    Esc back";
            format!("{} API key", provider.name())
        }
        Selector::Models { choices, selected } => {
            index = *selected;
            for (i, choice) in choices.iter().enumerate() {
                let provider = choice.provider;
                let model = choice.model.as_deref();
                let auth = accounts.available_auth(provider, choice.cli_default());
                let method = match auth {
                    Some(auth) => auth.label(),
                    None if accounts.checking(provider) => "checking sign-in…",
                    None if choice.cli_default() => "subscription required",
                    None => "connect with /provider",
                };
                let label = model.map(model_label).unwrap_or("Other model…");
                let name = if columns < 34 {
                    label.to_string()
                } else if columns < 54 {
                    format!("{}  {label}", provider.name())
                } else {
                    format!("{:<7}  {label:<22}", provider.name())
                };
                let method = if columns < 54 {
                    match auth {
                        Some(Auth::Subscription) => "sub",
                        Some(Auth::ApiKey) => "key",
                        None if accounts.checking(provider) => "…",
                        None => "offline",
                    }
                } else {
                    method
                };
                let mut line = row(
                    columns,
                    &name,
                    method,
                    i == index,
                    !group && current.provider == provider && model == Some(current.model.as_str()),
                );
                if auth.is_none() && i != index {
                    line = line.dim();
                }
                lines.push(line);
            }
            if columns < 34 {
                format!("Model · {}", choices[index].provider.name())
            } else if group {
                "Add participant · Choose model".to_owned()
            } else {
                "Model · all providers".to_owned()
            }
        }
        Selector::Custom { provider, value } => {
            lines.push(
                Line::from(if value.is_empty() {
                    "Type or paste a model ID".into()
                } else {
                    value.clone()
                })
                .fg(ACCENT),
            );
            help = "Enter choose effort    Ctrl+U clear    Esc back";
            format!("{} · Custom model", provider.name())
        }
        Selector::Effort(ModelDraft {
            provider,
            auth,
            model,
            selected,
        }) => {
            index = *selected;
            for (i, &effort) in provider.backend().efforts(model).iter().enumerate() {
                let desc = match effort {
                    Effort::Default => "let the provider choose",
                    Effort::None => "disable reasoning",
                    Effort::Low => "favor speed",
                    Effort::Medium => "balanced",
                    Effort::High => "more reasoning",
                    Effort::Xhigh => "extra reasoning",
                    Effort::Max => "highest effort",
                };
                lines.push(row(
                    columns,
                    effort.name(),
                    desc,
                    i == index,
                    !group
                        && current.provider == *provider
                        && current.model == *model
                        && current.effort == effort,
                ));
            }
            help = if accounts.can_change_auth(*provider, model) {
                "↑↓ effort    ←→ connection    Enter confirm effort    Esc back"
            } else {
                "↑↓ select    Enter confirm effort    Esc back"
            };
            if columns < 50 {
                format!("Effort · {}", auth.label())
            } else {
                format!(
                    "Reasoning effort · {} · {} · {}",
                    provider.name(),
                    auth.label(),
                    model_label(model)
                )
            }
        }
        Selector::Roles(picker) => match &picker.page {
            Page::Browse | Page::Choose(_) => {
                index = picker.selected;
                let active = app.controller.profile().map(|p| p.id());
                let title = if let Page::Choose(draft) = &picker.page {
                    lines.push(row(
                        columns,
                        "No role",
                        "",
                        index == 0,
                        !group && active.is_none(),
                    ));
                    help = if group {
                        "↑↓ select    Enter choose name    Esc back to effort"
                    } else {
                        "↑↓ select    Enter apply    Esc back to effort"
                    };
                    format!(
                        "Role · {} · {} · {} · {}",
                        draft.provider.name(),
                        model_label(&draft.model),
                        draft.effort().name(),
                        draft.auth.label(),
                    )
                } else {
                    lines.push(row(columns, "+ Create role…", "", index == 0, false));
                    help = if group {
                        "Enter open    N create    Esc close"
                    } else {
                        "Enter open    N create    /model assigns a role    Esc close"
                    };
                    "Roles".to_owned()
                };
                for (i, profile) in picker.profiles.iter().enumerate() {
                    lines.push(row(
                        columns,
                        &profile.name,
                        profile.id(),
                        i + 1 == index,
                        active == Some(profile.id()),
                    ));
                }
                title
            }
            Page::Create(name) => {
                lines.push(Line::from(vec![
                    "❯ ".fg(ACCENT),
                    if name.is_empty() {
                        "Enter a role name".fg(MUTED)
                    } else {
                        name.clone().fg(TEXT)
                    },
                    "▏".fg(ACCENT),
                ]));
                lines.push(Line::from("Edit SOUL.md directly to customize this role.").fg(MUTED));
                help = "Enter create    Ctrl+U clear    Esc back";
                "New role".to_owned()
            }
            Page::View {
                role,
                scroll: offset,
            } => {
                scroll = Some(*offset);
                lines = preview_lines(app, role);
                help = if group {
                    "↑↓ scroll    Edit the file directly    Esc back"
                } else {
                    "↑↓ scroll    Edit the file directly    /model to select    Esc back"
                };
                format!("{} · SOUL.md", role.profile.name)
            }
        },
        Selector::Name {
            draft,
            profile,
            value,
            suggestion,
        } => {
            let empty = value.is_empty();
            let name = if empty {
                suggestion
            } else {
                value.strip_prefix('@').unwrap_or(value)
            };
            lines.push(Line::from(vec![
                "❯ @".fg(ACCENT),
                fit(name, columns.saturating_sub(4))
                    .fg(if empty { MUTED } else { TEXT })
                    .bold(),
                "▏".fg(ACCENT),
            ]));
            lines.push(
                Line::from(if columns < 50 && empty {
                    "Type to rename"
                } else if columns < 50 {
                    "1–24 letters, 0–9, _ or -"
                } else if empty {
                    "Enter accepts this name. Type to choose your own."
                } else {
                    "Letters, digits, _ and -   ·   Up to 24 characters"
                })
                .fg(MUTED),
            );
            if area.height >= 12 {
                lines.push(Line::default());
            }
            lines.push(Line::from(vec![
                "Model    ".fg(MUTED),
                fit(
                    &format!("{} · {}", draft.provider.name(), model_label(&draft.model)),
                    columns.saturating_sub(9),
                )
                .fg(TEXT),
            ]));
            let mut effort =
                Line::from(vec!["Effort   ".fg(MUTED), draft.effort().name().fg(TEXT)]);
            if columns >= 36 {
                effort.push_span(format!("   ·   {}", draft.auth.label()).fg(MUTED));
            }
            lines.push(effort);
            lines.push(Line::from(vec![
                "Role     ".fg(MUTED),
                fit(
                    profile.as_ref().map_or("No role", |p| p.name.as_str()),
                    columns.saturating_sub(9),
                )
                .fg(TEXT),
            ]));
            help = if columns < 54 {
                "Enter add    Esc back"
            } else {
                "Enter add participant    Ctrl+U reset name    Esc back"
            };
            if columns < 34 {
                "Name and review"
            } else {
                "Add participant · Name and review"
            }
            .to_owned()
        }
    };
    let h = (lines.len() + PANEL_ROWS as usize).min(area.height as usize) as u16;
    let panel = Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    );
    frame.render_widget(Clear, panel);
    frame.render_widget(
        Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(IRIS)
            .title(format!(" {} ", fit(&title, columns)).fg(IRIS).bold())
            .bg(PANEL),
        panel,
    );
    let inner = panel.inner(Margin::new(2, 2));
    let [list, _, footer] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    let visible = list.height as usize;
    let offset = scroll
        .unwrap_or_else(|| index.saturating_sub(visible / 2))
        .min(lines.len().saturating_sub(visible));
    frame.render_widget(
        Paragraph::new(
            lines
                .into_iter()
                .skip(offset)
                .take(visible)
                .collect::<Vec<_>>(),
        ),
        list,
    );
    let hint = if !app.status.is_empty()
        && matches!(
            selector,
            Selector::ApiKey { .. }
                | Selector::Custom { .. }
                | Selector::Models { .. }
                | Selector::Name { .. }
                | Selector::Roles(_)
        ) {
        Line::from(fit(&app.status, columns)).fg(GOLD)
    } else if help.width() > columns {
        Line::from(if columns < 22 {
            "Enter   Esc"
        } else {
            "Enter choose  Esc back"
        })
        .fg(MUTED)
    } else {
        Line::from(help).fg(MUTED)
    };
    frame.render_widget(hint, footer);
}
