//! Snapshot rows → background rectangles, glyphs and decorations.
//!
//! The instances of a row are built once per copy of the row and cached
//! in the row ([`RowCache`]), keyed by the copy's serial number, the font
//! generation and the atlas generation: an unchanged row costs nothing
//! but emitting its cached instances.
//!
//! Text is split into "words" (runs of non-blank cells with the same
//! style and colour). Words that may form programming ligatures are shaped
//! as a whole when ligatures are on; everything else takes the font
//! system's per-character fast path, or per-cell shaping for cells with
//! combining marks, variation selectors or ZWJ sequences. Multicell
//! characters (kitty text sizing) are drawn by [`super::text_size`].

use meltty_font::{CellMetrics, Decoration, ShapedGlyph, Style};
use meltty_render::{AtlasGlyph, AtlasReset, Color, Layer, Rect, Renderer};
use meltty_term::{CellFlags, Rgb, UnderlineStyle};

use super::fonts::Fonts;
use super::snapshot::{SnapCell, SnapRow};

/// A run of cells with one background colour, in columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgRun {
    /// First column.
    pub start: u16,
    /// One past the last column.
    pub end: u16,
    /// Colour.
    pub color: Rgb,
}

/// A glyph placed relative to the row's top-left corner.
#[derive(Debug, Clone, Copy)]
pub struct GlyphInst {
    /// Pen x, pixels from the left edge of the text area.
    pub x: f32,
    /// Baseline, pixels below the top of the row.
    pub y: f32,
    /// The atlas entry.
    pub glyph: AtlasGlyph,
    /// Tint (text colour; colour glyphs only use its alpha).
    pub color: Color,
}

/// A glyph of which only the part inside a rectangle is drawn: one row's
/// part of a multicell character (kitty text sizing).
#[derive(Debug, Clone, Copy)]
pub struct ClippedGlyph {
    /// The glyph, placed relative to the row's top-left corner.
    pub glyph: GlyphInst,
    /// The part drawn, relative to the row's top-left corner too.
    pub clip: Rect,
}

impl ClippedGlyph {
    /// Add the glyph to `layer` with the row's top-left corner at
    /// `(x, y)`.
    pub fn emit(&self, layer: &mut Layer<'_>, x: f32, y: f32) {
        let g = &self.glyph;
        let clip = Rect::new(
            x + self.clip.x,
            y + self.clip.y,
            self.clip.width,
            self.clip.height,
        );
        layer.glyph_clipped(x + g.x, y + g.y, g.glyph, g.color, clip);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CacheKey {
    serial: u64,
    fonts: u64,
    atlas: u64,
}

/// The instances of one row.
#[derive(Debug, Default)]
pub struct RowCache {
    key: Option<CacheKey>,
    backgrounds: Vec<BgRun>,
    glyphs: Vec<GlyphInst>,
    /// Glyphs of multicell characters, clipped to the row.
    clipped: Vec<ClippedGlyph>,
}

impl RowCache {
    /// Background runs.
    pub fn backgrounds(&self) -> &[BgRun] {
        &self.backgrounds
    }

    /// Glyphs and decorations.
    pub fn glyphs(&self) -> &[GlyphInst] {
        &self.glyphs
    }

    /// Glyphs and decorations of multicell characters.
    pub fn clipped(&self) -> &[ClippedGlyph] {
        &self.clipped
    }
}

/// Reusable buffers for shaping.
#[derive(Debug, Default)]
pub struct Scratch {
    pub(super) text: String,
    /// Per cell of a word: byte offset of its text, column, width.
    clusters: Vec<(u32, u16, u8)>,
    /// Grapheme clusters of a multicell character's text: byte range,
    /// width in cells.
    pub(super) graphemes: Vec<(u32, u32, u8)>,
    /// Glyphs of a multicell character drawn outside a row cache.
    pub(super) clipped: Vec<ClippedGlyph>,
}

/// Builds row instances with a window's fonts into the shared atlas.
pub struct CellPainter<'a> {
    /// The window's fonts.
    pub fonts: &'a mut Fonts,
    /// The renderer owning the atlas.
    pub renderer: &'a mut Renderer,
    /// Shape words that may form ligatures.
    pub ligatures: bool,
    /// Shaping buffers.
    pub scratch: &'a mut Scratch,
}

impl CellPainter<'_> {
    /// Bring `row`'s cached instances up to date. Returns whether they
    /// were rebuilt.
    pub fn update_row(&mut self, row: &mut SnapRow) -> Result<bool, AtlasReset> {
        let key = CacheKey {
            serial: row.serial,
            fonts: self.fonts.generation(),
            atlas: u64::from(self.renderer.atlas_stats().generation),
        };
        if row.cache.key == Some(key) {
            return Ok(false);
        }
        let cache = &mut row.cache;
        cache.key = None;
        cache.backgrounds.clear();
        cache.glyphs.clear();
        cache.clipped.clear();
        backgrounds(&row.cells, &mut cache.backgrounds);
        self.text(&row.cells, &mut cache.glyphs, &mut cache.clipped)?;
        self.decorations(&row.cells, &mut cache.glyphs, &mut cache.clipped)?;
        cache.key = Some(key);
        Ok(true)
    }

