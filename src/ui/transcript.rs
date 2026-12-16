use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
};

use ratatui::prelude::*;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::{group, theme::*};
use crate::{
    controller::RunningTurn,
    group::Participant,
    session::{AssistantMessage, BackgroundStatus, BackgroundTask, Message},
    tools,
};

const TOOL_ROWS: usize = 4;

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
    sections: Vec<AgentSection>,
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
            self.sections.clear();
            self.streams.clear();
            self.cached = 0;
            self.last_height = 0;
        }
        for message in &self.messages[self.cached..] {
            render(
                &mut self.lines,
                &mut self.sections,
                message,
                width,
                self.expanded,
                roster,
            );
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
            reply.append(&turn.partial, width, roster);
        }

        let gap = [Line::default()];
        let blocks = self.blocks(&gap);
        let height = blocks.iter().map(|block| block.len()).sum::<usize>();
        // While reading an older page, keep it anchored as more text arrives.
        let mut scroll = self.scroll;
        if scroll > 0 && self.last_height > 0 {
            scroll = scroll
                .saturating_add(height)
                .saturating_sub(self.last_height);
        }
        let page = usize::from(area.height);
        scroll = scroll.min(height.saturating_sub(page));
        let start = (height - scroll).saturating_sub(page);
        let rows = blocks.into_iter().flatten();
        for (row, line) in area.rows().zip(rows.skip(start)) {
            frame.render_widget(line, row);
        }
        self.last_height = height;
        self.page = page;
        self.scroll = scroll;
    }

    // Continue an existing response in place, even if another agent started
    // streaming first. Remaining previews keep their first-token order.
    fn blocks<'a>(&'a self, gap: &'a [Line<'static>]) -> Vec<&'a [Line<'static>]> {
        let mut blocks = vec![self.lines.as_slice()];
        let mut previews: Vec<_> = self.streams.values().collect();
        for section in &self.sections {
            if let Some(i) = previews
                .iter()
                .position(|r| section.continues(&r.participant))
            {
                // Compact tool-only sections travel with their preview below.
                if !self.expanded && !section.has_reply {
                    continue;
                }
                let reply = previews.remove(i);
                blocks.extend([reply.heading.as_slice(), &section.rows, &reply.lines]);
            } else {
                blocks.extend([section.heading.as_slice(), &section.rows]);
            }
            blocks.push(gap);
        }
        for reply in previews {
            blocks.push(&reply.heading);
            if !self.expanded
                && let Some(section) = self
                    .sections
                    .iter()
                    .find(|s| !s.has_reply && s.continues(&reply.participant))
            {
                blocks.push(&section.rows);
            }
            blocks.push(&reply.lines);
            blocks.push(gap);
        }
        blocks
    }
}

fn user_row() -> Line<'static> {
    Line::from("▎ ".fg(IRIS)).bg(USER_BG)
}

fn agent_row(color: Color) -> Line<'static> {
    Line::from("▎ ".fg(color)).bg(AGENT_BG)
}

fn agent_color(participant: Option<&str>, roster: &[Participant]) -> Color {
    participant.map_or(ACCENT, |name| group::color(roster, name))
}

// Only the latest speaker and any concurrent tool blocks need mutable rows.
// Once dialogue moves on, fold the sections into the flat transcript cache.
struct AgentSection {
    participant: Option<String>,
    heading: Vec<Line<'static>>,
    rows: Vec<Line<'static>>,
    tool_rows: VecDeque<usize>,
    has_reply: bool,
    ends_with_tool: bool,
}

impl AgentSection {
    fn new(participant: &Option<String>, width: usize, color: Color) -> Self {
        let name = participant.as_deref().unwrap_or("Landline");
        Self {
            participant: participant.clone(),
            heading: vec![
                agent_row(color),
                agent_row(color) + fit(name, width).fg(color).bold(),
            ],
            rows: Vec::new(),
            tool_rows: VecDeque::new(),
            has_reply: false,
            ends_with_tool: false,
        }
    }

    fn finish(self, lines: &mut Vec<Line<'static>>) {
        lines.extend(self.heading);
        lines.extend(self.rows);
        lines.push(Line::default());
    }

    fn continues(&self, participant: &Option<String>) -> bool {
        self.ends_with_tool && &self.participant == participant
    }

