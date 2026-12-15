//! Drawing kitty text sizing (OSC 66) multicell characters.
//!
//! A multicell character covers a block of `cols × rows` cells and shows
//! its text at [`Multicell::font_scale`] times the normal size. The
//! terminal stores the text and metadata in every cell of the block, with
//! the cell's position in it, so the painter draws each row of a block on
//! its own, from the row's cell in the block's first column: the glyphs
//! of the whole character placed relative to the block and clipped to
//! the block's part in that row. Rows of a block are cached, scrolled and
//! partially scrolled out of view like any other row.
//!
//! Layout follows kitty: the text is drawn at `s × n / d` times the font
//! size from the block's top-left corner, one grapheme per scaled cell
//! (two for wide ones). With a fractional scale (`0 < n < d`) the text
//! takes less room than the block and `v` and `h` place it: top, bottom
//! or centred, and left, right or centred. A single grapheme with an
//! explicit width (`w`) is fitted into that width (an emoji with `w=1`
//! is shrunk to one scaled cell); text that does not fit is cut off at
//! the block's edges. Backgrounds are drawn per cell, so they cover the
//! whole block; underlines, strikethrough and overlines are drawn once,
//! at the scaled size, under the text rather than in every row.

use meltty_font::{CellMetrics, Decoration, ShapedGlyph};
use meltty_render::{AtlasReset, Color, Layer, Rect};
use meltty_term::{CellFlags, Multicell, Rgb};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::cells::{
    CellPainter, ClippedGlyph, GlyphInst, Scratch, keep_marks_in_cell, rgb, style, underline,
};
use super::snapshot::SnapCell;

/// Widest decoration sprite, in cells; wider decorations are drawn in
/// pieces.
const MAX_DECORATION_CELLS: usize = 8;

/// Where a multicell character's text goes, relative to the top-left
/// corner of one row of its block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlockLayout {
    /// Font size relative to normal text.
    pub scale: f32,
    /// Left edge of the text: the pen position of its first scaled cell.
    pub x: f32,
    /// The text's baseline, pixels below the row's top (negative in the
    /// rows below the one the baseline is in).
    pub baseline: f32,
    /// Width of one scaled cell.
    pub cell_width: f32,
    /// The block's part in this row: glyphs are cut off at its edges. A
    /// block of one row lets glyphs reach into the rows above and below,
    /// like normal text.
    pub clip: Rect,
}

impl BlockLayout {
    /// The layout for the row of character `m` that has a cell in column
    /// `col`, for text `text_cells` scaled cells wide, on cells of
    /// `metrics`.
    pub fn new(m: &Multicell, col: usize, text_cells: usize, metrics: &CellMetrics) -> BlockLayout {
        let (cw, ch) = (metrics.cell_width as f32, metrics.cell_height as f32);
        let scale = m.font_scale();
        let scaled = metrics.scaled(scale);
        let cell_width = cw * scale;
        let left = col.saturating_sub(usize::from(m.x)) as f32 * cw;
        let top = -f32::from(m.y) * ch;
        let (width, height) = (m.cols() as f32 * cw, m.rows() as f32 * ch);
        let (mut dx, mut dy) = (0.0, 0.0);
        if m.fraction().is_some() {
            let free_x = (width - text_cells as f32 * cell_width).max(0.0);
            let free_y = (height - scaled.cell_height as f32).max(0.0);
            dx = align(m.horizontal_align, free_x);
            dy = align(m.vertical_align, free_y);
        }
        let clip = if m.rows() > 1 {
            Rect::new(left, 0.0, width, ch)
        } else {
            Rect::new(left, -ch, width, 3.0 * ch)
        };
        BlockLayout {
            scale,
            x: left + dx,
            baseline: top + dy + scaled.baseline as f32,
            cell_width,
            clip,
        }
    }
}

/// The offset of something aligned with `alignment` (0 start, 1 end, 2
/// centre) when `free` pixels are left over.
fn align(alignment: u8, free: f32) -> f32 {
    match alignment {
        1 => free,
        2 => (free / 2.0).floor(),
        _ => 0.0,
    }
}

