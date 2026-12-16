use std::{collections::BTreeMap, sync::Arc};

use ratatui::prelude::*;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::{group, theme::*};
use crate::{
    controller::RunningTurn,
    group::Participant,
    session::{AssistantMessage, BackgroundStatus, Message},
    tools,
};

#[derive(Default)]
pub struct Transcript {
    pub messages: Vec<Arc<Message>>,
    pub expanded: bool,
    pub scroll: usize,
    pub page: usize,
    width: usize,
    members: usize,
    cached: usize,
    streams: BTreeMap<u64, LiveReply>,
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
        turns: &[RunningTurn],
        roster: &[Participant],
    ) {
        let width = usize::from(area.width.saturating_sub(3)).max(2);
        if self.width != width || self.members != roster.len() {
            self.width = width;
            self.members = roster.len();
            self.lines.clear();
            self.streams.clear();
            self.cached = 0;
            self.last_height = 0;
        }
        for message in &self.messages[self.cached..] {
            render(&mut self.lines, message, width, self.expanded, roster);
        }
        self.cached = self.messages.len();

        // Temporary previews follow the journal in first-token order. When a
        // message commits, only its own preview disappears. Keep each layout
        // independent so a busy peer never forces a full reflow.
        let streaming = turns.iter().filter(|turn| !turn.partial.text.is_empty());
        self.streams
            .retain(|&id, _| streaming.clone().any(|turn| turn.stream_id == id));
        for turn in streaming {
            let reply = self.streams.entry(turn.stream_id).or_default();
            reply
                .layout
                .append(&mut reply.lines, &turn.partial, width, roster);
        }
        let gap = (!self.streams.is_empty() && needs_gap(&self.lines)).then(Line::default);
        let height = self.lines.len()
            + usize::from(gap.is_some())
            + self
                .streams
                .values()
                .map(|reply| reply.lines.len())
                .sum::<usize>();
        // While reading an older page, keep it anchored as more text arrives.
        if self.scroll > 0 && self.last_height > 0 {
            self.scroll = self
                .scroll
                .saturating_add(height)
                .saturating_sub(self.last_height);
        }
        self.last_height = height;
        self.page = area.height as usize;
        self.scroll = self.scroll.min(height.saturating_sub(self.page));
        let end = height - self.scroll;
        let start = end.saturating_sub(self.page);
        let rows = self
            .lines
            .iter()
            .chain(gap.iter())
            .chain(self.streams.values().flat_map(|reply| &reply.lines));
        for (row, line) in area.rows().zip(rows.skip(start)) {
            frame.render_widget(line, row);
        }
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
            start_block(lines);
            lines.push(Line::from("▎ You").fg(IRIS).bold().bg(USER));
            for line in wrap(text, width) {
                let mut spans = vec!["▎ ".fg(IRIS)];
                spans.extend(group::highlight(&line, roster, Style::new().fg(TEXT)));
                lines.push(Line::from(spans).bg(USER));
            }
            lines.push(Line::default());
        }
        Message::Assistant(text) => ReplyLayout::default().append(lines, text, width, roster),
        Message::Notice(text) => {
            start_block(lines);
            for line in wrap(text, width) {
                lines.push(Line::from(vec!["· ".fg(GOLD), line.fg(GOLD)]));
            }
            lines.push(Line::default());
        }
        Message::Background {
            task,
            output,
            status,
        } => {
            let (symbol, state, color) = match status {
                BackgroundStatus::Completed => ("✓ ", "done", ACCENT),
                BackgroundStatus::Failed => ("× ", "failed", CORAL),
                BackgroundStatus::Cancelled => ("· ", "cancelled", GOLD),
            };
            let mut header = Line::from(symbol.fg(color));
            if let Some(name) = &task.participant {
                header.push_span(format!("@{name}  ").fg(group::color(roster, name)));
            }
            header.push_span(
                format!("{}  {state}  #{}", task.tool, &task.id.to_string()[..8]).fg(color),
            );
            lines.push(header);
            if expanded {
                for line in wrap(&task.id.to_string(), width) {
                    lines.push(Line::from(vec!["│ ".fg(EDGE), line.fg(IRIS)]));
                }
            }
            tool_output(
                lines,
                output,
                width,
                expanded,
                *status == BackgroundStatus::Failed,
            );
        }
        Message::Tool {
            participant,
            call,
            task_id,
            output,
            failed,
        } => {
            let failed = *failed;
            let accent = if failed { CORAL } else { ACCENT };
            let started = task_id.is_some();
            let mut header = Line::from(if started {
                "↗ ".fg(GOLD)
            } else if failed {
                "× ".fg(accent)
            } else {
                "✓ ".fg(accent)
            });
            if let Some(name) = participant {
                header.push_span(format!("@{name}  ").fg(group::color(roster, name)));
            }
            header.push_span(call.name.clone().fg(if failed { CORAL } else { TEXT }));
            if let Some(id) = task_id {
                header.push_span(format!("  #{}", &id.to_string()[..8]).fg(GOLD));
            }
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
                // Failures already have their own error row below the call.
                let detail = tools::detail(call, (!failed && !started).then_some(output.as_str()));
                if let Some(first) = detail.lines().next() {
                    let space = width.saturating_sub(header.width());
                    header.push_span(format!("  {}", fit(first, space)).fg(MUTED));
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
            tool_output(lines, output, width, expanded, failed);
        }
    }
}

