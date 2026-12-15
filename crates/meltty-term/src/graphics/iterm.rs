//! iTerm2 inline images (<https://iterm2.com/documentation-images.html>):
//! `OSC 1337 ; File = args : base64 ST`, or the same file in parts:
//! `MultipartFile = args`, any number of `FilePart = base64`, `FileEnd`.
//!
//! The file is decoded with the `image` crate (PNG, JPEG, GIF, BMP, WebP
//! and TIFF; animated GIF, PNG and WebP play) and sized like iTerm2 does
//! (see [`layout`]). Only inline files are shown: iTerm2 offers other
//! files (`inline=0`, the default) as downloads, which meltty ignores.
//!
//! Everything is bounded: the encoded file by the image memory limit (and
//! the parser's OSC cap), the decoder's allocations and the decoded
//! pixels by the same limit, an image side by [`MAX_DIMENSION`], and the
//! frames of an animation by [`MAX_ANIMATION_BYTES`] and [`MAX_FRAMES`].

use std::io::Cursor;
use std::sync::Arc;

use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::metadata::LoopCount;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};

use super::animation::MAX_FRAMES;
use super::base64;
use super::decode::Room;
use super::placement::CellSize;
use super::store::Frame;
use super::{Graphics, GraphicsError, ImageDecode, InlineImage, MAX_DIMENSION};

/// Most memory the frames of one animation take; frames past it are
/// dropped (the animation plays the ones that fit).
pub(crate) const MAX_ANIMATION_BYTES: usize = 128 * 1024 * 1024;

/// Most rows an image is high (iTerm2's limit).
pub(crate) const MAX_ROWS: u32 = 255;

/// Shortest frame delay honoured, in milliseconds; shorter delays (often
/// 0 in GIFs) play at [`SLOW_FRAME`], like browsers do.
const MIN_FRAME_DELAY: u32 = 20;
const SLOW_FRAME: u32 = 100;

/// Longest file name kept (for logging).
const MAX_NAME_LEN: usize = 256;

/// A requested image width or height.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Dim {
    /// From the image's own size (and the other dimension).
    #[default]
    Auto,
    /// `N`: character cells.
    Cells(u32),
    /// `Npx`: pixels.
    Pixels(u32),
    /// `N%`: percent of the screen's width or height.
    Percent(u32),
}

impl Dim {
    /// Parse `N`, `Npx`, `N%` or `auto`. Like iTerm2, the number's
    /// leading digits count; without any the dimension is automatic.
    fn parse(value: &[u8]) -> Dim {
        let value = value.trim_ascii();
        if value.eq_ignore_ascii_case(b"auto") {
            return Dim::Auto;
        }
        let Some(n) = leading_number(value) else {
            return Dim::Auto;
        };
        if value.ends_with(b"px") {
            Dim::Pixels(n)
        } else if value.ends_with(b"%") {
            Dim::Percent(n)
        } else {
            Dim::Cells(n)
        }
    }
}

/// The leading decimal digits of `value` (after an optional `+`),
/// saturating.
fn leading_number(value: &[u8]) -> Option<u32> {
    let value = value.strip_prefix(b"+").unwrap_or(value);
    let digits = value.iter().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    Some(value[..digits].iter().fold(0u32, |n, &d| {
        n.saturating_mul(10).saturating_add(u32::from(d - b'0'))
    }))
}

/// A boolean argument, read like Cocoa's `boolValue` (as iTerm2 does):
/// true if it starts with `Y`, `y`, `T`, `t` or a non-zero digit.
fn bool_value(value: &[u8]) -> bool {
    let value = value.trim_ascii_start();
    let value = value
        .strip_prefix(b"+")
        .or_else(|| value.strip_prefix(b"-"))
        .unwrap_or(value);
    let first = value.iter().find(|&&b| b != b'0');
    matches!(first, Some(b'Y' | b'y' | b'T' | b't' | b'1'..=b'9'))
}

