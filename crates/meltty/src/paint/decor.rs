//! Pane decorations around and over the cells: prompt marks in the left
//! padding, trigger highlights, the visual bell and the banner of inline
//! questions.

use meltty_config::Config;
use meltty_render::{AtlasReset, Layer, Quad, Rect};
use meltty_term::{Rgb, RowFlags};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::cells::{CellPainter, GlyphInst, rgb};
use super::snapshot::PaneSnapshot;
use crate::triggers::Highlights;

/// How far the mark of a successful prompt is mixed from the text colour
/// towards the background: it should be seen, not stand out.
const MARK_FADE: f32 = 0.55;

/// How far the banner's background is mixed from the text colour towards
/// the background: an inverted bar, slightly softened.
const BANNER_FADE: f32 = 0.12;

/// A pane's decoration state, kept between frames.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PaneDecor {
    /// A one-line message over the pane's last row (an inline question).
    pub banner: Option<String>,
    /// Strength of the visual bell's flash, 0 (none) to 1.
    pub flash: f32,
    /// Trigger highlights on the visible rows.
    pub highlights: Vec<RowSpan>,
}

/// A highlighted run of cells on a visible row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowSpan {
    /// Viewport row.
    pub row: usize,
    /// First column.
    pub start: usize,
    /// One past the last column.
    pub end: usize,
    /// The tint.
    pub color: Rgb,
}

/// How opaque trigger highlights are over the cell background.
const HIGHLIGHT_OPACITY: f32 = 0.4;

/// Find the highlights in `store` on `snapshot`'s rows (still showing the
/// text they were found in) for `decor`. Returns whether they changed.
pub fn find_highlights(snapshot: &PaneSnapshot, store: &Highlights, decor: &mut PaneDecor) -> bool {
    if store.is_empty() && decor.highlights.is_empty() {
        return false;
    }
    let before = std::mem::take(&mut decor.highlights);
    for (row, snap) in snapshot.rows.iter().enumerate() {
        for span in store.on_line(snap.line(), snap.generation()) {
            let end = usize::from(span.end).min(snapshot.cols);
            if usize::from(span.start) < end {
                decor.highlights.push(RowSpan {
                    row,
                    start: usize::from(span.start),
                    end,
                    color: span.color.unwrap_or(snapshot.colors.yellow),
                });
            }
        }
    }
    decor.highlights != before
}

/// Tint the background of trigger highlights (under the text: the cells'
/// layer draws backgrounds first).
pub fn paint_highlights(
    layer: &mut Layer<'_>,
    spans: &[RowSpan],
    origin: (f32, f32),
    cell: (f32, f32),
) {
    for span in spans {
        let rect = Rect::new(
            origin.0 + span.start as f32 * cell.0,
            origin.1 + span.row as f32 * cell.1,
            (span.end - span.start) as f32 * cell.0,
            cell.1,
        );
        layer.background(rect, rgb(span.color).with_opacity(HIGHLIGHT_OPACITY));
    }
}

/// How opaque the visual bell's flash is at its strongest.
const FLASH_OPACITY: f32 = 0.22;

/// Window-wide decoration settings of a frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct DecorParams {
    /// Mark prompts (OSC 133) in the left padding.
    pub prompt_marks: bool,
}

impl DecorParams {
    /// The settings `config` asks for.
    pub fn new(config: &Config) -> DecorParams {
        DecorParams {
            prompt_marks: config.terminal.prompt_marks,
        }
    }
}

