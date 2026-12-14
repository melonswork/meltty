//! PTY spawning and IO for meltty.
//!
//! See `docs/ARCHITECTURE.md` for this crate's responsibilities.

#[cfg(not(unix))]
compile_error!("meltty-pty supports Unix platforms only (macOS and Linux)");

mod exit;
mod process;
mod size;
mod sys;

pub use exit::ExitStatus;
pub use process::{parent_pid, process_cwd, process_name};
pub use size::PtySize;
