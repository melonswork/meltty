//! Image files whose decoding waits until the parser paused: decoding a
//! photo takes tens of milliseconds, which the terminal's owner can
//! spend without holding the terminal's lock (see
//! [`Terminal::advance_until_image`](crate::Terminal::advance_until_image)).

use std::fmt;

use super::InlineImage;
use super::iterm::{self, Args};
use super::kitty;

/// An image file that arrived and is not decoded yet: decode it with
/// [`decode`](ImageDecode::decode) and hand the result to
/// [`Terminal::finish_image`](crate::Terminal::finish_image).
pub struct ImageDecode(Job);

enum Job {
    /// An iTerm2 file (OSC 1337).
    Iterm {
        args: Args,
        data: Vec<u8>,
        max_bytes: usize,
    },
    /// A kitty graphics transmission.
    Kitty(Box<kitty::Job>),
}

/// A decoded [`ImageDecode`] (or the error decoding it), to hand to
/// [`Terminal::finish_image`](crate::Terminal::finish_image).
pub struct DecodedImage(pub(crate) Done);

/// Memory [`ImageDecode::decode`] asks the terminal's image memory quota
/// for before it allocates pixels: hand it to
/// [`Terminal::make_image_room`](crate::Terminal::make_image_room).
#[derive(Debug, Clone, Copy)]
pub struct ImageRoom {
    /// Bytes about to be allocated.
    pub(crate) bytes: usize,
    /// Bytes of the file being decoded, held outside the terminal.
    pub(crate) held: usize,
    /// The image a new animation frame is for, evicted last.
    pub(crate) keep: Option<u64>,
}

/// What [`ImageDecode::decode`] produced.
pub(crate) enum Done {
    /// An iTerm2 file and its image, `None` if it cannot be shown.
    Iterm {
        args: Args,
        image: Option<InlineImage>,
    },
    /// A kitty graphics transmission.
    Kitty(Box<kitty::Done>),
}

impl ImageDecode {
    pub(crate) fn iterm(args: Args, data: Vec<u8>, max_bytes: usize) -> ImageDecode {
        ImageDecode(Job::Iterm {
            args,
            data,
            max_bytes,
        })
    }

    pub(crate) fn kitty(job: kitty::Job) -> ImageDecode {
        ImageDecode(Job::Kitty(Box::new(job)))
    }

    /// Decode the image. Slow for large images (tens of milliseconds for
    /// a photo), so call it without holding the terminal's lock.
    ///
    /// Before pixels are allocated, `room` is asked whether they may be:
    /// have the terminal make room for them in its image memory quota
    /// with [`Terminal::make_image_room`](crate::Terminal::make_image_room)
    /// (taking its lock just for that) and return the answer. Pixels
    /// without room are not decoded, and the image is answered for as
    /// one that does not fit. So decoding is bounded by the terminal's
    /// image memory limit, like the rest of its image handling.
    pub fn decode(self, mut room: impl FnMut(ImageRoom) -> bool) -> DecodedImage {
        let room: &mut dyn FnMut(ImageRoom) -> bool = &mut room;
        DecodedImage(match self.0 {
            Job::Iterm {
                args,
                data,
                max_bytes,
            } => {
                let held = data.capacity();
                let image = iterm::decode_file(&args, &data, max_bytes, &mut |bytes| {
                    room(ImageRoom {
                        bytes,
                        held,
                        keep: None,
                    })
                });
                Done::Iterm { args, image }
            }
            Job::Kitty(job) => Done::Kitty(Box::new(job.run(room))),
        })
    }
}

impl fmt::Debug for ImageDecode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Job::Iterm { args, data, .. } => f
                .debug_struct("ImageDecode::Iterm")
                .field("name", &args.display_name())
                .field("bytes", &data.len())
                .finish(),
            Job::Kitty(_) => f.write_str("ImageDecode::Kitty"),
        }
    }
}

impl fmt::Debug for DecodedImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Done::Iterm { args, image } => f
                .debug_struct("DecodedImage::Iterm")
                .field("name", &args.display_name())
                .field("decoded", &image.is_some())
                .finish(),
            Done::Kitty(_) => f.write_str("DecodedImage::Kitty"),
        }
    }
}