/// Draw a short rounded bar in the left padding next to every prompt row
/// (red when the command run from it failed). `tile` is the pane's tile,
/// `origin` where its cells start: without room between them (a pane
/// that is not at the window's left edge) nothing is drawn.
pub fn paint_prompt_marks(
    layer: &mut Layer<'_>,
    snapshot: &PaneSnapshot,
    tile: Rect,
    origin: (f32, f32),
    cell_height: f32,
) {
    let gap = origin.0 - tile.x;
    if gap < 3.0 || cell_height < 4.0 {
        return;
    }
    let width = (gap / 4.0).round().clamp(1.0, 4.0);
    let x = tile.x + ((gap - width) / 2.0).round();
    let inset = (cell_height * 0.15).round();
    let colors = &snapshot.colors;
    let muted = colors.foreground.mix(colors.background, MARK_FADE);
    for (i, row) in snapshot.rows.iter().enumerate() {
        if !row.flags.contains(RowFlags::PROMPT) {
            continue;
        }
        let color = if row.flags.contains(RowFlags::FAILED) {
            colors.red
        } else {
            muted
        };
        let y = origin.1 + i as f32 * cell_height + inset;
        let rect = Rect::new(x, y, width, cell_height - 2.0 * inset);
        layer.background_quad(Quad::new(rect, rgb(color)).with_corner_radius(width / 2.0));
    }
}

/// Flash the pane's tile for the visual bell: the text colour over
/// everything, `level` (0–1) of the way to its strongest.
pub fn paint_flash(layer: &mut Layer<'_>, snapshot: &PaneSnapshot, tile: Rect, level: f32) {
    let opacity = FLASH_OPACITY * level.clamp(0.0, 1.0);
    if opacity > 0.0 {
        layer.overlay(tile, rgb(snapshot.colors.foreground).with_opacity(opacity));
    }
}

/// Draw `text` on an inverted bar over the last row of the pane, to the
/// bottom of its tile. Text that does not fit is cut.
pub fn paint_banner(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    snapshot: &PaneSnapshot,
    tile: Rect,
    origin: (f32, f32),
    text: &str,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    let Some(last) = snapshot.rows.len().checked_sub(1) else {
        return Ok(());
    };
    let m = painter.metrics();
    let ch = m.cell_height as f32;
    let y = origin.1 + last as f32 * ch;
    let colors = &snapshot.colors;
    let bar = colors.foreground.mix(colors.background, BANNER_FADE);
    let bottom = (tile.y + tile.height).max(y + ch);
    layer.background(Rect::new(tile.x, y, tile.width, bottom - y), rgb(bar));
    glyphs.clear();
    let mut col = 1;
    for grapheme in text.graphemes(true) {
        let width = grapheme.width().clamp(1, 2);
        if col + width > snapshot.cols {
            break;
        }
        if grapheme != " " {
            painter.cluster_glyphs(grapheme, col, width as u8, colors.background, glyphs)?;
        }
        col += width;
    }
    for g in glyphs.iter() {
        layer.glyph(origin.0 + g.x, y + g.y, g.glyph, g.color);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use meltty_render::Scene;
    use meltty_term::{TermConfig, TermSize, Terminal};

    fn snapshot(bytes: &[u8]) -> PaneSnapshot {
        let mut t = Terminal::new(TermSize::new(20, 4), TermConfig::default());
        t.advance(bytes);
        let mut s = PaneSnapshot::default();
        s.update(&t, 0);
        s
    }

    const TWO_COMMANDS: &[u8] = b"\x1b]133;A\x07$ \x1b]133;B\x07true\r\n\x1b]133;C\x07\
        \x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07false\r\n\x1b]133;C\x07\x1b]133;D;1\x07";

    #[test]
    fn prompt_rows_get_a_mark_in_the_padding() {
        let s = snapshot(TWO_COMMANDS);
        let mut scene = Scene::new();
        let tile = Rect::new(0.0, 0.0, 200.0, 80.0);
        paint_prompt_marks(&mut scene.layer(None), &s, tile, (12.0, 8.0), 20.0);
        assert_eq!(scene.quad_count(), 2, "one per prompt");

        let mut scene = Scene::new();
        paint_prompt_marks(&mut scene.layer(None), &s, tile, (1.0, 8.0), 20.0);
        assert_eq!(scene.quad_count(), 0, "no room");
    }

    #[test]
    fn rows_without_prompts_get_none() {
        let s = snapshot(b"plain\r\ntext");
        let mut scene = Scene::new();
        let tile = Rect::new(0.0, 0.0, 200.0, 80.0);
        paint_prompt_marks(&mut scene.layer(None), &s, tile, (12.0, 8.0), 20.0);
        assert_eq!(scene.quad_count(), 0);
    }
}
