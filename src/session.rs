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
    pub name: String,
    pub arguments: Value,
}

#[derive(Serialize, Deserialize, Debug)]
pub enum Message {
    User(String),
    Assistant(String),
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
            Self::User(text) | Self::Assistant(text) | Self::Notice(text) => text.len(),
            Self::Tool { call, output, .. } => output.len() + call.arguments.to_string().len(),
        }
    }
}

#[derive(Serialize, Deserialize)]
enum Record {
    Message(Message),
    Summary { through: usize, text: String },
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

// A subagent has an in-memory history. Only its result enters the parent journal.
#[derive(Default)]
pub struct History {
    journal: Option<Journal>,
    messages: Vec<Arc<Message>>,
    summary: String,
    through: usize,
    active_bytes: usize,
}

impl History {
    pub fn new(root: &Path, id: Uuid, cwd: PathBuf) -> Self {
        Self {
            journal: Some(Journal {
                path: path(root, id),
                header: Header {
                    id,
                    cwd,
                    title: String::new(),
                },
                file: None,
            }),
            ..Self::default()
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
        let mut history = Self::default();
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
        history.journal = Some(Journal {
            path,
            header,
            file: Some(file),
        });
        history.recount();
        Ok(history)
    }

    pub fn all(&self) -> &[Arc<Message>] {
        &self.messages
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
        if let Some(journal) = &mut self.journal {
            if journal.file.is_none()
                && let Record::Message(Message::User(text)) = &record
            {
                journal.header.title = text
                    .chars()
                    .take(100)
                    .map(|ch| if ch.is_whitespace() { ' ' } else { ch })
                    .collect();
            }
            journal.write(&record)?;
        }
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
        if let Some(journal) = &mut self.journal {
            journal.write(&Record::Summary {
                through,
                text: text.clone(),
            })?;
        }
        self.summary = text;
        self.through = through;
        self.recount();
        Ok(())
    }

    fn recount(&mut self) {
        self.active_bytes = self.messages[self.through..].iter().map(|m| m.size()).sum();
    }
}
