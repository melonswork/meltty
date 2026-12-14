//! Text decorations drawn as cell-wide sprites: underlines in five
//! styles, strikethrough and overline.
//!
//! Every sprite covers whole cells and repeats with the cell width (the
//! curly underline makes one wave per cell, dots and dashes are spaced
//! evenly within each cell), so the sprites of neighbouring cells join
//! into one seamless line.

use swash::zeno::{Command, PathBuilder};

use crate::bitmap::{BitmapKind, GlyphBitmap};
use crate::builtin::Canvas;
use crate::metrics::CellMetrics;
use crate::raster;
use crate::system::FontSystem;

/// A line drawn under, through or over text.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Decoration {
    /// A straight underline (SGR 4, 4:1).
    Underline,
    /// Two straight underlines (SGR 21, 4:2).
    DoubleUnderline,
    /// A wavy underline, one wave per cell (SGR 4:3).
    CurlyUnderline,
    /// A dotted underline (SGR 4:4).
    DottedUnderline,
    /// A dashed underline, one dash per cell (SGR 4:5).
    DashedUnderline,
    /// A line through the text (SGR 9).
    Strikethrough,
    /// A line along the top of the cell (SGR 53).
    Overline,
}

impl Decoration {
    /// All decorations, in index order.
    pub const ALL: [Decoration; 7] = [
        Decoration::Underline,
        Decoration::DoubleUnderline,
        Decoration::CurlyUnderline,
        Decoration::DottedUnderline,
        Decoration::DashedUnderline,
        Decoration::Strikethrough,
        Decoration::Overline,
    ];

