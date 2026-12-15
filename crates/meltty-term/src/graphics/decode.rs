//! Turning transmitted bytes into pixels: zlib inflation, PNG decoding and
//! the raw formats (24-bit RGB, 32-bit RGBA, 8/16-bit indexed colour).
//!
//! Every allocation here is bounded by the caller's limit, so hostile data
//! (a decompression bomb, a PNG claiming a gigantic size) fails cleanly.

use std::io::Cursor;

use super::{GraphicsError, MAX_DIMENSION};

/// Decoded pixels of an image or frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Pixels {
    /// Straight (not premultiplied) RGBA, 4 bytes per pixel.
    Rgba(Vec<u8>),
    /// Palette indices (`f=8`), or index and alpha pairs (`f=16`).
    Indexed {
        /// 1 or 2 bytes per pixel.
        data: Vec<u8>,
        /// Whether every pixel has an alpha byte.
        alpha: bool,
    },
}

/// Asked for the bytes the pixels about to be decoded take, before they
/// are: whether they may (the memory quota makes room for them first).
pub(crate) type Room<'a> = dyn FnMut(usize) -> bool + 'a;

/// Inflate zlib-compressed `data`, which must produce exactly `expected`
/// bytes (more is an error too: the size is part of the command).
pub(crate) fn inflate(data: &[u8], expected: usize) -> Result<Vec<u8>, GraphicsError> {
    // One byte more than expected detects oversized data without
    // allocating more.
    let limit = expected.saturating_add(1);
    match miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(data, limit) {
        Ok(out) if out.len() == expected => Ok(out),
        Ok(_) => Err(GraphicsError::new(
            "EINVAL",
            "Image data size post inflation does not match expected size",
        )),
        Err(e) if e.status == miniz_oxide::inflate::TINFLStatus::HasMoreOutput => {
            Err(GraphicsError::new(
                "EINVAL",
                "Image data size post inflation does not match expected size",
            ))
        }
        Err(e) => Err(GraphicsError::new(
            "EINVAL",
            format!("Failed to inflate image data with error: {:?}", e.status),
        )),
    }
}

/// Inflate zlib data of unknown size (compressed PNG data), producing at
/// most `limit` bytes.
pub(crate) fn inflate_unknown(data: &[u8], limit: usize) -> Result<Vec<u8>, GraphicsError> {
    miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(data, limit).map_err(|e| {
        GraphicsError::new(
            "EINVAL",
            format!("Failed to inflate image data with error: {:?}", e.status),
        )
    })
}

/// Decode a PNG into RGBA. `max_bytes` bounds the decoder's allocations
/// (the decoded image included); `room` is asked for the buffers once the
/// header gives their size.
pub(crate) fn png(
    data: &[u8],
    max_bytes: usize,
    room: &mut Room<'_>,
) -> Result<(u32, u32, Vec<u8>), GraphicsError> {
    let bad = |msg: String| GraphicsError::new("EBADPNG", msg);
    let limits = png::Limits { bytes: max_bytes };
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(data), limits);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(|e| bad(format!("Failed to read PNG header: {e}")))?;
    let (width, height) = reader.info().size();
    if width == 0 || height == 0 {
        return Err(bad("PNG image has zero width or height".into()));
    }
    if width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(bad(format!(
            "PNG image too large: {width}x{height}, at most {MAX_DIMENSION}x{MAX_DIMENSION} allowed"
        )));
    }
    let rgba_len = rgba_len(width, height).ok_or_else(|| bad("PNG image too large".into()))?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| bad("PNG image too large".into()))?;
    if size.max(rgba_len) > max_bytes {
        return Err(GraphicsError::new("EFBIG", "Too much data"));
    }
    // The decoded pixels, and the RGBA copy unless they are RGBA already.
    let rgba_already = reader.output_color_type().0 == png::ColorType::Rgba;
    if !room(if rgba_already {
        size
    } else {
        size.saturating_add(rgba_len)
    }) {
        return Err(GraphicsError::no_room());
    }
    let mut buf = vec![0; size];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| bad(format!("Failed to decode PNG data: {e}")))?;
    buf.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => expand(&buf, 3, |p| [p[0], p[1], p[2], 0xff]),
        png::ColorType::GrayscaleAlpha => expand(&buf, 2, |p| [p[0], p[0], p[0], p[1]]),
        png::ColorType::Grayscale => expand(&buf, 1, |p| [p[0], p[0], p[0], 0xff]),
        png::ColorType::Indexed => {
            return Err(bad("PNG palette was not expanded".into()));
        }
    };
    if rgba.len() != rgba_len {
        return Err(bad("PNG decoded to an unexpected size".into()));
    }
    Ok((width, height, rgba))
}

/// `width × height × 4`, if it fits.
pub(crate) fn rgba_len(width: u32, height: u32) -> Option<usize> {
    usize::try_from(u64::from(width) * u64::from(height) * 4).ok()
}