    fn tools(&mut self, message: &Message, width: usize, expanded: bool, color: Color) {
        // Reuse the reply's bottom padding above the first call. Consecutive
        // calls share a block, with padding outside the four-row preview.
        if self.ends_with_tool {
            self.rows.pop();
        } else if self.rows.is_empty() {
            self.rows.push(agent_row(color));
        }
        self.ends_with_tool = true;
        let mut rows = Vec::new();
        // Reserve two cells inside the message bar for the overflow marker.
        render_tool(&mut rows, message, width.saturating_sub(4).max(2), expanded);
        for mut row in rows {
            row.spans.insert(0, "▎ ".fg(color).bg(AGENT_BG));
            row.spans.insert(1, "  ".into());
            self.rows.push(row.bg(TOOL_BG));
            if !expanded {
                self.tool_rows.push_back(self.rows.len() - 1);
            }
        }
        self.rows.push(agent_row(color));

        if self.tool_rows.len() > TOOL_ROWS {
            while self.tool_rows.len() > TOOL_ROWS {
                let first = self.tool_rows.pop_front().unwrap();
                // When the last row of an older block rolls away, its
                // padding goes with it. Leave intervening reply text intact.
                let remove = if self.tool_rows[0] == first + 1 {
                    first..first + 1
                } else {
                    first - 1..first + 2
                };
                let count = remove.len();
                self.rows.drain(remove);
                for index in &mut self.tool_rows {
                    *index -= count;
                }
            }
            self.rows[self.tool_rows[0]].spans[1] = "… ".fg(color);
        }
    }
}

fn render(
    lines: &mut Vec<Line<'static>>,
    sections: &mut Vec<AgentSection>,
    message: &Message,
    width: usize,
    expanded: bool,
    roster: &[Participant],
) {
    let flush = |sections: &mut Vec<AgentSection>, lines: &mut Vec<Line<'static>>| {
        for section in sections.drain(..) {
            section.finish(lines);
        }
    };
    match message {
        Message::User(text) => {
            flush(sections, lines);
            lines.push(user_row());
            lines.push(user_row() + "You".fg(IRIS).bold());
            for line in wrap(text, width) {
                let mut row = user_row();
                row.spans
                    .extend(group::highlight(&line, roster, Style::new().fg(TEXT)));
                lines.push(row);
            }
            lines.push(user_row());
            lines.push(Line::default());
        }
        Message::Notice(text) => {
            flush(sections, lines);
            for line in wrap(text, width) {
                lines.push(Line::from(vec!["· ".fg(GOLD), line.fg(GOLD)]));
            }
            lines.push(Line::default());
        }
        Message::Assistant(answer) => {
            let color = agent_color(answer.participant.as_deref(), roster);
            // In compact mode keep other participants' tool-only sections
            // open until their replies arrive. Only the first section can
            // contain committed text.
            let mut section = match sections
                .iter()
                .position(|s| s.continues(&answer.participant))
            {
                Some(i) => sections.remove(i),
                None => AgentSection::new(&answer.participant, width, color),
            };
            if expanded {
                flush(sections, lines);
            } else if sections.first().is_some_and(|s| s.has_reply) {
                sections.remove(0).finish(lines);
            }
            section.heading.clear();
            speaker(&mut section.heading, answer, width, color);
            section.has_reply = true;
            section.ends_with_tool = false;
            ReplyLayout::default().append(&mut section.rows, answer, width, roster);
            sections.insert(0, section);
        }
        Message::Tool { participant, .. }
        | Message::Background {
            task: BackgroundTask { participant, .. },
            ..
        } => {
            let color = agent_color(participant.as_deref(), roster);
            // Compact concurrent calls independently. Expanded mode follows
            // journal order even when participants alternate on every call.
            if expanded
                && sections
                    .last()
                    .is_some_and(|s| &s.participant != participant)
            {
                flush(sections, lines);
            }
            let section = match sections.iter_mut().find(|s| &s.participant == participant) {
                Some(section) => section,
                None => {
                    sections.push(AgentSection::new(participant, width, color));
                    sections.last_mut().unwrap()
                }
            };
            section.tools(message, width, expanded, color);
        }
    }
}

fn render_tool(lines: &mut Vec<Line<'static>>, message: &Message, width: usize, expanded: bool) {
    match message {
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
            call,
            task_id,
            output,
            failed,
            ..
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
        _ => unreachable!("expected a tool call or background result"),
    }
}

