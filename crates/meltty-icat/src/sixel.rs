//! Sixel output, for terminals that show neither kitty's images nor
//! iTerm2's but sixel (xterm, foot, Windows Terminal, mlterm …).
//!
//! The image is quantized to at most [`MAX_COLORS`] colours by median
//! cut over its colours at 5 bits a channel, without dithering, and
//! written with run-length encoding. Pixels at least half transparent
//! are left out (background mode 1: the terminal's background shows).

use image::RgbaImage;

/// Most colour registers used: what xterm and most terminals have.
pub const MAX_COLORS: usize = 256;

/// Colours at 5 bits a channel.
const BUCKETS: usize = 1 << 15;

/// The 15-bit colour of an RGBA pixel, or `None` if it is transparent.
fn bucket(px: [u8; 4]) -> Option<u16> {
    (px[3] >= 128).then(|| {
        (u16::from(px[0] >> 3) << 10) | (u16::from(px[1] >> 3) << 5) | u16::from(px[2] >> 3)
    })
}

/// A channel (0 red, 1 green, 2 blue) of a 15-bit colour.
fn channel(c: u16, ch: usize) -> u16 {
    (c >> (10 - 5 * ch)) & 31
}

/// A palette of at most [`MAX_COLORS`] colours for `image`, and the
/// register of each 15-bit colour.
fn quantize(image: &RgbaImage) -> (Vec<[u8; 3]>, Vec<u8>) {
    let mut counts = vec![0u32; BUCKETS];
    let mut sums = vec![[0u64; 3]; BUCKETS];
    for px in image.pixels() {
        if let Some(c) = bucket(px.0) {
            let c = usize::from(c);
            counts[c] = counts[c].saturating_add(1);
            for (sum, &v) in sums[c].iter_mut().zip(&px.0[..3]) {
                *sum += u64::from(v);
            }
        }
    }
    let colors: Vec<u16> = (0..BUCKETS as u16)
        .filter(|&c| counts[usize::from(c)] > 0)
        .collect();
    // Median cut: split the box with the most pixels (that has two
    // colours) across its widest channel, at the median pixel.
    let mut boxes: Vec<Vec<u16>> = vec![colors];
    while boxes.len() < MAX_COLORS {
        let weight =
            |b: &Vec<u16>| -> u64 { b.iter().map(|&c| u64::from(counts[usize::from(c)])).sum() };
        let Some(i) = (0..boxes.len())
            .filter(|&i| boxes[i].len() > 1)
            .max_by_key(|&i| weight(&boxes[i]))
        else {
            break;
        };
        let mut b = std::mem::take(&mut boxes[i]);
        let range = |ch: usize| {
            let (lo, hi) = b.iter().fold((31, 0), |(lo, hi), &c| {
                (channel(c, ch).min(lo), channel(c, ch).max(hi))
            });
            hi - lo
        };
        let ch = (0..3).max_by_key(|&ch| range(ch)).unwrap_or(0);
        b.sort_unstable_by_key(|&c| channel(c, ch));
        let half = weight(&b) / 2;
        let mut seen = 0;
        let at = b
            .iter()
            .position(|&c| {
                seen += u64::from(counts[usize::from(c)]);
                seen > half
            })
            .unwrap_or(0)
            .clamp(1, b.len() - 1);
        let upper = b.split_off(at);
        boxes[i] = b;
        boxes.push(upper);
    }
    boxes.retain(|b| !b.is_empty());
    let mut map = vec![0u8; BUCKETS];
    let palette = boxes
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let (mut n, mut sum) = (0u64, [0u64; 3]);
            for &c in b {
                let c = usize::from(c);
                map[c] = i as u8;
                n += u64::from(counts[c]);
                for (s, &v) in sum.iter_mut().zip(&sums[c]) {
                    *s += v;
                }
            }
            sum.map(|s| (s / n.max(1)) as u8)
        })
        .collect();
    (palette, map)
}

/// Write `n` sixels `c`, run-length encoded.
fn run(out: &mut Vec<u8>, c: u8, n: usize) {
    if n > 3 {
        out.extend_from_slice(format!("!{n}").as_bytes());
        out.push(c);
    } else {
        out.extend(std::iter::repeat_n(c, n));
    }
}

