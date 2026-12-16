mod agent;
mod awake;
mod config;
mod context;
mod controller;
mod group;
mod process;
mod prompts;
mod providers;
mod roles;
mod session;
mod state;
mod tools;
mod ui;

use std::{
    env,
    io::{self, IsTerminal},
    path::PathBuf,
    time::Duration,
};

use agent::Environment;
use anyhow::{Context, Result, ensure};
use clap::Parser;
use config::{Args, Config, private_dir};
use controller::Controller;
use crossterm::{
    event::{DisableBracketedPaste, EnableBracketedPaste, EventStream},
    execute,
};
use session::History;
use uuid::Uuid;

struct Restore;

impl Drop for Restore {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), DisableBracketedPaste);
        ratatui::restore();
    }
}

fn main() -> Result<()> {
    let mut raw = env::args_os().skip(1);
    if raw.next().is_some_and(|arg| arg == providers::BRIDGE_FLAG) {
        let path = PathBuf::from(raw.next().context("Missing private socket")?);
        return providers::bridge(&path);
    }
    let args = Args::parse();
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "Landline requires an interactive terminal"
    );
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(start(args))
}

async fn start(args: Args) -> Result<()> {
    let home = env::home_dir().context("Cannot locate your home directory")?;
    let root = private_dir(&home.join(".landline"))?;
    let config = Config::load(&root)
        .with_context(|| format!("Reading {}", root.join("config.toml").display()))?;
    let mut cwd = env::current_dir()?.canonicalize()?;
    let mut listings = session::scan(&root, args.resume || args.resume_all)?;
    if args.resume {
        listings.retain(|session| session.header.cwd == cwd);
    }
    if let Some(kind) = args.kind {
        listings.retain(|session| session.header.kind == kind);
    }

    let mut terminal = ratatui::try_init()?;
    let _restore = Restore;
    execute!(io::stdout(), EnableBracketedPaste)?;
    let mut events = EventStream::new();
    let mut id = Uuid::new_v4();
    let history = if args.resume || args.resume_all {
        match ui::pick(
            &mut terminal,
            &mut events,
            &root,
            &listings,
            args.resume_all,
        )
        .await?
        {
            ui::Choice::Quit => return Ok(()),
            ui::Choice::Resume(index, loaded) => {
                let header = &listings[index].header;
                id = header.id;
                cwd = header.cwd.clone();
                *loaded
            }
            ui::Choice::New => History::new(&root, id, cwd.clone(), args.kind.unwrap_or_default()),
        }
    } else {
        History::new(&root, id, cwd.clone(), args.kind.unwrap_or_default())
    };
    drop(listings);
    let instructions = context::Instructions::discover(&home, &cwd);
    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(300))
        .build()?;
    let env = Environment {
        root,
        home,
        cwd,
        id,
        config,
        instructions,
        http,
    };
    let previous = history.all().to_vec();
    let controller = Controller::new(env, history, &args)?;
    ui::run(&mut terminal, &mut events, controller, previous).await
}
