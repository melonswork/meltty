//! Platform specifics behind one interface: window attributes, Option as
//! Alt, lock states of key events, opening files and links, the primary
//! selection, passwords on the clipboard, the Dock tile and the desktop's
//! light or dark appearance where winit does not report it.

use std::process::Command;

#[cfg(target_os = "linux")]
mod appearance_linux;
#[cfg(target_os = "linux")]
mod clipboard_linux;
#[cfg(target_os = "linux")]
mod launcher_linux;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod macos_app;
#[cfg(target_os = "macos")]
pub mod macos_menu;
#[cfg(target_os = "linux")]
mod notify_linux;
#[cfg(target_os = "macos")]
mod notify_macos;
#[cfg(target_os = "macos")]
mod secure_input_macos;

#[cfg(target_os = "linux")]
pub use appearance_linux::AppearanceWatcher;
#[cfg(target_os = "linux")]
pub use clipboard_linux::clipboard_is_secret;
#[cfg(target_os = "linux")]
pub use launcher_linux::Dock;
#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(target_os = "macos")]
pub use macos_app::*;
#[cfg(target_os = "macos")]
pub use macos_menu::{
    choose_menu_bar_item, install_menu_bar, native_menus, on_menu_choice, popup_menu,
    set_menu_keys, update_menu_bar,
};
#[cfg(target_os = "linux")]
pub use notify_linux::notification_backend;
#[cfg(target_os = "macos")]
pub use notify_macos::notification_backend;
#[cfg(target_os = "macos")]
pub use secure_input_macos::*;

/// Where the system's window buttons (macOS's traffic lights) are in a
/// unified title row, in logical points from the window's left edge, and
/// how high the title bar they are in is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ButtonsExtent {
    /// The left edge of the first button.
    pub left: f32,
    /// The right edge of the last button.
    pub right: f32,
    /// The height of the title bar, logical points.
    pub height: f32,
}

impl ButtonsExtent {
    /// Points the buttons take with a gap after them as wide as the
    /// margin before them.
    pub fn gap(self) -> f32 {
        self.right + self.left.max(0.0)
    }
}

/// Start `command` and wait for it on a thread, so it leaves no zombie.
pub(crate) fn spawn_reaped(command: &mut Command) -> std::io::Result<()> {
    let mut child = command.spawn()?;
    std::thread::Builder::new()
        .name("meltty-open".into())
        .spawn(move || {
            let _ = child.wait();
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tabs_keep_the_buttons_margin_after_them() {
        let buttons = ButtonsExtent {
            left: 9.0,
            right: 69.0,
            height: 32.0,
        };
        assert_eq!(buttons.gap(), 78.0);
    }
}
