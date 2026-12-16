//! PTY spawning and IO for meltty.
//!
//! See `docs/ARCHITECTURE.md` for this crate's responsibilities.
//!
//! # Usage
//!
//! ```no_run
//! use meltty_pty::{Pty, SpawnOptions};
//!
//! let (pty, reader) = Pty::spawn(&SpawnOptions::default(), |status| {
//!     println!("shell {status}");
//! })?;
//! // Replies to terminal queries are written from the reader thread.
//! let replies = pty.writer();
//! let reader = std::thread::spawn(move || {
//!     reader.run(|bytes| {
//!         // Feed `bytes` to the terminal, write its replies back.
//!         let _ = bytes;
//!         replies.write(b"\x1b[?62c".as_slice());
//!     })
//! });
//! pty.write("echo hello\n"); // never blocks
//! drop(pty); // hangs up the shell
//! reader.join().unwrap()?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Design
//!
//! The crate talks to the kernel through `libc` directly instead of using
//! `portable-pty`. portable-pty is built around blocking `Read`/`Write`
//! trait objects and a `Child` that the caller polls, which leaves the
//! parts a terminal emulator needs most to the caller: interrupting a
//! blocked reader on close, reaping without racing a `SIGHUP` against pid
//! reuse, `ws_xpixel`/`ws_ypixel`, `tcgetpgrp` on the master, `IUTF8`, and
//! not leaking the GUI process's descriptors into the shell. Here that is
//! about 300 lines of commented FFI, and process spawning itself (exec
//! error reporting, `PATH` lookup, argv\[0\]) is still done by
//! `std::process::Command`.
//!
//! - The master is non-blocking; the reader and writer threads `poll` it
//!   together with a shutdown pipe, so closing a [`Pty`] wakes them at once
//!   even when a background process keeps the terminal open.
//! - The child becomes a session leader (`setsid`, `TIOCSCTTY`), gets
//!   default signal dispositions and an empty signal mask, and every
//!   inherited descriptor above 2 is marked close-on-exec before `exec`.
//! - The waiter thread waits with `waitid(WNOWAIT)`, so the pid stays
//!   reserved until it is reaped under the same lock that guards signals.

#[cfg(not(unix))]
compile_error!("meltty-pty supports Unix platforms only (macOS and Linux)");

mod env;
mod exit;
mod options;
mod process;
mod pty;
mod reader;
mod size;
mod sys;
mod writer;

pub use env::{DEFAULT_PATH, SCRUBBED_PREFIXES, SCRUBBED_VARS};
pub use exit::ExitStatus;
pub use options::{CommandLine, Program, SpawnOptions, default_shell};
pub use process::{
    MAX_ARGS, MAX_ARGS_BYTES, host_name, parent_pid, process_args, process_cwd, process_name,
};
pub use pty::{DEFAULT_KILL_GRACE, Pty, SpawnError};
pub use reader::{PtyReader, READ_BUFFER_SIZE, ReadEnd};
pub use size::PtySize;
pub use writer::PtyWriter;
