//! Linux (X11 and Wayland): application id, the primary selection,
//! `xdg-open`.

use std::path::Path;
use std::process::Command;

use arboard::{GetExtLinux, LinuxClipboardKind, SetExtLinux};
use meltty_config::Config;
use winit::event::Modifiers;
use winit::event_loop::EventLoopBuilder;
use winit::platform::wayland::WindowAttributesExtWayland;
use winit::platform::x11::WindowAttributesExtX11;
use winit::window::{Window, WindowAttributes};

/// The application id (Wayland) and WM_CLASS (X11).
const APP_ID: &str = "meltty";

/// Event loop settings (nothing to set on Linux).
pub fn event_loop<T>(_builder: &mut EventLoopBuilder<T>, _background: bool) {}

/// Window attributes for the configuration.
pub fn window_attributes(attributes: WindowAttributes, _config: &Config) -> WindowAttributes {
    let attributes = WindowAttributesExtWayland::with_name(attributes, APP_ID, APP_ID);
    WindowAttributesExtX11::with_name(attributes, APP_ID, APP_ID)
}

/// Linux title bars are never over the content.
pub fn titlebar_inset(_config: &Config) -> f32 {
    0.0
}

/// Apply settings that can change while the window is open.
pub fn configure_window(_window: &Window, _config: &Config) {}

/// Alt is always Alt on Linux.
pub fn alt_is_alt(_config: &Config, _modifiers: &Modifiers) -> bool {
    true
}

/// Whether a process name is a helper that starts login shells, not a
/// program to name. Shells start directly on Linux.
pub fn is_session_helper(_name: &str) -> bool {
    false
}

/// Open `path` with the desktop's handler.
pub fn open_in_editor(path: &Path) -> std::io::Result<()> {
    Command::new("xdg-open").arg(path).spawn().map(drop)
}

/// Open a web or mail `url` with the desktop's handler.
pub fn open_url(url: &str) -> std::io::Result<()> {
    super::spawn_reaped(Command::new("xdg-open").arg(url))
}

/// Open `path` with the desktop's handler.
pub fn open_path(path: &Path) -> std::io::Result<()> {
    super::spawn_reaped(Command::new("xdg-open").arg(path))
}

/// Show `path` in the file manager: its directory opened (`xdg-open` has
/// no way to select a file).
pub fn reveal_path(path: &Path) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(path);
    super::spawn_reaped(Command::new("xdg-open").arg(dir))
}

/// Put `text` in the primary selection.
pub fn set_primary_selection(clipboard: &mut arboard::Clipboard, text: &str) {
    if let Err(e) = clipboard
        .set()
        .clipboard(LinuxClipboardKind::Primary)
        .text(text.to_owned())
    {
        log::debug!("cannot set the primary selection: {e}");
    }
}

/// Text of the primary selection.
pub fn primary_selection(clipboard: &mut arboard::Clipboard) -> Option<String> {
    clipboard
        .get()
        .clipboard(LinuxClipboardKind::Primary)
        .text()
        .ok()
}
