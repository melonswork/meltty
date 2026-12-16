//! The kitty graphics protocol: commands and their answers.
//!
//! Behaviour follows kitty's implementation where the specification is
//! silent: which keys a chunk continuation keeps, when answers are sent,
//! the error codes and messages.

use std::fmt::Write as _;

use super::command::{self, Command};
use super::decode::{self, Pixels, Room};
use super::file::{self, MAX_NAME_LEN, ReadRequest};
use super::placement::CellSize;
use super::store::{Frame, Image, ImageData};
use super::{Graphics, GraphicsError, ImageRoom, MAX_DIMENSION, Screen, shm};

/// Formats (`f`).
const INDEXED: u32 = 8;
const INDEXED_ALPHA: u32 = 16;
const RGB: u32 = 24;
const RGBA: u32 = 32;
const PNG: u32 = 100;

/// Initial size guess of PNG data sent without `S`.
const PNG_GUESS: usize = 100 * 1024;

/// The terminal state a command needs, and the cursor movement it asks
/// for.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Context {
    /// The active screen.
    pub screen: Screen,
    /// Cursor position on the screen.
    pub cursor_x: usize,
    pub cursor_y: usize,
    /// Absolute line of screen row 0.
    pub screen_top: i64,
    pub cell: CellSize,
    /// Set by a placement: move the cursor right by this many columns and
    /// down by this many rows.
    pub cursor_move: Option<(u32, u32)>,
}

/// A chunked direct transmission (`m=1`) in progress.
#[derive(Debug, Clone)]
pub(crate) struct Loading {
    /// The command that started it, with the assigned image id; chunks
    /// only update `m` and `q`.
    cmd: Command,
    /// The screen it was started on.
    screen: Screen,
    /// Data received so far.
    data: Vec<u8>,
    /// Most bytes accepted.
    cap: usize,
    /// Expected size of the (decompressed) data.
    expected: usize,
    /// The client id a query (`a=q`) answers with.
    query: Option<u32>,
    /// For animation frame data (`a=f`): the image and the 1-based number
    /// of the frame (one past the last for a new frame).
    frame: Option<(u64, u32)>,
}

impl Loading {
    /// Memory the data received so far holds.
    pub fn held(&self) -> usize {
        self.data.capacity()
    }

    fn new(cmd: &Command, screen: Screen) -> Loading {
        Loading {
            cmd: *cmd,
            screen,
            data: Vec::new(),
            cap: 0,
            expected: 0,
            query: None,
            frame: None,
        }
    }
}

/// A finished transmission whose data is not decoded yet: decoding a
/// large PNG takes tens of milliseconds, so the terminal does it without
/// holding its lock (see [`ImageDecode`](super::ImageDecode)).
#[derive(Debug, Clone)]
pub(crate) struct Job {
    load: Loading,
    /// The data was read from a file or shared memory.
    from_file: bool,
    /// Most bytes a decoded PNG may take.
    max: usize,
    /// The command that finished the transmission.
    last: Command,
}

impl Job {
    /// Decode the data. `room` is asked for the memory of the pixels
    /// before they are decoded, next to the data they are decoded from.
    pub(crate) fn run(mut self, room: &mut dyn FnMut(ImageRoom) -> bool) -> Done {
        let held = self.load.held();
        let keep = self.load.frame.map(|(key, _)| key);
        let result = decode(&mut self.load, self.from_file, self.max, &mut |bytes| {
            room(ImageRoom { bytes, held, keep })
        });
        Done {
            load: self.load,
            result,
            last: self.last,
        }
    }
}

/// A decoded [`Job`], to store with [`Graphics::finish_kitty`].
pub(crate) struct Done {
    load: Loading,
    result: Result<Decoded, GraphicsError>,
    last: Command,
}

/// What a finished transmission produced.
#[derive(Debug)]
pub(crate) struct Decoded {
    pub width: u32,
    pub height: u32,
    pub pixels: Pixels,
}

