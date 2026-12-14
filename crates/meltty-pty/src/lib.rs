//! PTY spawning and IO for meltty.
//!
//! See `docs/ARCHITECTURE.md` for this crate's responsibilities.

#[cfg(not(unix))]
compile_error!("meltty-pty supports Unix platforms only (macOS and Linux)");

mod env;
mod exit;
mod options;
mod process;
mod size;
mod sys;

pub use env::{SCRUBBED_PREFIXES, SCRUBBED_VARS};
pub use exit::ExitStatus;
pub use options::{CommandLine, Program, SpawnOptions, default_shell};
pub use process::{parent_pid, process_cwd, process_name};
pub use size::PtySize;
