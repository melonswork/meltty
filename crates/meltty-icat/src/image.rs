//! Reading and decoding images.
//!
//! Files are untrusted: sizes are capped before anything is allocated
//! (the file, the image's pixels, the decoder's buffers, the frames of an
//! animation), and a bad file is an error, never a panic. An image is
//! decoded once at its own size, in its own colour type, and scaled
//! before anything else (rotating, converting to RGBA) touches it.

use std::fs::{File, Metadata};
use std::io::{Cursor, Read};
use std::num::NonZeroU32;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::imageops::FilterType;
use image::metadata::{LoopCount, Orientation};
use image::{
    AnimationDecoder, DynamicImage, GenericImageView, ImageDecoder, ImageFormat, ImageReader,
    Limits, RgbaImage,
};

use crate::Error;
use crate::args::Mirror;

/// Largest image file read.
pub const MAX_FILE: u64 = 256 << 20;

/// Largest width or height decoded.
const MAX_DECODED_DIMENSION: u32 = 30_000;

/// Most pixels an image (or an animation's canvas) may have: 8192 × 8192,
/// about 67 megapixels. Decoders keep up to a dozen bytes a pixel (a
/// progressive JPEG all its coefficients, a 16-bit PNG eight bytes), so
/// this, checked from the header before decoding, is what bounds their
/// memory: about 700 MB at worst (a progressive CMYK JPEG).
pub const MAX_PIXELS: u64 = 1 << 26;

/// Most memory a decoder may take for its own buffers, the decoded image
/// included.
const MAX_DECODER_BYTES: u64 = 1 << 30;

/// Most frames of an animation shown.
pub const MAX_FRAMES: usize = 1000;

/// Most bytes the (scaled) frames of an animation take together.
pub const MAX_ANIMATION_BYTES: usize = 256 << 20;

/// Most canvas pixels decoded for an animation, its frames together.
/// Every frame is put together on the whole canvas and scaled from it,
/// however small the frame itself is, so this bounds the work (a second
/// and a half): 8 frames of the largest canvas, 259 of 1920 × 1080. Tiny
/// frames on a huge canvas took minutes before.
pub const MAX_ANIMATION_PIXELS: u64 = 1 << 29;

/// The bytes of an image file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// The file name or URL, for messages and `imgcat -p`.
    pub name: String,
    /// The contents.
    pub data: Vec<u8>,
    /// The file's absolute path, when it is a regular file a terminal on
    /// this machine could read itself (see [`terminal_path`]).
    pub path: Option<PathBuf>,
}

/// Read an image file (at most [`MAX_FILE`] bytes).
pub fn read_file(path: &Path) -> Result<Source, Error> {
    let name = path.display().to_string();
    let fail = |e: std::io::Error| Error::Read(name.clone(), e.to_string());
    let file = File::open(path).map_err(fail)?;
    let meta = file.metadata().map_err(fail)?;
    if meta.is_dir() {
        return Err(Error::Read(name, "is a directory".into()));
    }
    let data = read_capped(file, &name)?;
    let path = meta.is_file().then(|| terminal_path(path, &meta)).flatten();
    Ok(Source { name, data, path })
}

/// The path a terminal on this machine reads the file opened as `path`
/// (with `meta`) by: absolute with links resolved, still that file, and
/// outside `/dev`, `/proc` and `/sys`, which terminals refuse to read
/// from (kitty, meltty). `None` for `/dev/stdin` and the like (on macOS
/// `/dev/fd/0`), whose data then goes another way.
pub fn terminal_path(path: &Path, meta: &Metadata) -> Option<PathBuf> {
    let real = path.canonicalize().ok()?;
    let top = real.components().find_map(|c| match c {
        Component::Normal(part) => Some(part),
        _ => None,
    })?;
    if ["dev", "proc", "sys"].iter().any(|refused| top == *refused) {
        return None;
    }
    let found = std::fs::metadata(&real).ok()?;
    ((found.dev(), found.ino()) == (meta.dev(), meta.ino())).then_some(real)
}

/// Read an image from standard input.
pub fn read_stdin() -> Result<Source, Error> {
    let name = "standard input".to_owned();
    let data = read_capped(std::io::stdin().lock(), &name)?;
    Ok(Source {
        name,
        data,
        path: None,
    })
}

