use std::{
    collections::HashMap,
    fs::{self, File},
    io::{BufRead, BufReader, Seek, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tempfile::NamedTempFile;
use uuid::Uuid;

use crate::{
    config::{new_file, private_dir},
    group::{ChatKind, Participant, validate_name},
};

const RETENTION: Duration = Duration::from_secs(90 * 86400);

#[derive(Clone, Serialize, Deserialize)]
pub struct Header {
    pub id: Uuid,
    pub cwd: PathBuf,
    pub title: String,
    #[serde(default)]
    custom_title: bool,
    #[serde(default)]
    pub kind: ChatKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role: Option<String>,
}

pub struct Listing {
    pub header: Header,
    pub modified: SystemTime,
}

fn path(root: &Path, id: Uuid) -> PathBuf {
    root.join("sessions").join(format!("{id}.jsonl"))
}

pub fn workspace(root: &Path, id: Uuid) -> PathBuf {
    root.join("session_workspaces").join(id.to_string())
}

// Identify sessions by their headers. Never treat an unrelated file as a session.
pub fn scan(root: &Path, list: bool) -> Result<Vec<Listing>> {
    let mut sessions = Vec::new();
    for entry in fs::read_dir(private_dir(&root.join("sessions"))?)? {
        let entry = entry?;
        let file_path = entry.path();
        let Some(id) = file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.parse::<Uuid>().ok())
        else {
            continue;
        };
        if file_path != path(root, id) || !entry.file_type()?.is_file() {
            continue;
        }
        let Ok(modified) = entry.metadata().and_then(|m| m.modified()) else {
            continue;
        };
        let expired = modified.elapsed().is_ok_and(|age| age >= RETENTION);
        if !list && !expired {
            continue;
        }
        let Ok(file) = File::open(&file_path) else {
            continue;
        };
        let mut reader = BufReader::new(&file);
        let Ok(mut header) = read_header(&mut reader) else {
            continue;
        };
        if header.id != id {
            continue;
        }
        if expired && file.try_lock().is_ok() && file.metadata()?.modified()? == modified {
            let dir = workspace(root, id);
            match fs::remove_dir_all(&dir) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e).with_context(|| format!("Cleaning {}", dir.display())),
            }
            fs::remove_file(file_path)?;
        } else if list {
            // Inviting the first agent creates the journal before the chat
            // has a topic. Look only at the short opening sequence.
            if header.kind == ChatKind::Group
                && !header.custom_title
                && let Some(title) = group_title(reader)
            {
                header.title = title;
            }
            sessions.push(Listing { header, modified });
        }
    }
    sessions.sort_by_key(|s| std::cmp::Reverse(s.modified));
    Ok(sessions)
}

fn read_header(reader: &mut impl BufRead) -> Result<Header> {
    let mut line = String::new();
    reader.read_line(&mut line)?;
    Ok(serde_json::from_str(&line)?)
}

fn title(text: &str) -> String {
    text.chars()
        .take(100)
        .map(|ch| if ch.is_whitespace() { ' ' } else { ch })
        .collect()
}

