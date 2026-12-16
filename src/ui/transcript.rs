use std::sync::Arc;

use ratatui::prelude::*;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::{group, view::*};
use crate::{
    group::Participant,
    session::{AssistantMessage, Message},
    tools,
};

#[derive(Default)]
pub struct Transcript {
    pub messages: Vec<Arc<Message>>,
    pub expanded: bool,
    pub scroll: usize,
    pub page: usize,
    width: usize,
    cached: usize,
    last_height: usize,
    lines: Vec<Line<'static>>,
}

impl Transcript {
    pub fn new(messages: Vec<Arc<Message>>, expanded: bool) -> Self {
        Self {
            messages,
            expanded,
            ..Self::default()
        }
    }

    pub fn toggle(&mut self) {
        self.expanded = !self.expanded;
        self.width = 0;
    }

    pub fn note(&mut self, text: String) {
        self.messages.push(Arc::new(Message::Notice(text)));
        self.scroll = 0;
    }

    pub fn draw(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        partial: &AssistantMessage,
        roster: &[Participant],
    ) {
        let width = usize::from(area.width.saturating_sub(3)).max(2);
        if self.width != width {
            self.width = width;
            self.lines.clear();
            self.cached = 0;
            self.last_height = 0;
        }
        for message in &self.messages[self.cached..] {
            render(&mut self.lines, message, width, self.expanded, roster);
        }
        self.cached = self.messages.len();
        let fixed = self.lines.len();
        if !partial.text.is_empty() {
            assistant(&mut self.lines, partial, width, roster);
        }
        // While reading an older page, keep it anchored as more text arrives.
        if self.scroll > 0 && self.last_height > 0 {
            self.scroll = self
                .scroll
                .saturating_add(self.lines.len())
                .saturating_sub(self.last_height);
        }
        self.last_height = self.lines.len();
        self.page = area.height as usize;
        self.scroll = self.scroll.min(self.lines.len().saturating_sub(self.page));
        let end = self.lines.len() - self.scroll;
        let start = end.saturating_sub(self.page);
        // Rendering each line directly fills the row with its background.
        for (row, line) in area.rows().zip(&self.lines[start..end]) {
            frame.render_widget(line, row);
        }
        self.lines.truncate(fixed);
    }
}

fn render(
    lines: &mut Vec<Line<'static>>,
    message: &Message,
    width: usize,
    expanded: bool,
    roster: &[Participant],
) {
    match message {
        Message::User(text) => {
            lines.push(Line::from("  YOU").fg(IRIS).bold());
            for line in wrap(text, width) {
                let mut spans = vec!["▎ ".fg(IRIS)];
                spans.extend(group::highlight(&line, roster, Style::new().fg(TEXT)));
                lines.push(Line::from(spans).bg(PANEL));
            }
            lines.push(Line::default());
        }
        Message::Assistant(text) => assistant(lines, text, width, roster),
        Message::Notice(text) => {
            for line in wrap(text, width) {
                lines.push(Line::from(vec!["· ".fg(GOLD), line.fg(GOLD)]));
            }
            lines.push(Line::default());
        }
        Message::Tool {
            participant,
            call,
            output,
            failed,
        } => {
            let failed = *failed;
            let accent = if failed { CORAL } else { ACCENT };
            let mut header = Line::from(if failed {
                "× ".fg(accent)
            } else {
                "✓ ".fg(accent)
            });
            if let Some(name) = participant {
                header.push_span(format!("@{name}  ").fg(group::color(roster, name)));
            }
            header.push_span(call.name.clone().fg(accent).bold());
            let command = call.arguments["command"]
                .as_str()
                .filter(|_| call.name == tools::SHELL_COMMAND);
            if let Some(command) = command {
                if expanded {
                    shell_command(lines, header, command, width, true);
                } else {
                    shell_command(lines, header, &tools::detail(call, None), width, false);
                }
            } else {
                let detail = tools::detail(call, Some(output));
                if let Some(first) = detail.lines().next() {
                    header.push_span(format!("  {first}").fg(MUTED));
                }
                lines.push(header);
            }
            if expanded && let Some(arguments) = call.arguments.as_object() {
                for (key, value) in arguments {
                    if command.is_some() && key == "command" {
                        continue;
                    }
                    let text = value
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| value.to_string());
                    for line in wrap(&format!("{key}  {text}"), width) {
                        lines.push(Line::from(vec!["│ ".fg(EDGE), line.fg(IRIS)]));
                    }
                }
            }
            if expanded || failed {
                let mut output = wrap(output, width).into_iter();
                let count = if expanded { usize::MAX } else { 3 };
                for line in output.by_ref().take(count) {
                    lines.push(Line::from(vec![
                        "│ ".fg(EDGE),
                        line.fg(if failed { CORAL } else { MUTED }),
                    ]));
                }
                if output.next().is_some() {
                    lines.push(Line::from("  …  Ctrl+T for details").fg(MUTED));
                }
            }
        }
    }
}

