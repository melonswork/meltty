//! Braille patterns, U+2800–U+28FF, drawn on an even grid so braille
//! graphs (btop, plotting tools) line up across cells.

use swash::zeno::{Command, PathBuilder};

use super::Canvas;

/// Column and row of dots 1–8 (bit 0–7 of the pattern).
const DOTS: [(u32, u32); 8] = [
    (0, 0),
    (0, 1),
    (0, 2),
    (1, 0),
    (1, 1),
    (1, 2),
    (0, 3),
    (1, 3),
];

/// Draws a braille pattern; false if `ch` is not one.
pub(super) fn draw(ch: char, c: &mut Canvas) -> bool {
    let Some(bits) = (ch as u32).checked_sub(0x2800).filter(|&b| b <= 0xFF) else {
        return false;
    };
    // Dots in a 2 × 4 grid, each a little over half its grid cell.
    let (col_w, row_h) = (c.width as f32 / 2.0, c.height as f32 / 4.0);
    let size = (col_w.min(row_h) * 0.6).round().max(1.0);
    for (i, &(col, row)) in DOTS.iter().enumerate() {
        if bits & (1 << i) == 0 {
            continue;
        }
        let x = (col as f32 * col_w + (col_w - size) / 2.0).round();
        let y = (row as f32 * row_h + (row_h - size) / 2.0).round();
        if size >= 4.0 {
            // Round dots once they are big enough to look round.
            let r = size / 2.0;
            let mut path: Vec<Command> = Vec::new();
            path.add_circle((x + r, y + r), r);
            c.fill(&path);
        } else {
            let (x, y, s) = (x as u32, y as u32, size as u32);
            c.rect(x, y, x + s, y + s, 255);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::tests::{SIZES, metrics, picture};
    use super::super::{GlyphBitmap, draw};

    fn glyph(bits: u32, w: u32, h: u32) -> Option<GlyphBitmap> {
        draw(char::from_u32(0x2800 + bits).unwrap(), &metrics(w, h, 1), 1)
    }

    /// The centre of mass of a bitmap's ink.
    fn centre(b: &GlyphBitmap) -> (f32, f32) {
        let (mut x, mut y, mut total) = (0.0, 0.0, 0.0);
        for py in 0..b.height {
            for px in 0..b.width {
                let a = b.alpha(px, py) as f32;
                x += a * px as f32;
                y += a * py as f32;
                total += a;
            }
        }
        (x / total, y / total)
    }

    #[test]
    fn the_blank_pattern_is_empty() {
        assert!(glyph(0, 8, 16).is_none());
    }

    #[test]
    fn dots_are_separate_and_in_braille_order() {
        for (w, h, _) in SIZES[1..].iter().copied() {
            let all = glyph(0xFF, w, h).unwrap();
            let dots: Vec<GlyphBitmap> = (0..8).map(|i| glyph(1 << i, w, h).unwrap()).collect();
            // Every dot is part of ⣿ and no two dots touch.
            for (i, a) in dots.iter().enumerate() {
                for (pa, pall) in a.data.iter().zip(&all.data) {
                    assert!(pa <= pall);
                }
                for b in &dots[i + 1..] {
                    assert!(a.data.iter().zip(&b.data).all(|(&p, &q)| p == 0 || q == 0));
                }
            }
            // Dots 1-3 and 7 on the left, 4-6 and 8 on the right, rows in
            // order top to bottom, columns and rows evenly aligned.
            let c: Vec<(f32, f32)> = dots.iter().map(centre).collect();
            let close = |a: f32, b: f32| (a - b).abs() < 0.01;
            for (left, right) in [(0, 3), (1, 4), (2, 5), (6, 7)] {
                assert!(close(c[left].1, c[right].1), "\n{}", picture(&all));
                assert!(c[left].0 < c[right].0);
            }
            for (a, b) in [(0, 1), (1, 2), (2, 6)] {
                assert!(
                    close(c[a].0, c[b].0) && c[a].1 < c[b].1,
                    "\n{}",
                    picture(&all)
                );
            }
        }
    }
}
