use std::io;

use tokio::process::{Child, Command};

// On macOS, std creates a pipe and sets close-on-exec in separate steps.
// A concurrent spawn between them can inherit a sibling's stdin writer,
// leaving that sibling waiting for EOF. Only protect process creation.
// The children run and exchange data concurrently after spawn returns.
pub fn spawn(command: &mut Command) -> io::Result<Child> {
    #[cfg(target_os = "macos")]
    let _guard = {
        static SPAWN: std::sync::Mutex<()> = std::sync::Mutex::new(());
        SPAWN.lock().unwrap()
    };
    command.spawn()
}