fn shell_command(
    lines: &mut Vec<Line<'static>>,
    mut header: Line<'static>,
    command: &str,
    width: usize,
    expanded: bool,
) {
    // On narrow terminals let the command use the whole next row.
    if expanded || header.width() + 22 > width {
        lines.push(header);
        header = Line::from("│ ".fg(EDGE));
    } else {
        header.push_span("  ");
    }
    header.push_span("$ ".fg(IRIS));
    let indent = header.width();
    let available = (width + 2).saturating_sub(indent).max(2);
    let mut rows = wrap(command, available).into_iter();
    header.push_span(rows.next().unwrap_or_default().fg(TEXT));
    lines.push(header);
    if expanded {
        for row in rows {
            lines.push(Line::from(vec!["│   ".fg(EDGE), row.fg(TEXT)]));
        }
    } else if let Some(mut row) = rows.next() {
        if rows.len() > 0 {
            row.push('…');
        }
        lines.push(Line::from(vec![" ".repeat(indent).into(), row.fg(TEXT)]));
    }
}

fn assistant(
    lines: &mut Vec<Line<'static>>,
    message: &AssistantMessage,
    width: usize,
    roster: &[Participant],
) {
    if let Some(name) = &message.participant {
        lines.push(Line::from(vec![
            format!("  @{name}").fg(group::color(roster, name)).bold(),
            format!("   {}", message.display_name).fg(MUTED),
        ]));
    } else {
        for part in wrap(&message.display_name, width) {
            lines.push(Line::from(format!("  {part}")).fg(ACCENT).bold());
        }
    }
    let mut fenced = false;
    for raw in message.text.lines() {
        if let Some(lang) = raw.trim_start().strip_prefix("```") {
            fenced = !fenced;
            lines.push(Line::from(format!("  ── {lang}")).fg(MUTED));
            continue;
        }
        let heading = !fenced && raw.starts_with('#');
        let raw = if heading {
            raw.trim_start_matches('#').trim_start()
        } else {
            raw
        };
        for part in wrap(raw, width) {
            let line = if fenced {
                Line::from(vec![
                    "│ ".fg(EDGE).bg(PANEL),
                    part.fg(Color::Rgb(177, 214, 255)).bg(PANEL),
                ])
            } else if heading {
                Line::from(format!("  {part}")).fg(ACCENT).bold()
            } else {
                let mut spans = vec!["  ".into()];
                for (index, phrase) in part.split('`').enumerate() {
                    if index % 2 == 1 {
                        spans.push(phrase.to_owned().fg(IRIS));
                    } else {
                        for (i, segment) in phrase.split("**").enumerate() {
                            let style = Style::new().fg(TEXT);
                            spans.extend(group::highlight(
                                segment,
                                roster,
                                if i % 2 == 1 { style.bold() } else { style },
                            ));
                        }
                    }
                }
                Line::from(spans)
            };
            lines.push(line);
        }
    }
    lines.push(Line::default());
}

// Wrap once per message/width instead of walking the complete history every frame.
pub(super) fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for raw in text.split('\n') {
        let clean = raw.replace('\t', "    ");
        let mut line = String::new();
        let mut cols = 0;
        for word in clean.split_word_bounds() {
            if word.chars().any(char::is_control) {
                continue;
            }
            if cols > 0 && cols + word.width() > width {
                lines.push(std::mem::take(&mut line));
                cols = 0;
                if word.trim().is_empty() {
                    continue;
                }
            }
            if word.width() <= width {
                line.push_str(word);
                cols += word.width();
            } else {
                for g in word.graphemes(true) {
                    if cols + g.width() > width {
                        lines.push(std::mem::take(&mut line));
                        cols = 0;
                    }
                    line.push_str(g);
                    cols += g.width();
                }
            }
        }
        lines.push(line);
    }
    lines
}
