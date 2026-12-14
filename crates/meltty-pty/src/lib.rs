//! PTY spawning and IO for meltty.
//!
//! See `docs/ARCHITECTURE.md` for this crate's responsibilities.

#[cfg(not(unix))]
compile_error!("meltty-pty supports Unix platforms only (macOS and Linux)");

mod exit;
mod size;

pub use exit::ExitStatus;
pub use size::PtySize;
