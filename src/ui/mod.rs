mod child_chat;
mod commands;
mod editor;
mod group;
mod picker;
mod selectors;
mod sidebar;
mod signin;
mod theme;
mod transcript;
mod view;

pub use picker::{Choice, pick};

use std::{io, sync::Arc, time::Duration};

use anyhow::Result;
use crossterm::{
    event::{
        DisableBracketedPaste, EnableBracketedPaste, Event, EventStream, KeyCode, KeyEvent,
        KeyEventKind, KeyModifiers, KeyboardEnhancementFlags, MouseEventKind,
        PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    },
    execute,
    style::Print,
};
use futures_util::StreamExt;
use ratatui::{DefaultTerminal, layout::Rect};
use tokio::time;

use crate::{
    awake::Awake,
    context::{Instructions, Skill},
    controller::{Controller, Submission, Update},
    session::Message,
};
use commands::{Dispatch, Palette};
use editor::Editor;
use selectors::Selector;
use signin::Login;
use transcript::Transcript;

pub fn enable_input_modes() -> io::Result<()> {
    // Normal tracking with SGR coordinates reports wheel events without
    // requesting a redraw for every pointer movement like EnableMouseCapture.
    // The keyboard flags distinguish Shift+Enter from plain Enter.
    execute!(
        io::stdout(),
        EnableBracketedPaste,
        Print("\x1b[?1000h\x1b[?1006h"),
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
    )
}

pub fn disable_input_modes() -> io::Result<()> {
    execute!(
        io::stdout(),
        PopKeyboardEnhancementFlags,
        Print("\x1b[?1006l\x1b[?1000l"),
        DisableBracketedPaste
    )
}

// Preserve wheel navigation in focused menus without sending synthetic
// arrow keys to the chat editor.
fn menu_event(event: Event) -> Event {
    if let Event::Mouse(mouse) = event {
        let code = match mouse.kind {
            MouseEventKind::ScrollUp => KeyCode::Up,
            MouseEventKind::ScrollDown => KeyCode::Down,
            _ => return event,
        };
        return Event::Key(KeyEvent::from(code));
    }
    event
}

enum Overlay {
    Help(usize),
    Members { selected: usize },
    Selector(Selector),
    Skills { search: String, selected: usize },
}

impl Overlay {
    fn skills() -> Self {
        Self::Skills {
            search: String::new(),
            selected: 0,
        }
    }
}

fn matching_skills<'a>(instructions: &'a Instructions, search: &str) -> Vec<&'a Skill> {
    let search = search.to_lowercase();
    instructions
        .skills
        .values()
        .filter(|skill| skill.visible && skill.name.to_lowercase().contains(&search))
        .collect()
}

struct App {
    controller: Controller,
    transcript: Transcript,
    sidebar: sidebar::Sidebar,
    child_chat: Option<child_chat::ChildChat>,
    editor: Editor,
    viewport: Rect,
    overlay: Option<Overlay>,
    palette: Palette,
    login: Option<Login>,
    awake: Awake,
    send_blocked: bool,
    status: String,
}

impl App {
    fn new(controller: Controller, previous: Vec<Arc<Message>>) -> Self {
        let mut editor = Editor::default();
        for message in &previous {
            if let Message::User(text) = message.as_ref() {
                editor.remember(text);
            }
        }
        let mut transcript = Transcript::new(previous, controller.env().config.expand_tools);
        for warning in &controller.env().instructions.warnings {
            transcript.note(warning.clone());
        }
        Self {
            controller,
            editor,
            transcript,
            sidebar: sidebar::Sidebar::default(),
            child_chat: None,
            viewport: Rect::default(),
            overlay: None,
            palette: Palette::default(),
            login: None,
            awake: Awake::default(),
            send_blocked: false,
            status: String::new(),
        }
    }

    fn editor_width(&self) -> usize {
        self.viewport.width.saturating_sub(6) as usize
    }

    fn update(&mut self, update: Update) {
        match update {
            Update::Message(message) => self.transcript.messages.push(message),
            Update::Notice(text) => self.transcript.note(text),
            Update::Compacted(result) => match result {
                Ok(count) => self.status = format!("Summarized through message {count}"),
                Err(error) => self.transcript.note(format!(
                    "Couldn't summarize. Kept the previous context. {error:#}"
                )),
            },
        }
    }

    fn submit(&mut self) -> Result<bool> {
        let input = self.editor.text.trim().to_owned();
        if input.is_empty() {
            return Ok(false);
        }
        match self.command(&input)? {
            Dispatch::Quit => return Ok(true),
            Dispatch::Handled => {
                self.editor.take();
                self.palette = Palette::default();
                return Ok(false);
            }
            Dispatch::Chat => {}
        }
        match self.controller.submit(&input)? {
            Submission::Accepted => {}
            Submission::TurnRunning | Submission::Summarizing => {
                self.send_blocked = true;
                return Ok(false);
            }
        }
        self.editor.remember(&input);
        self.transcript.scroll = 0;
        self.status.clear();
        self.editor.take();
        self.palette = Palette::default();
        Ok(false)
    }