/// Build the answer `ESC _ G <keys> ; <message> ESC \` to a command with
/// these keys, honouring the quiet mode. `None`: nothing to send.
pub(crate) fn answer(
    cmd: &Command,
    result: &Result<(), GraphicsError>,
    extra: &str,
) -> Option<Vec<u8>> {
    let ok = result.is_ok();
    if (ok && cmd.quiet >= 1) || cmd.quiet >= 2 {
        return None;
    }
    if cmd.id == 0 && cmd.number == 0 {
        return None;
    }
    let mut keys = Vec::new();
    if cmd.id != 0 {
        keys.push(format!("i={}", cmd.id));
    }
    if cmd.number != 0 {
        keys.push(format!("I={}", cmd.number));
    }
    if cmd.placement != 0 {
        keys.push(format!("p={}", cmd.placement));
    }
    if cmd.rows != 0 && matches!(cmd.action, b'f' | b'a') {
        keys.push(format!("r={}", cmd.rows));
    }
    let mut body = keys.join(",");
    if ok {
        body.push_str(extra);
        body.push_str(";OK");
    } else if let Err(e) = result {
        let _ = write!(body, ";{}:{}", e.code, e.msg);
    }
    // Messages are ours, but keep the answer a well-formed string
    // whatever they contain.
    let body: String = body.chars().filter(|c| !c.is_control()).collect();
    let mut out = Vec::with_capacity(body.len() + 5);
    out.extend_from_slice(b"\x1b_G");
    out.extend_from_slice(body.as_bytes());
    out.extend_from_slice(b"\x1b\\");
    Some(out)
}

/// Delete the temporary file (`t=t`) or unlink the shared memory object
/// (`t=s`) named by a transmission that was refused, as reading it would
/// have: the client leaves that to the terminal, so nothing else does (a
/// refused 400 MB image stayed in the temporary directory). The same
/// checks as for reading apply, and nothing is read; one that was read
/// is gone already. Files sent by path (`t=f`) are the client's and stay.
fn discard_media(medium: u8, payload: &[u8]) {
    if payload.len() > MAX_NAME_LEN {
        return;
    }
    let nothing = ReadRequest {
        size: 0,
        offset: 0,
        max: 0,
    };
    let _ = match medium {
        b't' => file::read_file(payload, nothing, true),
        b's' => shm::read_shm(payload, nothing),
        _ => return,
    };
}

impl Graphics {
    /// Handle the graphics command `data` (the APC payload after `G`).
    /// Returns the answer to send to the client, if any.
    pub fn command(&mut self, data: &[u8], ctx: &mut Context) -> Option<Vec<u8>> {
        let (cmd, encoded) = match command::parse(data) {
            Ok(parsed) => parsed,
            Err(e) => {
                log::debug!("graphics: malformed command: {e:?}");
                return None;
            }
        };
        let mut payload = std::mem::take(&mut self.payload);
        let answer = if super::base64::decode(encoded, &mut payload) {
            self.dispatch(&cmd, &payload, ctx)
        } else {
            log::debug!("graphics: invalid base64 payload");
            None
        };
        payload.clear();
        // Keep a small buffer around, not the largest chunk ever seen.
        if payload.capacity() <= 1 << 20 {
            self.payload = payload;
        }
        answer
    }

    fn dispatch(&mut self, cmd: &Command, payload: &[u8], ctx: &mut Context) -> Option<Vec<u8>> {
        if cmd.id != 0 && cmd.number != 0 {
            let err =
                GraphicsError::new("EINVAL", "Must not specify both image id and image number");
            return answer(cmd, &Err(err), "");
        }
        match cmd.action {
            0 | b't' | b'T' | b'q' => self.transmit(cmd, payload, ctx),
            b'p' => {
                if cmd.id == 0 && cmd.number == 0 {
                    log::debug!("graphics: put without image id or number");
                    return None;
                }
                let screen = ctx.screen;
                let result = self.put(cmd, screen, ctx);
                let id = match &result {
                    Ok(id) | Err((id, _)) => *id,
                };
                let reply = Command { id, ..*cmd };
                answer(&reply, &result.map(|_| ()).map_err(|(_, e)| e), "")
            }
            b'd' => {
                self.delete(cmd, ctx);
                None
            }
            b'f' => {
                if cmd.id == 0 && cmd.number == 0 && self.loading.is_none() {
                    log::debug!("graphics: frame data without image id or number");
                    return None;
                }
                self.transmit(cmd, payload, ctx)
            }
            b'a' | b'c' => {
                if cmd.id == 0 && cmd.number == 0 {
                    log::debug!("graphics: animation command without image id or number");
                    return None;
                }
                let screen = ctx.screen;
                let set = self.set(screen);
                let Some(i) = set.find(cmd.id, cmd.number) else {
                    let msg = format!(
                        "Animation command refers to non-existent image with id: {} and number: {}",
                        cmd.id, cmd.number
                    );
                    return answer(cmd, &Err(GraphicsError::new("ENOENT", msg)), "");
                };
                let key = set.images[i].key;
                if cmd.action == b'a' {
                    self.control_animation(cmd, screen, key);
                    None
                } else {
                    let result = self.compose(cmd, screen, key);
                    answer(cmd, &result, "")
                }
            }
            other => {
                log::debug!("graphics: unsupported action {:?}", char::from(other));
                None
            }
        }
    }