fn group_title(reader: impl BufRead) -> Option<String> {
    for line in reader.take(64 * 1024).lines() {
        match serde_json::from_str::<Record>(&line.ok()?).ok()? {
            Record::Participant(_) => continue,
            Record::Message(Message::User(input)) => return Some(title(&input)),
            _ => break,
        }
    }
    None
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct BackgroundTask {
    pub id: Uuid,
    pub participant: Option<String>,
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<Participant>,
    pub detail: String,
}

impl BackgroundTask {
    pub fn result(self, result: Result<String>) -> Message {
        let (output, status) = match result {
            Ok(output) => (output, BackgroundStatus::Completed),
            Err(error) => (format!("{error:#}"), BackgroundStatus::Failed),
        };
        Message::Background {
            task: self,
            output,
            status,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum BackgroundStatus {
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Call {
    pub id: String,
    #[serde(deserialize_with = "read_tool_name")]
    pub name: String,
    pub arguments: Value,
}

// Normalize old calls for both the transcript and future provider requests.
// The original journal stays intact.
fn read_tool_name<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let name = String::deserialize(deserializer)?;
    Ok(if name == "submit_command" {
        crate::tools::SHELL_COMMAND.to_owned()
    } else {
        name
    })
}

#[derive(Default, Serialize, Deserialize, Debug)]
pub struct AssistantMessage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub participant: Option<String>,
    pub display_name: String,
    pub text: String,
}

// Older sessions stored only the answer text. Their original model is
// unknown, so keep their old label even after a different model is selected.
fn read_assistant<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<AssistantMessage, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        Named(AssistantMessage),
        Legacy(String),
    }
    Ok(match Stored::deserialize(deserializer)? {
        Stored::Named(message) => message,
        Stored::Legacy(text) => AssistantMessage {
            participant: None,
            display_name: "LANDLINE".to_owned(),
            text,
        },
    })
}

#[derive(Serialize, Deserialize, Debug)]
pub enum Message {
    User(String),
    Assistant(#[serde(deserialize_with = "read_assistant")] AssistantMessage),
    Tool {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        participant: Option<String>,
        call: Call,
        #[serde(skip_serializing_if = "Option::is_none")]
        task_id: Option<Uuid>,
        output: String,
        failed: bool,
    },
    Background {
        task: BackgroundTask,
        output: String,
        status: BackgroundStatus,
    },
    Notice(String),
}

impl Message {
    pub fn in_transcript(&self) -> bool {
        match self {
            Self::Background { task, .. } => task.tool != crate::tools::SPAWN_SUBAGENT,
            Self::Tool { call, .. } => !matches!(
                call.name.as_str(),
                crate::tools::READ_SUBAGENT | crate::tools::SEND_SUBAGENT
            ),
            _ => true,
        }
    }

    fn is_background_result(&self) -> bool {
        matches!(self, Self::Background { status, .. } if *status != BackgroundStatus::Cancelled)
    }

    fn visible_to(&self, viewer: Option<&str>) -> bool {
        match self {
            Self::Tool { participant, .. } => participant.as_deref() == viewer,
            Self::Background { task, .. } => task.participant.as_deref() == viewer,
            Self::Notice(_) => viewer.is_none(),
            Self::User(_) | Self::Assistant(_) => true,
        }
    }

    pub fn size(&self) -> usize {
        match self {
            Self::User(text) | Self::Notice(text) => text.len(),
            Self::Assistant(message) => message.text.len(),
            Self::Background { task, output, .. } => task.detail.len() + output.len(),
            Self::Tool { call, output, .. } => output.len() + call.arguments.to_string().len(),
        }
    }
}

#[derive(Serialize, Deserialize)]
enum Record {
    Message(Message),
    // Display only. Neither model snapshots nor summary offsets include these.
    SubagentReply {
        id: Uuid,
        #[serde(default)]
        parent: bool,
        reply: AssistantMessage,
    },
    Summary {
        through: usize,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        participant: Option<String>,
    },
    Participant(Participant),
    Role(Option<String>),
}

#[derive(Default, Clone)]
pub struct Snapshot {
    pub viewer: Option<String>,
    pub through: usize,
    pub summary: String,
    pub messages: Vec<Arc<Message>>,
}

struct Journal {
    path: Option<PathBuf>,
    header: Header,
    file: Option<File>,
}

impl Journal {
    fn write(&mut self, record: &Record) -> Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        // Keep one journal position per message for summary boundaries.
        // The viewer stores individual replies separately from the model report.
        let mut data = match record {
            Record::Message(message @ Message::Background { task, status, .. })
                if !message.in_transcript() =>
            {
                serde_json::to_vec(&Record::Message(Message::Background {
                    task: task.clone(),
                    status: *status,
                    output: crate::prompts::PRIVATE_REPORT_EXPIRED.into(),
                }))?
            }
            Record::Message(Message::Tool {
                participant,
                call,
                task_id,
                failed,
                ..
            }) if call.name == crate::tools::READ_SUBAGENT && !failed => {
                serde_json::to_vec(&Record::Message(Message::Tool {
                    participant: participant.clone(),
                    call: call.clone(),
                    task_id: *task_id,
                    output: crate::prompts::PRIVATE_REPORT_EXPIRED.into(),
                    failed: false,
                }))?
            }
            _ => serde_json::to_vec(record)?,
        };
        data.push(b'\n');
        if self.file.is_none() {
            if let Record::Message(Message::User(text)) = record {
                self.header.title = title(text);
            } else if let Record::Participant(person) = record {
                self.header.title = format!("With @{}", person.name);
            }
            let mut file = new_file(path)?;
            file.try_lock()?;
            serde_json::to_writer(&file, &self.header)?;
            file.write_all(b"\n")?;
            self.file = Some(file);
        }
        let file = self.file.as_mut().unwrap();
        let start = file.stream_position()?;
        if let Err(error) = file.write_all(&data) {
            // A failed append must not corrupt the next complete JSON record.
            file.set_len(start)?;
            file.seek(std::io::SeekFrom::Start(start))?;
            return Err(error.into());
        }
        Ok(())
    }
}

struct ChildMessage {
    parent: bool,
    message: Arc<Message>,
}

pub struct History {
    journal: Journal,
    messages: Vec<Arc<Message>>,
    participants: Vec<Participant>,
    child_messages: HashMap<Uuid, Vec<ChildMessage>>,
    // Summary boundaries are indices into the complete journal. Each reader
    // counts only visible bytes and has its own private summary.
    windows: HashMap<Option<String>, Window>,
}

#[derive(Default)]
struct Window {
    summary: String,
    through: usize,
    active_bytes: usize,
    // Journal results immediately, but keep them out of earlier turns and
    // summaries until the controller starts their private follow-up.
    pending_from: Option<usize>,
}

impl History {
    pub fn new(root: &Path, id: Uuid, cwd: PathBuf, kind: ChatKind) -> Self {
        Self::with_header(
            Some(path(root, id)),
            Header {
                id,
                cwd,
                kind,
                title: String::new(),
                custom_title: false,
                role: None,
            },
        )
    }

    // Private tool calls and summaries never enter the session file.
    pub fn private(id: Uuid, cwd: PathBuf) -> Self {
        Self::with_header(
            None,
            Header {
                id,
                cwd,
                kind: ChatKind::Normal,
                title: String::new(),
                custom_title: false,
                role: None,
            },
        )
    }

    fn with_header(path: Option<PathBuf>, header: Header) -> Self {
        let mut windows = HashMap::new();
        if header.kind == ChatKind::Normal {
            windows.insert(None, Window::default());
        }
        Self {
            journal: Journal {
                path,
                header,
                file: None,
            },
            messages: Vec::new(),
            participants: Vec::new(),
            child_messages: HashMap::new(),
            windows,
        }
    }

    pub fn resume(root: &Path, selected: &Header) -> Result<Self> {
        let id = selected.id;
        let path = path(root, id);
        let mut file = File::options().read(true).write(true).open(&path)?;
        file.try_lock()
            .context("This session is already open in another terminal")?;
        let mut reader = BufReader::new(&mut file);
        let header = read_header(&mut reader)?;
        ensure!(
            header.id == id && header.cwd == selected.cwd && header.kind == selected.kind,
            "The session changed since it was selected"
        );
        ensure!(
            header.cwd.is_dir(),
            "Directory is unavailable: {}",
            header.cwd.display()
        );
        let mut history = Self::with_header(Some(path), header);
        let mut line = Vec::new();
        loop {
            line.clear();
            if reader.read_until(b'\n', &mut line)? == 0 {
                break;
            }
            if !line.ends_with(b"\n") {
                // A crash can leave an incomplete final record. Keep all complete records.
                let end = reader.stream_position()? - line.len() as u64;
                reader.get_mut().set_len(end)?;
                reader.seek(std::io::SeekFrom::Start(end))?;
                break;
            }
            match serde_json::from_slice(&line).context("Invalid session record")? {
                Record::Message(message) => {
                    history.check_author(&message)?;
                    history.messages.push(Arc::new(message));
                }
                Record::SubagentReply { id, parent, reply } => {
                    history.push_child_message(id, parent, reply)
                }
                Record::Role(role) => history.journal.header.role = role,
                Record::Participant(person) => {
                    history.check_participant(&person)?;
                    history.register(person, Window::default());
                }
                Record::Summary {
                    through,
                    text,
                    participant,
                } => {
                    let window = history
                        .windows
                        .get_mut(&participant)
                        .context("Unknown summary owner")?;
                    ensure!(
                        through >= window.through && through <= history.messages.len(),
                        "Invalid summary position"
                    );
                    window.through = through;
                    window.summary = text;
                }
            }
        }
        file.set_modified(SystemTime::now())?;
        history.journal.file = Some(file);
        history.recount();
        Ok(history)
    }

    pub fn rename(&mut self, name: &str) -> Result<()> {
        let journal = &mut self.journal;
        let path = journal
            .path
            .as_ref()
            .context("Private history has no session file")?;
        let header = Header {
            title: name.to_owned(),
            custom_title: true,
            ..journal.header.clone()
        };
        // The picker reads only the header for named sessions. Lock the replacement
        // before publishing it and leave the original append cursor untouched.
        let mut pending = NamedTempFile::new_in(path.parent().unwrap())?;
        pending.as_file().try_lock()?;
        serde_json::to_writer(&mut pending, &header)?;
        pending.write_all(b"\n")?;
        let file = if journal.file.is_some() {
            let mut original = BufReader::new(File::open(path)?);
            original.skip_until(b'\n')?;
            std::io::copy(&mut original, &mut pending)?;
            pending.persist(path)?
        } else {
            pending.persist_noclobber(path)?
        };
        journal.file = Some(file);
        journal.header = header;
        Ok(())
    }

    pub fn is_new(&self) -> bool {
        self.journal.file.is_none()
    }

    pub fn all(&self) -> &[Arc<Message>] {
        &self.messages
    }

    pub fn kind(&self) -> ChatKind {
        self.journal.header.kind
    }

    pub fn participants(&self) -> &[Participant] {
        &self.participants
    }

    fn check_participant(&self, person: &Participant) -> Result<()> {
        ensure!(self.kind() == ChatKind::Group, "This is not a group chat");
        if let Some(role) = &person.role {
            role.validate()?;
        }
        validate_name(&person.name, &self.participants)
    }

    fn register(&mut self, person: Participant, window: Window) {
        self.windows.insert(Some(person.name.clone()), window);
        self.participants.push(person);
    }

    pub fn add_participant(&mut self, person: &Participant) -> Result<()> {
        self.check_participant(person)?;
        self.journal.write(&Record::Participant(person.clone()))?;
        let mut window = Window::default();
        window.recount(Some(&person.name), &self.messages);
        self.register(person.clone(), window);
        Ok(())
    }

    fn check_author(&self, message: &Message) -> Result<()> {
        let author = match message {
            Message::Assistant(answer) => &answer.participant,
            Message::Tool { participant, .. } => participant,
            Message::Background { task, .. } => &task.participant,
            Message::User(_) | Message::Notice(_) => return Ok(()),
        };
        ensure!(self.windows.contains_key(author), "Unknown message author");
        Ok(())
    }

    pub fn role(&self) -> Option<&str> {
        self.journal.header.role.as_deref()
    }

    pub fn set_role(&mut self, role: Option<&str>) -> Result<()> {
        if self.role() == role {
            return Ok(());
        }
        // Role changes are metadata and never count toward summary boundaries.
        let role = role.map(str::to_owned);
        if self.journal.file.is_some() {
            self.journal.write(&Record::Role(role.clone()))?;
        }
        self.journal.header.role = role;
        Ok(())
    }

    pub fn save_child_message(
        &mut self,
        id: Uuid,
        parent: bool,
        reply: AssistantMessage,
    ) -> Result<()> {
        let record = Record::SubagentReply { id, parent, reply };
        self.journal.write(&record)?;
        if let Record::SubagentReply { reply, .. } = record {
            self.push_child_message(id, parent, reply);
        }
        Ok(())
    }

    fn push_child_message(&mut self, id: Uuid, parent: bool, reply: AssistantMessage) {
        self.child_messages
            .entry(id)
            .or_default()
            .push(ChildMessage {
                parent,
                message: Arc::new(Message::Assistant(reply)),
            });
    }

    pub fn child_messages(&self, id: Uuid, from: usize) -> Vec<Arc<Message>> {
        self.child_messages
            .get(&id)
            .and_then(|chat| chat.get(from..))
            .unwrap_or_default()
            .iter()
            .map(|entry| entry.message.clone())
            .collect()
    }

    pub fn child_replies(&self, id: Uuid) -> impl Iterator<Item = &str> {
        self.child_messages
            .get(&id)
            .into_iter()
            .flatten()
            .filter_map(|entry| match entry.message.as_ref() {
                Message::Assistant(reply) if !entry.parent => Some(reply.text.as_str()),
                _ => None,
            })
    }

    pub fn take_background(&mut self, viewer: &Option<String>) -> Vec<Arc<Message>> {
        let Some(start) = self.windows.get_mut(viewer).unwrap().pending_from.take() else {
            return Vec::new();
        };
        self.messages[start..]
            .iter()
            .filter(|message| {
                message.is_background_result() && message.visible_to(viewer.as_deref())
            })
            .cloned()
            .collect()
    }

    pub fn updated_context(&self, viewer: &Option<String>, through: usize) -> Option<Snapshot> {
        (self.windows[viewer].through != through).then(|| self.snapshot(viewer))
    }

    pub fn snapshot(&self, viewer: &Option<String>) -> Snapshot {
        self.snapshot_until(viewer, self.messages.len())
    }

    fn snapshot_until(&self, viewer: &Option<String>, end: usize) -> Snapshot {
        let window = &self.windows[viewer];
        Snapshot {
            viewer: viewer.clone(),
            through: window.through,
            summary: window.summary.clone(),
            messages: self.messages[window.through..end]
                .iter()
                .enumerate()
                .filter_map(|(offset, message)| {
                    if message.is_background_result()
                        && window
                            .pending_from
                            .is_some_and(|start| window.through + offset >= start)
                    {
                        return None;
                    }
                    message.visible_to(viewer.as_deref()).then_some(message)
                })
                .cloned()
                .collect(),
        }
    }

    pub fn append(&mut self, message: Message) -> Result<Arc<Message>> {
        self.check_author(&message)?;
        let record = Record::Message(message);
        self.journal.write(&record)?;
        let Record::Message(message) = record else {
            unreachable!()
        };
        let size = message.size();
        for (viewer, window) in &mut self.windows {
            if message.visible_to(viewer.as_deref()) {
                window.active_bytes += size;
                if message.is_background_result() {
                    window.pending_from.get_or_insert(self.messages.len());
                }
            }
        }
        let message = Arc::new(message);
        self.messages.push(message.clone());
        Ok(message)
    }

    pub fn begin_summary(
        &self,
        viewer: &Option<String>,
        threshold: usize,
        force: bool,
    ) -> Option<(usize, Snapshot)> {
        let window = &self.windows[viewer];
        if !force && window.active_bytes < threshold {
            return None;
        }
        let mut end = window.pending_from.unwrap_or(self.messages.len());
        if !force {
            // Retain at least the latest visible message, even if a different
            // participant made several tool calls after it.
            let mut retained = 0;
            let keep = (threshold / 5).max(1);
            while end > window.through && retained < keep {
                end -= 1;
                let message = &self.messages[end];
                if message.visible_to(viewer.as_deref()) {
                    retained += message.size();
                }
            }
        }
        if end <= window.through {
            return None;
        }
        let snapshot = self.snapshot_until(viewer, end);
        (!snapshot.messages.is_empty()).then_some((end, snapshot))
    }

    pub fn finish_summary(
        &mut self,
        viewer: &Option<String>,
        through: usize,
        text: String,
    ) -> Result<()> {
        ensure!(!text.trim().is_empty(), "The summary was empty");
        ensure!(
            self.windows[viewer].through < through && through <= self.messages.len(),
            "Invalid summary boundary"
        );
        self.journal.write(&Record::Summary {
            through,
            text: text.clone(),
            participant: viewer.clone(),
        })?;
        let window = self.windows.get_mut(viewer).unwrap();
        window.summary = text;
        window.through = through;
        window.recount(viewer.as_deref(), &self.messages);
        Ok(())
    }

    fn recount(&mut self) {
        for (viewer, window) in &mut self.windows {
            window.recount(viewer.as_deref(), &self.messages);
        }
    }
}

impl Window {
    fn recount(&mut self, viewer: Option<&str>, messages: &[Arc<Message>]) {
        self.active_bytes = messages[self.through..]
            .iter()
            .filter(|message| message.visible_to(viewer))
            .map(|message| message.size())
            .sum();
    }
}