/// Download an image with `curl` (at most [`MAX_FILE`] bytes).
pub fn read_url(url: &str) -> Result<Source, Error> {
    let fail = |e: String| Error::Read(url.to_owned(), e);
    let child = Command::new("curl")
        .args(["--fail", "--silent", "--show-error", "--location"])
        .arg("--max-filesize")
        .arg(MAX_FILE.to_string())
        .arg("--")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(fail(
                "downloading needs curl, which is not installed".into(),
            ));
        }
        Err(e) => return Err(fail(e.to_string())),
    };
    let stdout = child.stdout.take();
    let data = match stdout {
        Some(out) => read_capped(out, url),
        None => Err(fail("no output".into())),
    };
    let output = child.wait_with_output().map_err(|e| fail(e.to_string()))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let err = err.trim().trim_start_matches("curl: ");
        return Err(fail(if err.is_empty() {
            format!("curl failed ({})", output.status)
        } else {
            err.to_owned()
        }));
    }
    Ok(Source {
        name: url.to_owned(),
        data: data?,
        path: None,
    })
}

fn read_capped(reader: impl Read, name: &str) -> Result<Vec<u8>, Error> {
    let mut data = Vec::new();
    reader
        .take(MAX_FILE + 1)
        .read_to_end(&mut data)
        .map_err(|e| Error::Read(name.to_owned(), e.to_string()))?;
    if data.len() as u64 > MAX_FILE {
        return Err(Error::Read(
            name.to_owned(),
            format!("larger than {} MiB", MAX_FILE >> 20),
        ));
    }
    if data.is_empty() {
        return Err(Error::Read(name.to_owned(), "empty".into()));
    }
    Ok(data)
}

/// Refuse an image of more than [`MAX_PIXELS`] pixels.
fn check_pixels(width: u32, height: u32) -> Result<(), Error> {
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(Error::TooLarge);
    }
    Ok(())
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODED_DIMENSION);
    limits.max_image_height = Some(MAX_DECODED_DIMENSION);
    limits.max_alloc = Some(MAX_DECODER_BYTES);
    limits
}

/// What an image file is, read from its header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// The format.
    pub format: ImageFormat,
    /// Width as shown (after the orientation the file asks for).
    pub width: u32,
    /// Height as shown.
    pub height: u32,
    /// The file asks to be rotated or flipped.
    pub oriented: bool,
    /// The file may be an animation (GIF, APNG, animated WebP).
    pub animated: bool,
}

/// Read the header of `data`.
pub fn header(data: &[u8]) -> Result<Header, Error> {
    let mut reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|e| Error::Decode(e.to_string()))?;
    reader.limits(limits());
    let format = reader.format().ok_or(Error::UnknownFormat)?;
    let mut decoder = reader.into_decoder().map_err(decode_error)?;
    let (w, h) = decoder.dimensions();
    check_pixels(w, h)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let (width, height) = if swaps(orientation) { (h, w) } else { (w, h) };
    let animated = match format {
        ImageFormat::Gif => true,
        ImageFormat::Png => PngDecoder::with_limits(Cursor::new(data), limits())
            .and_then(|d| d.is_apng())
            .unwrap_or(false),
        ImageFormat::WebP => WebPDecoder::new(Cursor::new(data))
            .map(|d| d.has_animation())
            .unwrap_or(false),
        _ => false,
    };
    if width == 0 || height == 0 {
        return Err(Error::Decode("the image is empty".into()));
    }
    Ok(Header {
        format,
        width,
        height,
        oriented: orientation != Orientation::NoTransforms,
        animated,
    })
}

/// Whether `orientation` turns the image on its side (width and height
/// swap).
fn swaps(orientation: Orientation) -> bool {
    matches!(
        orientation,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    )
}

fn decode_error(e: image::ImageError) -> Error {
    match e {
        image::ImageError::Limits(_) => Error::TooLarge,
        image::ImageError::Unsupported(e) => Error::Decode(e.to_string()),
        e => Error::Decode(e.to_string()),
    }
}