/// The arguments of a file transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Args {
    /// The file name (base64 in the sequence), for logging.
    pub name: Option<String>,
    /// The file size in bytes, if given.
    pub size: Option<u64>,
    pub width: Dim,
    pub height: Dim,
    /// Keep the image's aspect ratio inside the requested size (default)
    /// rather than stretching it.
    pub preserve_aspect_ratio: bool,
    /// Show the file (`inline=1`) rather than download it.
    pub inline: bool,
    /// WezTerm's `doNotMoveCursor=1`: the cursor stays where it was.
    pub move_cursor: bool,
}

impl Default for Args {
    fn default() -> Args {
        Args {
            name: None,
            size: None,
            width: Dim::Auto,
            height: Dim::Auto,
            preserve_aspect_ratio: true,
            inline: false,
            move_cursor: true,
        }
    }
}

impl Args {
    /// Parse `key=value;key=value…`. Unknown keys, and parts without a
    /// value (like the empty first one of WezTerm's `File=;size=…`), are
    /// ignored.
    pub fn parse(args: &[u8]) -> Args {
        let mut out = Args::default();
        for part in args.split(|&b| b == b';') {
            let Some(eq) = part.iter().position(|&b| b == b'=') else {
                continue;
            };
            let (key, value) = (&part[..eq], &part[eq + 1..]);
            match key {
                b"name" => out.name = decode_name(value),
                b"size" => out.size = leading_number(value).map(u64::from),
                b"width" => out.width = Dim::parse(value),
                b"height" => out.height = Dim::parse(value),
                b"preserveAspectRatio" => out.preserve_aspect_ratio = bool_value(value),
                b"inline" => out.inline = bool_value(value),
                b"doNotMoveCursor" => out.move_cursor = !bool_value(value),
                _ => {}
            }
        }
        out
    }

    /// The name for log lines.
    pub(crate) fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or("unnamed file")
    }
}

/// A base64 file name, shortened and without control characters.
fn decode_name(value: &[u8]) -> Option<String> {
    let value = &value[..value.len().min((MAX_NAME_LEN / 3 + 1) * 4)];
    let mut bytes = Vec::new();
    let mut stream = base64::Stream::default();
    if !stream.feed(value, &mut bytes) || !stream.finish(&mut bytes) {
        return None;
    }
    let name: String = String::from_utf8_lossy(&bytes)
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_LEN)
        .collect();
    (!name.is_empty()).then_some(name)
}

/// Where and how big an image is drawn, in cells.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Layout {
    /// The cells the image takes.
    pub cols: u32,
    pub rows: u32,
    /// The size drawn from the top-left corner of those cells, in cells
    /// (fractions allowed), at most `cols` × `rows`.
    pub extent: (f32, f32),
}

