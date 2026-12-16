//! meltty's image viewer for the terminal: `icat`, `imgcat` and
//! `meltty icat`.
//!
//! See `docs/ARCHITECTURE.md` for this crate's place. It has no GUI
//! dependencies and depends on no other meltty crate, so it builds on
//! its own for a standalone binary.
//!
//! - [`tty`], [`query`], [`reply`]: asking the terminal over `/dev/tty`
//!   what it supports, with a timeout;
//! - [`image`], [`fit`]: reading, decoding and sizing images, within
//!   limits (files are untrusted);
//! - [`kitty`], [`transfer`]: the kitty graphics protocol (chunks, files,
//!   shared memory, animation, tmux passthrough, Unicode placeholders);
//! - [`base64`]: how binary data travels in escape sequences.

pub mod base64;
pub mod fit;
pub mod image;
pub mod kitty;
pub mod query;
pub mod reply;
pub mod transfer;
pub mod tty;

/// Why an image could not be shown.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Reading the file (or URL, or stdin) failed.
    #[error("{0}: {1}")]
    Read(String, String),
    /// Not an image format this viewer knows.
    #[error("not an image (PNG, JPEG, GIF, WebP, BMP or TIFF)")]
    UnknownFormat,
    /// The image data is broken.
    #[error("{0}")]
    Decode(String),
    /// The image is too large to decode.
    #[error("the image is too large")]
    TooLarge,
    /// Writing the output failed.
    #[error("{0}")]
    Io(#[from] std::io::Error),
}