/// Decode a still image to RGBA, rotated or flipped as the file asks,
/// and scaled to `size` (as shown, after the rotation).
///
/// It is scaled first, in the colour type it was decoded to: rotating it
/// or converting it to RGBA at its own size would take another copy of
/// it, four bytes a pixel for RGBA (3.6 GB for 30000 × 30000 grey pixels).
pub fn decode(data: &[u8], size: (u32, u32)) -> Result<RgbaImage, Error> {
    let mut reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|e| Error::Decode(e.to_string()))?;
    reader.limits(limits());
    let mut decoder = reader.into_decoder().map_err(decode_error)?;
    let (w, h) = decoder.dimensions();
    check_pixels(w, h)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let image = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    let stored = if swaps(orientation) {
        (size.1, size.0)
    } else {
        size
    };
    let mut image = scale(image, stored);
    image.apply_orientation(orientation);
    Ok(image.into_rgba8())
}

/// Extensions of the files a directory given to icat shows.
const IMAGE_EXTENSIONS: [&str; 8] = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff"];

/// Add the image files in directory `dir` and under it to `out`, by
/// name, depth first: the files with an extension of a format icat
/// reads. Symbolic links to directories are not followed (no loops);
/// directories that cannot be read are skipped.
pub fn image_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let is_image = || {
            path.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        };
        match entry.file_type() {
            Ok(t) if t.is_dir() => image_files(&path, out),
            Ok(_) if is_image() && path.is_file() => out.push(path),
            _ => {}
        }
    }
}

/// Change the pixels as `--mirror` and `--background` ask: flip, then
/// compose transparent pixels over the background colour.
pub fn adjust(image: &mut RgbaImage, background: Option<[u8; 3]>, mirror: Mirror) {
    if matches!(mirror, Mirror::Horizontal | Mirror::Both) {
        image::imageops::flip_horizontal_in_place(image);
    }
    if matches!(mirror, Mirror::Vertical | Mirror::Both) {
        image::imageops::flip_vertical_in_place(image);
    }
    let Some(bg) = background else {
        return;
    };
    for px in image.pixels_mut() {
        let a = u32::from(px[3]);
        if a == 255 {
            continue;
        }
        for (c, &b) in px.0[..3].iter_mut().zip(&bg) {
            *c = ((u32::from(*c) * a + u32::from(b) * (255 - a) + 127) / 255) as u8;
        }
        px[3] = 255;
    }
}

/// Whether the PNG `data` decodes: its image data is read row by row,
/// nothing kept but a row. A PNG goes to the terminal as it is only when
/// it does; the terminal's answer to a broken one goes unread (`q=2`),
/// so a truncated file showed nothing, and icat exited 0.
pub fn png_decodes(data: &[u8]) -> bool {
    let decoder = png::Decoder::new(Cursor::new(data));
    let Ok(mut reader) = decoder.read_info() else {
        return false;
    };
    loop {
        match reader.next_row() {
            Ok(Some(_)) => {}
            Ok(None) => return true,
            Err(_) => return false,
        }
    }
}

/// Scale `image` to `size`: averaging where it shrinks, a smooth filter
/// where it grows. Shrinking comes first, so the filter's buffer (the
/// source's width by the new height, 16 bytes a pixel) never has more
/// pixels than the result.
pub fn scale(image: DynamicImage, size: (u32, u32)) -> DynamicImage {
    let (w, h) = size;
    if image.dimensions() == (w, h) {
        return image;
    }
    let shrunk = (w.min(image.width()), h.min(image.height()));
    let image = if shrunk == image.dimensions() {
        image
    } else {
        image.thumbnail_exact(shrunk.0, shrunk.1)
    };
    if image.dimensions() == (w, h) {
        image
    } else {
        image.resize_exact(w, h, FilterType::CatmullRom)
    }
}

/// One frame of an animation.
#[derive(Debug, Clone)]
pub struct Frame {
    /// The whole picture, RGBA.
    pub image: RgbaImage,
    /// How long it shows, in milliseconds.
    pub delay_ms: u32,
}

/// The frames of an animation.
#[derive(Debug, Clone)]
pub struct Animation {
    /// The frames, scaled.
    pub frames: Vec<Frame>,
    /// How often it plays; `None`: forever.
    pub loops: Option<NonZeroU32>,
    /// Frames may have been left out (a limit was reached, or a broken
    /// frame came after good ones).
    pub truncated: bool,
}