/// Size an `image_w × image_h` pixel image as iTerm2 does, on a screen of
/// `screen_cols × screen_rows` cells with the cursor in column `x`.
///
/// The requested width and height (cells, pixels, percent of the screen,
/// or automatic) give the cells the image takes; an automatic dimension
/// follows the image's aspect ratio, both automatic its own size. An
/// image wider than the rest of the line, or higher than [`MAX_ROWS`], is
/// scaled down to fit. With `preserve_aspect_ratio` the image is fitted
/// into the requested size, keeping its proportions, at the top-left
/// corner of its cells; without, it is stretched to the requested size.
pub(crate) fn layout(
    args: &Args,
    image_w: u32,
    image_h: u32,
    cell: CellSize,
    screen_cols: u32,
    screen_rows: u32,
    x: u32,
) -> Layout {
    let (cw, ch) = (f64::from(cell.w.max(1)), f64::from(cell.h.max(1)));
    let (iw, ih) = (f64::from(image_w.max(1)), f64::from(image_h.max(1)));
    let percent = |p: u32| f64::from(p.min(100)) / 100.0;

    // Width in cells and in pixels; `None` when it follows the height.
    let width = match (args.width, args.height) {
        (Dim::Pixels(n), _) => Some(((f64::from(n) / cw).ceil(), f64::from(n))),
        (Dim::Percent(p), _) => {
            let cols = f64::from(screen_cols) * percent(p);
            Some((cols.ceil(), cols * cw))
        }
        (Dim::Cells(n), _) => Some((f64::from(n), f64::from(n) * cw)),
        (Dim::Auto, Dim::Auto) => Some(((iw / cw).ceil(), iw)),
        (Dim::Auto, _) => None,
    };
    let (mut rows, mut req_h) = match args.height {
        Dim::Pixels(n) => ((f64::from(n) / ch).ceil(), f64::from(n)),
        Dim::Percent(p) => {
            let rows = f64::from(screen_rows) * percent(p);
            (rows.ceil(), rows * ch)
        }
        Dim::Cells(n) => (f64::from(n), f64::from(n) * ch),
        Dim::Auto => {
            let h = width.map_or(ih, |(_, w)| w * ih / iw);
            ((h / ch).ceil(), h)
        }
    };
    let (mut cols, mut req_w) = width.unwrap_or_else(|| {
        let w = req_h * iw / ih;
        ((w / cw).round(), w)
    });
    cols = cols.max(1.0);
    rows = rows.max(1.0);

    // Too wide for the rest of the line: scale down to fit.
    let max_cols = f64::from(screen_cols.saturating_sub(x).max(1));
    if cols > max_cols {
        let scale = max_cols / cols;
        cols = max_cols;
        rows = (rows * scale).trunc().max(1.0);
        req_w = cols * cw;
        req_h = rows * ch;
    }
    let max_rows = f64::from(MAX_ROWS);
    if rows > max_rows {
        let scale = max_rows / rows;
        rows = max_rows;
        cols = (cols * scale).trunc().max(1.0);
        req_w = cols * cw;
        req_h = rows * ch;
    }

    // The drawn size, within the cells.
    let (box_w, box_h) = (cols * cw, rows * ch);
    let (w, h) = if args.preserve_aspect_ratio {
        let (fit_w, fit_h) = (req_w.min(box_w), req_h.min(box_h));
        let scale = (fit_w / iw).min(fit_h / ih);
        (iw * scale, ih * scale)
    } else {
        (req_w.min(box_w), req_h.min(box_h))
    };
    Layout {
        cols: cols as u32,
        rows: rows as u32,
        extent: ((w / cw) as f32, (h / ch) as f32),
    }
}

/// A multipart transfer being received.
#[derive(Debug, Clone)]
pub(crate) struct Upload {
    args: Args,
    data: Vec<u8>,
    base64: base64::Stream,
    /// Most decoded bytes accepted.
    max: usize,
}

impl Upload {
    fn new(args: Args, max: usize) -> Option<Upload> {
        if args.size.is_some_and(|size| size > max as u64) {
            log::debug!(
                "iTerm2 image {} ignored: {} bytes, more than the image memory limit allows",
                args.display_name(),
                args.size.unwrap_or_default()
            );
            return None;
        }
        Some(Upload {
            args,
            data: Vec::new(),
            base64: base64::Stream::default(),
            max,
        })
    }

    /// Memory the file holds so far.
    pub fn held(&self) -> usize {
        self.data.capacity()
    }

    /// The allocation the file needs to take base64 `part`: grown
    /// geometrically, but not past the limit. `None` if it gets too big.
    fn capacity_for(&self, part: &[u8]) -> Option<usize> {
        // Each 4 characters decode to at most 3 bytes, plus a group
        // carried over.
        let most = (part.len() / 4 + 1) * 3;
        let needed = self.data.len().saturating_add(most);
        let max = self.max.saturating_add(3);
        if needed > max {
            log::debug!(
                "iTerm2 image {} ignored: more data than the image memory limit allows",
                self.args.display_name()
            );
            return None;
        }
        let capacity = self.data.capacity();
        Some(if needed > capacity {
            needed.max(capacity.saturating_mul(2)).min(max)
        } else {
            capacity
        })
    }

    /// Append base64 `part`. `false` if it is not base64 or the file gets
    /// too big.
    fn push(&mut self, part: &[u8]) -> bool {
        let Some(target) = self.capacity_for(part) else {
            return false;
        };
        if target > self.data.capacity() {
            self.data.reserve_exact(target - self.data.len());
        }
        if !self.base64.feed(part, &mut self.data) {
            log::debug!(
                "iTerm2 image {} ignored: invalid base64",
                self.args.display_name()
            );
            return false;
        }
        true
    }

