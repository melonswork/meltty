//! The cursor (block, bar, underline; hollow without focus; blinking) and
//! the IME preedit text drawn at it.
//!
//! Both go into a layer of their own on top of the pane's layer, so a
//! block cursor can cover the cell and redraw its glyph in the cursor
//! text colour.

use meltty_config::schema::UnfocusedCursor;
use meltty_font::Decoration;
use meltty_render::{AtlasReset, Color, Layer, Quad, Rect};
use meltty_term::{CursorShape, Rgb};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::cells::{CellPainter, GlyphInst, rgb};
use super::snapshot::PaneSnapshot;

/// Text being composed with an input method, shown at the cursor until
/// it is committed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preedit {
    /// The composed text.
    pub text: String,
    /// The input method's cursor, as a byte offset into `text`.
    pub cursor: Option<usize>,
}

/// How the cursor should look in this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorLook {
    /// The pane has keyboard focus (and its window too).
    pub focused: bool,
    /// The blink phase: `false` hides a blinking cursor.
    pub blink_on: bool,
    /// The style without focus.
    pub unfocused: UnfocusedCursor,
}

/// Draw the cursor of `snap` with the text area's top-left at `origin`.
pub fn paint_cursor(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    snap: &PaneSnapshot,
    origin: (f32, f32),
    look: CursorLook,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    let Some(cursor) = snap.cursor else {
        return Ok(());
    };
    let Some(cell) = snap
        .rows
        .get(cursor.row)
        .and_then(|r| r.cells.get(cursor.col))
    else {
        return Ok(());
    };
    let (shape, hollow) = if look.focused {
        if cursor.blinking && !look.blink_on {
            return Ok(());
        }
        (cursor.shape, false)
    } else {
        match look.unfocused {
            UnfocusedCursor::Hidden => return Ok(()),
            UnfocusedCursor::Hollow => (CursorShape::Block, true),
            UnfocusedCursor::Unchanged => (cursor.shape, false),
        }
    };
    let m = painter.metrics();
    let (cw, ch) = (m.cell_width as f32, m.cell_height as f32);
    // The cell, or all visible cells of a multicell character.
    let x = origin.0 + cursor.col as f32 * cw;
    let y = origin.1 + cursor.top as f32 * ch;
    let width = cursor.cols as f32 * cw;
    let height = cursor.rows as f32 * ch;
    let color = snap.colors.cursor.unwrap_or(cell.fg);
    let cell_rect = Rect::new(x, y, width, height);
    match shape {
        _ if hollow => {
            let border = m.box_thickness.max(1) as f32;
            layer.overlay_quad(
                Quad::new(cell_rect, Color::TRANSPARENT).with_border(border, rgb(color)),
            );
        }
        CursorShape::Block => {
            layer.background(cell_rect, rgb(color));
            let text = snap
                .colors
                .cursor_text
                .unwrap_or(cell.bg.unwrap_or(snap.colors.background));
            // Every covered row draws its part of the text again.
            for row in cursor.top..cursor.top + cursor.rows {
                let Some(cell) = snap.rows.get(row).and_then(|r| r.cells.get(cursor.col)) else {
                    continue;
                };
                let row_y = origin.1 + row as f32 * ch;
                if let Some(m) = cell.multicell() {
                    let at = (origin.0, row_y);
                    painter.emit_multicell_text(layer, cell, m, cursor.col, text, at)?;
                    continue;
                }
                glyphs.clear();
                painter.cell_glyphs(cell, cursor.col, text, glyphs)?;
                for g in glyphs.iter() {
                    layer.glyph(origin.0 + g.x, row_y + g.y, g.glyph, g.color);
                }
            }
        }
        CursorShape::Bar => {
            let w = bar_width(cw);
            layer.overlay(Rect::new(x, y, w, height), rgb(color));
        }
        CursorShape::Underline => {
            let h = (ch / 14.0).round().max(1.0);
            layer.overlay(Rect::new(x, y + height - h, width, h), rgb(color));
        }
    }
    Ok(())
}

/// Draw `preedit` over the cells from the cursor on, underlined, with a
/// bar at the input method's cursor.
pub fn paint_preedit(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    snap: &PaneSnapshot,
    origin: (f32, f32),
    preedit: &Preedit,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    let Some(cursor) = snap.cursor else {
        return Ok(());
    };
    if preedit.text.is_empty() {
        return Ok(());
    }
    let m = painter.metrics();
    let (cw, ch) = (m.cell_width as f32, m.cell_height as f32);
    let y = origin.1 + cursor.row as f32 * ch;
    let fg = snap.colors.foreground;
    let bg = snap.colors.background;
    // Start further left if the text would not fit.
    let total: usize = preedit
        .text
        .graphemes(true)
        .map(|g| g.width().clamp(1, 2))
        .sum();
    let start = cursor.col.min(snap.cols.saturating_sub(total));
    let mut col = start;
    let mut ime_cursor = None;
    glyphs.clear();
    for (offset, grapheme) in preedit.text.grapheme_indices(true) {
        let width = grapheme.width().clamp(1, 2);
        if col + width > snap.cols {
            break;
        }
        if preedit.cursor == Some(offset) {
            ime_cursor = Some(col);
        }
        layer.background(
            Rect::new(origin.0 + col as f32 * cw, y, width as f32 * cw, ch),
            rgb(bg),
        );
        painter.cluster_glyphs(grapheme, col, width as u8, fg, glyphs)?;
        for c in col..col + width {
            painter.decoration_glyph(Decoration::Underline, c, fg, glyphs)?;
        }
        col += width;
    }
    if preedit.cursor == Some(preedit.text.len()) {
        ime_cursor = Some(col);
    }
    for g in glyphs.iter() {
        layer.glyph(origin.0 + g.x, y + g.y, g.glyph, g.color);
    }
    if let Some(col) = ime_cursor {
        let color: Rgb = snap.colors.cursor.unwrap_or(fg);
        let x = origin.0 + col as f32 * cw;
        layer.overlay(Rect::new(x, y, bar_width(cw), ch), rgb(color));
    }
    Ok(())
}

/// Width of a bar cursor for cells `cw` pixels wide.
fn bar_width(cw: f32) -> f32 {
    (cw / 8.0).round().max(1.0)
}