/// Decode the frames of an animated GIF, PNG or WebP, each scaled to
/// `size`, within [`MAX_FRAMES`], [`MAX_ANIMATION_BYTES`] and
/// [`MAX_ANIMATION_PIXELS`].
pub fn decode_animation(
    data: &[u8],
    format: ImageFormat,
    size: (u32, u32),
) -> Result<Animation, Error> {
    let budget = Budget {
        bytes: MAX_ANIMATION_BYTES,
        pixels: MAX_ANIMATION_PIXELS,
    };
    match format {
        ImageFormat::Gif => {
            let mut decoder = GifDecoder::new(Cursor::new(data)).map_err(decode_error)?;
            decoder.set_limits(limits()).map_err(decode_error)?;
            let canvas = decoder.dimensions();
            frames(decoder, canvas, size, budget)
        }
        ImageFormat::Png => {
            let decoder =
                PngDecoder::with_limits(Cursor::new(data), limits()).map_err(decode_error)?;
            let canvas = decoder.dimensions();
            frames(decoder.apng().map_err(decode_error)?, canvas, size, budget)
        }
        ImageFormat::WebP => {
            let mut decoder = WebPDecoder::new(Cursor::new(data)).map_err(decode_error)?;
            decoder.set_limits(limits()).map_err(decode_error)?;
            let canvas = decoder.dimensions();
            frames(decoder, canvas, size, budget)
        }
        _ => Err(Error::Decode("not an animation".into())),
    }
}

/// What an animation may take.
#[derive(Debug, Clone, Copy)]
struct Budget {
    /// Bytes of scaled frames.
    bytes: usize,
    /// Canvas pixels decoded.
    pixels: u64,
}

