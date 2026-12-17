//! Pane decorations around and over the cells: prompt marks in the left
//! padding, trigger highlights, the visual bell, the banner of inline
//! questions and the start of a paste above it.

use meltty_config::Config;
use meltty_render::{AtlasReset, Layer, Quad, Rect};
use meltty_term::{Rgb, RowFlags};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::cells::{CellPainter, GlyphInst, rgb};
use super::snapshot::PaneSnapshot;
use crate::paste_preview::PastePreview;
use crate::tabs::title::ellipsize;
use crate::triggers::Highlights;

/// How far the mark of a successful prompt is mixed from the text colour
/// towards the background: it should be seen, not stand out.
const MARK_FADE: f32 = 0.55;

/// How far the banner's background is mixed from the text colour towards
/// the background: an inverted bar, slightly softened.
const BANNER_FADE: f32 = 0.12;

/// How far the paste preview's panel is mixed from the background
/// towards the text colour: a shade off the pane.
const PREVIEW_FADE: f32 = 0.1;

/// How far the preview's "+N more lines" is mixed from the text colour
/// towards the background.
const MORE_FADE: f32 = 0.4;

/// A pane's decoration state, kept between frames.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PaneDecor {
    /// A one-line message over the pane's last row (an inline question).
    pub banner: Option<String>,
    /// The start of the text a paste question asks about, shown on the
    /// rows above the banner.
    pub paste_preview: Option<PastePreview>,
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
/// when `prompts` (red when the command run from it failed), and a yellow
/// one next to every row marked with Set Mark, where the jumps stop.
/// `tile` is the pane's tile, `origin` where its cells start: without
/// room between them (a pane that is not at the window's left edge)
/// nothing is drawn.
pub fn paint_prompt_marks(
    layer: &mut Layer<'_>,
    snapshot: &PaneSnapshot,
    tile: Rect,
    origin: (f32, f32),
    cell_height: f32,
    prompts: bool,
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
        let color = if row.flags.contains(RowFlags::MARK) {
            colors.yellow
        } else if !prompts || !row.flags.contains(RowFlags::PROMPT) {
            continue;
        } else if row.flags.contains(RowFlags::FAILED) {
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

/// `text` as the banner of a pane `cols` wide shows it. A question ends
/// in the keys that answer it (`  Enter: yes  Esc: no`); in a pane too
/// narrow for all of it the question is cut (`…`) and the keys stay.
/// Other text that does not fit ends in `…`.
pub fn fit_banner(text: &str, cols: usize) -> std::borrow::Cow<'_, str> {
    // The bar starts at column 1 and leaves the last column free.
    let room = cols.saturating_sub(2);
    if text.width() <= room {
        return text.into();
    }
    let keys = text.rfind("  Enter: ").unwrap_or(text.len());
    let (question, keys) = text.split_at(keys);
    if keys.is_empty() {
        let mut out = String::new();
        ellipsize(text, room, &mut out);
        return out.into();
    }
    let left = room.saturating_sub(keys.width() + 1);
    if left == 0 {
        return text.into();
    }
    let mut out = String::new();
    let mut used = 0;
    for g in question.graphemes(true) {
        let w = g.width();
        if used + w > left {
            break;
        }
        out.push_str(g);
        used += w;
    }
    out.push('…');
    out.push_str(keys);
    out.into()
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
    let text = fit_banner(text, snapshot.cols);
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

/// How much of `preview` shows over a pane of `rows` rows: how many of
/// its lines, and whether a line below them says how much more there is.
/// Banner and preview take half the pane at most; the empty row that
/// stands for blank lines never ends what is shown.
pub fn preview_rows(preview: &PastePreview, rows: usize) -> (usize, bool) {
    let room = (rows / 2).saturating_sub(1);
    let lines = preview.lines.len();
    if preview.more_lines(lines) == 0 && lines <= room {
        return (lines, false);
    }
    let (shown, more) = if room >= 2 {
        (lines.min(room - 1), true)
    } else {
        (lines.min(room), false)
    };
    let gap_last = shown > 0 && preview.lines[shown - 1].text.is_empty();
    (shown - usize::from(gap_last), more)
}

/// Draw the start of a paste on a panel over the rows above the banner
/// (see [`preview_rows`]): its lines from column 1, cut to the pane's
/// width with `…`, control characters in red, and how much more there is.
pub fn paint_paste_preview(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    snapshot: &PaneSnapshot,
    tile: Rect,
    origin: (f32, f32),
    preview: &PastePreview,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    let rows = snapshot.rows.len();
    let (shown, more) = preview_rows(preview, rows);
    let count = shown + usize::from(more);
    // The banner takes the last row.
    let Some(first) = rows.checked_sub(1 + count).filter(|_| count > 0) else {
        return Ok(());
    };
    let ch = painter.metrics().cell_height as f32;
    let top = origin.1 + first as f32 * ch;
    let colors = &snapshot.colors;
    let panel = colors.background.mix(colors.foreground, PREVIEW_FADE);
    layer.background(
        Rect::new(tile.x, top, tile.width, count as f32 * ch),
        rgb(panel),
    );
    let cols = snapshot.cols;
    let text = (colors.foreground, colors.red);
    for (i, line) in preview.lines[..shown].iter().enumerate() {
        let y = top + i as f32 * ch;
        paint_preview_line(
            layer,
            painter,
            cols,
            (origin.0, y),
            &line.text,
            &line.controls,
            text,
            glyphs,
        )?;
    }
    if more && let Some(line) = preview.more(shown) {
        let dim = colors.foreground.mix(panel, MORE_FADE);
        let y = top + shown as f32 * ch;
        paint_preview_line(
            layer,
            painter,
            cols,
            (origin.0, y),
            &line,
            &[],
            (dim, dim),
            glyphs,
        )?;
    }
    Ok(())
}

/// Draw `text` on the row at `origin` from column 1 to the column before
/// the last, cut with `…` when it is longer, its `controls` (sorted byte
/// ranges) in the second colour of `(color, control)`.
#[allow(clippy::too_many_arguments)]
fn paint_preview_line(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    cols: usize,
    origin: (f32, f32),
    text: &str,
    controls: &[(usize, usize)],
    (color, control): (Rgb, Rgb),
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    glyphs.clear();
    let end = cols.saturating_sub(1);
    let cut = 1 + text.width() > end;
    // Room for the `…` when cut.
    let limit = if cut { end.saturating_sub(1) } else { end };
    let mut col = 1;
    let mut ranges = controls.iter().peekable();
    for (at, grapheme) in text.grapheme_indices(true) {
        let width = grapheme.width().clamp(1, 2);
        if col + width > limit {
            break;
        }
        while ranges.next_if(|&&(_, stop)| stop <= at).is_some() {}
        let is_control = ranges.peek().is_some_and(|&&(start, _)| start <= at);
        if grapheme != " " {
            let c = if is_control { control } else { color };
            painter.cluster_glyphs(grapheme, col, width as u8, c, glyphs)?;
        }
        col += width;
    }
    if cut && col < end {
        painter.cluster_glyphs("…", col, 1, color, glyphs)?;
    }
    for g in glyphs.iter() {
        layer.glyph(origin.0 + g.x, origin.1 + g.y, g.glyph, g.color);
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
        paint_prompt_marks(&mut scene.layer(None), &s, tile, (12.0, 8.0), 20.0, true);
        assert_eq!(scene.quad_count(), 2, "one per prompt");

        let mut scene = Scene::new();
        paint_prompt_marks(&mut scene.layer(None), &s, tile, (1.0, 8.0), 20.0, true);
        assert_eq!(scene.quad_count(), 0, "no room");
    }

    #[test]
    fn paste_previews_take_half_the_pane_at_most() {
        let few = PastePreview::new("make\nmake install\n");
        let many = PastePreview::new(&"echo\n".repeat(40));
        // Rows of the pane: lines shown, and the line saying how many more.
        assert_eq!(preview_rows(&few, 24), (2, false));
        assert_eq!(preview_rows(&many, 24), (5, true));
        assert_eq!(preview_rows(&few, 6), (2, false));
        assert_eq!(
            preview_rows(&many, 6),
            (1, true),
            "half of 6, the banner too"
        );
        assert_eq!(preview_rows(&many, 4), (1, false));
        assert_eq!(preview_rows(&few, 3), (0, false), "no room");
        assert_eq!(preview_rows(&few, 0), (0, false));
        // Five lines exactly and room for five: no "more" line.
        let five = PastePreview::new("1\n2\n3\n4\n5");
        assert_eq!(preview_rows(&five, 12), (5, false));
        assert_eq!(preview_rows(&five, 10), (3, true));
        // Blank lines between two are an empty row, not a line to count.
        let gaps = PastePreview::new("make\n\nmake install\n\n\nmake test\n");
        assert_eq!(preview_rows(&gaps, 24), (5, false));
        assert_eq!(preview_rows(&gaps, 10), (3, true));
        assert_eq!(preview_rows(&gaps, 8), (1, true), "not ending in the gap");
    }

    #[test]
    fn marked_rows_get_a_mark_even_without_prompt_marks() {
        let s = snapshot(b"one\x1b]1337;SetMark\x07\r\ntwo");
        let mut scene = Scene::new();
        let tile = Rect::new(0.0, 0.0, 200.0, 80.0);
        paint_prompt_marks(&mut scene.layer(None), &s, tile, (12.0, 8.0), 20.0, false);
        assert_eq!(scene.quad_count(), 1, "the marked row only");
    }

    #[test]
    fn a_question_keeps_its_keys_in_a_narrow_pane() {
        let ask = "Quit meltty? sleep is still running.  Enter: yes  Esc: no";
        assert_eq!(fit_banner(ask, 80), ask);
        let narrow = fit_banner(ask, 40);
        assert!(narrow.ends_with("  Enter: yes  Esc: no"), "{narrow}");
        assert!(narrow.contains('…'));
        assert!(narrow.width() <= 38, "{narrow}");
        // No keys to keep: an ellipsis ends it.
        let cut = fit_banner("a long notice about it", 10);
        assert!(cut.starts_with("a long") && cut.ends_with('…'), "{cut}");
        assert!(cut.width() <= 8, "{cut}");
        assert_eq!(fit_banner("short", 10), "short");
        // Too narrow even for the keys.
        assert_eq!(fit_banner(ask, 10), ask);
    }

    #[test]
    fn rows_without_prompts_get_none() {
        let s = snapshot(b"plain\r\ntext");
        let mut scene = Scene::new();
        let tile = Rect::new(0.0, 0.0, 200.0, 80.0);
        paint_prompt_marks(&mut scene.layer(None), &s, tile, (12.0, 8.0), 20.0, true);
        assert_eq!(scene.quad_count(), 0);
    }
}
