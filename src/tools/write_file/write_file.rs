use std::{
    fs::{self, Permissions},
    io::Write,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
};

use anyhow::{Context, Result};
use serde_json::Value;

use crate::{agent::Agent, tools};

pub async fn run(agent: &Agent, args: &Value) -> Result<String> {
    let path = tools::path(agent, args)?;
    let content = tools::string(args, "content")?.to_owned();
    let append = match args.get("append") {
        None => false,
        Some(v) => v.as_bool().context("append must be a boolean")?,
    };
    tokio::task::spawn_blocking(move || {
        write(&path, content.as_bytes(), append)
            .with_context(|| format!("Writing {}", path.display()))?;
        Ok(format!(
            "Wrote {} bytes to {}",
            content.len(),
            path.display()
        ))
    })
    .await?
}

fn write(path: &Path, bytes: &[u8], append: bool) -> Result<()> {
    let parent = path.parent().context("Expected a file path")?;
    fs::create_dir_all(parent)?;
    if append {
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?
            .write_all(bytes)?;
        return Ok(());
    }
    let permissions = match fs::symlink_metadata(path) {
        // Replacing a link would break its relationship with the target.
        Ok(meta) if meta.is_symlink() || meta.nlink() > 1 => return Ok(fs::write(path, bytes)?),
        Ok(meta) => {
            anyhow::ensure!(meta.is_file(), "Expected a regular file");
            Some(meta.permissions())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    // Stage in the destination directory. A cancelled turn or failed write
    // must not leave an existing source file truncated.
    let mut pending = tempfile::Builder::new()
        .prefix(".landline-")
        .permissions(
            permissions
                .clone()
                .unwrap_or_else(|| Permissions::from_mode(0o666)),
        )
        .tempfile_in(parent)?;
    pending.write_all(bytes)?;
    if let Some(mode) = permissions {
        pending.as_file().set_permissions(mode)?;
    }
    pending.persist(path)?;
    Ok(())
}
