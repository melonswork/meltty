//! Platform specifics behind one interface: window attributes, Option as
//! Alt, lock states of key events, opening files and links, the primary
//! selection and the Dock tile.

use std::process::Command;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod macos_app;
#[cfg(target_os = "linux")]
mod notify_linux;
#[cfg(target_os = "macos")]
mod notify_macos;
#[cfg(target_os = "macos")]
mod secure_input_macos;

#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(target_os = "macos")]
pub use macos_app::*;
#[cfg(target_os = "linux")]
pub use notify_linux::notification_backend;
#[cfg(target_os = "macos")]
pub use notify_macos::notification_backend;
#[cfg(target_os = "macos")]
pub use secure_input_macos::*;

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