    /// The glyphs of one cell drawn in `color` (for the block cursor).
    /// Multicell characters are drawn by
    /// [`emit_multicell_text`](CellPainter::emit_multicell_text).
    pub fn cell_glyphs(
        &mut self,
        cell: &SnapCell,
        col: usize,
        color: Rgb,
        out: &mut Vec<GlyphInst>,
    ) -> Result<(), AtlasReset> {
        if cell.is_spacer() || (cell.ch == ' ' && cell.tail().is_empty()) {
            return Ok(());
        }
        self.cell_text(cell, col, rgb(color), out)
    }

    fn text(
        &mut self,
        cells: &[SnapCell],
        out: &mut Vec<GlyphInst>,
        clipped: &mut Vec<ClippedGlyph>,
    ) -> Result<(), AtlasReset> {
        let mut col = 0;
        while col < cells.len() {
            let first = &cells[col];
            if !first.has_text() {
                col += 1;
                continue;
            }
            if let Some(m) = first.multicell() {
                // Drawn once per row of the character, from its first
                // column.
                if m.x == 0 {
                    self.multicell_text(first, m, col, rgb(first.fg), clipped)?;
                }
                col += 1;
                continue;
            }
            // A word: following cells with text in the same style and
            // colour (wide characters' spacers belong to them).
            let style = style(first.flags);
            let mut end = col + 1;
            while let Some(cell) = cells.get(end) {
                let same = cell.is_spacer()
                    || (cell.has_text()
                        && cell.multicell().is_none()
                        && style_of(cell) == style
                        && cell.fg == first.fg);
                if !same {
                    break;
                }
                end += 1;
            }
            let word = &cells[col..end];
            if self.ligatures && word.len() > 1 && word.iter().any(|c| ligature_candidate(c.ch)) {
                self.shape_word(word, col, style, rgb(first.fg), out)?;
            } else {
                for (i, cell) in word.iter().enumerate() {
                    if cell.has_text() {
                        self.cell_text(cell, col + i, rgb(cell.fg), out)?;
                    }
                }
            }
            col = end;
        }
        Ok(())
    }

    /// One cell's text: the fast path for single characters, shaping for
    /// clusters.
    fn cell_text(
        &mut self,
        cell: &SnapCell,
        col: usize,
        color: Color,
        out: &mut Vec<GlyphInst>,
    ) -> Result<(), AtlasReset> {
        let style = style(cell.flags);
        let width = cell.width();
        if cell.tail().is_empty() {
            let glyph = self.fonts.system_mut().glyph_for_char(cell.ch, style);
            return self.place(glyph, col, width, color, out);
        }
        let text = &mut self.scratch.text;
        text.clear();
        text.push(cell.ch);
        text.push_str(cell.tail());
        let run = self.fonts.system_mut().shape_cluster(text, style);
        let span = self.span(width);
        for (i, glyph) in run.iter().enumerate() {
            self.place(
                keep_marks_in_cell(*glyph, i > 0, span),
                col,
                width,
                color,
                out,
            )?;
        }
        Ok(())
    }

