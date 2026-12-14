//! Glyphs drawn in code instead of taken from a font: box drawing, block
//! elements, legacy computing sextants, eighth blocks and smooth mosaics,
//! braille and powerline separators.
//!
//! Fonts draw these with their own idea of the cell, so lines leave gaps
//! or overlap between cells, and many fonts lack them. Drawn here they
//! fill the cell exactly at any size, so lines and blocks join seamlessly.

mod blocks;
mod boxes;
mod braille;
mod mosaics;
mod powerline;

use swash::zeno::{Command, Fill, Mask, Stroke};

use crate::bitmap::{BitmapKind, GlyphBitmap};
use crate::metrics::CellMetrics;

/// Whether `ch` is drawn in code (when built-in glyphs are enabled).
pub(crate) fn is_builtin(ch: char) -> bool {
    index(ch).is_some()
}

/// A dense index of the drawn characters (below 1024), for cache keys.
pub(crate) fn index(ch: char) -> Option<u32> {
    let c = ch as u32;
    match c {
        0x2500..=0x259F => Some(c - 0x2500),
        0x1FB00..=0x1FBFF if blocks::covers(c) || mosaics::covers(c) => Some(0x100 + c - 0x1FB00),
        0x2800..=0x28FF => Some(0x200 + c - 0x2800),
        0xE0B0..=0xE0BF => Some(0x300 + c - 0xE0B0),
        _ => None,
    }
}

/// Draws `ch` across `cells` cells of metrics `m`. The bitmap covers the
/// cells exactly: left 0, top at the baseline. `None` for characters that
/// are not drawn here or have no ink.
pub(crate) fn draw(ch: char, m: &CellMetrics, cells: u8) -> Option<GlyphBitmap> {
    let mut canvas = Canvas::new(m.cell_width * cells.max(1) as u32, m.cell_height);
    if canvas.width == 0 || canvas.height == 0 {
        return None;
    }
    let drawn = match ch as u32 {
        0x2500..=0x257F => boxes::draw(ch, &mut canvas, m.box_thickness.max(1)),
        0x2800..=0x28FF => braille::draw(ch, &mut canvas),
        0xE0B0..=0xE0BF => powerline::draw(ch, &mut canvas, m.box_thickness.max(1)),
        c if mosaics::covers(c) => mosaics::draw(ch, &mut canvas),
        _ => blocks::draw(ch, &mut canvas),
    };
    (drawn && canvas.data.iter().any(|&a| a != 0)).then(|| canvas.into_bitmap(m.baseline))
}

/// An A8 drawing surface the size of the glyph's cells.
pub(crate) struct Canvas {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Canvas {
    pub fn new(width: u32, height: u32) -> Canvas {
        Canvas {
            width,
            height,
            data: vec![0; width as usize * height as usize],
        }
    }

    /// Fills the pixels in `x0..x1 × y0..y1` (clipped) with `alpha`.
    pub fn rect(&mut self, x0: u32, y0: u32, x1: u32, y1: u32, alpha: u8) {
        let (x1, y1) = (x1.min(self.width), y1.min(self.height));
        for y in y0.min(y1)..y1 {
            let row = (y * self.width) as usize;
            for px in &mut self.data[row + x0.min(x1) as usize..row + x1 as usize] {
                *px = (*px).max(alpha);
            }
        }
    }

    /// Fills a path (in pixels, y down) with anti-aliasing.
    pub fn fill(&mut self, path: &[Command]) {
        let (mask, _) = Mask::new(path)
            .style(Fill::NonZero)
            .size(self.width, self.height)
            .render();
        self.merge(&mask);
    }

    /// Strokes a path (in pixels, y down) `width` wide with butt caps.
    pub fn stroke(&mut self, path: &[Command], width: f32) {
        let (mask, _) = Mask::new(path)
            .style(Stroke::new(width))
            .size(self.width, self.height)
            .render();
        self.merge(&mask);
    }

    /// Flips the canvas left to right.
    pub fn mirror(&mut self) {
        for row in self.data.chunks_mut(self.width as usize) {
            row.reverse();
        }
    }

    fn merge(&mut self, mask: &[u8]) {
        for (px, &a) in self.data.iter_mut().zip(mask) {
            *px = (*px).max(a);
        }
    }

    fn into_bitmap(self, baseline: u32) -> GlyphBitmap {
        GlyphBitmap {
            kind: BitmapKind::Mask,
            width: self.width,
            height: self.height,
            left: 0,
            top: baseline as i32,
            data: self.data,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Cell metrics of a given size, for drawing without a font.
    pub fn metrics(cell_width: u32, cell_height: u32, box_thickness: u32) -> CellMetrics {
        CellMetrics {
            cell_width,
            cell_height,
            baseline: cell_height * 4 / 5,
            underline_position: cell_height * 4 / 5 + 1,
            underline_thickness: box_thickness,
            strikeout_position: cell_height / 2,
            strikeout_thickness: box_thickness,
            box_thickness,
            font_size: cell_height as f32 / 1.2,
            ascent: cell_height as f32 * 0.8,
            descent: cell_height as f32 * 0.2,
            advance: cell_width as f32,
        }
    }

    /// Cell sizes to test with: tiny, odd, typical, Retina, text-sized.
    pub const SIZES: [(u32, u32, u32); 6] = [
        (5, 10, 1),
        (7, 15, 1),
        (8, 17, 1),
        (16, 30, 2),
        (17, 35, 2),
        (40, 90, 6),
    ];

    /// Renders `ch` as rows of `#`/`.` for assertion messages.
    pub fn picture(b: &GlyphBitmap) -> String {
        let mut s = String::new();
        for y in 0..b.height {
            for x in 0..b.width {
                s.push(match b.alpha(x, y) {
                    0 => '.',
                    255 => '#',
                    _ => '+',
                });
            }
            s.push('\n');
        }
        s
    }

    #[test]
    fn index_is_dense_and_covers_the_drawn_ranges() {
        let mut seen = std::collections::HashSet::new();
        for c in 0..=0x10FFFF {
            if let Some(ch) = char::from_u32(c)
                && let Some(i) = index(ch)
            {
                assert!(i < 1024);
                assert!(seen.insert(i), "{ch:?}");
                assert!(is_builtin(ch));
            }
        }
        assert!(!is_builtin('a') && !is_builtin('中'));
    }

    #[test]
    fn every_builtin_draws_within_its_cells() {
        for (w, h, t) in SIZES {
            let m = metrics(w, h, t);
            for c in 0..=0x10FFFF {
                // The blank braille pattern has no ink, by design.
                let Some(ch) = char::from_u32(c).filter(|&ch| is_builtin(ch) && ch != '\u{2800}')
                else {
                    continue;
                };
                for cells in [1, 2] {
                    let b = draw(ch, &m, cells).unwrap_or_else(|| panic!("{ch:?} has no ink"));
                    assert_eq!((b.width, b.height), (w * cells as u32, h), "{ch:?}");
                    assert_eq!((b.left, b.top), (0, m.baseline as i32));
                }
            }
        }
    }

    #[test]
    fn empty_cells_draw_nothing() {
        assert!(draw('─', &metrics(0, 10, 1), 1).is_none());
        assert!(draw('a', &metrics(8, 16, 1), 1).is_none());
    }
}
