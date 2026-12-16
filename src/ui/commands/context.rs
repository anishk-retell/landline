use anyhow::Result;

use super::{App, Command, Dispatch};

pub(super) const COMMAND: Command =
    Command::new("context", "Show session and instruction files", run);

fn run(app: &mut App, _: &[&str]) -> Result<Dispatch> {
    let env = app.controller.env();
    let files = env
        .instructions
        .files
        .iter()
        .map(|(path, _)| path.display().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    app.transcript.note(format!(
        "Session {}\n{}\n{} instruction files · {} skills\n{files}",
        env.id,
        env.cwd.display(),
        env.instructions.files.len(),
        env.instructions.skills.len()
    ));
    Ok(Dispatch::Handled)
}