    /// The glyphs of one grapheme cluster `width` cells wide at `col`
    /// (IME preedit text).
    pub fn cluster_glyphs(
        &mut self,
        cluster: &str,
        col: usize,
        width: u8,
        color: Rgb,
        out: &mut Vec<GlyphInst>,
    ) -> Result<(), AtlasReset> {
        let mut chars = cluster.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            let glyph = self.fonts.system_mut().glyph_for_char(ch, Style::Regular);
            return self.place(glyph, col, width, rgb(color), out);
        }
        let run = self
            .fonts
            .system_mut()
            .shape_cluster(cluster, Style::Regular);
        let span = self.span(width);
        for (i, glyph) in run.iter().enumerate() {
            let glyph = keep_marks_in_cell(*glyph, i > 0, span);
            self.place(glyph, col, width, rgb(color), out)?;
        }
        Ok(())
    }

    /// The atlas entry of a decoration (IME preedit underline).
    pub fn decoration_glyph(
        &mut self,
        decoration: Decoration,
        col: usize,
        color: Rgb,
        out: &mut Vec<GlyphInst>,
    ) -> Result<(), AtlasReset> {
        self.decoration(decoration, col, 1, rgb(color), out)
    }

    /// Cell metrics of the fonts in use.
    pub fn metrics(&self) -> CellMetrics {
        *self.fonts.metrics()
    }

    /// Shape a word as a whole so ligatures can form.
    fn shape_word(
        &mut self,
        word: &[SnapCell],
        first_col: usize,
        style: Style,
        color: Color,
        out: &mut Vec<GlyphInst>,
    ) -> Result<(), AtlasReset> {
        let Scratch { text, clusters, .. } = &mut *self.scratch;
        text.clear();
        clusters.clear();
        for (i, cell) in word.iter().enumerate() {
            if cell.is_spacer() {
                continue;
            }
            let col = u16::try_from(first_col + i).unwrap_or(u16::MAX);
            clusters.push((text.len() as u32, col, cell.width()));
            text.push(cell.ch);
            text.push_str(cell.tail());
        }
        let run = self.fonts.system_mut().shape_run(text, style);
        let mut previous = None;
        for glyph in run.iter() {
            let clusters = &self.scratch.clusters;
            let i = clusters
                .partition_point(|&(offset, _, _)| offset <= glyph.cluster)
                .saturating_sub(1);
            let Some(&(_, col, width)) = clusters.get(i) else {
                continue;
            };
            let follows = previous.replace(glyph.cluster) == Some(glyph.cluster);
            let glyph = keep_marks_in_cell(*glyph, follows, self.span(width));
            self.place(glyph, usize::from(col), width, color, out)?;
        }
        Ok(())
    }

    /// Width in pixels of `cells` cells.
    pub(super) fn span(&self, cells: u8) -> f32 {
        f32::from(cells) * self.fonts.metrics().cell_width as f32
    }

    /// Look a shaped glyph up in the atlas and place it in its cell.
    fn place(
        &mut self,
        glyph: ShapedGlyph,
        col: usize,
        width: u8,
        color: Color,
        out: &mut Vec<GlyphInst>,
    ) -> Result<(), AtlasReset> {
        if let Some(atlas) = self.fonts.glyph(self.renderer, glyph.glyph, width)? {
            let m = self.fonts.metrics();
            out.push(GlyphInst {
                x: col as f32 * m.cell_width as f32 + glyph.x,
                y: m.baseline as f32 - glyph.y,
                glyph: atlas,
                color,
            });
        }
        Ok(())
    }

    /// Underlines, strikethrough and overlines.
    fn decorations(
        &mut self,
        cells: &[SnapCell],
        out: &mut Vec<GlyphInst>,
        clipped: &mut Vec<ClippedGlyph>,
    ) -> Result<(), AtlasReset> {
        for (col, cell) in cells.iter().enumerate() {
            if cell.is_spacer() || cell.flags.contains(CellFlags::HIDDEN) {
                continue;
            }
            if let Some(m) = cell.multicell() {
                if m.x == 0 {
                    self.multicell_decorations(cell, m, col, clipped)?;
                }
                continue;
            }
            let width = cell.width();
            if let Some(d) = underline(cell.underline) {
                self.decoration(d, col, width, rgb(cell.decoration), out)?;
            }
            if cell.flags.contains(CellFlags::STRIKETHROUGH) {
                self.decoration(Decoration::Strikethrough, col, width, rgb(cell.fg), out)?;
            }
            if cell.flags.contains(CellFlags::OVERLINE) {
                self.decoration(Decoration::Overline, col, width, rgb(cell.fg), out)?;
            }
        }
        Ok(())
    }

    fn decoration(
        &mut self,
        decoration: Decoration,
        col: usize,
        width: u8,
        color: Color,
        out: &mut Vec<GlyphInst>,
    ) -> Result<(), AtlasReset> {
        if let Some(atlas) = self.fonts.decoration(self.renderer, decoration, width)? {
            let m = self.fonts.metrics();
            out.push(GlyphInst {
                x: col as f32 * m.cell_width as f32,
                y: m.baseline as f32,
                glyph: atlas,
                color,
            });
        }
        Ok(())
    }
}

/// The decoration sprite of an underline style.
pub(super) fn underline(style: UnderlineStyle) -> Option<Decoration> {
    match style {
        UnderlineStyle::None => None,
        UnderlineStyle::Single => Some(Decoration::Underline),
        UnderlineStyle::Double => Some(Decoration::DoubleUnderline),
        UnderlineStyle::Curly => Some(Decoration::CurlyUnderline),
        UnderlineStyle::Dotted => Some(Decoration::DottedUnderline),
        UnderlineStyle::Dashed => Some(Decoration::DashedUnderline),
    }
}