fn tool_output(
    lines: &mut Vec<Line<'static>>,
    output: &str,
    width: usize,
    expanded: bool,
    failed: bool,
) {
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
    header.push_span("$ ".fg(ACCENT));
    let indent = header.width();
    let available = (width + 2).saturating_sub(indent).max(2);
    let mut rows = wrap(command, available).into_iter();
    header.push_span(rows.next().unwrap_or_default().fg(BLUE));
    lines.push(header);
    if expanded {
        for row in rows {
            lines.push(Line::from(vec!["│   ".fg(EDGE), row.fg(BLUE)]));
        }
    } else if let Some(mut row) = rows.next() {
        if rows.len() > 0 {
            row.push('…');
        }
        lines.push(Line::from(vec![" ".repeat(indent).into(), row.fg(BLUE)]));
    }
}

#[derive(Default)]
struct LiveReply {
    layout: ReplyLayout,
    lines: Vec<Line<'static>>,
}

// The controller only appends to a partial reply between message boundaries.
// Keep the finished source lines and reflow just the last one as tokens arrive.
#[derive(Default)]
struct ReplyLayout {
    rendered: usize,
    complete_bytes: usize,
    complete_rows: usize,
    fenced: bool,
}

impl ReplyLayout {
    fn append(
        &mut self,
        lines: &mut Vec<Line<'static>>,
        message: &AssistantMessage,
        width: usize,
        roster: &[Participant],
    ) {
        if self.rendered == message.text.len() {
            return;
        }
        if self.rendered == 0 {
            start_block(lines);
            speaker(lines, message, width, roster);
        } else {
            lines.truncate(self.complete_rows);
        }
        let rest = &message.text[self.complete_bytes..];
        let (complete, tail) = rest.split_at(rest.rfind('\n').map_or(0, |i| i + 1));
        for raw in complete.lines() {
            self.fenced = assistant_line(lines, raw, self.fenced, width, roster);
        }
        self.complete_bytes += complete.len();
        self.complete_rows = lines.len();
        self.rendered = message.text.len();
        if !tail.is_empty() {
            // An unfinished fence may still become a different line.
            assistant_line(lines, tail, self.fenced, width, roster);
        }
        lines.push(Line::default());
    }
}