    /// The whole file, if it arrived intact.
    fn finish(mut self) -> Option<(Args, Vec<u8>)> {
        if !self.base64.finish(&mut self.data) {
            log::debug!(
                "iTerm2 image {} ignored: truncated base64",
                self.args.display_name()
            );
            return None;
        }
        if self.data.len() > self.max {
            log::debug!(
                "iTerm2 image {} ignored: more data than the image memory limit allows",
                self.args.display_name()
            );
            return None;
        }
        Some((self.args, self.data))
    }
}

impl Graphics {
    /// `File=args:base64`: the image to decode and show, if any.
    pub(crate) fn iterm_file(&mut self, args_and_data: &[u8]) -> Option<ImageDecode> {
        if !self.enabled() {
            return None;
        }
        let Some(colon) = args_and_data.iter().position(|&b| b == b':') else {
            log::debug!("iTerm2 file without data ignored");
            return None;
        };
        let args = Args::parse(&args_and_data[..colon]);
        if !wanted(&args) {
            return None;
        }
        let mut upload = Upload::new(args, self.max_data())?;
        if !self.push_upload(&mut upload, &args_and_data[colon + 1..]) {
            return None;
        }
        let (args, data) = upload.finish()?;
        Some(self.iterm_decode(args, data))
    }

    /// Append base64 `part` to `upload` (not in `self`), making room for
    /// it in the memory quota first. `false` if it does not fit or is not
    /// base64.
    fn push_upload(&mut self, upload: &mut Upload, part: &[u8]) -> bool {
        let held = upload.held();
        let Some(target) = upload.capacity_for(part) else {
            return false;
        };
        if target > held && !self.make_room(target - held, held, None) {
            log::debug!(
                "iTerm2 image {} ignored: more data than the image memory left allows",
                upload.args.display_name()
            );
            return false;
        }
        upload.push(part)
    }

    /// `MultipartFile=args`: a transfer in parts starts (replacing any
    /// unfinished one).
    pub(crate) fn iterm_upload_start(&mut self, args: &[u8]) {
        self.upload = None;
        if !self.enabled() {
            return;
        }
        let args = Args::parse(args);
        if wanted(&args) {
            self.upload = Upload::new(args, self.max_data()).map(Box::new);
        }
    }

    /// `FilePart=base64`: more of the transfer. Without one (none
    /// started, or it failed) the data is dropped.
    pub(crate) fn iterm_upload_part(&mut self, data: &[u8]) {
        if let Some(mut upload) = self.upload.take()
            && self.push_upload(&mut upload, data)
        {
            self.upload = Some(upload);
        }
    }

    /// `FileEnd`: the transfer is complete; the image to decode and
    /// show, if any.
    pub(crate) fn iterm_upload_end(&mut self) -> Option<ImageDecode> {
        let (args, data) = self.upload.take()?.finish()?;
        Some(self.iterm_decode(args, data))
    }

    fn iterm_decode(&self, args: Args, data: Vec<u8>) -> ImageDecode {
        let max_bytes = self
            .limit
            .min(MAX_DIMENSION as usize * MAX_DIMENSION as usize * 4);
        ImageDecode::iterm(args, data, max_bytes)
    }
}

/// Decode the file `data` sent with `args` for display, allocating at
/// most about `max_bytes` for the pixels. `room` is asked for the pixels
/// before they are decoded (see [`decode`]). `None` (logged) if it is not
/// an image that can be shown.
pub(crate) fn decode_file(
    args: &Args,
    data: &[u8],
    max_bytes: usize,
    room: &mut Room<'_>,
) -> Option<InlineImage> {
    match decode(data, max_bytes, room) {
        Ok(image) => Some(image),
        Err(e) => {
            log::debug!("iTerm2 image {} ignored: {}", args.display_name(), e.msg);
            None
        }
    }
}

/// Whether to receive a file with `args`: only inline ones are shown.
fn wanted(args: &Args) -> bool {
    if !args.inline {
        log::info!(
            "iTerm2 file download ({}) ignored: only inline images are supported",
            args.display_name()
        );
    }
    args.inline
}