/// Convert pixels of `n` bytes to RGBA with `f`.
fn expand(src: &[u8], n: usize, f: impl Fn(&[u8]) -> [u8; 4]) -> Vec<u8> {
    let mut out = Vec::with_capacity(src.len() / n * 4);
    for p in src.chunks_exact(n) {
        out.extend_from_slice(&f(p));
    }
    out
}

/// Convert `data` of format `format` (24 or 32) to RGBA.
pub(crate) fn raw_to_rgba(format: u32, data: Vec<u8>) -> Vec<u8> {
    if format == 24 {
        expand(&data, 3, |p| [p[0], p[1], p[2], 0xff])
    } else {
        data
    }
}

/// The colours indexed images refer to: the 256 palette entries with
/// the special indices 248–255 resolved against the terminal's colours.
pub(crate) type IndexedPalette = [[u8; 3]; 256];

/// Convert indexed pixels to RGBA with `palette`.
pub(crate) fn indexed_to_rgba(data: &[u8], alpha: bool, palette: &IndexedPalette) -> Vec<u8> {
    if alpha {
        expand(data, 2, |p| {
            let [r, g, b] = palette[usize::from(p[0])];
            [r, g, b, p[1]]
        })
    } else {
        expand(data, 1, |p| {
            let [r, g, b] = palette[usize::from(p[0])];
            [r, g, b, 0xff]
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Encode RGBA pixels as a PNG.
    pub(crate) fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, width, height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().unwrap();
        writer.write_image_data(rgba).unwrap();
        writer.finish().unwrap();
        out
    }

    pub(crate) fn zlib(data: &[u8]) -> Vec<u8> {
        miniz_oxide::deflate::compress_to_vec_zlib(data, 6)
    }

    #[test]
    fn png_round_trip() {
        let px: Vec<u8> = (0..2 * 3 * 4).map(|i| i as u8).collect();
        let (w, h, rgba) = png(&encode_png(2, 3, &px), 1 << 20, &mut |_| true).unwrap();
        assert_eq!((w, h), (2, 3));
        assert_eq!(rgba, px);
    }

    #[test]
    fn rgb_png_gets_opaque_alpha() {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, 1, 1);
        enc.set_color(png::ColorType::Rgb);
        let mut w = enc.write_header().unwrap();
        w.write_image_data(&[1, 2, 3]).unwrap();
        w.finish().unwrap();
        assert_eq!(png(&out, 1 << 20, &mut |_| true).unwrap().2, [1, 2, 3, 255]);
    }

    #[test]
    fn truncated_png_is_an_error() {
        let data = encode_png(4, 4, &[7; 64]);
        for len in [0, 8, 20, data.len() / 2, data.len() - 13] {
            let err = png(&data[..len], 1 << 20, &mut |_| true).unwrap_err();
            assert_eq!(err.code, "EBADPNG", "{len}");
        }
    }

    #[test]
    fn png_bigger_than_the_limit_is_refused() {
        let data = encode_png(64, 64, &[0; 64 * 64 * 4]);
        assert!(png(&data, 1000, &mut |_| true).is_err());
    }

    #[test]
    fn huge_png_header_is_refused_before_allocating() {
        // A valid header claiming 20000x20000 pixels, no data.
        let mut data = encode_png(1, 1, &[0; 4]);
        data[16..20].copy_from_slice(&20000u32.to_be_bytes());
        data[20..24].copy_from_slice(&20000u32.to_be_bytes());
        // Fix the IHDR CRC so the decoder gets to the size check.
        let crc = crc32(&data[12..29]);
        data[29..33].copy_from_slice(&crc.to_be_bytes());
        let err = png(&data, usize::MAX, &mut |_| true).unwrap_err();
        assert_eq!(err.code, "EBADPNG");
    }

    /// The decoder asks for the memory of the pixels before decoding
    /// them, and decodes nothing without it.
    #[test]
    fn png_asks_for_room_before_decoding() {
        let data = encode_png(8, 4, &[9; 8 * 4 * 4]);
        let mut asked = Vec::new();
        let refused = png(&data, 1 << 20, &mut |n| {
            asked.push(n);
            false
        });
        assert_eq!(refused.unwrap_err().code, "ENOSPC");
        assert_eq!(asked, [8 * 4 * 4]);
        assert!(png(&data, 1 << 20, &mut |n| n == 8 * 4 * 4).is_ok());
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    #[test]
    fn inflate_checks_the_size() {
        let data = zlib(&[5; 100]);
        assert_eq!(inflate(&data, 100).unwrap(), [5; 100]);
        assert_eq!(inflate(&data, 99).unwrap_err().code, "EINVAL");
        assert_eq!(inflate(&data, 101).unwrap_err().code, "EINVAL");
        assert_eq!(inflate(b"garbage", 10).unwrap_err().code, "EINVAL");
    }

    #[test]
    fn zip_bomb_stops_at_the_limit() {
        let data = zlib(&vec![0; 10 << 20]);
        assert!(inflate(&data, 1000).is_err());
        assert!(inflate_unknown(&data, 1000).is_err());
    }
}