    // ----- transmission ------------------------------------------------------

    /// `a=t`, `a=T`, `a=q` and chunk continuations.
    fn transmit(&mut self, cmd: &Command, payload: &[u8], ctx: &mut Context) -> Option<Vec<u8>> {
        let is_query = cmd.action == b'q';
        if is_query && cmd.id == 0 {
            log::debug!("graphics: query without image id");
            return None;
        }
        if is_query && cmd.report != 0 {
            // A feature query: transmits nothing, and must not disturb a
            // chunked transmission in progress.
            let q = Command {
                id: cmd.id,
                quiet: cmd.quiet,
                ..Command::default()
            };
            return answer(&q, &Ok(()), &command::supported_keys(cmd));
        }
        let medium = if cmd.medium == 0 { b'd' } else { cmd.medium };
        let (load, done) = if medium == b'd'
            && let Some(mut load) = self.loading.take()
        {
            // Any direct transmission continues the one in progress.
            load.cmd.more = cmd.more;
            if cmd.quiet != 0 {
                load.cmd.quiet = cmd.quiet;
            }
            if let Err(e) = self.append(&mut load, payload) {
                return self.finish(&load, Err(e), cmd, ctx);
            }
            let done = load.cmd.more == 0;
            (load, done)
        } else {
            self.loading = None;
            let started = if cmd.action == b'f' {
                self.start_frame(cmd, payload, medium, ctx)
            } else {
                self.start(cmd, payload, medium, ctx)
            };
            match started {
                Ok(started) => started,
                Err((start, e)) => {
                    discard_media(medium, payload);
                    return self.finish(&start, Err(e), cmd, ctx);
                }
            }
        };
        if !done {
            self.loading = Some(load);
            return None;
        }
        // Decoded and finished later (`finish_kitty`), outside the
        // terminal's lock if the caller wants.
        self.decoding = Some(Job {
            load,
            from_file: medium != b'd',
            max: self.max_data(),
            last: *cmd,
        });
        None
    }

    /// The transmission the last command finished, to decode.
    pub(crate) fn take_kitty_job(&mut self) -> Option<Job> {
        self.decoding.take()
    }

    /// Store (and for `a=T` place) the image of a decoded transmission,
    /// and answer, as the command that finished it would have.
    pub(crate) fn finish_kitty(&mut self, done: Done, ctx: &mut Context) -> Option<Vec<u8>> {
        self.finish(&done.load, done.result, &done.last, ctx)
    }

    /// Start a transmission: validate the keys, assign the image id, and
    /// read the data (all of it for files, the first chunk otherwise).
    #[allow(clippy::result_large_err)]
    fn start(
        &mut self,
        cmd: &Command,
        payload: &[u8],
        medium: u8,
        ctx: &Context,
    ) -> Result<(Loading, bool), (Loading, GraphicsError)> {
        let is_query = cmd.action == b'q';
        let mut load = Loading::new(cmd, ctx.screen);
        if is_query {
            load.query = Some(cmd.id);
            load.cmd.id = 0;
        }
        if cmd.data_width > MAX_DIMENSION || cmd.data_height > MAX_DIMENSION {
            let msg = format!("Image too large, width or height greater than {MAX_DIMENSION}");
            return Err((load, GraphicsError::new("EINVAL", msg)));
        }
        if !is_query {
            let set = self.set_mut(ctx.screen);
            // Retransmitting an id replaces the image (and its placements).
            if let Some(i) = set.by_id(cmd.id) {
                set.images.remove(i);
            }
            // Anonymous images nothing refers to are useless now.
            set.images
                .retain(|img| img.id != 0 || !img.placements.is_empty());
            if cmd.id == 0 && cmd.number != 0 {
                load.cmd.id = set.free_id();
            }
            self.remove_orphans(ctx.screen);
        }
        self.read_data(cmd, payload, medium, load)
    }

