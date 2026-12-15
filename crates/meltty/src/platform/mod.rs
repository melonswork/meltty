//! Platform specifics behind one interface: window attributes, Option as
//! Alt, opening files, the primary selection and the Dock tile.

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
