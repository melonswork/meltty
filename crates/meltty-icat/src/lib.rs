//! meltty's image viewer for the terminal: `icat`, `imgcat` and
//! `meltty icat`.
//!
//! See `docs/ARCHITECTURE.md` for this crate's place. It has no GUI
//! dependencies and depends on no other meltty crate, so it builds on
//! its own for a standalone binary.
//!
//! - [`tty`], [`query`], [`reply`]: asking the terminal over `/dev/tty`
//!   what it supports, with a timeout;
//! - [`kitty`], [`transfer`]: the kitty graphics protocol (chunks, files,
//!   shared memory, animation, tmux passthrough, Unicode placeholders);
//! - [`base64`]: how binary data travels in escape sequences.

pub mod base64;
pub mod kitty;
pub mod query;
pub mod reply;
pub mod transfer;
pub mod tty;