/// Split the text of multicell character `m` (`cell`'s text) into
/// grapheme clusters in `scratch` (byte range and width in scaled cells).
/// Returns the text's width in scaled cells.
fn split_text(scratch: &mut Scratch, cell: &SnapCell, m: &Multicell) -> usize {
    let Scratch {
        text, graphemes, ..
    } = scratch;
    text.clear();
    graphemes.clear();
    text.push(cell.ch);
    text.push_str(cell.tail());
    let end = u32::try_from(text.len()).unwrap_or(u32::MAX);
    if !m.explicit_width {
        // The terminal split the text: one grapheme as wide as the block.
        let cells = m.width.max(1);
        graphemes.push((0, end, cells));
        return usize::from(cells);
    }
    let mut clusters = text.grapheme_indices(true);
    if let (Some(_), None) = (clusters.next(), clusters.next()) {
        // A single grapheme fits into the width the application gave.
        let cells = natural_width(text).min(m.width.max(1));
        graphemes.push((0, end, cells));
        return usize::from(cells);
    }
    let mut total = 0;
    for (offset, cluster) in text.grapheme_indices(true) {
        let cells = natural_width(cluster);
        let start = u32::try_from(offset).unwrap_or(u32::MAX);
        let end = u32::try_from(offset + cluster.len()).unwrap_or(u32::MAX);
        graphemes.push((start, end, cells));
        total += usize::from(cells);
    }
    total
}

/// Cells a grapheme cluster takes as normal text: 1 or 2.
fn natural_width(cluster: &str) -> u8 {
    if cluster.width() >= 2 { 2 } else { 1 }
}