// Leave consecutive tools together, with one quiet row before the next speaker.
fn needs_gap(lines: &[Line<'static>]) -> bool {
    lines.last().is_some_and(|line| !line.spans.is_empty())
}

fn start_block(lines: &mut Vec<Line<'static>>) {
    if needs_gap(lines) {
        lines.push(Line::default());
    }
}

fn speaker(
    lines: &mut Vec<Line<'static>>,
    message: &AssistantMessage,
    width: usize,
    roster: &[Participant],
) {
    let (color, label, detail) = if let Some(name) = &message.participant {
        (
            group::color(roster, name),
            format!("@{name}"),
            message.display_name.as_str(),
        )
    } else {
        let (name, model) = message
            .display_name
            .split_once(" · ")
            .unwrap_or((&message.display_name, ""));
        (ACCENT, name.to_owned(), model)
    };
    let mut heading = Line::from(vec!["◆ ".fg(color), fit(&label, width).fg(color).bold()]);
    if detail.is_empty() {
        lines.push(heading);
    } else if heading.width() + 3 + detail.width() <= width + 2 {
        heading.push_span(format!(" · {detail}").fg(MUTED));
        lines.push(heading);
    } else {
        lines.push(heading);
        for part in wrap(detail, width) {
            lines.push(Line::from(format!("  {part}")).fg(MUTED));
        }
    }
}

fn assistant_line(
    lines: &mut Vec<Line<'static>>,
    raw: &str,
    fenced: bool,
    width: usize,
    roster: &[Participant],
) -> bool {
    if let Some(lang) = raw.trim_start().strip_prefix("```") {
        let edge = if fenced { "╰─" } else { "╭─" };
        let mut line = Line::from(edge.fg(FIELD_EDGE));
        if !lang.is_empty() {
            line.push_span(format!(" {lang}").fg(MUTED));
        }
        lines.push(line.bg(PANEL));
        return !fenced;
    }
    let heading = !fenced && raw.starts_with('#');
    let raw = if heading {
        raw.trim_start_matches('#').trim_start()
    } else {
        raw
    };
    if !fenced && !heading && (raw.contains(['`', '@']) || raw.contains("**")) {
        inline(lines, raw, width, roster);
    } else {
        for part in wrap(raw, width) {
            lines.push(if fenced {
                Line::from(vec!["│ ".fg(FIELD_EDGE), part.fg(BLUE)]).bg(PANEL)
            } else if heading {
                Line::from(format!("  {part}")).fg(ACCENT).bold()
            } else {
                Line::from(vec!["  ".into(), part.fg(TEXT)])
            });
        }
    }
    fenced
}

// Parse before wrapping so hidden delimiters don't occupy cells or split at a margin.
fn inline(lines: &mut Vec<Line<'static>>, raw: &str, width: usize, roster: &[Participant]) {
    let mut row = Line::from("  ");
    let mut col = 0;
    let mut append = |span: Span<'static>| {
        if span.content.is_empty() {
            return;
        }
        let size = span.width();
        if col + size <= width && !span.content.chars().any(char::is_control) {
            col += size;
            row.push_span(span);
            return;
        }
        let tail = wrap_run(&span.content, width, &mut col, |part| {
            row.push_span(Span::styled(part, span.style));
            lines.push(std::mem::replace(&mut row, Line::from("  ")));
        });
        row.push_span(Span::styled(tail, span.style));
    };
    let mut bold = false;
    for (index, phrase) in raw.split('`').enumerate() {
        if index % 2 == 1 {
            append(phrase.to_owned().fg(IRIS));
            continue;
        }
        for (i, segment) in phrase.split("**").enumerate() {
            if i != 0 {
                bold = !bold;
            }
            let style = Style::new().fg(TEXT);
            let style = if bold { style.bold() } else { style };
            for span in group::highlight(segment, roster, style) {
                append(span);
            }
        }
    }
    lines.push(row);
}

pub(super) fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for raw in text.split('\n') {
        let line = if raw.width() <= width && !raw.chars().any(char::is_control) {
            raw.to_owned()
        } else {
            wrap_run(raw, width, &mut 0, |line| lines.push(line))
        };
        lines.push(line);
    }
    lines
}

// A style change can occur halfway across a row. Carry the current column
// across runs, flushing complete rows and returning the unfinished fragment.
fn wrap_run(raw: &str, width: usize, col: &mut usize, mut finish: impl FnMut(String)) -> String {
    let mut line = String::new();
    let clean = raw.replace('\t', "    ");
    for word in clean.split_word_bounds() {
        if word.chars().any(char::is_control) {
            continue;
        }
        let word_width = word.width();
        if *col > 0 && *col + word_width > width {
            finish(std::mem::take(&mut line));
            *col = 0;
            if word.trim().is_empty() {
                continue;
            }
        }
        if word_width <= width {
            line.push_str(word);
            *col += word_width;
        } else {
            for g in word.graphemes(true) {
                if *col + g.width() > width {
                    finish(std::mem::take(&mut line));
                    *col = 0;
                }
                line.push_str(g);
                *col += g.width();
            }
        }
    }
    line
}
