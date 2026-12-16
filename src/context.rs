use std::{
    collections::{BTreeMap, HashSet},
    env, fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    sync::LazyLock,
};

use anyhow::{Context, Result, ensure};
use regex::{Captures, Regex};
use serde::Deserialize;
use uuid::Uuid;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct Metadata {
    name: String,
    description: String,
    disable_model_invocation: bool,
    user_invocable: Option<bool>,
    arguments: Vec<String>,
    context: Option<String>,
}

pub struct Skill {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub automatic: bool,
    pub visible: bool,
    arguments: Vec<String>,
    pub fork: bool,
}

pub struct Invocation {
    pub name: String,
    pub args: String,
}

pub enum Part {
    Text(String),
    Command(String),
}

fn split_document(text: &str) -> (&str, &str) {
    if text.lines().next().is_some_and(|line| line.trim() == "---") {
        let mut offset = text.find('\n').map_or(text.len(), |i| i + 1);
        let start = offset;
        for line in text[start..].split_inclusive('\n') {
            if line.trim() == "---" {
                return (&text[start..offset], &text[offset + line.len()..]);
            }
            offset += line.len();
        }
    }
    ("", text)
}

impl Skill {
    fn read(path: PathBuf, default_name: String) -> Result<Self> {
        // Only the frontmatter and a fallback description belong in the catalog.
        let mut reader = BufReader::new(fs::File::open(&path)?);
        let mut text = String::new();
        let mut in_header = false;
        loop {
            let start = text.len();
            if reader.read_line(&mut text)? == 0 {
                break;
            }
            let line = text[start..].trim();
            if start == 0 && line == "---" {
                in_header = true;
                continue;
            }
            if in_header {
                if line == "---" {
                    in_header = false;
                }
            } else if !line.is_empty() {
                break;
            }
        }
        let (header, body) = split_document(&text);
        let meta: Metadata = if header.is_empty() {
            Metadata::default()
        } else {
            serde_yaml_ng::from_str(header)?
        };
        let description = if meta.description.trim().is_empty() {
            body.trim()
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect()
        } else {
            meta.description
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        };
        let options = path.with_file_name("agents").join("openai.yaml");
        let implicit = if options.is_file() {
            let config: serde_yaml_ng::Value =
                serde_yaml_ng::from_str(&fs::read_to_string(options)?)?;
            config["policy"]["allow_implicit_invocation"]
                .as_bool()
                .unwrap_or(true)
        } else {
            true
        };
        Ok(Self {
            name: if meta.name.trim().is_empty() {
                default_name
            } else {
                meta.name
            },
            description,
            path,
            automatic: implicit && !meta.disable_model_invocation,
            fork: meta.context.as_deref() == Some("fork"),
            visible: meta.user_invocable.unwrap_or(true),
            arguments: meta.arguments,
        })
    }

