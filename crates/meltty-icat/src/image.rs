//! Reading and decoding images.
//!
//! Files are untrusted: sizes are capped before anything is allocated
//! (the file, the decoder's buffers, the frames of an animation), and a
//! bad file is an error, never a panic.

use std::fs::File;
use std::io::{Cursor, Read};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::imageops::{self, FilterType};
use image::metadata::{LoopCount, Orientation};
use image::{
    AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage,
};

use crate::Error;

/// Largest image file read.
pub const MAX_FILE: u64 = 256 << 20;

/// Largest width or height decoded.
const MAX_DECODED_DIMENSION: u32 = 30_000;

/// Most memory a decoder may take, the decoded image included.
const MAX_DECODER_BYTES: u64 = 1 << 30;

/// Most frames of an animation shown.
pub const MAX_FRAMES: usize = 1000;

/// Most bytes the (scaled) frames of an animation take together.
pub const MAX_ANIMATION_BYTES: usize = 256 << 20;

/// The bytes of an image file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// The file name or URL, for messages and `imgcat -p`.
    pub name: String,
    /// The contents.
    pub data: Vec<u8>,
    /// The file's absolute path, when it is a regular file a terminal on
    /// this machine could read itself.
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
    let path = meta.is_file().then(|| path.canonicalize().ok()).flatten();
    Ok(Source { name, data, path })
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
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let swap = matches!(
        orientation,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    );
    let (width, height) = if swap { (h, w) } else { (w, h) };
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

fn decode_error(e: image::ImageError) -> Error {
    match e {
        image::ImageError::Limits(_) => Error::TooLarge,
        image::ImageError::Unsupported(e) => Error::Decode(e.to_string()),
        e => Error::Decode(e.to_string()),
    }
}

/// Decode a still image to RGBA, rotated or flipped as the file asks,
/// and scaled to `size`.
pub fn decode(data: &[u8], size: (u32, u32)) -> Result<RgbaImage, Error> {
    let mut reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|e| Error::Decode(e.to_string()))?;
    reader.limits(limits());
    let mut decoder = reader.into_decoder().map_err(decode_error)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    image.apply_orientation(orientation);
    Ok(scale(image.into_rgba8(), size))
}

/// Scale `image` to `size`: averaging when it shrinks, a smooth filter
/// when it grows.
pub fn scale(image: RgbaImage, size: (u32, u32)) -> RgbaImage {
    let (w, h) = size;
    if image.dimensions() == (w, h) {
        image
    } else if w <= image.width() && h <= image.height() {
        imageops::thumbnail(&image, w, h)
    } else {
        imageops::resize(&image, w, h, FilterType::CatmullRom)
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
    /// Frames were left out (too many, too large, or a broken frame
    /// after good ones).
    pub truncated: bool,
}

/// Decode the frames of an animated GIF, PNG or WebP, each scaled to
/// `size`, within [`MAX_FRAMES`] and [`MAX_ANIMATION_BYTES`].
pub fn decode_animation(
    data: &[u8],
    format: ImageFormat,
    size: (u32, u32),
) -> Result<Animation, Error> {
    match format {
        ImageFormat::Gif => {
            let mut decoder = GifDecoder::new(Cursor::new(data)).map_err(decode_error)?;
            decoder.set_limits(limits()).map_err(decode_error)?;
            frames(decoder, size, MAX_ANIMATION_BYTES)
        }
        ImageFormat::Png => {
            let decoder = PngDecoder::with_limits(Cursor::new(data), limits())
                .and_then(PngDecoder::apng)
                .map_err(decode_error)?;
            frames(decoder, size, MAX_ANIMATION_BYTES)
        }
        ImageFormat::WebP => {
            let mut decoder = WebPDecoder::new(Cursor::new(data)).map_err(decode_error)?;
            decoder.set_limits(limits()).map_err(decode_error)?;
            frames(decoder, size, MAX_ANIMATION_BYTES)
        }
        _ => Err(Error::Decode("not an animation".into())),
    }
}

/// The frames `decoder` produces, scaled to `size`, at most
/// [`MAX_FRAMES`] taking at most `max_bytes`.
fn frames<'a>(
    decoder: impl AnimationDecoder<'a>,
    size: (u32, u32),
    max_bytes: usize,
) -> Result<Animation, Error> {
    let loops = match decoder.loop_count() {
        LoopCount::Infinite => None,
        LoopCount::Finite(n) => Some(n),
    };
    let frame_bytes = size.0 as usize * size.1 as usize * 4;
    let mut animation = Animation {
        frames: Vec::new(),
        loops,
        truncated: false,
    };
    let mut total = 0usize;
    for frame in decoder.into_frames() {
        let frame = match frame {
            Ok(frame) => frame,
            Err(e) if animation.frames.is_empty() => return Err(decode_error(e)),
            Err(_) => {
                animation.truncated = true;
                break;
            }
        };
        if animation.frames.len() >= MAX_FRAMES || total + frame_bytes > max_bytes {
            animation.truncated = true;
            break;
        }
        total += frame_bytes;
        let (num, den) = frame.delay().numer_denom_ms();
        let ms = num.checked_div(den).unwrap_or(0);
        // Like browsers: (almost) no delay means the common default.
        let delay_ms = if ms <= 10 { 100 } else { ms };
        let image = scale(frame.into_buffer(), size);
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
        let a = frames(decoder, (8, 8), 8 * 8 * 4 * 5).unwrap();
        assert!(a.truncated);
        assert_eq!(a.frames.len(), 5);
        let data = gif(1, 1, MAX_FRAMES as u32 + 5);
        let a = decode_animation(&data, ImageFormat::Gif, (1, 1)).unwrap();
        assert!(a.truncated);
        assert_eq!(a.frames.len(), MAX_FRAMES);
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
