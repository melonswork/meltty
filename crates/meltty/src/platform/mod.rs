//! Platform specifics behind one interface: window attributes, Option as
//! Alt, opening files and links, and the primary selection.

use std::process::Command;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(target_os = "macos")]
pub use macos::*;

/// Start `command` and wait for it on a thread, so it leaves no zombie.
fn spawn_reaped(command: &mut Command) -> std::io::Result<()> {
    let mut child = command.spawn()?;
    std::thread::Builder::new()
        .name("meltty-open".into())
        .spawn(move || {
            let _ = child.wait();
        })?;
    Ok(())
}
