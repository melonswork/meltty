//! Block elements (U+2580–U+259F) and the blocks of Symbols for Legacy
//! Computing: sextants (U+1FB00–U+1FB3B) and eighth blocks
//! (U+1FB70–U+1FB8F).
//!
//! All edges sit on one grid of rounded eighths (and thirds for
//! sextants), so complementary blocks such as ▀ and ▄ split a cell at the
//! same row and neighbouring cells tile without seams.

use super::Canvas;

/// Coverage of the shades ░ ▒ ▓.
const SHADES: [u8; 3] = [0x40, 0x80, 0xC0];

/// Draws a block character; false if `ch` is not one.
pub(super) fn draw(ch: char, c: &mut Canvas) -> bool {
    let b = Blocks {
        w: c.width,
        h: c.height,
    };
    let code = ch as u32;
    match code {
        0x2580 => b.rows(c, 0, 4, 255),
        // Lower one eighth … seven eighths.
        0x2581..=0x2587 => b.rows(c, 8 - (code - 0x2580), 8, 255),
        0x2588 => b.rows(c, 0, 8, 255),
        // Left seven eighths … one eighth.
        0x2589..=0x258F => b.cols(c, 0, 0x2590 - code, 255),
        0x2590 => b.cols(c, 4, 8, 255),
        0x2591..=0x2593 => b.rows(c, 0, 8, SHADES[(code - 0x2591) as usize]),
        0x2594 => b.rows(c, 0, 1, 255),
        0x2595 => b.cols(c, 7, 8, 255),
        0x2596..=0x259F => {
            // Quadrants as upper left, upper right, lower left, lower right.
            const QUADRANTS: [u8; 10] = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14];
            b.quadrants(c, QUADRANTS[(code - 0x2596) as usize]);
        }
        0x1FB00..=0x1FB3B => b.sextants(c, sextant_bits(code - 0x1FB00)),
        // Vertical / horizontal one eighth block 2 … 7.
        0x1FB70..=0x1FB75 => {
            let k = code - 0x1FB70 + 1;
            b.cols(c, k, k + 1, 255);
        }
        0x1FB76..=0x1FB7B => {
            let k = code - 0x1FB76 + 1;
            b.rows(c, k, k + 1, 255);
        }
        // Left and lower, left and upper, right and upper, right and lower
        // one eighth.
        0x1FB7C => {
            b.cols(c, 0, 1, 255);
            b.rows(c, 7, 8, 255);
        }
        0x1FB7D => {
            b.cols(c, 0, 1, 255);
            b.rows(c, 0, 1, 255);
        }
        0x1FB7E => {
            b.cols(c, 7, 8, 255);
            b.rows(c, 0, 1, 255);
        }
        0x1FB7F => {
            b.cols(c, 7, 8, 255);
            b.rows(c, 7, 8, 255);
        }
        0x1FB80 => {
            b.rows(c, 0, 1, 255);
            b.rows(c, 7, 8, 255);
        }
        // Horizontal one eighth block 1, 3, 5 and 8.
        0x1FB81 => {
            for k in [0, 2, 4, 7] {
                b.rows(c, k, k + 1, 255);
            }
        }
        // Upper one quarter, three eighths, five eighths, three quarters,
        // seven eighths.
        0x1FB82..=0x1FB86 => b.rows(c, 0, [2, 3, 5, 6, 7][(code - 0x1FB82) as usize], 255),
        // Right one quarter … seven eighths.
        0x1FB87..=0x1FB8B => b.cols(c, [6, 5, 3, 2, 1][(code - 0x1FB87) as usize], 8, 255),
        // Left, right, upper and lower half medium shade.
        0x1FB8C => b.cols(c, 0, 4, SHADES[1]),
        0x1FB8D => b.cols(c, 4, 8, SHADES[1]),
        0x1FB8E => b.rows(c, 0, 4, SHADES[1]),
        0x1FB8F => b.rows(c, 4, 8, SHADES[1]),
        _ => return false,
    }
    true
}

/// Whether `code` is drawn by [`draw`].
pub(super) fn covers(code: u32) -> bool {
    matches!(code, 0x2580..=0x259F | 0x1FB00..=0x1FB3B | 0x1FB70..=0x1FB8F)
}

/// The cells of sextant `i` (U+1FB00 + i) as bits: 1 top left, 2 top
/// right, 4 middle left, 8 middle right, 16 bottom left, 32 bottom right.
/// The sextants count up through all patterns except empty, full and the
/// left and right halves (▌ ▐ exist already).
fn sextant_bits(i: u32) -> u8 {
    let mut n = i + 1;
    if n >= 0b010101 {
        n += 1;
    }
    if n >= 0b101010 {
        n += 1;
    }
    n as u8
}

struct Blocks {
    w: u32,
    h: u32,
}

/// The `k`th of `n` rounded divisions of `len`.
pub(super) fn split(len: u32, k: u32, n: u32) -> u32 {
    (len * k + n / 2) / n
}

/// The pixel range from eighth `k0` to eighth `k1` of `len`, at least one
/// pixel wide (cells too small for eighths still show something).
fn eighths(len: u32, k0: u32, k1: u32) -> (u32, u32) {
    let (a, b) = (split(len, k0, 8), split(len, k1, 8));
    if b > a || k1 <= k0 {
        (a, b)
    } else if b < len {
        (a, b + 1)
    } else {
        (a.saturating_sub(1), b)
    }
}