fn bad(msg: impl std::fmt::Display) -> GraphicsError {
    GraphicsError::new("EINVAL", msg.to_string())
}

/// Decode an image file into RGBA frames, allocating at most about
/// `max_bytes` for the pixels. `room` is asked for the pixels of each
/// frame before it is decoded.
pub(crate) fn decode(
    data: &[u8],
    max_bytes: usize,
    room: &mut Room<'_>,
) -> Result<InlineImage, GraphicsError> {
    let format = image::guess_format(data).map_err(|_| bad("unknown image format"))?;
    let animation = match format {
        ImageFormat::Gif => {
            let mut decoder = GifDecoder::new(Cursor::new(data)).map_err(bad)?;
            let size = decoder.dimensions();
            check_size(size, max_bytes)?;
            decoder.set_limits(limits(max_bytes)).map_err(bad)?;
            let loops = loop_count(decoder.loop_count());
            animation(decoder.into_frames(), size, loops, max_bytes, room)
        }
        ImageFormat::Png => {
            let decoder =
                PngDecoder::with_limits(Cursor::new(data), limits(max_bytes)).map_err(bad)?;
            let size = decoder.dimensions();
            check_size(size, max_bytes)?;
            if decoder.is_apng().unwrap_or(false) {
                let decoder = decoder.apng().map_err(bad)?;
                let loops = loop_count(decoder.loop_count());
                animation(decoder.into_frames(), size, loops, max_bytes, room)
            } else {
                None
            }
        }
        ImageFormat::WebP => {
            let mut decoder = WebPDecoder::new(Cursor::new(data)).map_err(bad)?;
            let size = decoder.dimensions();
            check_size(size, max_bytes)?;
            if decoder.has_animation() {
                decoder.set_limits(limits(max_bytes)).map_err(bad)?;
                let loops = loop_count(decoder.loop_count());
                animation(decoder.into_frames(), size, loops, max_bytes, room)
            } else {
                None
            }
        }
        _ => None,
    };
    match animation {
        Some(image) => Ok(image),
        None => still(data, format, max_bytes, room),
    }
}

/// RGBA bytes of a `width × height` frame.
fn frame_bytes((width, height): (u32, u32)) -> usize {
    (width as usize * height as usize).saturating_mul(4)
}

/// Decoder limits for `max_bytes`.
fn limits(max_bytes: usize) -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(max_bytes as u64);
    limits
}

/// Reject images larger than [`MAX_DIMENSION`] or than `max_bytes` of
/// RGBA, before decoding them.
fn check_size((width, height): (u32, u32), max_bytes: usize) -> Result<(), GraphicsError> {
    if width == 0 || height == 0 {
        return Err(bad("image has no pixels"));
    }
    if width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(bad(format!(
            "image too large: {width}x{height}, at most {MAX_DIMENSION}x{MAX_DIMENSION} allowed"
        )));
    }
    if (width as usize * height as usize).saturating_mul(4) > max_bytes {
        return Err(bad(format!(
            "image too large: {width}x{height} is more than the image memory limit"
        )));
    }
    Ok(())
}

fn loop_count(count: LoopCount) -> u32 {
    match count {
        LoopCount::Infinite => 0,
        LoopCount::Finite(n) => n.get(),
    }
}

/// A still image in `format`.
fn still(
    data: &[u8],
    format: ImageFormat,
    max_bytes: usize,
    room: &mut Room<'_>,
) -> Result<InlineImage, GraphicsError> {
    let mut reader = ImageReader::with_format(Cursor::new(data), format);
    reader.limits(limits(max_bytes));
    let mut decoder = reader.into_decoder().map_err(bad)?;
    check_size(decoder.dimensions(), max_bytes)?;
    if !room(frame_bytes(decoder.dimensions())) {
        return Err(GraphicsError::no_room());
    }
    let orientation = decoder.orientation().ok();
    let mut image = DynamicImage::from_decoder(decoder).map_err(bad)?;
    if let Some(orientation) = orientation {
        image.apply_orientation(orientation);
    }
    let image = image.into_rgba8();
    let (width, height) = image.dimensions();
    check_size((width, height), max_bytes)?;
    let pixels = image.into_raw();
    let opaque = is_opaque(&pixels);
    Ok(InlineImage {
        width,
        height,
        frames: vec![Frame::new(pixels)],
        loops: 0,
        opaque,
    })
}

