use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Seek, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::config::{new_file, private_dir};

const RETENTION: Duration = Duration::from_secs(90 * 86400);

#[derive(Serialize, Deserialize)]
pub struct Header {
    pub id: Uuid,
    pub cwd: PathBuf,
    pub title: String,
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

// Only inspect headers in the picker. Never treat an unrelated file as a session.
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
        let Ok(header) = read_header(&mut BufReader::new(&file)) else {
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

#[derive(Serialize, Deserialize, Debug)]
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
        call: Call,
        output: String,
        failed: bool,
    },
    Notice(String),
}

impl Message {
    pub fn size(&self) -> usize {
        match self {
            Self::User(text) | Self::Notice(text) => text.len(),
            Self::Assistant(message) => message.text.len(),
            Self::Tool { call, output, .. } => output.len() + call.arguments.to_string().len(),
        }
    }
}

#[derive(Serialize, Deserialize)]
enum Record {
    Message(Message),
    Summary { through: usize, text: String },
    Role(Option<String>),
}

#[derive(Default, Clone)]
pub struct Snapshot {
    pub through: usize,
    pub summary: String,
    pub messages: Vec<Arc<Message>>,
}

struct Journal {
    path: PathBuf,
    header: Header,
    file: Option<File>,
}

impl Journal {
    fn write(&mut self, record: &Record) -> Result<()> {
        let mut data = serde_json::to_vec(record)?;
        data.push(b'\n');
        if self.file.is_none() {
            if let Record::Message(Message::User(text)) = record {
                self.header.title = text
                    .chars()
                    .take(100)
                    .map(|ch| if ch.is_whitespace() { ' ' } else { ch })
                    .collect();
            }
            let mut file = new_file(&self.path)?;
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

pub struct History {
    journal: Journal,
    messages: Vec<Arc<Message>>,
    summary: String,
    through: usize,
    active_bytes: usize,
}

impl History {
    pub fn new(root: &Path, id: Uuid, cwd: PathBuf) -> Self {
        Self::with_header(
            path(root, id),
            Header {
                id,
                cwd,
                title: String::new(),
                role: None,
            },
        )
    }

    fn with_header(path: PathBuf, header: Header) -> Self {
        Self {
            journal: Journal {
                path,
                header,
                file: None,
            },
            messages: Vec::new(),
            summary: String::new(),
            through: 0,
            active_bytes: 0,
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
            header.id == id && header.cwd == selected.cwd,
            "The session changed since it was selected"
        );
        ensure!(
            header.cwd.is_dir(),
            "Directory is unavailable: {}",
            header.cwd.display()
        );
        let mut history = Self::with_header(path, header);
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
                Record::Message(message) => history.messages.push(Arc::new(message)),
                Record::Role(role) => history.journal.header.role = role,
                Record::Summary { through, text } => {
                    ensure!(
                        through <= history.messages.len(),
                        "Invalid summary position"
                    );
                    history.through = through;
                    history.summary = text;
                }
            }
        }
        file.set_modified(SystemTime::now())?;
        history.journal.file = Some(file);
        history.recount();
        Ok(history)
    }

    pub fn is_new(&self) -> bool {
        self.journal.file.is_none()
    }

    pub fn all(&self) -> &[Arc<Message>] {
        &self.messages
    }

    pub fn role(&self) -> Option<&str> {
        self.journal.header.role.as_deref()
    }

    pub fn set_role(&mut self, role: Option<&str>) -> Result<()> {
        if self.role() == role {
            return Ok(());
        }
        // The first message creates the journal. Subsequent role changes are
        // metadata and never count toward messages or summary boundaries.
        let role = role.map(str::to_owned);
        if self.journal.file.is_some() {
            self.journal.write(&Record::Role(role.clone()))?;
        }
        self.journal.header.role = role;
        Ok(())
    }

    pub fn updated_context(&self, through: usize) -> Option<Snapshot> {
        (self.through != through).then(|| self.snapshot())
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            through: self.through,
            summary: self.summary.clone(),
            messages: self.messages[self.through..].to_vec(),
        }
    }

    pub fn append(&mut self, message: Message) -> Result<Arc<Message>> {
        let record = Record::Message(message);
        self.journal.write(&record)?;
        let Record::Message(message) = record else {
            unreachable!()
        };
        self.active_bytes += message.size();
        let message = Arc::new(message);
        self.messages.push(message.clone());
        Ok(message)
    }

    pub fn begin_summary(&self, threshold: usize, force: bool) -> Option<(usize, Snapshot)> {
        if !force && self.active_bytes < threshold {
            return None;
        }
        // Keep recent messages verbatim, including the most recent action. New
        // arrivals can only extend this tail while the summary is in flight.
        let mut end = self.messages.len();
        if !force {
            let mut retained = 0;
            while end > self.through + 1 && retained < threshold / 5 {
                end -= 1;
                retained += self.messages[end].size();
            }
            end = end.min(self.messages.len().saturating_sub(1));
        }
        if end <= self.through {
            return None;
        }
        Some((
            end,
            Snapshot {
                through: self.through,
                summary: self.summary.clone(),
                messages: self.messages[self.through..end].to_vec(),
            },
        ))
    }

    pub fn finish_summary(&mut self, through: usize, text: String) -> Result<()> {
        ensure!(!text.trim().is_empty(), "The summary was empty");
        self.journal.write(&Record::Summary {
            through,
            text: text.clone(),
        })?;
        self.summary = text;
        self.through = through;
        self.recount();
        Ok(())
    }

    fn recount(&mut self) {
        self.active_bytes = self.messages[self.through..].iter().map(|m| m.size()).sum();
    }
}