/// The frames `decoder` produces on a canvas of `canvas` pixels, scaled
/// to `size`: at most [`MAX_FRAMES`], within `budget`. No frame is
/// decoded once the next would go over it.
fn frames<'a>(
    decoder: impl AnimationDecoder<'a>,
    canvas: (u32, u32),
    size: (u32, u32),
    budget: Budget,
) -> Result<Animation, Error> {
    check_pixels(canvas.0, canvas.1)?;
    let loops = match decoder.loop_count() {
        LoopCount::Infinite => None,
        LoopCount::Finite(n) => Some(n),
    };
    let frame_bytes = size.0 as usize * size.1 as usize * 4;
    let canvas_pixels = u64::from(canvas.0) * u64::from(canvas.1);
    let mut animation = Animation {
        frames: Vec::new(),
        loops,
        truncated: false,
    };
    let (mut bytes, mut pixels) = (0usize, 0u64);
    let mut decoder = decoder.into_frames();
    loop {
        if animation.frames.len() >= MAX_FRAMES
            || bytes + frame_bytes > budget.bytes
            || pixels + canvas_pixels > budget.pixels
        {
            animation.truncated = true;
            break;
        }
        let Some(frame) = decoder.next() else {
            break;
        };
        pixels += canvas_pixels;
        let frame = match frame {
            Ok(frame) => frame,
            Err(e) if animation.frames.is_empty() => return Err(decode_error(e)),
            Err(_) => {
                animation.truncated = true;
                break;
            }
        };
        bytes += frame_bytes;
        let (num, den) = frame.delay().numer_denom_ms();
        let ms = num.checked_div(den).unwrap_or(0);
        // Like browsers: (almost) no delay means the common default.
        let delay_ms = if ms <= 10 { 100 } else { ms };
        let image = scale(DynamicImage::ImageRgba8(frame.into_buffer()), size).into_rgba8();
        animation.frames.push(Frame { image, delay_ms });
    }
    if animation.frames.is_empty() {
        return Err(Error::Decode("the animation has no frames".into()));
    }
    Ok(animation)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{ImageEncoder, Rgba};
    use std::os::fd::AsRawFd;

    /// A `w × h` PNG with a gradient.
    pub(crate) fn png(w: u32, h: u32) -> Vec<u8> {
        let img = RgbaImage::from_fn(w, h, |x, y| Rgba([x as u8, y as u8, 128, 255]));
        let mut out = Vec::new();
        image::codecs::png::PngEncoder::new(&mut out)
            .write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgba8)
            .unwrap();
        out
    }

    /// A GIF of `frames` frames of `w × h`, looping forever.
    pub(crate) fn gif(w: u32, h: u32, frames: u32) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = GifEncoder::new(&mut out);
            enc.set_repeat(Repeat::Infinite).unwrap();
            for i in 0..frames {
                let img = RgbaImage::from_pixel(w, h, Rgba([(i * 60) as u8, 0, 0, 255]));
                let frame =
                    image::Frame::from_parts(img, 0, 0, image::Delay::from_numer_denom_ms(50, 1));
                enc.encode_frame(frame).unwrap();
            }
        }
        out
    }

    #[test]
    fn png_header_and_decode() {
        let data = png(40, 30);
        let h = header(&data).unwrap();
        assert_eq!((h.format, h.width, h.height), (ImageFormat::Png, 40, 30));
        assert!(!h.animated && !h.oriented);
        let img = decode(&data, (40, 30)).unwrap();
        assert_eq!(img.get_pixel(3, 2), &Rgba([3, 2, 128, 255]));
        let small = decode(&data, (20, 15)).unwrap();
        assert_eq!(small.dimensions(), (20, 15));
        let big = decode(&data, (80, 60)).unwrap();
        assert_eq!(big.dimensions(), (80, 60));
    }

    #[test]
    fn gif_frames() {
        let data = gif(8, 4, 3);
        let h = header(&data).unwrap();
        assert!(h.animated);
        let a = decode_animation(&data, h.format, (16, 8)).unwrap();
        assert_eq!(a.frames.len(), 3);
        assert_eq!(a.loops, None);
        assert!(!a.truncated);
        assert_eq!(a.frames[0].image.dimensions(), (16, 8));
        assert_eq!(a.frames[1].delay_ms, 50);
        assert_eq!(a.frames[2].image.get_pixel(0, 0)[0], 120);
    }

    #[test]
    fn animations_are_capped() {
        let data = gif(4, 4, 20);
        let decoder = GifDecoder::new(Cursor::new(&data[..])).unwrap();
        let budget = Budget {
            bytes: 8 * 8 * 4 * 5,
            pixels: u64::MAX,
        };
        let a = frames(decoder, (4, 4), (8, 8), budget).unwrap();
        assert!(a.truncated);
        assert_eq!(a.frames.len(), 5);
        // Canvas pixels count whatever the frames are scaled to.
        let decoder = GifDecoder::new(Cursor::new(&data[..])).unwrap();
        let budget = Budget {
            bytes: usize::MAX,
            pixels: 4 * 4 * 7 + 3,
        };
        let a = frames(decoder, (4, 4), (1, 1), budget).unwrap();
        assert!(a.truncated);
        assert_eq!(a.frames.len(), 7);
        let data = gif(1, 1, MAX_FRAMES as u32 + 5);
        let a = decode_animation(&data, ImageFormat::Gif, (1, 1)).unwrap();
        assert!(a.truncated);
        assert_eq!(a.frames.len(), MAX_FRAMES);
    }

    /// A GIF of a `w × h` canvas and `n` frames of one pixel each.
    fn sparse_gif(w: u16, h: u16, n: u16) -> Vec<u8> {
        let mut out = b"GIF89a".to_vec();
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&h.to_le_bytes());
        // A two-colour global table, then loop forever.
        out.extend_from_slice(b"\xf0\x00\x00\xff\x00\x00\x00\x00\xff");
        out.extend_from_slice(b"\x21\xff\x0bNETSCAPE2.0\x03\x01\x00\x00\x00");
        for i in 0..n {
            out.extend_from_slice(b"\x21\xf9\x04\x00\x05\x00\x00\x00");
            out.push(b',');
            for v in [i % w, 0, 1, 1] {
                out.extend_from_slice(&v.to_le_bytes());
            }
            // No local table; LZW of one pixel.
            out.extend_from_slice(b"\x00\x02\x02\x44\x01\x00");
        }
        out.push(b';');
        out
    }

    #[test]
    fn tiny_frames_on_a_huge_canvas_are_bounded() {
        // 1000 frames of a pixel on 4000 × 4000: 16 G canvas pixels to
        // put together and scale, 42 s of work, without the budget.
        let data = sparse_gif(4000, 4000, 1000);
        assert!(data.len() < 30_000, "{}", data.len());
        let start = std::time::Instant::now();
        let a = decode_animation(&data, ImageFormat::Gif, (2, 2)).unwrap();
        let per_frame = 4000 * 4000;
        assert_eq!(a.frames.len() as u64, MAX_ANIMATION_PIXELS / per_frame);
        assert!(a.truncated);
        // Generous: it takes about 1.5 s.
        assert!(start.elapsed() < std::time::Duration::from_secs(60));
    }

    #[test]
    fn garbage_is_an_error() {
        assert!(matches!(
            header(b"not an image at all"),
            Err(Error::UnknownFormat)
        ));
        let mut data = png(10, 10);
        data.truncate(data.len() / 2);
        assert!(decode(&data, (10, 10)).is_err());
        // A GIF header claiming 65535×65535 pixels.
        let mut bomb = b"GIF89a\xff\xff\xff\xff\x00\x00\x00".to_vec();
        bomb.extend_from_slice(b",\x00\x00\x00\x00\xff\xff\xff\xff\x00\x02\x02\x44\x01\x00;");
        assert!(decode_animation(&bomb, ImageFormat::Gif, (10, 10)).is_err());
        assert!(decode(&bomb, (10, 10)).is_err());
    }

    #[test]
    fn broken_pngs_do_not_decode() {
        let data = png(200, 100);
        assert!(png_decodes(&data));
        for cut in [300, data.len() / 2, data.len() - 20] {
            assert!(!png_decodes(&data[..cut]), "the first {cut} bytes");
        }
        // A flipped bit in the image data.
        let mut flipped = data.clone();
        let at = flipped.len() / 2;
        flipped[at] ^= 0x10;
        assert!(!png_decodes(&flipped));
        assert!(!png_decodes(b"\x89PNG\r\n\x1a\n"));
        // Grey 16-bit ones decode too.
        let mut grey = Vec::new();
        image::codecs::png::PngEncoder::new(&mut grey)
            .write_image(&[7; 10 * 3 * 2], 10, 3, image::ExtendedColorType::L16)
            .unwrap();
        assert!(png_decodes(&grey));
    }

    #[test]
    fn huge_png_is_refused_before_decoding() {
        // An IHDR claiming 100000×100000 pixels, and no data.
        let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = b"IHDR".to_vec();
        ihdr.extend_from_slice(&100_000u32.to_be_bytes());
        ihdr.extend_from_slice(&100_000u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        data.extend_from_slice(&13u32.to_be_bytes());
        data.extend_from_slice(&ihdr);
        data.extend_from_slice(&crc32(&ihdr).to_be_bytes());
        assert!(header(&data).is_err());
        assert!(decode(&data, (10, 10)).is_err());
    }

    /// A PNG of `w × h` (colour type `ct`, 8 bits) whose image data is
    /// empty: its header reads fine, decoding it fails.
    fn png_header_only(w: u32, h: u32, ct: u8) -> Vec<u8> {
        let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = w.to_be_bytes().to_vec();
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, ct, 0, 0, 0]);
        push_chunk(&mut data, b"IHDR", &ihdr);
        push_chunk(&mut data, b"IDAT", &[]);
        push_chunk(&mut data, b"IEND", &[]);
        data
    }

    fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let mut crc_input = kind.to_vec();
        crc_input.extend_from_slice(body);
        out.extend_from_slice(&crc_input);
        out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    }

    #[test]
    fn images_of_too_many_pixels_are_refused_before_decoding() {
        // Within the 30000 pixels a side, over the pixel count: a grey
        // image like this took 4.3 GB to show.
        for (w, h) in [(8193, 8193), (30_000, 30_000), (30_000, 2300)] {
            let data = png_header_only(w, h, 0);
            assert!(matches!(header(&data), Err(Error::TooLarge)), "{w}x{h}");
            assert!(matches!(decode(&data, (10, 10)), Err(Error::TooLarge)));
        }
        // The canvas of an animation counts too.
        let mut gif = b"GIF89a\x00\x30\x00\x30\x00\x00\x00".to_vec();
        gif.extend_from_slice(b",\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00;");
        assert!(matches!(header(&gif), Err(Error::TooLarge)));
    }

    /// A PNG of `w × h`, its left half red and its right half blue, with
    /// an EXIF orientation (an `eXIf` chunk before the image data).
    fn oriented_png(w: u32, h: u32, orientation: u16) -> Vec<u8> {
        let img = RgbaImage::from_fn(w, h, |x, _| {
            if x < w / 2 {
                Rgba([255, 0, 0, 255])
            } else {
                Rgba([0, 0, 255, 255])
            }
        });
        let mut plain = Vec::new();
        image::codecs::png::PngEncoder::new(&mut plain)
            .write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgba8)
            .unwrap();
        // Big-endian TIFF header, one IFD entry: orientation (0x0112),
        // SHORT, one value.
        let mut exif =
            b"MM\x00\x2a\x00\x00\x00\x08\x00\x01\x01\x12\x00\x03\x00\x00\x00\x01".to_vec();
        exif.extend_from_slice(&orientation.to_be_bytes());
        exif.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        // Signature (8) and IHDR (25) first.
        let mut out = plain[..33].to_vec();
        push_chunk(&mut out, b"eXIf", &exif);
        out.extend_from_slice(&plain[33..]);
        out
    }

    #[test]
    fn oriented_images_are_scaled_then_turned() {
        // 6: turn 90 degrees clockwise, so the left half goes on top.
        let data = oriented_png(40, 20, 6);
        let h = header(&data).unwrap();
        assert!(h.oriented);
        assert_eq!((h.width, h.height), (20, 40));
        for size in [(20, 40), (10, 20), (30, 60), (5, 50)] {
            let img = decode(&data, size).unwrap();
            assert_eq!(img.dimensions(), size);
            let (w, h) = size;
            assert_eq!(img.get_pixel(w / 2, 1), &Rgba([255, 0, 0, 255]), "{size:?}");
            assert_eq!(img.get_pixel(w / 2, h - 2), &Rgba([0, 0, 255, 255]));
        }
    }

    #[test]
    fn grey_and_deep_images_are_scaled_in_their_own_type() {
        let mut grey = Vec::new();
        image::codecs::png::PngEncoder::new(&mut grey)
            .write_image(&[200; 64 * 32], 64, 32, image::ExtendedColorType::L8)
            .unwrap();
        let img = decode(&grey, (16, 8)).unwrap();
        assert_eq!(img.dimensions(), (16, 8));
        assert_eq!(img.get_pixel(3, 3), &Rgba([200, 200, 200, 255]));
        let deep: Vec<u8> = [0xc8u8, 0xc8].repeat(64 * 32);
        let mut png16 = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png16)
            .write_image(&deep, 64, 32, image::ExtendedColorType::L16)
            .unwrap();
        let img = decode(&png16, (128, 64)).unwrap();
        assert_eq!(img.dimensions(), (128, 64));
        assert_eq!(img.get_pixel(70, 40), &Rgba([200, 200, 200, 255]));
    }

    #[test]
    fn stretching_shrinks_one_side_and_grows_the_other() {
        let wide = DynamicImage::ImageRgba8(RgbaImage::from_pixel(100, 10, Rgba([9, 8, 7, 255])));
        let tall = scale(wide, (10, 100)).into_rgba8();
        assert_eq!(tall.dimensions(), (10, 100));
        assert_eq!(tall.get_pixel(5, 50), &Rgba([9, 8, 7, 255]));
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    crc >> 1 ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    #[test]
    fn files_and_their_paths() {
        let dir = std::env::temp_dir().join(format!("meltty-icat-image-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.png");
        std::fs::write(&file, png(2, 2)).unwrap();
        let source = read_file(&file).unwrap();
        assert_eq!(source.path, Some(file.canonicalize().unwrap()));
        // As `/dev/stdin` gives it: the data, and no path in /dev (Linux
        // resolves it to the file's own).
        let open = File::open(&file).unwrap();
        let by_fd = PathBuf::from(format!("/dev/fd/{}", open.as_raw_fd()));
        let source = read_file(&by_fd).unwrap();
        assert_eq!(source.data, png(2, 2));
        assert!(
            source
                .path
                .as_deref()
                .is_none_or(|p| p == file.canonicalize().unwrap()),
            "{:?}",
            source.path
        );
        assert!(matches!(read_file(&dir), Err(Error::Read(..))));
        assert!(matches!(
            read_file(&dir.join("missing")),
            Err(Error::Read(..))
        ));
        std::fs::write(dir.join("empty"), b"").unwrap();
        assert!(matches!(
            read_file(&dir.join("empty")),
            Err(Error::Read(..))
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