/// A glyph after the first of its cluster (a combining mark) that the
/// shaper placed at or past the end of the cluster's cells goes back to the
/// cluster origin, over its base.
// TODO(font): the font system has no fallback mark positioning: with fonts
// whose marks have no anchors (Menlo: `q` + U+0323 U+0307) marks come back
// with spacing advances, beside the base instead of on it.
pub(super) fn keep_marks_in_cell(mut glyph: ShapedGlyph, follows: bool, span: f32) -> ShapedGlyph {
    if follows && glyph.x >= span - 0.5 {
        glyph.x = 0.0;
    }
    glyph
}

/// Merge runs of equal, non-default backgrounds.
fn backgrounds(cells: &[SnapCell], out: &mut Vec<BgRun>) {
    let mut col = 0;
    while col < cells.len() {
        let Some(color) = cells[col].bg else {
            col += 1;
            continue;
        };
        let mut end = col + 1;
        while cells.get(end).is_some_and(|c| c.bg == Some(color)) {
            end += 1;
        }
        out.push(BgRun {
            start: u16::try_from(col).unwrap_or(u16::MAX),
            end: u16::try_from(end).unwrap_or(u16::MAX),
            color,
        });
        col = end;
    }
}

/// Draw a row's cached instances with the row's top-left corner at
/// `(x, y)`.
pub fn emit_row(layer: &mut Layer<'_>, cache: &RowCache, x: f32, y: f32, m: &CellMetrics) {
    let cw = m.cell_width as f32;
    let ch = m.cell_height as f32;
    for run in &cache.backgrounds {
        let rect = Rect::new(
            x + f32::from(run.start) * cw,
            y,
            f32::from(run.end - run.start) * cw,
            ch,
        );
        layer.background(rect, rgb(run.color));
    }
    for g in &cache.glyphs {
        layer.glyph(x + g.x, y + g.y, g.glyph, g.color);
    }
    for g in &cache.clipped {
        g.emit(layer, x, y);
    }
}

/// A terminal colour for the renderer.
pub fn rgb(c: Rgb) -> Color {
    Color::rgb(c.r, c.g, c.b)
}

pub(super) fn style(flags: CellFlags) -> Style {
    Style::new(
        flags.contains(CellFlags::BOLD),
        flags.contains(CellFlags::ITALIC),
    )
}

fn style_of(cell: &SnapCell) -> Style {
    style(cell.flags)
}

/// Characters that take part in common programming ligatures (`->`,
/// `!=`, `<=>`, `::`, `/*` …). Words without any are drawn character by
/// character.
// TODO(font): letter ligatures some fonts have (`www`, `0xF`) are only
// formed next to one of these.
fn ligature_candidate(c: char) -> bool {
    matches!(
        c,
        '!' | '#'
            | '$'
            | '%'
            | '&'
            | '*'
            | '+'
            | '-'
            | '.'
            | '/'
            | ':'
            | ';'
            | '<'
            | '='
            | '>'
            | '?'
            | '@'
            | '\\'
            | '^'
            | '_'
            | '|'
            | '~'
            | '['
            | ']'
            | '{'
            | '}'
            | '('
            | ')'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(ch: char, bg: Option<Rgb>) -> SnapCell {
        SnapCell {
            ch,
            bg,
            ..SnapCell::default()
        }
    }

    #[test]
    fn marks_past_the_cell_go_back_over_their_base() {
        let mark = |x: f32| ShapedGlyph {
            glyph: meltty_font::GlyphRef::Tofu,
            cluster: 0,
            x,
            y: 0.0,
            advance: 16.0,
        };
        assert_eq!(keep_marks_in_cell(mark(16.0), true, 16.0).x, 0.0);
        assert_eq!(keep_marks_in_cell(mark(3.0), true, 16.0).x, 3.0);
        assert_eq!(keep_marks_in_cell(mark(16.0), false, 16.0).x, 16.0);
    }

    #[test]
    fn background_runs_merge() {
        let red = Some(Rgb::new(255, 0, 0));
        let blue = Some(Rgb::new(0, 0, 255));
        let cells = [
            cell('a', red),
            cell('b', red),
            cell('c', None),
            cell('d', blue),
            cell('e', red),
            cell('f', red),
        ];
        let mut runs = Vec::new();
        backgrounds(&cells, &mut runs);
        let spans: Vec<(u16, u16)> = runs.iter().map(|r| (r.start, r.end)).collect();
        assert_eq!(spans, [(0, 2), (3, 4), (4, 6)]);
    }
}