    /// Start loading animation frame data (`a=f`) for an existing image.
    #[allow(clippy::result_large_err)]
    fn start_frame(
        &mut self,
        cmd: &Command,
        payload: &[u8],
        medium: u8,
        ctx: &Context,
    ) -> Result<(Loading, bool), (Loading, GraphicsError)> {
        let mut load = Loading::new(cmd, ctx.screen);
        let set = self.set(ctx.screen);
        let Some(i) = set.find(cmd.id, cmd.number) else {
            let msg = format!(
                "Animation command refers to non-existent image with id: {} and number: {}",
                cmd.id, cmd.number
            );
            return Err((load, GraphicsError::new("ENOENT", msg)));
        };
        let img = &set.images[i];
        let frames = img.frames().len() as u32;
        let number = if cmd.rows == 0 || cmd.rows > frames.saturating_add(1) {
            frames.saturating_add(1)
        } else {
            cmd.rows
        };
        load.cmd.rows = number;
        load.frame = Some((img.key, number));
        if frames == 0 || matches!(cmd.format, INDEXED | INDEXED_ALPHA) {
            let msg = "Animation is not supported for indexed color images";
            return Err((load, GraphicsError::new("EINVAL", msg)));
        }
        if cmd.data_width > MAX_DIMENSION || cmd.data_height > MAX_DIMENSION {
            let msg = format!("Image too large, width or height greater than {MAX_DIMENSION}");
            return Err((load, GraphicsError::new("EINVAL", msg)));
        }
        self.read_data(cmd, payload, medium, load)
    }

    /// Check the format and size keys and read the data: all of it for
    /// files and shared memory, the first chunk otherwise.
    #[allow(clippy::result_large_err)]
    fn read_data(
        &mut self,
        cmd: &Command,
        payload: &[u8],
        medium: u8,
        mut load: Loading,
    ) -> Result<(Loading, bool), (Loading, GraphicsError)> {
        let format = if cmd.format == 0 { RGBA } else { cmd.format };
        let bpp = match format {
            PNG => {
                if cmd.data_size as usize > self.max_data() {
                    return Err((
                        load,
                        GraphicsError::new("EINVAL", "PNG data size too large"),
                    ));
                }
                0
            }
            RGB | RGBA | INDEXED | INDEXED_ALPHA => format as usize / 8,
            _ => {
                let msg = format!("Unknown image format: {format}");
                return Err((load, GraphicsError::new("EINVAL", msg)));
            }
        };
        if bpp == 0 {
            load.expected = if cmd.data_size != 0 {
                cmd.data_size as usize
            } else {
                PNG_GUESS
            };
        } else {
            let pixels = u64::from(cmd.data_width) * u64::from(cmd.data_height);
            if pixels == 0 {
                return Err((
                    load,
                    GraphicsError::new("EINVAL", "Zero width/height not allowed"),
                ));
            }
            // Both bounded by MAX_DIMENSION, so no overflow.
            load.expected = (pixels * bpp as u64) as usize;
            if pixels as usize * 4 > self.limit {
                let msg = "Image larger than the image memory limit";
                return Err((load, GraphicsError::new("ENOSPC", msg)));
            }
        }
        let compressed = cmd.compression != 0;
        if medium == b'd' {
            load.cap = if bpp == 0 {
                self.max_data()
            } else {
                load.expected + if compressed { 1024 } else { 10 }
            };
            if let Err(e) = self.append(&mut load, payload) {
                return Err((load, e));
            }
            let done = cmd.more == 0;
            return Ok((load, done));
        }
        if payload.len() > MAX_NAME_LEN {
            return Err((load, GraphicsError::new("EINVAL", "Filename too long")));
        }
        let req = ReadRequest {
            size: cmd.data_size,
            offset: cmd.data_offset,
            max: if compressed || bpp == 0 {
                self.max_data()
            } else {
                load.expected
            },
        };
        let read = match medium {
            b's' => shm::read_shm(payload, req),
            b't' => file::read_file(payload, req, true),
            _ => file::read_file(payload, req, false),
        };
        match read {
            Ok(data) => {
                load.data = data;
                Ok((load, true))
            }
            Err(e) => Err((load, e)),
        }
    }

