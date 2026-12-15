//! Decoding images away from the terminal.
//!
//! Turning a received file into pixels (inflating, decoding a PNG, the
//! frames of a GIF) can take hundreds of milliseconds, and the terminal
//! is locked while it parses. So the commands that finish a transmission
//! (kitty's last chunk, iTerm2's `File` and `FileEnd`) stop there with an
//! [`ImageJob`] holding the data: the parse pauses right after the
//! command, the job decodes on its own (the caller can unlock the
//! terminal meanwhile), and [`Terminal::finish_image`] then stores and
//! places the image and answers, before the bytes that followed it are
//! parsed. See [`Terminal::advance_until_image`].
//!
//! [`Terminal::finish_image`]: crate::Terminal::finish_image
//! [`Terminal::advance_until_image`]: crate::Terminal::advance_until_image

use std::fmt;

use super::command::Command;
use super::iterm::{self, Args};
use super::kitty::{self, Context, Decoded, Loading};
use super::{Graphics, GraphicsError, InlineImage};

/// An image waiting to be decoded, from
/// [`Terminal::advance_until_image`](crate::Terminal::advance_until_image).
#[derive(Clone)]
pub struct ImageJob(Job);

#[derive(Clone)]
enum Job {
    /// A finished kitty transmission (`a=t`, `a=T`, `a=q` or `a=f`).
    Kitty {
        load: Box<Loading>,
        /// Whether the data came from a file (or shared memory).
        from_file: bool,
        /// Most bytes a decoded PNG may take.
        max: usize,
        /// The command that finished the transmission.
        last: Command,
        decoded: Option<Result<Decoded, GraphicsError>>,
    },
    /// An iTerm2 file.
    Iterm {
        args: Args,
        data: Vec<u8>,
        /// Most bytes the pixels may take.
        max_bytes: usize,
        decoded: Option<Result<InlineImage, GraphicsError>>,
    },
}

/// What a finished job leaves for the terminal to do.
pub(crate) enum Finished {
    /// A kitty command's answer (the context has the cursor movement).
    Answer(Option<Vec<u8>>),
    /// An iTerm2 image to show at the cursor.
    Inline(Args, InlineImage),
    /// Nothing (an iTerm2 file that did not decode).
    Nothing,
}

impl ImageJob {
    /// Decode the image. This is the slow part, and it needs no
    /// terminal: run it without holding the terminal's lock. Decoding
    /// again does nothing.
    pub fn decode(&mut self) {
        match &mut self.0 {
            Job::Kitty {
                load,
                from_file,
                max,
                decoded,
                ..
            } => {
                if decoded.is_none() {
                    *decoded = Some(kitty::decode(load, *from_file, *max));
                }
            }
            Job::Iterm {
                data,
                max_bytes,
                decoded,
                ..
            } => {
                if decoded.is_none() {
                    *decoded = Some(iterm::decode(data, *max_bytes));
                    *data = Vec::new();
                }
            }
        }
    }

    /// Store the decoded image in `graphics` (decoding it first if that
    /// was not done), with the terminal's state in `ctx`.
    pub(crate) fn finish(mut self, graphics: &mut Graphics, ctx: &mut Context) -> Finished {
        self.decode();
        match self.0 {
            Job::Kitty {
                load,
                last,
                decoded: Some(result),
                ..
            } => Finished::Answer(graphics.finish(&load, result, &last, ctx)),
            Job::Iterm {
                args,
                decoded: Some(result),
                ..
            } => match result {
                Ok(image) => Finished::Inline(args, image),
                Err(e) => {
                    log::debug!("iTerm2 image {} ignored: {}", args.display_name(), e.msg);
                    Finished::Nothing
                }
            },
            // `decode` above filled in `decoded`.
            Job::Kitty { decoded: None, .. } | Job::Iterm { decoded: None, .. } => {
                Finished::Nothing
            }
        }
    }
}

impl fmt::Debug for ImageJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (kind, decoded) = match &self.0 {
            Job::Kitty { decoded, .. } => ("kitty", decoded.is_some()),
            Job::Iterm { decoded, .. } => ("iTerm2", decoded.is_some()),
        };
        f.debug_struct("ImageJob")
            .field("protocol", &kind)
            .field("decoded", &decoded)
            .finish()
    }
}

impl Graphics {
    /// Leave a finished kitty transmission to be decoded (the command
    /// answers when it is finished).
    pub(super) fn defer_transmission(&mut self, load: Loading, from_file: bool, last: &Command) {
        let max = self.max_data();
        self.job = Some(Box::new(ImageJob(Job::Kitty {
            load: Box::new(load),
            from_file,
            max,
            last: *last,
            decoded: None,
        })));
    }

    /// Leave a received iTerm2 file to be decoded and shown.
    pub(super) fn defer_iterm(&mut self, args: Args, data: Vec<u8>, max_bytes: usize) {
        self.job = Some(Box::new(ImageJob(Job::Iterm {
            args,
            data,
            max_bytes,
            decoded: None,
        })));
    }

    /// Whether a command stopped for an image to decode.
    #[inline]
    pub(crate) fn has_job(&self) -> bool {
        self.job.is_some()
    }

    /// The image a command stopped for, if any.
    pub(crate) fn take_job(&mut self) -> Option<ImageJob> {
        self.job.take().map(|job| *job)
    }
}