impl Blocks {
    /// Fills rows from eighth `k0` to eighth `k1`.
    fn rows(&self, c: &mut Canvas, k0: u32, k1: u32, alpha: u8) {
        let (y0, y1) = eighths(self.h, k0, k1);
        c.rect(0, y0, self.w, y1, alpha);
    }

    /// Fills columns from eighth `k0` to eighth `k1`.
    fn cols(&self, c: &mut Canvas, k0: u32, k1: u32, alpha: u8) {
        let (x0, x1) = eighths(self.w, k0, k1);
        c.rect(x0, 0, x1, self.h, alpha);
    }

    fn quadrants(&self, c: &mut Canvas, bits: u8) {
        let xs = [0, split(self.w, 4, 8), self.w];
        let ys = [0, split(self.h, 4, 8), self.h];
        self.grid(c, bits, &xs, &ys);
    }

    fn sextants(&self, c: &mut Canvas, bits: u8) {
        let xs = [0, split(self.w, 4, 8), self.w];
        let ys = [0, split(self.h, 1, 3), split(self.h, 2, 3), self.h];
        self.grid(c, bits, &xs, &ys);
    }

    /// Fills the grid cells whose bits are set, row by row.
    fn grid(&self, c: &mut Canvas, bits: u8, xs: &[u32; 3], ys: &[u32]) {
        for row in 0..ys.len() - 1 {
            for col in 0..2 {
                if bits & (1 << (row * 2 + col)) != 0 {
                    c.rect(xs[col], ys[row], xs[col + 1], ys[row + 1], 255);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{SIZES, metrics, picture};
    use super::super::{GlyphBitmap, draw};
    use super::sextant_bits;

    fn glyph(ch: char, w: u32, h: u32) -> GlyphBitmap {
        draw(ch, &metrics(w, h, 1), 1).unwrap()
    }

    fn ink(b: &GlyphBitmap) -> Vec<bool> {
        b.data.iter().map(|&a| a == 255).collect()
    }

    #[test]
    fn full_and_complementary_blocks_tile_the_cell() {
        for (w, h, _) in SIZES {
            assert!(glyph('█', w, h).data.iter().all(|&a| a == 255));
            // Each pair splits the cell at the same line: no overlap, no gap.
            for (a, b) in [
                ('▀', '▄'),
                ('▌', '▐'),
                ('▘', '▟'),
                ('▚', '▞'),
                ('▔', '▇'),
                ('▏', '🮋'),
            ] {
                let (a, b) = (glyph(a, w, h), glyph(b, w, h));
                for (pa, pb) in ink(&a).into_iter().zip(ink(&b)) {
                    assert!(pa != pb, "\n{}\n{}", picture(&a), picture(&b));
                }
            }
            // Eighths grow monotonically.
            let mut last = 0;
            for ch in ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'] {
                let n = ink(&glyph(ch, w, h)).iter().filter(|&&p| p).count();
                assert!(n >= last, "{ch:?}");
                last = n;
            }
        }
    }

    #[test]
    fn shades_are_uniform() {
        let shades = ['░', '▒', '▓'].map(|ch| glyph(ch, 8, 16));
        for (b, alpha) in shades.iter().zip(super::SHADES) {
            assert!(b.data.iter().all(|&a| a == alpha));
        }
    }

    #[test]
    fn sextants_skip_the_halves() {
        assert_eq!(sextant_bits(0), 1);
        assert_eq!(sextant_bits(19), 20);
        assert_eq!(sextant_bits(20), 22);
        assert_eq!(sextant_bits(40), 43);
        assert_eq!(sextant_bits(59), 62);
        // 🬀 is the top left third; 🬻 everything but the top left.
        let (w, h) = (16, 30);
        let top_left = glyph('\u{1FB00}', w, h);
        assert_eq!(top_left.alpha(0, 0), 255);
        assert_eq!(top_left.alpha(w - 1, 0), 0);
        assert_eq!(top_left.alpha(0, 10), 0);
        let rest = glyph('\u{1FB3B}', w, h);
        for (a, b) in ink(&top_left).into_iter().zip(ink(&rest)) {
            assert!(a != b);
        }
        // Sextant rows line up with each other across characters.
        let middle_left = glyph('\u{1FB03}', w, h);
        assert_eq!(sextant_bits(3), 4);
        assert_eq!(middle_left.alpha(0, 10), 255);
        assert_eq!(middle_left.alpha(0, 9), 0);
        assert_eq!(middle_left.alpha(0, 20), 0);
    }

    #[test]
    fn eighth_blocks_partition_the_cell() {
        let (w, h) = (16, 32);
        let columns: Vec<GlyphBitmap> = std::iter::once('▏')
            .chain((0x1FB70..=0x1FB75).map(|c| char::from_u32(c).unwrap()))
            .chain(std::iter::once('▕'))
            .map(|ch| glyph(ch, w, h))
            .collect();
        for x in 0..w {
            let hits = columns.iter().filter(|b| b.alpha(x, 0) == 255).count();
            assert_eq!(hits, 1, "column {x}");
        }
        let rows: Vec<GlyphBitmap> = std::iter::once('▔')
            .chain((0x1FB76..=0x1FB7B).map(|c| char::from_u32(c).unwrap()))
            .chain(std::iter::once('▁'))
            .map(|ch| glyph(ch, w, h))
            .collect();
        for y in 0..h {
            let hits = rows.iter().filter(|b| b.alpha(0, y) == 255).count();
            assert_eq!(hits, 1, "row {y}");
        }
    }
}
