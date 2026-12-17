//! Quick select's hints over a pane ([`crate::quick_select`]): the text
//! of the matches left as it is, the rest of the pane dimmed towards its
//! background, and each match's letters over its first cells in the
//! colours of the current search match.

use meltty_render::{AtlasReset, Layer, Quad, Rect, Scene};
use meltty_term::{CellFlags, Point};

use super::cells::{CellPainter, GlyphInst, rgb};
use super::highlight::MarkColors;
use super::overlay::{TextLine, mix};
use super::snapshot::PaneSnapshot;

/// How much of the pane's background covers the text that is no match.
const DIM: f32 = 0.6;

/// One place of a hint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HintLabel {
    /// The match's first cell (an absolute line).
    pub first: Point,
    /// Its last cell.
    pub last: Point,
    /// The hint's letters.
    pub label: String,
    /// How many of them were typed.
    pub typed: usize,
}

/// What quick select draws over a pane.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HintsView {
    /// The cells left bright, `(line, first column, end column)` with the
    /// end exclusive (`usize::MAX`: to the end of the row), sorted.
    pub keep: Vec<(u64, usize, usize)>,
    /// The letters to draw, at the places of the hints left.
    pub labels: Vec<HintLabel>,
}

/// Draw `view` over the pane whose cells start at `origin` in `tile`: two
/// layers, the dimming under the letters.
#[allow(clippy::too_many_arguments)]
pub fn paint_hints(
    scene: &mut Scene,
    clip: Option<meltty_render::ClipRect>,
    painter: &mut CellPainter<'_>,
    view: &HintsView,
    snap: &PaneSnapshot,
    origin: (f32, f32),
    tile: Rect,
    marks: &MarkColors,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    let m = painter.metrics();
    let cell = (m.cell_width.max(1) as f32, m.cell_height.max(1) as f32);
    paint_dim(&mut scene.layer(clip), view, snap, origin, tile, cell);
    let mut layer = scene.layer(clip);
    let (cw, ch) = cell;
    let top = snap.top_line();
    let rows = snap.rows.len() as u64;
    let accent = marks.current_background;
    let text = marks.current_foreground;
    let typed_text = mix(text, accent, 0.55);
    for hint in &view.labels {
        // A match wrapped from above the view shows its letters on the
        // first row it has in view.
        let at = if hint.first.line < top && hint.last.line >= top {
            Point::new(top, 0)
        } else {
            hint.first
        };
        let Some(row) = at.line.checked_sub(top).filter(|&r| r < rows) else {
            continue;
        };
        let x = origin.0 + at.col as f32 * cw;
        let y = origin.1 + row as f32 * ch;
        let cols = hint.label.chars().count();
        let rect = Rect::new(x, y, cols as f32 * cw, ch);
        layer.background_quad(Quad::new(rect, rgb(accent)).with_corner_radius((ch / 8.0).round()));
        glyphs.clear();
        let mut line = TextLine {
            painter: &mut *painter,
            glyphs: &mut *glyphs,
        };
        let split = hint
            .label
            .char_indices()
            .nth(hint.typed)
            .map_or(hint.label.len(), |(i, _)| i);
        let col = line.text(&hint.label[..split], 0, typed_text)?;
        line.text(&hint.label[split..], col, text)?;
        for g in glyphs.iter() {
            layer.glyph(x + g.x, y + g.y, g.glyph, g.color);
        }
    }
    Ok(())
}

/// Cover what is no match, the padding included, with the pane's
/// background.
fn paint_dim(
    layer: &mut Layer<'_>,
    view: &HintsView,
    snap: &PaneSnapshot,
    origin: (f32, f32),
    tile: Rect,
    (cw, ch): (f32, f32),
) {
    let dim = rgb(snap.colors.background).with_opacity(DIM);
    let right = tile.x + tile.width;
    let bottom = tile.y + tile.height;
    let mut cover = |x0: f32, y0: f32, x1: f32, y1: f32| {
        let (x0, x1) = (x0.max(tile.x), x1.min(right));
        let (y0, y1) = (y0.max(tile.y), y1.min(bottom));
        if x1 > x0 && y1 > y0 {
            layer.overlay(Rect::new(x0, y0, x1 - x0, y1 - y0), dim);
        }
    };
    let rows_end = origin.1 + snap.rows.len() as f32 * ch;
    cover(tile.x, tile.y, right, origin.1);
    cover(tile.x, rows_end, right, bottom);
    let top = snap.top_line();
    for (i, row) in snap.rows.iter().enumerate() {
        let line = top + i as u64;
        let y = origin.1 + i as f32 * ch;
        let mut x = tile.x;
        let first = view.keep.partition_point(|k| k.0 < line);
        for &(_, start, end) in view.keep[first..].iter().take_while(|k| k.0 == line) {
            let start = start.min(snap.cols);
            let mut end = end.min(snap.cols);
            // A wide character ending the match takes its spacer too.
            let wide = end
                .checked_sub(1)
                .and_then(|c| row.cells.get(c))
                .is_some_and(|c| c.flags.contains(CellFlags::WIDE));
            if wide {
                end = (end + 1).min(snap.cols);
            }
            let left = origin.0 + start as f32 * cw;
            cover(x, y, left, y + ch);
            x = x.max(origin.0 + end as f32 * cw);
        }
        cover(x, y, right, y + ch);
    }
}