fn tool_output(
    lines: &mut Vec<Line<'static>>,
    output: &str,
    width: usize,
    expanded: bool,
    failed: bool,
) {
    if !expanded && !failed {
        return;
    }
    let output = if expanded { output } else { output.trim_end() };
    if !expanded && output.is_empty() {
        return;
    }
    let output = wrap(output, width);
    let skip = if expanded {
        0
    } else {
        // Keep the failed call visible above the end of its error.
        output
            .len()
            .saturating_sub(TOOL_ROWS.saturating_sub(lines.len()))
    };
    for (i, line) in output.into_iter().enumerate().skip(skip) {
        let marker = if skip > 0 && i == skip {
            "… ".fg(MUTED)
        } else {
            "│ ".fg(EDGE)
        };
        lines.push(Line::from(vec![
            marker,
            line.fg(if failed { CORAL } else { MUTED }),
        ]));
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
    participant: Option<String>,
    heading: Vec<Line<'static>>,
    lines: Vec<Line<'static>>,
}

impl LiveReply {
    fn append(&mut self, message: &AssistantMessage, width: usize, roster: &[Participant]) {
        if self.heading.is_empty() {
            self.participant = message.participant.clone();
            let color = agent_color(self.participant.as_deref(), roster);
            speaker(&mut self.heading, message, width, color);
        }
        self.layout.append(&mut self.lines, message, width, roster);
    }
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
        let color = agent_color(message.participant.as_deref(), roster);
        if self.rendered != 0 {
            lines.truncate(self.complete_rows);
        }
        let rest = &message.text[self.complete_bytes..];
        let (complete, tail) = rest.split_at(rest.rfind('\n').map_or(0, |i| i + 1));
        for raw in complete.lines() {
            self.fenced = assistant_line(lines, raw, self.fenced, width, roster, color);
        }
        self.complete_bytes += complete.len();
        self.complete_rows = lines.len();
        self.rendered = message.text.len();
        if !tail.is_empty() {
            // An unfinished fence may still become a different line.
            assistant_line(lines, tail, self.fenced, width, roster, color);
        }
        // Keep the padding out of complete_rows so it moves with the stream.
        lines.push(agent_row(color));
    }
}

fn speaker(lines: &mut Vec<Line<'static>>, message: &AssistantMessage, width: usize, color: Color) {
    let (label, detail) = if let Some(name) = message.participant.as_deref() {
        (name, message.display_name.as_str())
    } else {
        message
            .display_name
            .split_once(" · ")
            .unwrap_or((&message.display_name, ""))
    };
    lines.push(agent_row(color));
    let mut heading = agent_row(color) + fit(label, width).fg(color).bold();
    if detail.is_empty() {
        lines.push(heading);
    } else if heading.width() + 3 + detail.width() <= width + 2 {
        heading.push_span(format!(" · {detail}").fg(MUTED));
        lines.push(heading);
    } else {
        lines.push(heading);
        for part in wrap(detail, width) {
            lines.push(agent_row(color) + part.fg(MUTED));
        }
    }
}

fn assistant_line(
    lines: &mut Vec<Line<'static>>,
    raw: &str,
    fenced: bool,
    width: usize,
    roster: &[Participant],
    color: Color,
) -> bool {
    if let Some(lang) = raw.trim_start().strip_prefix("```") {
        let edge = if fenced { "╰─" } else { "╭─" };
        let mut line = agent_row(color) + edge.fg(FIELD_EDGE);
        if !lang.is_empty() {
            line.push_span(format!(" {lang}").fg(MUTED));
        }
        lines.push(line);
        return !fenced;
    }
    let heading = !fenced && raw.starts_with('#');
    let raw = if heading {
        raw.trim_start_matches('#').trim_start()
    } else {
        raw
    };
    if !fenced && !heading && (raw.contains(['`', '@']) || raw.contains("**")) {
        inline(lines, raw, width, roster, color);
    } else if fenced {
        for part in wrap(raw, width.saturating_sub(2).max(2)) {
            lines.push(agent_row(color) + "│ ".fg(FIELD_EDGE) + part.fg(BLUE));
        }
    } else {
        for part in wrap(raw, width) {
            let text = if heading {
                part.fg(ACCENT).bold()
            } else {
                part.fg(TEXT)
            };
            lines.push(agent_row(color) + text);
        }
    }
    fenced
}

// Parse before wrapping so hidden delimiters don't occupy cells or split at a margin.
fn inline(
    lines: &mut Vec<Line<'static>>,
    raw: &str,
    width: usize,
    roster: &[Participant],
    color: Color,
) {
    let mut row = agent_row(color);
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
            lines.push(std::mem::replace(&mut row, agent_row(color)));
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
