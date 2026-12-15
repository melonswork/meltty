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

/// Memory a decoder asks the image memory quota for before it allocates
/// pixels (see [`Graphics::make_room`](super::Graphics::make_room)).
#[derive(Debug, Clone, Copy)]
pub(crate) struct ImageRoom {
    /// Bytes about to be allocated.
    pub bytes: usize,
    /// Bytes of the file being decoded, held outside the terminal.
    pub held: usize,
    /// The image a new animation frame is for, evicted last.
    pub keep: Option<u64>,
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
    /// a photo), so call it without holding the terminal's lock. Bounded
    /// by the terminal's image memory limit, like the rest of the
    /// terminal's image handling.
    pub fn decode(self) -> DecodedImage {
        self.decode_with(&mut |_| true)
    }

    /// Decode the image, asking `room` for the memory of its pixels
    /// before they are decoded: whether they may be (the memory quota
    /// makes room for them first).
    pub(crate) fn decode_with(self, room: &mut dyn FnMut(ImageRoom) -> bool) -> DecodedImage {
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
