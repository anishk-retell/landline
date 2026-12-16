use std::{collections::HashMap, io::ErrorKind, path::Path, time::Duration};

use anyhow::{Context, Result};
use clap::ValueEnum;
use rusqlite::{Connection, OpenFlags, OptionalExtension};

use crate::{config::new_file, providers::ProviderId};

// This database is shared by sessions. Conversation data stays in the journal.
pub struct State(Connection);

impl State {
    pub fn open(root: &Path) -> Result<Self> {
        let path = root.join("state.sqlite3");
        // Use the same private file mode as the config and session journals.
        match new_file(&path) {
            Ok(file) => drop(file),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(error).with_context(|| format!("Creating {}", path.display()));
            }
        }
        let db = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .with_context(|| format!("Opening {}", path.display()))?;
        db.busy_timeout(Duration::from_millis(150))?;
        db.execute(
            "CREATE TABLE IF NOT EXISTS kv (
                key TEXT PRIMARY KEY NOT NULL,
                value TEXT NOT NULL
             ) STRICT, WITHOUT ROWID",
            [],
        )?;
        Ok(Self(db))
    }

    fn get(&self, key: &str) -> rusqlite::Result<Option<String>> {
        self.0
            .query_row("SELECT value FROM kv WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        self.0.execute(
            "INSERT INTO kv (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value
             WHERE kv.value <> excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    pub fn last_models(&self) -> Result<HashMap<ProviderId, String>> {
        let mut models = HashMap::new();
        for provider in ProviderId::all() {
            if let Some(model) = self.get(&model_key(provider))? {
                models.insert(provider, model);
            }
        }
        Ok(models)
    }

    pub fn remember_model(&self, provider: ProviderId, model: &str) -> Result<()> {
        self.set(&model_key(provider), model)
    }
}

fn model_key(provider: ProviderId) -> String {
    // Use the stable --provider spelling, independent of its display label.
    let id = provider
        .to_possible_value()
        .expect("provider has a CLI name");
    format!("last_model_used_{}", id.get_name())
}
