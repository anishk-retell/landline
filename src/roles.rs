use std::{
    fs::{self, Permissions},
    io::{ErrorKind, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    config::{new_file, private_dir},
    prompts,
};

const ROLE_DIR: &str = "role";
const CONFIG: &str = "role_config.toml";
const SOUL: &str = "SOUL.md";

#[derive(Serialize, Deserialize)]
struct RoleConfig {
    name: String,
}

// Listing roles reads only their small config files. The selected role's
// instructions are a separate snapshot, shared for the lifetime of a turn.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    id: String,
}

pub struct Role {
    pub profile: Profile,
    pub soul: String,
}

#[derive(Default)]
pub struct Catalog {
    pub profiles: Vec<Profile>,
    pub warnings: Vec<String>,
}

pub fn normalize(name: &str) -> Result<String> {
    ensure!(
        !name.contains(['/', '\\']) && !name.contains(char::is_control),
        "Use a single-line role name without path separators"
    );
    let id = name
        .to_lowercase()
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    ensure!(
        !id.is_empty(),
        "Include a letter or number in the role name"
    );
    ensure!(id.len() <= 255, "Use a shorter role name");
    Ok(id)
}

fn check_directory(path: &Path) -> Result<()> {
    ensure!(
        path.symlink_metadata()
            .with_context(|| format!("Opening {}", path.display()))?
            .is_dir(),
        "Expected a directory at {}",
        path.display()
    );
    Ok(())
}

fn prepare_role_dir(root: &Path) -> Result<PathBuf> {
    let parent = private_dir(&root.join(ROLE_DIR))?;
    check_directory(&parent)?;
    Ok(parent)
}

fn read_file(path: &Path) -> Result<String> {
    ensure!(
        path.symlink_metadata()
            .with_context(|| format!("Opening {}", path.display()))?
            .is_file(),
        "Expected a regular file at {}",
        path.display()
    );
    fs::read_to_string(path).with_context(|| format!("Reading {}", path.display()))
}

impl Profile {
    // Profiles in saved group rosters must obey the same path and display
    // rules as profiles read directly from a role directory.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            normalize(&self.name)? == self.id,
            "Role name and directory do not match"
        );
        Ok(())
    }

    pub fn create(root: &Path, name: &str) -> Result<Self> {
        let name = name.trim();
        let id = normalize(name)?;
        let parent = prepare_role_dir(root)?;
        let dir = parent.join(&id);
        match dir.symlink_metadata() {
            Ok(_) => bail!("The directory {id} already exists. Choose another name."),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("Checking {}", dir.display())),
        }
        let config = RoleConfig {
            name: name.to_owned(),
        };
        // Publish both files in one rename. Parallel creators cannot replace
        // an existing nonempty role, and failed writes leave no partial role.
        let staged = tempfile::Builder::new()
            .prefix(".role-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(&parent)?;
        new_file(&staged.path().join(SOUL))?.write_all(prompts::initial_soul(name).as_bytes())?;
        new_file(&staged.path().join(CONFIG))?.write_all(toml::to_string(&config)?.as_bytes())?;
        fs::rename(staged.path(), &dir)
            .with_context(|| format!("Creating role in {}", dir.display()))?;
        Ok(Self {
            name: config.name,
            id,
        })
    }

    fn read(parent: &Path, id: &str) -> Result<Self> {
        // Session metadata is untrusted. Validate the identifier before using
        // it as a path, even when the session came from this machine.
        ensure!(normalize(id)? == id, "Invalid role directory name");
        let dir = parent.join(id);
        check_directory(&dir)?;
        let path = dir.join(CONFIG);
        let config: RoleConfig = toml::from_str(&read_file(&path)?)
            .with_context(|| format!("Reading {}", path.display()))?;
        let profile = Self {
            name: config.name,
            id: id.to_owned(),
        };
        profile
            .validate()
            .with_context(|| format!("Reading {}", path.display()))?;
        Ok(profile)
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn soul_path(&self, root: &Path) -> PathBuf {
        root.join(ROLE_DIR).join(&self.id).join(SOUL)
    }

    pub fn workspace(&self, root: &Path) -> Result<PathBuf> {
        let parent = private_dir(&root.join("role_workspaces"))?;
        check_directory(&parent)?;
        let path = private_dir(&parent.join(&self.id))?;
        check_directory(&path)?;
        Ok(path)
    }
}

impl Role {
    pub fn load(root: &Path, id: &str) -> Result<Self> {
        let parent = root.join(ROLE_DIR);
        check_directory(&parent)?;
        let profile = Profile::read(&parent, id)?;
        let soul = read_file(&profile.soul_path(root))?;
        Ok(Self { profile, soul })
    }
}

pub fn discover(root: &Path) -> Result<Catalog> {
    let mut catalog = Catalog::default();
    let parent = prepare_role_dir(root)?;
    for entry in fs::read_dir(&parent)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(id) = name.to_str() else { continue };
        if id.starts_with('.') || !entry.file_type()?.is_dir() {
            continue;
        }
        let config = entry.path().join(CONFIG);
        match config.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => {
                catalog.warnings.push(format!("{}: {e}", config.display()));
                continue;
            }
            Ok(_) => {}
        }
        match Profile::read(&parent, id) {
            Ok(profile) => catalog.profiles.push(profile),
            Err(e) => catalog.warnings.push(format!("{e:#}")),
        }
    }
    catalog.profiles.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(catalog)
}