    pub fn render(&self, args: &str, id: Uuid) -> Result<(Vec<Part>, bool)> {
        static VARIABLE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r"\\?\$(?:ARGUMENTS\[(\d+)\]|(\d+)|([a-zA-Z_][\w-]*)|\{(CLAUDE_SKILL_DIR|CLAUDE_SESSION_ID)\})"
        ).unwrap()
        });
        let document = fs::read_to_string(&self.path)
            .with_context(|| format!("Loading {}", self.path.display()))?;
        let (_, body) = split_document(&document);
        let values = shlex::split(args)
            .unwrap_or_else(|| args.split_whitespace().map(String::from).collect());
        let dir = self.path.parent().unwrap_or(Path::new("."));
        let mut used = false;
        let mut substitute = |source: &str| {
            VARIABLE
                .replace_all(source, |caps: &Captures| {
                    let raw = &caps[0];
                    if let Some(literal) = raw.strip_prefix('\\') {
                        return literal.to_owned();
                    }
                    if let Some(variable) = caps.get(4) {
                        return match variable.as_str() {
                            "CLAUDE_SKILL_DIR" => dir.display().to_string(),
                            _ => id.to_string(),
                        };
                    }
                    let replacement = if let Some(index) = caps.get(1).or_else(|| caps.get(2)) {
                        index
                            .as_str()
                            .parse::<usize>()
                            .ok()
                            .and_then(|i| values.get(i))
                            .map(String::as_str)
                    } else if &caps[3] == "ARGUMENTS" {
                        Some(args)
                    } else {
                        self.arguments
                            .iter()
                            .position(|name| name == &caps[3])
                            .map(|i| values.get(i).map_or("", String::as_str))
                    };
                    used |= replacement.is_some();
                    replacement.unwrap_or(raw).to_owned()
                })
                .into_owned()
        };
        // Recognize command placeholders on the original body only, never on
        // text inserted from arguments or the output of an earlier command.
        static COMMAND: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?ms)^(```![ \t]*\r?\n(.*?)^```[ \t]*\r?$)|(?:^|\s)(!`([^`\n]+)`)")
                .unwrap()
        });
        let mut start = 0;
        let mut parts = Vec::new();
        for captures in COMMAND.captures_iter(body) {
            let (span, command) = if let Some(block) = captures.get(1) {
                (block, &captures[2])
            } else {
                (captures.get(3).unwrap(), &captures[4])
            };
            parts.push(Part::Text(substitute(&body[start..span.start()])));
            parts.push(Part::Command(substitute(command)));
            start = span.end();
        }
        parts.push(Part::Text(substitute(&body[start..])));
        Ok((parts, used))
    }
}

#[derive(Default)]
pub struct Instructions {
    pub files: Vec<(PathBuf, String)>,
    pub skills: BTreeMap<String, Skill>,
    pub warnings: Vec<String>,
}

impl Instructions {
    pub fn discover(home: &Path, cwd: &Path) -> Self {
        let mut result = Self::default();
        let mut dirs: Vec<PathBuf> = [
            "/etc",
            "/etc/landline",
            "/etc/codex",
            "/etc/claude",
            "/etc/claude-code",
            "/Library/Application Support/ClaudeCode",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect();
        dirs.extend([
            home.to_owned(),
            home.join(".agents"),
            env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".codex")),
            env::var_os("CLAUDE_CONFIG_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".claude")),
            home.join(".landline"),
        ]);
        let mut ancestors = Vec::new();
        for dir in cwd.ancestors() {
            if dir == home || dir.parent().is_none() {
                break;
            }
            ancestors.push(dir);
            if dir.join(".git").exists() {
                break;
            }
        }
        for dir in ancestors.into_iter().rev() {
            dirs.push(dir.to_owned());
            for folder in [".agents", ".codex", ".claude", ".landline"] {
                dirs.push(dir.join(folder));
            }
        }
        let mut seen = HashSet::new();
        for dir in dirs {
            let override_file = dir.join("AGENTS.override.md");
            let agents = if override_file.is_file() {
                override_file
            } else {
                dir.join("AGENTS.md")
            };
            for file in [agents, dir.join("CLAUDE.md"), dir.join("CLAUDE.local.md")] {
                if !file.is_file() {
                    continue;
                }
                match fs::read_to_string(&file) {
                    Ok(data) => {
                        let text = data.replace("\r\n", "\n").trim().to_owned();
                        if !text.is_empty()
                            && !result.files.iter().any(|(_, existing)| existing == &text)
                        {
                            result.files.push((file, text));
                        }
                    }
                    Err(e) => result.warnings.push(format!("{}: {e}", file.display())),
                }
            }
            if dir.ends_with(".claude") {
                result.collect(&dir.join("commands"), true, &mut seen);
            }
            result.collect(&dir.join("skills"), false, &mut seen);
        }
        result
    }

    fn collect(&mut self, dir: &Path, legacy: bool, seen: &mut HashSet<PathBuf>) {
        let Ok(real) = dir.canonicalize() else { return };
        if !seen.insert(real) {
            return;
        }
        let file = dir.join("SKILL.md");
        if !legacy && file.is_file() {
            self.add_skill(
                file,
                dir.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            );
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            if path.is_dir() && !path.ends_with(".git") && !path.ends_with("node_modules") {
                self.collect(&path, legacy, seen);
            } else if legacy && path.extension().is_some_and(|ext| ext == "md") {
                let name = path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                self.add_skill(path, name);
            }
        }
    }

    fn add_skill(&mut self, file: PathBuf, default_name: String) {
        match Skill::read(file.clone(), default_name) {
            Ok(skill) => {
                self.skills.insert(skill.name.clone(), skill);
            }
            Err(e) => self.warnings.push(format!("{}: {e}", file.display())),
        }
    }

    pub fn invocations(&self, prompt: &str) -> Result<Vec<Invocation>> {
        static MENTION: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?:^|\s)\$([\w.:-]+)").unwrap());
        let mut selected = Vec::new();
        let mut loaded = HashSet::new();
        let mut rest = prompt;
        while let Some(command) = rest.strip_prefix('/') {
            let (name, tail) = command
                .split_once(char::is_whitespace)
                .unwrap_or((command, ""));
            let Some(skill) = self.skills.get(name) else {
                break;
            };
            ensure!(skill.visible, "Skill {name} is only available to the model");
            if loaded.insert(name) {
                selected.push(name);
            }
            rest = tail.trim_start();
            if skill.fork {
                break;
            }
        }
        let mut calls: Vec<_> = selected
            .into_iter()
            .map(|name| Invocation {
                name: name.to_owned(),
                args: rest.to_owned(),
            })
            .collect();
        for matched in MENTION.captures_iter(prompt) {
            let name = matched.get(1).unwrap().as_str().trim_end_matches('.');
            if let Some(skill) = self.skills.get(name)
                && loaded.insert(name)
            {
                ensure!(skill.visible, "Skill {name} is only available to the model");
                let args = if matched.get(0).unwrap().start() == 0 {
                    prompt[matched.get(1).unwrap().end()..].trim()
                } else {
                    ""
                };
                calls.push(Invocation {
                    name: name.to_owned(),
                    args: args.to_owned(),
                });
            }
        }
        Ok(calls)
    }
}