/// `image` as a sixel DCS sequence (background mode 1, raster
/// attributes with its size).
pub fn encode(image: &RgbaImage) -> Vec<u8> {
    let (w, h) = (image.width() as usize, image.height() as usize);
    let (palette, map) = quantize(image);
    let mut out = format!("\x1bP0;1;0q\"1;1;{w};{h}").into_bytes();
    let percent = |v: u8| (u32::from(v) * 100 + 127) / 255;
    for (i, [r, g, b]) in palette.iter().enumerate() {
        let (r, g, b) = (percent(*r), percent(*g), percent(*b));
        out.extend_from_slice(format!("#{i};2;{r};{g};{b}").as_bytes());
    }
    // The bits of each colour across the band, and where they are.
    let n = palette.len();
    let mut bits = vec![0u8; n * w];
    let mut span = vec![(usize::MAX, 0usize); n];
    for top in (0..h).step_by(6) {
        for y in top..(top + 6).min(h) {
            for x in 0..w {
                let px = image.get_pixel(x as u32, y as u32).0;
                if let Some(c) = bucket(px) {
                    let i = usize::from(map[usize::from(c)]);
                    bits[i * w + x] |= 1 << (y - top);
                    let s = &mut span[i];
                    *s = (s.0.min(x), s.1.max(x + 1));
                }
            }
        }
        for (i, s) in span.iter_mut().enumerate() {
            let (start, end) = std::mem::replace(s, (usize::MAX, 0));
            if start >= end {
                continue;
            }
            out.extend_from_slice(format!("#{i}").as_bytes());
            let row = &mut bits[i * w..(i + 1) * w];
            // From the left edge: `$` goes back to it.
            run(&mut out, b'?', start);
            let mut x = start;
            while x < end {
                let b = row[x];
                let len = row[x..end].iter().take_while(|&&v| v == b).count();
                run(&mut out, 63 + b, len);
                x += len;
            }
            row[start..end].fill(0);
            out.push(b'$');
        }
        out.push(b'-');
    }
    out.extend_from_slice(b"\x1b\\");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn few_colours_are_kept_exactly() {
        let img = RgbaImage::from_fn(4, 7, |x, y| match (x, y) {
            (0, _) => Rgba([255, 0, 0, 255]),
            (1, _) => Rgba([0, 0, 248, 255]),
            (2, 0) => Rgba([0, 0, 0, 0]),
            _ => Rgba([0, 255, 0, 255]),
        });
        let (palette, _) = quantize(&img);
        let mut sorted = palette.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, [[0, 0, 248], [0, 255, 0], [255, 0, 0]]);
        let text = String::from_utf8(encode(&img)).unwrap();
        assert!(text.starts_with("\x1bP0;1;0q\"1;1;4;7#"), "{text}");
        assert!(text.ends_with("-\x1b\\"));
        assert_eq!(text.matches('-').count(), 2, "two bands");
    }

    #[test]
    fn many_colours_fit_the_registers() {
        let img = RgbaImage::from_fn(64, 64, |x, y| {
            Rgba([(x * 4) as u8, (y * 4) as u8, 128, 255])
        });
        let (palette, map) = quantize(&img);
        assert_eq!(palette.len(), MAX_COLORS);
        // Every colour maps close to itself.
        for px in img.pixels() {
            let c = palette[usize::from(map[usize::from(bucket(px.0).unwrap())])];
            for (a, b) in c.iter().zip(&px.0[..3]) {
                assert!(a.abs_diff(*b) <= 24, "{c:?} for {px:?}");
            }
        }
    }

    #[test]
    fn transparent_and_empty_images() {
        let img = RgbaImage::new(3, 2);
        let text = String::from_utf8(encode(&img)).unwrap();
        assert_eq!(text, "\x1bP0;1;0q\"1;1;3;2-\x1b\\");
        let img = RgbaImage::new(0, 0);
        assert!(encode(&img).ends_with(b"\x1b\\"));
    }
}
