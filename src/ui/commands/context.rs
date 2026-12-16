use anyhow::Result;

use super::{App, Command, Dispatch};

pub(super) const COMMAND: Command =
    Command::new("context", "Show session and instruction files", run);

fn run(app: &mut App, _: &[&str]) -> Result<Dispatch> {
    let env = app.controller.env();
    let mut files = env
        .instructions
        .files
        .iter()
        .map(|(path, _)| path.display().to_string())
        .collect::<Vec<_>>();
    if let Some(profile) = app.controller.profile() {
        files.push(profile.soul_path(&env.root).display().to_string());
    }
    let description = if let Some(group) = app.controller.group() {
        for person in group.roster() {
            if let Some(role) = &person.role {
                files.push(format!(
                    "@{}  {}",
                    person.name,
                    role.soul_path(&env.root).display()
                ));
            }
        }
        format!("Group chat · {} agents", group.roster().len())
    } else {
        app.controller.display_name()
    };
    app.transcript.note(format!(
        "Session {}\n{}\n{}\n{} instruction files · {} skills\n{}",
        env.id,
        env.cwd.display(),
        description,
        files.len(),
        env.instructions.skills.len(),
        files.join("\n")
    ));
    Ok(Dispatch::Handled)
}