    /// Store a finished transmission's image, place it for `a=T`, and
    /// answer.
    fn finish(
        &mut self,
        load: &Loading,
        result: Result<Decoded, GraphicsError>,
        last: &Command,
        ctx: &mut Context,
    ) -> Option<Vec<u8>> {
        let mut cmd = load.cmd;
        if last.quiet != 0 {
            cmd.quiet = last.quiet;
        }
        if cmd.action == b'f' {
            let result = result.and_then(|decoded| match load.frame {
                Some((key, number)) => self.add_frame(&cmd, load.screen, key, number, decoded),
                None => Err(GraphicsError::new("ENOENT", "Image is gone")),
            });
            return answer(&cmd, &result, "");
        }
        if let Some(id) = load.query {
            // Queries only check the data; the image is not kept.
            let q = Command {
                id,
                quiet: cmd.quiet,
                ..Command::default()
            };
            return answer(&q, &result.map(|_| ()), "");
        }
        let decoded = match result {
            Ok(decoded) => decoded,
            Err(e) => return answer(&cmd, &Err(e), ""),
        };
        let data = match decoded.pixels {
            Pixels::Rgba(px) => ImageData::Rgba(vec![Frame::new(px)]),
            Pixels::Indexed { data, alpha } => ImageData::Indexed {
                data,
                alpha,
                rgba: None,
            },
        };
        let mut image = Image::new(decoded.width, decoded.height, data);
        image.id = cmd.id;
        image.number = cmd.number;
        image.transient = cmd.hints & 1 != 0;
        image.atime = self.tick();
        let key = image.key;
        let set = self.set_mut(load.screen);
        if let Some(i) = set.by_id(cmd.id) {
            // Retransmitted while this one was loading.
            set.images.remove(i);
        }
        set.add(image);
        self.remove_orphans(load.screen);
        // The answer is about the transmission; errors placing the image
        // are not reported (like kitty).
        let reply = answer(&cmd, &Ok(()), "");
        if cmd.action == b'T'
            && let Err((_, e)) = self.put_image(&cmd, load.screen, key, ctx)
        {
            log::debug!("graphics: cannot place image: {}:{}", e.code, e.msg);
        }
        self.enforce_quota(Some(key));
        reply
    }
}

impl Graphics {
    /// Append a chunk to the data of `load` (not in `self`), refusing to
    /// grow past its cap. The allocation grows geometrically up to the
    /// cap, and the memory quota makes room for the growth first.
    fn append(&mut self, load: &mut Loading, chunk: &[u8]) -> Result<(), GraphicsError> {
        let data = &mut load.data;
        let needed = data.len() + chunk.len();
        if needed > load.cap {
            return Err(GraphicsError::new("EFBIG", "Too much data"));
        }
        let held = data.capacity();
        if needed > held {
            let target = needed.max(held.saturating_mul(2)).min(load.cap);
            let keep = load.frame.map(|(key, _)| key);
            if !self.make_room(target - held, held, keep) {
                let msg = if keep.is_some() {
                    "Cache size exceeded cannot add new frames"
                } else {
                    "Image data larger than the image memory left"
                };
                return Err(GraphicsError::new("ENOSPC", msg));
            }
            data.reserve_exact(target - data.len());
        }
        data.extend_from_slice(chunk);
        Ok(())
    }
}

/// Turn the received bytes into pixels (taking them out of `load`).
/// `max`: most bytes a decoded PNG may take. `room` is asked for the
/// memory decoding takes before it is allocated.
fn decode(
    load: &mut Loading,
    from_file: bool,
    max: usize,
    room: &mut Room<'_>,
) -> Result<Decoded, GraphicsError> {
    let cmd = load.cmd;
    let received = std::mem::take(&mut load.data);
    let format = if cmd.format == 0 { RGBA } else { cmd.format };
    let insufficient = |got: usize, want: usize| {
        if from_file {
            log::debug!("graphics: insufficient image data in file: {got} < {want}");
            file::file_error()
        } else {
            GraphicsError::new(
                "ENODATA",
                format!("Insufficient image data: {got} < {want}"),
            )
        }
    };
    if format == PNG {
        let (data, inflated) = if cmd.compression != 0 {
            let data = decode::inflate_unknown(&received, max)?;
            let held = data.capacity();
            (data, held)
        } else {
            (received, 0)
        };
        let (width, height, rgba) =
            decode::png(&data, max, &mut |n| room(n.saturating_add(inflated)))?;
        return Ok(Decoded {
            width,
            height,
            pixels: Pixels::Rgba(rgba),
        });
    }
    // Inflating makes a copy, and so does expanding RGB to RGBA.
    let inflated = if cmd.compression != 0 {
        load.expected
    } else {
        0
    };
    let expanded = if format == RGB {
        decode::rgba_len(cmd.data_width, cmd.data_height).unwrap_or(usize::MAX)
    } else {
        0
    };
    if !room(inflated.saturating_add(expanded)) {
        return Err(GraphicsError::no_room());
    }
    let mut data = if cmd.compression != 0 {
        decode::inflate(&received, load.expected)?
    } else {
        received
    };
    if data.len() < load.expected {
        return Err(insufficient(data.len(), load.expected));
    }
    data.truncate(load.expected);
    let pixels = match format {
        INDEXED | INDEXED_ALPHA => Pixels::Indexed {
            data,
            alpha: format == INDEXED_ALPHA,
        },
        _ => Pixels::Rgba(decode::raw_to_rgba(format, data)),
    };
    Ok(Decoded {
        width: cmd.data_width,
        height: cmd.data_height,
        pixels,
    })
}
