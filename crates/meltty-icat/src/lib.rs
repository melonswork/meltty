//! meltty's image viewer for the terminal: `icat`, `imgcat` and
//! `meltty icat`.
//!
//! See `docs/ARCHITECTURE.md` for this crate's place. It has no GUI
//! dependencies and depends on no other meltty crate: the `meltty`
//! binary calls [`multicall`] first thing in `main` (`icat` and `imgcat`
//! are links to it, found through the `PATH` meltty gives its shells),
//! and the crate builds on its own for a standalone binary.
//!
//! - [`args`]: the `icat` (kitty's `kitten icat`) and `imgcat` (iTerm2's
//!   `imgcat`) command lines;
//! - [`tty`], [`query`], [`reply`]: asking the terminal over `/dev/tty`
//!   what it supports, with a timeout;
//! - [`image`], [`fit`]: reading, decoding and sizing images, within
//!   limits (files are untrusted);
//! - [`kitty`], [`transfer`]: the kitty graphics protocol (chunks, files,
//!   shared memory, animation, tmux passthrough, Unicode placeholders);
//!   [`iterm`]: iTerm2's inline images, the fallback;
//! - [`run`]: putting it together.

pub mod args;
pub mod base64;
pub mod fit;
pub mod image;
pub mod iterm;
pub mod kitty;
pub mod query;
pub mod reply;
pub mod run;
pub mod sixel;
pub mod transfer;
pub mod tty;

use std::ffi::{OsStr, OsString};
use std::path::Path;

pub use args::Flavor;
pub use run::run;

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
    #[error("the image is too large (at most 67 megapixels, 30000 pixels a side)")]
    TooLarge,
    /// Writing the output failed.
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// The flavor a program name runs: `icat` or `imgcat` (the file name of
/// `argv[0]`, wherever the link is).
pub fn flavor_of_program(arg0: &OsStr) -> Option<Flavor> {
    match Path::new(arg0).file_name()?.to_str()? {
        "icat" => Some(Flavor::Icat),
        "imgcat" => Some(Flavor::Imgcat),
        _ => None,
    }
}

/// Whether the command line (`argv[0]` included) asks for the image
/// viewer: run as `icat` or `imgcat` (links to the `meltty` binary), or
/// as `meltty icat …` / `meltty imgcat …`. Returns the flavor and the
/// viewer's arguments.
pub fn multicall(args: impl IntoIterator<Item = OsString>) -> Option<(Flavor, Vec<OsString>)> {
    let mut args = args.into_iter();
    let arg0 = args.next()?;
    if let Some(flavor) = flavor_of_program(&arg0) {
        return Some((flavor, args.collect()));
    }
    let first = args.next()?;
    let flavor = match first.to_str()? {
        "icat" => Flavor::Icat,
        "imgcat" => Flavor::Imgcat,
        _ => return None,
    };
    Some((flavor, args.collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(args: &[&str]) -> Option<(Flavor, Vec<OsString>)> {
        multicall(args.iter().map(OsString::from))
    }

    #[test]
    fn program_names() {
        let os = |s: &str| OsString::from(s);
        assert_eq!(
            call(&["icat", "a.png"]),
            Some((Flavor::Icat, vec![os("a.png")]))
        );
        assert_eq!(
            call(&[
                "/Applications/meltty.app/Contents/Resources/bin/imgcat",
                "-p",
                "a.png"
            ]),
            Some((Flavor::Imgcat, vec![os("-p"), os("a.png")]))
        );
        assert_eq!(call(&["../meltty-bin/icat"]), Some((Flavor::Icat, vec![])));
        // As a link, every argument is the viewer's, `icat` too.
        assert_eq!(
            call(&["imgcat", "icat"]),
            Some((Flavor::Imgcat, vec![os("icat")]))
        );
    }

    #[test]
    fn subcommands() {
        let os = |s: &str| OsString::from(s);
        assert_eq!(
            call(&["/usr/bin/meltty", "icat", "--place", "1x1@0x0", "a.png"]),
            Some((
                Flavor::Icat,
                vec![os("--place"), os("1x1@0x0"), os("a.png")]
            ))
        );
        assert_eq!(call(&["meltty", "imgcat"]), Some((Flavor::Imgcat, vec![])));
    }

    #[test]
    fn the_terminal_itself() {
        assert_eq!(call(&["meltty"]), None);
        assert_eq!(
            call(&["meltty", "--snapshot", "o.png", "-e", "icat", "x"]),
            None
        );
        assert_eq!(call(&["meltty", "-e", "icat"]), None);
        assert_eq!(call(&["meltty", "icats"]), None);
        assert_eq!(call(&["myicat", "a.png"]), None);
        assert_eq!(call(&["icat.sh"]), None);
        assert_eq!(call(&[]), None);
    }
}