    /// Dense index (0..7), e.g. for lookup tables.
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Cache key kind of decorations, in the top two bits (font glyphs,
/// built-in glyphs and tofu use 0–2).
const KIND_DECORATION: u64 = 3;

impl FontSystem {
    /// A key identifying the bitmap
    /// [`rasterize_decoration`](Self::rasterize_decoration) returns for
    /// these arguments. Shares the key space of
    /// [`glyph_key`](Self::glyph_key) without collisions, so one atlas can
    /// hold glyphs and decorations, with the same exactness guarantees.
    pub fn decoration_key(&mut self, decoration: Decoration, cells: u8, scale: f32) -> u64 {
        (KIND_DECORATION << 62)
            | (decoration.index() as u64) << 30
            | self.geometry_key(cells, scale)
    }

    /// Draws a decoration across `cells` cells (1, or 2 for wide
    /// characters) at `scale` times the font size, as a
    /// [`BitmapKind::Mask`] to tint with the decoration colour.
    ///
    /// The bitmap is exactly `cells` cells wide and only as tall as the
    /// line; like built-in glyphs it is placed relative to the left edge of
    /// the first cell on the baseline (`left` is 0, `top` says how far
    /// above the baseline the bitmap starts, negative for underlines). It
    /// never leaves the cell vertically. `None` only for absurd sizes.
    pub fn rasterize_decoration(
        &self,
        decoration: Decoration,
        cells: u8,
        scale: f32,
    ) -> Option<GlyphBitmap> {
        let scale = raster::sanitize_scale(scale);
        let cells = cells.clamp(1, 8);
        let m = self.metrics.scaled(scale);
        if !raster::within_limits(&m, cells, self.pixel_size() * scale) {
            return None;
        }
        Some(draw(decoration, &m, cells))
    }
}

/// Draws a decoration for metrics `m` (see
/// [`FontSystem::rasterize_decoration`]).
pub(crate) fn draw(decoration: Decoration, m: &CellMetrics, cells: u8) -> GlyphBitmap {
    let cell_w = m.cell_width.max(1);
    let width = cell_w * cells.max(1) as u32;
    let cell_h = m.cell_height.max(1);
    let t = m.underline_thickness.clamp(1, cell_h);
    match decoration {
        Decoration::Underline => {
            let y = m.underline_position.min(cell_h - t);
            band(width, y, t, m.baseline, |c| c.rect(0, 0, width, t, 255))
        }
        Decoration::DoubleUnderline => {
            // Two lines with a gap as thick as a line; moved up if the
            // cell is too short below the underline position.
            let gap = t;
            let height = (2 * t + gap).min(cell_h);
            let y = m.underline_position.min(cell_h - height);
            band(width, y, height, m.baseline, |c| {
                c.rect(0, 0, width, t, 255);
                c.rect(0, height.saturating_sub(t), width, height, 255);
            })
        }
        Decoration::CurlyUnderline => curly(m, width, cell_w, t),
        Decoration::DottedUnderline => {
            let y = m.underline_position.min(cell_h - t);
            band(width, y, t, m.baseline, |c| {
                for cell in 0..cells.max(1) as u32 {
                    dots(c, cell * cell_w, cell_w, t);
                }
            })
        }
        Decoration::DashedUnderline => {
            let y = m.underline_position.min(cell_h - t);
            // One dash over the middle half of every cell: dashes and gaps
            // are equally long, also across cell boundaries.
            let start = cell_w / 4;
            let end = (start + cell_w.div_ceil(2)).clamp(start + 1, cell_w);
            band(width, y, t, m.baseline, |c| {
                for cell in 0..cells.max(1) as u32 {
                    let x = cell * cell_w;
                    c.rect(x + start, 0, x + end, t, 255);
                }
            })
        }
        Decoration::Strikethrough => {
            let t = m.strikeout_thickness.clamp(1, cell_h);
            let y = m.strikeout_position.min(cell_h - t);
            band(width, y, t, m.baseline, |c| c.rect(0, 0, width, t, 255))
        }
        Decoration::Overline => band(width, 0, t, m.baseline, |c| c.rect(0, 0, width, t, 255)),
    }
}

/// A bitmap of `height` rows starting `y` rows below the cell top, drawn
/// by `paint` in its own coordinates.
fn band(
    width: u32,
    y: u32,
    height: u32,
    baseline: u32,
    paint: impl FnOnce(&mut Canvas),
) -> GlyphBitmap {
    let mut canvas = Canvas::new(width, height.max(1));
    paint(&mut canvas);
    GlyphBitmap {
        kind: BitmapKind::Mask,
        width: canvas.width,
        height: canvas.height,
        left: 0,
        top: baseline as i32 - y as i32,
        data: canvas.data,
    }
}

/// Evenly spaced dots about twice their size apart in one cell starting
/// at `x0`. Small dots are pixel squares; larger ones are anti-aliased
/// discs.
fn dots(c: &mut Canvas, x0: u32, cell_w: u32, t: u32) {
    let count = (cell_w / (2 * t)).max(1);
    let pitch = cell_w as f32 / count as f32;
    for i in 0..count {
        let centre = x0 as f32 + (i as f32 + 0.5) * pitch;
        if t < 3 {
            let left = (centre - t as f32 / 2.0).round().max(x0 as f32) as u32;
            c.rect(left, 0, left + t, t, 255);
        } else {
            let mut path: Vec<Command> = Vec::new();
            let r = t as f32 / 2.0;
            path.add_circle((centre, r), r);
            c.fill(&path);
        }
    }
}

/// A sine wave with one period per cell, stroked `t` thick, between the
/// underline position and the bottom of the cell.
fn curly(m: &CellMetrics, width: u32, cell_w: u32, t: u32) -> GlyphBitmap {
    let cell_h = m.cell_height.max(1);
    // Peak-to-peak height of the stroke's centre line: a quarter of the
    // cell width, at least two strokes, less if the cell is too short.
    let wanted = (cell_w / 4).max(2 * t);
    let y = m.underline_position.min(cell_h.saturating_sub(wanted + t));
    let amplitude = wanted.min(cell_h - y - t.min(cell_h - y));
    let height = (amplitude + t).min(cell_h - y);
    band(width, y, height, m.baseline, |c| {
        let (t, a) = (t as f32, amplitude as f32);
        let period = cell_w as f32;
        let wave = |x: f32| t / 2.0 + a / 2.0 * (1.0 - (x / period * std::f32::consts::TAU).cos());
        // Sampled every half pixel, starting and ending half a period
        // outside the bitmap so no stroke end shows.
        let mut path: Vec<Command> = Vec::new();
        let start = -period / 2.0;
        let end = width as f32 + period / 2.0;
        path.move_to((start, wave(start)));
        let steps = ((end - start) * 2.0).ceil() as u32;
        for i in 1..=steps {
            let x = start + i as f32 * 0.5;
            path.line_to((x, wave(x)));
        }
        c.stroke(&path, t);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin::tests::{SIZES, metrics, picture};
    use crate::spec::FontSpec;
    use crate::system::tests::system;

    /// Rows of the cell (from its top) a bitmap covers.
    fn rows(b: &GlyphBitmap, m: &CellMetrics) -> std::ops::Range<i32> {
        let y = m.baseline as i32 - b.top;
        y..y + b.height as i32
    }

    /// Columns with ink in row `y` (alpha above half).
    fn ink(b: &GlyphBitmap, y: u32) -> Vec<bool> {
        (0..b.width).map(|x| b.alpha(x, y) > 127).collect()
    }

    #[test]
    fn every_decoration_spans_its_cells_inside_the_cell_height() {
        for (w, h, t) in SIZES {
            let m = metrics(w, h, t);
            for d in Decoration::ALL {
                for cells in [1, 2] {
                    let b = draw(d, &m, cells);
                    assert_eq!(b.kind, BitmapKind::Mask);
                    assert_eq!((b.width, b.left), (w * cells as u32, 0), "{d:?}");
                    assert_eq!(b.data.len(), (b.width * b.height) as usize);
                    let r = rows(&b, &m);
                    assert!(r.start >= 0 && r.end <= h as i32, "{d:?} {w}x{h}: {r:?}");
                    assert!(!b.is_empty(), "{d:?} {w}x{h}");
                }
            }
        }
    }

    #[test]
    fn straight_lines_sit_at_the_metric_positions() {
        let m = metrics(16, 30, 2);
        let under = draw(Decoration::Underline, &m, 1);
        assert_eq!(rows(&under, &m).start, m.underline_position as i32);
        assert_eq!(under.height, m.underline_thickness);
        assert!(under.data.iter().all(|&a| a == 255));
        let strike = draw(Decoration::Strikethrough, &m, 1);
        assert_eq!(rows(&strike, &m).start, m.strikeout_position as i32);
        assert_eq!(strike.height, m.strikeout_thickness);
        let over = draw(Decoration::Overline, &m, 1);
        assert_eq!(rows(&over, &m), 0..m.underline_thickness as i32);
    }

    #[test]
    fn double_underline_has_two_lines_and_a_gap() {
        for (w, h, t) in SIZES {
            let m = metrics(w, h, t);
            let b = draw(Decoration::DoubleUnderline, &m, 1);
            let solid: Vec<bool> = (0..b.height)
                .map(|y| ink(&b, y).iter().all(|&i| i))
                .collect();
            let empty: Vec<bool> = (0..b.height)
                .map(|y| ink(&b, y).iter().all(|&i| !i))
                .collect();
            assert!(
                solid[0] && solid[b.height as usize - 1],
                "{w}x{h}\n{}",
                picture(&b)
            );
            assert!(empty.iter().any(|&e| e), "{w}x{h}\n{}", picture(&b));
        }
    }

    #[test]
    fn curly_underline_waves_once_per_cell_and_tiles() {
        for (w, h, t) in SIZES {
            let m = metrics(w, h, t);
            let one = draw(Decoration::CurlyUnderline, &m, 1);
            let two = draw(Decoration::CurlyUnderline, &m, 2);
            assert_eq!((one.top, one.height), (two.top, two.height));
            // The second cell of a two-cell wave is the one-cell wave.
            for y in 0..one.height {
                for x in 0..w {
                    let (a, b) = (one.alpha(x, y) as i32, two.alpha(x + w, y) as i32);
                    assert!((a - b).abs() <= 8, "{w}x{h} ({x}, {y}): {a} vs {b}");
                }
            }
            // Every column has ink: the wave is unbroken.
            for x in 0..two.width {
                let column = (0..two.height).map(|y| two.alpha(x, y) as u32).sum::<u32>();
                assert!(column >= 128, "{w}x{h} column {x}\n{}", picture(&two));
            }
            // Where there is room, it really is a wave: the top row has ink
            // at the cell edges but not in the middle.
            if one.height >= t + 2 {
                assert!(one.alpha(0, 0) > 0, "{w}x{h}\n{}", picture(&one));
                assert_eq!(one.alpha(w / 2, 0), 0, "{w}x{h}\n{}", picture(&one));
            }
        }
    }

    /// Lengths of the runs of equal values in a row, first value included.
    fn runs(row: &[bool]) -> Vec<(bool, usize)> {
        let mut runs: Vec<(bool, usize)> = Vec::new();
        for &v in row {
            match runs.last_mut() {
                Some((last, n)) if *last == v => *n += 1,
                _ => runs.push((v, 1)),
            }
        }
        runs
    }

    #[test]
    fn dots_and_dashes_are_evenly_spaced_across_cells() {
        for (w, h, t) in SIZES {
            let m = metrics(w, h, t);
            for d in [Decoration::DottedUnderline, Decoration::DashedUnderline] {
                // Four cells side by side, as the painter draws them.
                let single = draw(d, &m, 1);
                let mid = single.height / 2;
                let cell = ink(&single, mid);
                let row: Vec<bool> = cell.iter().copied().cycle().take(4 * w as usize).collect();
                let inner: Vec<(bool, usize)> = runs(&row)[1..].to_vec();
                let inner = &inner[..inner.len() - 1];
                assert!(
                    inner.iter().any(|r| r.0) && inner.iter().any(|r| !r.0),
                    "{d:?} {w}"
                );
                for value in [true, false] {
                    let lengths: Vec<usize> =
                        inner.iter().filter(|r| r.0 == value).map(|r| r.1).collect();
                    let (min, max) = (lengths.iter().min(), lengths.iter().max());
                    assert!(
                        max.unwrap() - min.unwrap() <= 1,
                        "{d:?} {w}x{h}: {value} runs {lengths:?}"
                    );
                }
                // The same as one sprite over four cells.
                assert_eq!(ink(&draw(d, &m, 4), mid), row, "{d:?} {w}");
            }
        }
    }

    #[test]
    fn decorations_from_the_font_system() {
        let Some(mut fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        let m = *fs.metrics();
        let mut keys = Vec::new();
        for d in Decoration::ALL {
            let b = fs.rasterize_decoration(d, 1, 1.0).unwrap();
            assert_eq!(b.width, m.cell_width);
            let b2 = fs.rasterize_decoration(d, 1, 2.0).unwrap();
            assert_eq!(b2.width, 2 * m.cell_width);
            for (cells, scale) in [(1, 1.0), (2, 1.0), (1, 2.0)] {
                keys.push(fs.decoration_key(d, cells, scale));
            }
        }
        for glyph in [crate::GlyphRef::Tofu, crate::GlyphRef::Builtin('─')] {
            keys.push(fs.glyph_key(glyph, 1, 1.0));
        }
        let n = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), n);
        assert!(
            fs.rasterize_decoration(Decoration::Underline, 8, 16.0)
                .is_some_and(|b| b.width == 8 * fs.metrics().scaled(16.0).cell_width)
                || fs.pixel_size() * 16.0 > raster::MAX_EM_PX
        );
    }
}