/// The frames of an animation of `size` (in pixels), as many as fit in
/// the limits and the room `room` gives (asked before the first frame is
/// decoded, and for each other before it is kept). `None` if not even
/// the first frame decodes (the caller then tries a still image).
fn animation(
    frames: image::Frames<'_>,
    size: (u32, u32),
    loops: u32,
    max_bytes: usize,
    room: &mut Room<'_>,
) -> Option<InlineImage> {
    let budget = max_bytes.min(MAX_ANIMATION_BYTES);
    let mut out: Vec<Frame> = Vec::new();
    let (mut width, mut height) = (0, 0);
    let mut used = 0usize;
    let mut opaque = true;
    if !room(frame_bytes(size)) {
        return None;
    }
    for frame in frames {
        let frame = match frame {
            Ok(frame) => frame,
            Err(e) => {
                log::debug!("iTerm2 image: animation frame {} failed: {e}", out.len());
                break;
            }
        };
        let delay = frame.delay();
        let buffer = frame.into_buffer();
        if out.is_empty() {
            (width, height) = buffer.dimensions();
        } else if buffer.dimensions() != (width, height) {
            break;
        }
        used = used.saturating_add(buffer.as_raw().len());
        if out.len() >= MAX_FRAMES
            || (!out.is_empty() && (used > budget || !room(buffer.as_raw().len())))
        {
            log::debug!(
                "iTerm2 image: animation cut to {} frames, the most that fit",
                out.len()
            );
            break;
        }
        let (numer, denom) = delay.numer_denom_ms();
        let ms = numer.checked_div(denom).unwrap_or(0);
        let gap = if ms < MIN_FRAME_DELAY { SLOW_FRAME } else { ms };
        let pixels = buffer.into_raw();
        opaque &= is_opaque(&pixels);
        out.push(Frame {
            pixels: Arc::new(pixels),
            gap,
        });
    }
    if out.is_empty() || width == 0 || height == 0 {
        return None;
    }
    Some(InlineImage {
        width,
        height,
        frames: out,
        loops,
        opaque,
    })
}