    fn key(&mut self, key: KeyEvent) -> Result<bool> {
        use KeyCode::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == Char('d') {
            return Ok(true);
        }
        if key.code == Esc {
            self.child_chat = None;
            return Ok(false);
        }
        if let Some(chat) = &mut self.child_chat {
            chat.key(key.code, self.viewport.height);
            return Ok(false);
        }
        self.status.clear();
        self.send_blocked = false;
        if ctrl && key.code == Char('c') && self.controller.running() {
            self.controller.interrupt();
            return Ok(false);
        }
        if let Some(overlay) = self.overlay.take() {
            match (key.code, overlay) {
                (Char('c'), _) if ctrl => {}
                (_, Overlay::Selector(selector)) => selector.key(self, key)?,
                (_, Overlay::Members { selected }) => self.members_key(selected, key),
                (Char('g'), _) if ctrl => {}
                (F(1), _) => {}
                (code, Overlay::Help(offset)) => {
                    let page = self.viewport.height.saturating_sub(4).max(1) as usize;
                    let offset = match code {
                        Up => offset.saturating_sub(1),
                        Down => offset.saturating_add(1),
                        PageUp => offset.saturating_sub(page),
                        PageDown => offset.saturating_add(page),
                        Home => 0,
                        End => usize::MAX,
                        _ => offset,
                    };
                    self.overlay = Some(Overlay::Help(offset));
                }
                (
                    code,
                    Overlay::Skills {
                        mut search,
                        mut selected,
                    },
                ) => {
                    let skills = matching_skills(&self.controller.env().instructions, &search);
                    match code {
                        Up => selected = selected.saturating_sub(1),
                        Down => selected = (selected + 1).min(skills.len().saturating_sub(1)),
                        Backspace => {
                            search.pop();
                            selected = 0;
                        }
                        Char(ch) => {
                            search.push(ch);
                            selected = 0;
                        }
                        Enter => {
                            if let Some(skill) = skills.get(selected) {
                                self.editor.insert_skill(&skill.name);
                                return Ok(false);
                            }
                        }
                        _ => {}
                    }
                    self.overlay = Some(Overlay::Skills { search, selected });
                }
            }
            return Ok(false);
        }
        if self.sidebar.key(key.code) || self.mention_key(key) || self.palette_key(key) {
            return Ok(false);
        }
        match key.code {
            Char('c') if ctrl && !self.controller.active() => {
                self.editor.take();
                self.palette = Palette::default();
            }
            Char('c' | 'g') if ctrl => {}
            Char('t') if ctrl => self.transcript.toggle(),
            F(1) => self.overlay = Some(Overlay::Help(0)),
            F(2) => self.overlay = Some(Overlay::skills()),
            F(3) if self.controller.group().is_some() => self.open_members(),
            Enter if key.modifiers.is_empty() => return self.submit(),
            _ => {
                self.palette = Palette::default();
                self.editor.key(key, self.editor_width());
            }
        }
        Ok(false)
    }
}

pub async fn run(
    terminal: &mut DefaultTerminal,
    events: &mut EventStream,
    controller: Controller,
    previous: Vec<Arc<Message>>,
) -> Result<()> {
    let mut app = App::new(controller, previous);
    let mut tick = time::interval(Duration::from_millis(50));
    tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    loop {
        for update in app.controller.updates().await {
            app.update(update);
        }
        if let Some(login) = app.login.take() {
            if let Err(error) = app.sign_in(terminal, events, login).await {
                app.status.clear();
                app.transcript.note(format!("Sign-in failed. {error:#}"));
            }
            continue;
        }
        let active = app.controller.active();
        if app
            .controller
            .env()
            .config
            .keep_computer_active_while_agent_running
            && let Err(error) = app.awake.update(active)
        {
            app.transcript
                .note(format!("Could not keep this computer awake: {error:#}"));
        }
        terminal.draw(|frame| view::draw(frame, &mut app))?;
        tokio::select! {
            event = events.next() => {
                let Some(event) = event else { break };
                let event = event?;
                let event = if app.overlay.is_some() || app.child_chat.is_some() { menu_event(event) } else { event };
                match event {
                    Event::Mouse(mouse) if app.overlay.is_none() && app.child_chat.is_none() => {
                        match app.sidebar.mouse(mouse) {
                            sidebar::Click::Sidebar => continue,
                            sidebar::Click::Child(id, name) => {
                                app.child_chat = child_chat::ChildChat::open(id, name, &app.transcript.messages);
                                continue;
                            }
                            sidebar::Click::Chat => {}
                        }
                        let scroll = &mut app.transcript.scroll;
                        match mouse.kind {
                            MouseEventKind::ScrollUp => *scroll = scroll.saturating_add(3),
                            MouseEventKind::ScrollDown => *scroll = scroll.saturating_sub(3),
                            _ => {}
                        }
                    }
                    Event::Key(key) if key.kind != KeyEventKind::Release => match app.key(key) {
                        Ok(true) => break,
                        Ok(false) => {}
                        Err(error) => app.transcript.note(format!("{error:#}")),
                    },
                    Event::Paste(text) if app.child_chat.is_none() => match &mut app.overlay {
                        Some(Overlay::Selector(selector)) => selector.paste(text),
                        None => {
                            app.sidebar.focused = false;
                            app.palette = Palette::default();
                            app.editor.insert(&text);
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            _ = tick.tick(), if active => {}
            _ = app.controller.wait_for_account() => {}
        }
    }
    app.controller.close().await;
    Ok(())
}