impl CellPainter<'_> {
    /// The glyphs of multicell character `m` for the row in which `cell`
    /// is in column `col`, drawn in `color`, relative to the row.
    pub fn multicell_text(
        &mut self,
        cell: &SnapCell,
        m: Multicell,
        col: usize,
        color: Color,
        out: &mut Vec<ClippedGlyph>,
    ) -> Result<(), AtlasReset> {
        let text_cells = split_text(self.scratch, cell, &m);
        let layout = BlockLayout::new(&m, col, text_cells, self.fonts.metrics());
        let style = style(cell.flags);
        let mut pen = layout.x;
        for i in 0..self.scratch.graphemes.len() {
            if pen >= layout.clip.right() {
                // The rest is cut off at the block's right edge.
                break;
            }
            let (start, end, cells) = self.scratch.graphemes[i];
            let cluster = &self.scratch.text[start as usize..end as usize];
            let mut chars = cluster.chars();
            if let (Some(ch), None) = (chars.next(), chars.next()) {
                let glyph = self.fonts.system_mut().glyph_for_char(ch, style);
                self.place_scaled(glyph, pen, &layout, cells, color, out)?;
            } else {
                let run = self.fonts.system_mut().shape_cluster(cluster, style);
                let span = self.span(cells);
                for (j, glyph) in run.iter().enumerate() {
                    let glyph = keep_marks_in_cell(*glyph, j > 0, span);
                    self.place_scaled(glyph, pen, &layout, cells, color, out)?;
                }
            }
            pen += f32::from(cells) * layout.cell_width;
        }
        Ok(())
    }

    /// The underline, strikethrough and overline of multicell character
    /// `m`, for the row in which `cell` is in column `col`: under the
    /// whole block, or under the text when it is fractionally scaled.
    pub fn multicell_decorations(
        &mut self,
        cell: &SnapCell,
        m: Multicell,
        col: usize,
        out: &mut Vec<ClippedGlyph>,
    ) -> Result<(), AtlasReset> {
        let decorations = [
            (underline(cell.underline), cell.decoration),
            (
                cell.flags
                    .contains(CellFlags::STRIKETHROUGH)
                    .then_some(Decoration::Strikethrough),
                cell.fg,
            ),
            (
                cell.flags
                    .contains(CellFlags::OVERLINE)
                    .then_some(Decoration::Overline),
                cell.fg,
            ),
        ];
        if decorations.iter().all(|(d, _)| d.is_none()) {
            return Ok(());
        }
        let text_cells = if m.fraction().is_some() {
            split_text(self.scratch, cell, &m)
        } else {
            usize::from(m.width.max(1))
        };
        let layout = BlockLayout::new(&m, col, text_cells, self.fonts.metrics());
        for (decoration, color) in decorations {
            let Some(decoration) = decoration else {
                continue;
            };
            let mut x = layout.x;
            let mut left = text_cells;
            while left > 0 && x < layout.clip.right() {
                let n = left.min(MAX_DECORATION_CELLS);
                let cells = u8::try_from(n).unwrap_or(1);
                let sprite =
                    self.fonts
                        .scaled_decoration(self.renderer, decoration, cells, layout.scale)?;
                if let Some(glyph) = sprite {
                    out.push(ClippedGlyph {
                        glyph: GlyphInst {
                            x,
                            y: layout.baseline,
                            glyph,
                            color: rgb(color),
                        },
                        clip: layout.clip,
                    });
                }
                x += n as f32 * layout.cell_width;
                left -= n;
            }
        }
        Ok(())
    }

    /// Draw multicell character `m`'s text for the row in which `cell` is
    /// in column `col` straight into `layer`, in `color`, with the row's
    /// top-left corner at `origin` (the block cursor redraws it).
    pub fn emit_multicell_text(
        &mut self,
        layer: &mut Layer<'_>,
        cell: &SnapCell,
        m: Multicell,
        col: usize,
        color: Rgb,
        origin: (f32, f32),
    ) -> Result<(), AtlasReset> {
        let mut glyphs = std::mem::take(&mut self.scratch.clipped);
        glyphs.clear();
        self.multicell_text(cell, m, col, rgb(color), &mut glyphs)?;
        for g in &glyphs {
            g.emit(layer, origin.0, origin.1);
        }
        self.scratch.clipped = glyphs;
        Ok(())
    }

    /// Look a glyph of scaled text up in the atlas and place it at `pen`.
    fn place_scaled(
        &mut self,
        glyph: ShapedGlyph,
        pen: f32,
        layout: &BlockLayout,
        cells: u8,
        color: Color,
        out: &mut Vec<ClippedGlyph>,
    ) -> Result<(), AtlasReset> {
        let atlas = self
            .fonts
            .scaled_glyph(self.renderer, glyph.glyph, cells, layout.scale)?;
        if let Some(atlas) = atlas {
            out.push(ClippedGlyph {
                glyph: GlyphInst {
                    x: pen + glyph.x * layout.scale,
                    y: layout.baseline - glyph.y * layout.scale,
                    glyph: atlas,
                    color,
                },
                clip: layout.clip,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 10×20 cells with the baseline at 16.
    fn metrics() -> CellMetrics {
        CellMetrics {
            cell_width: 10,
            cell_height: 20,
            baseline: 16,
            underline_position: 17,
            underline_thickness: 1,
            strikeout_position: 10,
            strikeout_thickness: 1,
            box_thickness: 1,
            font_size: 16.0,
            ascent: 14.0,
            descent: 4.0,
            advance: 10.0,
        }
    }

    fn multicell(scale: u8, width: u8) -> Multicell {
        Multicell {
            scale,
            width,
            ..Multicell::default()
        }
    }

    #[test]
    fn scale_2_rows_draw_their_half_of_the_block() {
        let m = multicell(2, 1);
        let top = BlockLayout::new(&m, 3, 1, &metrics());
        assert_eq!(top.scale, 2.0);
        assert_eq!((top.x, top.baseline, top.cell_width), (30.0, 32.0, 20.0));
        assert_eq!(top.clip, Rect::new(30.0, 0.0, 20.0, 20.0));
        // The second row, seen from its other cell: same block.
        let bottom = BlockLayout::new(&m.at(1, 1), 4, 1, &metrics());
        assert_eq!((bottom.x, bottom.baseline), (30.0, 12.0));
        assert_eq!(bottom.clip, Rect::new(30.0, 0.0, 20.0, 20.0));
    }

    #[test]
    fn one_row_blocks_clip_only_at_the_sides() {
        let layout = BlockLayout::new(&multicell(1, 3), 0, 1, &metrics());
        assert_eq!(layout.clip, Rect::new(0.0, -20.0, 30.0, 60.0));
        assert_eq!(layout.baseline, 16.0);
    }

    #[test]
    fn fractional_scale_is_aligned_in_the_block() {
        // Half-size text in a 1×1 block: top left by default.
        let half = Multicell {
            numerator: 1,
            denominator: 2,
            ..multicell(1, 1)
        };
        let l = BlockLayout::new(&half, 0, 1, &metrics());
        assert_eq!(
            (l.scale, l.x, l.baseline, l.cell_width),
            (0.5, 0.0, 8.0, 5.0)
        );
        // Subscript: bottom, right.
        let sub = Multicell {
            vertical_align: 1,
            horizontal_align: 1,
            ..half
        };
        let l = BlockLayout::new(&sub, 0, 1, &metrics());
        assert_eq!((l.x, l.baseline), (5.0, 18.0));
        // Normal size with half a line above and below, centred.
        let spaced = Multicell {
            scale: 2,
            width: 3,
            numerator: 1,
            denominator: 2,
            vertical_align: 2,
            horizontal_align: 2,
            ..Multicell::default()
        };
        let l = BlockLayout::new(&spaced, 0, 3, &metrics());
        assert_eq!(l.scale, 1.0);
        assert_eq!((l.x, l.baseline), (15.0, 26.0));
        // Text wider than the block starts at its left edge.
        let l = BlockLayout::new(&spaced, 0, 9, &metrics());
        assert_eq!(l.x, 0.0);
    }

    #[test]
    fn alignment_is_ignored_without_a_fraction() {
        let m = Multicell {
            vertical_align: 1,
            horizontal_align: 2,
            ..multicell(2, 2)
        };
        let l = BlockLayout::new(&m, 0, 1, &metrics());
        assert_eq!((l.x, l.baseline), (0.0, 32.0));
    }

    fn split(ch: char, tail: &str, m: &Multicell) -> (usize, Vec<(String, u8)>) {
        let mut scratch = Scratch::default();
        let cell = SnapCell {
            ch,
            tail: Some(std::sync::Arc::new(meltty_term::CellExtra {
                grapheme_tail: tail.into(),
                multicell: Some(*m),
                ..Default::default()
            })),
            ..SnapCell::default()
        };
        let total = split_text(&mut scratch, &cell, m);
        let parts = scratch
            .graphemes
            .iter()
            .map(|&(s, e, w)| (scratch.text[s as usize..e as usize].to_owned(), w))
            .collect();
        (total, parts)
    }

    #[test]
    fn text_is_split_into_graphemes_of_their_width() {
        let natural = multicell(2, 2);
        assert_eq!(split('漢', "", &natural), (2, vec![("漢".into(), 2)]));
        let explicit = Multicell {
            explicit_width: true,
            ..multicell(1, 1)
        };
        assert_eq!(
            split('a', "b漢e\u{301}", &explicit),
            (
                5,
                vec![
                    ("a".into(), 1),
                    ("b".into(), 1),
                    ("漢".into(), 2),
                    ("e\u{301}".into(), 1)
                ]
            )
        );
        // One grapheme fits into the width given.
        assert_eq!(
            split('\u{1F408}', "", &explicit),
            (1, vec![("\u{1F408}".into(), 1)])
        );
        let wide = Multicell {
            width: 3,
            ..explicit
        };
        assert_eq!(split('x', "", &wide), (1, vec![("x".into(), 1)]));
    }
}