fn is_opaque(rgba: &[u8]) -> bool {
    rgba.as_chunks::<4>().0.iter().all(|px| px[3] == 0xff)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: CellSize = CellSize { w: 10, h: 20 };

    fn args(s: &str) -> Args {
        Args::parse(s.as_bytes())
    }

    #[test]
    fn args_from_imgcat() {
        let a = args("inline=1;size=1234;name=aW1hZ2UucG5n;width=50%;preserveAspectRatio=0");
        assert_eq!(a.name.as_deref(), Some("image.png"));
        assert_eq!(a.size, Some(1234));
        assert_eq!(a.width, Dim::Percent(50));
        assert_eq!(a.height, Dim::Auto);
        assert!(!a.preserve_aspect_ratio);
        assert!(a.inline);
        assert!(a.move_cursor);
    }

    #[test]
    fn args_defaults_and_oddities() {
        let a = args("");
        assert_eq!(a, Args::default());
        assert!(!a.inline, "a download by default");
        assert!(a.preserve_aspect_ratio);
        // WezTerm's empty first argument, its doNotMoveCursor.
        let a = args(";size=3;inline=1;doNotMoveCursor=1");
        assert_eq!(a.size, Some(3));
        assert!(a.inline && !a.move_cursor);
        // Units.
        assert_eq!(args("width=12").width, Dim::Cells(12));
        assert_eq!(args("width=120px").width, Dim::Pixels(120));
        assert_eq!(args("height=auto").height, Dim::Auto);
        assert_eq!(args("height=33.3%").height, Dim::Percent(33));
        assert_eq!(args("height=bogus").height, Dim::Auto);
        assert_eq!(args("width=99999999999999").width, Dim::Cells(u32::MAX));
        // Booleans like Cocoa's boolValue.
        assert!(args("inline=yes").inline);
        assert!(args("inline=true").inline);
        assert!(args("inline=01").inline);
        assert!(!args("inline=0").inline);
        assert!(!args("inline=no").inline);
        // Unknown keys and parts without a value are skipped; bad names
        // are dropped.
        let a = args("type=image/png;mode=wide-gamut;junk;name=***;inline=1");
        assert!(a.inline);
        assert_eq!(a.name, None);
    }

    #[test]
    fn names_are_sanitised() {
        // "a\x1bb" in base64.
        assert_eq!(args("name=YRti").name.as_deref(), Some("ab"));
        let long = "eHh4".repeat(700);
        let name = args(&format!("name={long}")).name.unwrap();
        assert!(name.len() <= MAX_NAME_LEN);
    }

    fn lay(spec: &str, w: u32, h: u32, x: u32) -> Layout {
        layout(&args(spec), w, h, CELL, 80, 24, x)
    }

    #[test]
    fn automatic_size_is_the_image_size() {
        let l = lay("", 95, 30, 0);
        assert_eq!((l.cols, l.rows), (10, 2));
        assert_eq!(l.extent, (9.5, 1.5));
    }

    #[test]
    fn width_in_cells_keeps_the_aspect_ratio() {
        // 200 × 100 px into 10 cells: 100 px wide, 50 px high.
        let l = lay("width=10", 200, 100, 0);
        assert_eq!((l.cols, l.rows), (10, 3));
        assert_eq!(l.extent, (10.0, 2.5));
    }

    #[test]
    fn height_alone_rounds_the_width() {
        // 3 rows = 60 px high: 120 px = 12 cells wide.
        let l = lay("height=3", 200, 100, 0);
        assert_eq!((l.cols, l.rows), (12, 3));
        assert_eq!(l.extent, (12.0, 3.0));
        // 25 px wide = 2.5 cells, rounded to 3: fits in the box.
        let l = lay("height=1", 25, 20, 0);
        assert_eq!((l.cols, l.rows), (3, 1));
        assert_eq!(l.extent, (2.5, 1.0));
    }

    #[test]
    fn percent_and_pixels() {
        // 50% of 80 columns = 40 cells, 400 px: a 4:3 image is 300 px high.
        let l = lay("width=50%", 640, 480, 0);
        assert_eq!((l.cols, l.rows), (40, 15));
        assert_eq!(l.extent, (40.0, 15.0));
        let l = lay("width=25px;height=10%", 100, 100, 0);
        // 25 px = 3 cells; 10% of 24 rows = 2.4 rows = 3. The 48 px high
        // box holds a 25 × 25 px square.
        assert_eq!((l.cols, l.rows), (3, 3));
        assert_eq!(l.extent, (2.5, 1.25));
        assert_eq!(lay("width=500%", 10, 10, 0).cols, 80);
    }

    #[test]
    fn stretching_fills_the_requested_size() {
        let l = lay("width=10;height=2;preserveAspectRatio=0", 30, 300, 0);
        assert_eq!((l.cols, l.rows), (10, 2));
        assert_eq!(l.extent, (10.0, 2.0));
        // Kept: the tall image fits in the 40 px of height.
        let l = lay("width=10;height=2", 30, 300, 0);
        assert_eq!(l.extent, (0.4, 2.0));
    }

    #[test]
    fn too_wide_shrinks_to_the_rest_of_the_line() {
        // 200 cells wide from column 70: 10 columns left.
        let l = lay("width=200;height=20", 100, 100, 70);
        assert_eq!((l.cols, l.rows), (10, 1));
        assert_eq!(l.extent, (2.0, 1.0));
        // Automatic width too.
        let l = lay("", 2000, 400, 0);
        assert_eq!((l.cols, l.rows), (80, 8));
        assert_eq!(l.extent, (80.0, 8.0));
    }

    #[test]
    fn too_high_shrinks_to_255_rows() {
        let l = lay("width=1;height=1000", 100, 100, 0);
        assert_eq!((l.cols, l.rows), (1, MAX_ROWS));
        assert_eq!(l.extent, (1.0, 0.5));
    }

    #[test]
    fn hostile_sizes_stay_in_range() {
        for spec in [
            "width=4294967295;height=4294967295",
            "width=4294967295px",
            "height=4294967295px",
            "width=0;height=0",
            "width=0px;height=0%",
            "width=1px;height=4294967295",
        ] {
            for (w, h) in [(1, 1), (1, 10_000), (10_000, 1)] {
                for x in [0, 79, 1000] {
                    let l = lay(spec, w, h, x);
                    assert!((1..=80).contains(&l.cols), "{spec} {w}x{h}: {l:?}");
                    assert!((1..=MAX_ROWS).contains(&l.rows), "{spec} {w}x{h}: {l:?}");
                    assert!(l.extent.0.is_finite() && l.extent.1.is_finite());
                    assert!(l.extent.0 <= l.cols as f32 + 1e-3, "{spec}: {l:?}");
                    assert!(l.extent.1 <= l.rows as f32 + 1e-3, "{spec}: {l:?}");
                }
            }
        }
    }

    #[test]
    fn upload_is_capped() {
        let mut up = Upload::new(args("inline=1"), 6).unwrap();
        assert!(up.push(b"aGVs"));
        assert!(up.push(b"bG8h"));
        assert_eq!(up.finish().unwrap().1, b"hello!");
        let mut up = Upload::new(args("inline=1"), 6).unwrap();
        assert!(up.push(b"aGVsbG8h"));
        assert!(!up.push(b"aGVsbG8h"));
        assert!(Upload::new(args("inline=1;size=7"), 6).is_none());
        let mut up = Upload::new(args("inline=1"), 100).unwrap();
        assert!(!up.push(b"not base64!"));
    }

    /// A `w × 2` GIF of `frames` frames.
    fn gif(w: u32, frames: u8) -> Vec<u8> {
        use image::codecs::gif::GifEncoder;
        let mut out = Vec::new();
        {
            let mut enc = GifEncoder::new(&mut out);
            for i in 0..frames {
                let img = image::RgbaImage::from_pixel(w, 2, image::Rgba([i * 50, 0, 0, 255]));
                let delay = image::Delay::from_numer_denom_ms(100, 1);
                enc.encode_frame(image::Frame::from_parts(img, 0, 0, delay))
                    .unwrap();
            }
        }
        out
    }

    /// Decoding asks for the memory of the pixels before decoding them,
    /// and decodes nothing without it.
    #[test]
    fn decoding_asks_for_room_for_the_pixels_first() {
        let data = crate::graphics::decode::tests::encode_png(8, 4, &[9; 128]);
        let mut asked = Vec::new();
        let refused = decode(&data, 1 << 20, &mut |n| {
            asked.push(n);
            false
        });
        assert_eq!(refused.unwrap_err().code, "ENOSPC");
        assert_eq!(asked, [128]);
        let img = decode(&data, 1 << 20, &mut |n| n == 128).unwrap();
        assert_eq!((img.width, img.height), (8, 4));
        assert!(decode(&gif(4, 1), 1 << 20, &mut |_| false).is_err());
    }

    /// An animation keeps the frames the room given holds.
    #[test]
    fn animations_keep_the_frames_the_room_holds() {
        let data = gif(4, 3);
        let mut given = 0;
        let img = decode(&data, 1 << 20, &mut |n| {
            given += n;
            given <= 2 * 4 * 2 * 4
        })
        .unwrap();
        assert_eq!(img.frames.len(), 2);
        let img = decode(&data, 1 << 20, &mut |_| true).unwrap();
        assert_eq!(img.frames.len(), 3);
    }

    #[test]
    fn decode_rejects_garbage() {
        assert!(decode(b"", 1 << 20, &mut |_| true).is_err());
        assert!(decode(b"GIF89a", 1 << 20, &mut |_| true).is_err());
        assert!(decode(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR", 1 << 20, &mut |_| true).is_err());
        assert!(decode(&[0xff; 100], 1 << 20, &mut |_| true).is_err());
    }
}
