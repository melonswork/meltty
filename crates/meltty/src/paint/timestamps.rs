//! The timestamps strip (`toggle_timestamps`): the time each visible row
//! was last written, right-aligned in a dimmed strip over the right edge
//! of the pane, like iTerm2's Show Timestamps. Rows nothing was written
//! to have no time; the strip is as wide as the widest time shown.

use meltty_render::{AtlasReset, Layer, Quad, Rect};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::cells::{CellPainter, GlyphInst, rgb};
use super::overlay::mix;
use super::snapshot::PaneSnapshot;
use crate::timestamps::{Labeler, TimeFormat};

/// What a frame shows timestamps with.
#[derive(Debug, Clone, Copy)]
pub struct Timestamps<'a> {
    /// How times are written.
    pub format: &'a TimeFormat,
    /// The time the frame is drawn, seconds since the Unix epoch (which
    /// rows were written today).
    pub now: u32,
}

/// How much the strip is mixed from the background towards the text.
const STRIP_TINT: f32 = 0.08;
/// Opacity of the strip over the text below it.
const STRIP_OPACITY: f32 = 0.92;
/// How much the times are mixed from the background towards the text.
const TEXT_TINT: f32 = 0.6;
/// The strip needs at least this many columns of the pane besides the
/// times.
const MIN_FREE_COLS: usize = 4;

/// Buffers reused from frame to frame.
#[derive(Debug, Default)]
pub struct Scratch {
    labeler: Labeler,
    /// The label of each visible row (empty: none).
    labels: Vec<String>,
}

/// Draw the times of `snap`'s rows over the right edge of the pane at
/// `tile`, whose cell grid starts at `origin`.
#[allow(clippy::too_many_arguments)]
pub fn paint_timestamps(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    snap: &PaneSnapshot,
    tile: Rect,
    origin: (f32, f32),
    timestamps: Timestamps<'_>,
    scratch: &mut Scratch,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    let Scratch { labeler, labels } = scratch;
    labeler.start(timestamps.now);
    labels.resize_with(snap.rows.len(), String::new);
    let mut widest = 0;
    for (row, label) in snap.rows.iter().zip(labels.iter_mut()) {
        label.clear();
        if let Some(text) = labeler.label(row.time, timestamps.format) {
            label.push_str(text);
            widest = widest.max(label.width());
        }
    }
    if widest == 0 || widest + MIN_FREE_COLS > snap.cols {
        return Ok(());
    }
    let m = painter.metrics();
    let (cw, ch) = (m.cell_width.max(1) as f32, m.cell_height.max(1) as f32);
    let pad = (cw / 2.0).round();
    let grid_right = origin.0 + snap.cols as f32 * cw;
    let text_x = grid_right - widest as f32 * cw;
    let left = text_x - pad;
    let right = (grid_right + pad).min(tile.x + tile.width);
    let (fg, bg) = (snap.colors.foreground, snap.colors.background);
    layer.background_quad(Quad::new(
        Rect::new(left, tile.y, right - left, tile.height),
        rgb(mix(bg, fg, STRIP_TINT)).with_opacity(STRIP_OPACITY),
    ));
    let color = mix(bg, fg, TEXT_TINT);
    for (i, label) in labels.iter().enumerate() {
        if label.is_empty() {
            continue;
        }
        glyphs.clear();
        // Right-aligned: shorter times start further right.
        let mut col = widest - label.width();
        for c in label.chars() {
            let width = c.width().unwrap_or(1).clamp(1, 2);
            let mut utf8 = [0; 4];
            painter.cluster_glyphs(c.encode_utf8(&mut utf8), col, width as u8, color, glyphs)?;
            col += width;
        }
        let top = origin.1 + i as f32 * ch;
        for g in glyphs.iter() {
            layer.glyph(text_x + g.x, top + g.y, g.glyph, g.color);
        }
    }
    Ok(())
}
