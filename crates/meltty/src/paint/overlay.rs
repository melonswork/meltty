//! Boxes drawn over a pane: the search bar, lists to choose from (the
//! paste history, the password manager), and copy mode's cursor and mode
//! label.
//!
//! The window describes what to show in the pane's
//! [`PaneRender::overlay`](super::PaneRender::overlay); the painter draws
//! it in its own layer above the text and the cursor, in the pane's
//! colours, with the search colours as the accent.

use meltty_font::Decoration;
use meltty_render::{AtlasReset, Layer, Quad, Rect};
use meltty_term::{CellFlags, Point, Rgb};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::cells::{CellPainter, GlyphInst, rgb};
use super::highlight::MarkColors;
use super::snapshot::{PaneSnapshot, SnapColors};
use crate::find::CaseMode;

/// What to draw over a pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Overlay {
    /// The search bar.
    Find(FindView),
    /// A list to choose from, in the middle of the pane.
    List(ListView),
}

/// A list to choose from as drawn.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ListView {
    /// Above the items.
    pub title: String,
    /// One line each.
    pub items: Vec<String>,
    /// The chosen item.
    pub selected: usize,
    /// Shown instead of items when there are none.
    pub empty: String,
    /// Below the items (keys to press, a message), if not empty.
    pub footer: String,
    /// A row under the items that acts on all of them ("Clear
    /// History"), shown when there are items; `selected == items.len()`
    /// chooses it.
    pub command: Option<String>,
}

/// Where a list's box and rows are over a pane (see [`list_box`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ListBox {
    /// The box.
    pub rect: Rect,
    /// The top left of the title's row; the items start two rows lower.
    pub text: (f32, f32),
    /// The size of a cell.
    pub cell: (f32, f32),
    /// Columns of text.
    pub cols: usize,
    /// Rows of items shown.
    pub shown: usize,
    /// The first item shown.
    pub first: usize,
    /// Whether the command row shows, under the items.
    pub command: bool,
    /// Whether the footer shows, a row under the items and the command.
    pub footer: bool,
    /// Space around the text.
    pub pad: f32,
}

impl ListBox {
    /// The top of text row `row` (the title's is 0).
    pub fn row_top(&self, row: usize) -> f32 {
        self.text.1 + row as f32 * self.cell.1
    }

    /// The row of the list under `(x, y)` for a list of `items`: an
    /// item, or `items` for the command row.
    pub fn row_at(&self, x: f32, y: f32, items: usize) -> Option<usize> {
        let r = self.rect;
        if x < r.x || x >= r.x + r.width || y < self.row_top(2) {
            return None;
        }
        let row = ((y - self.row_top(2)) / self.cell.1).floor() as usize;
        if row < self.shown {
            Some(self.first + row).filter(|&i| i < items)
        } else {
            (self.command && row == self.shown).then_some(items)
        }
    }

    /// Whether `(x, y)` is on the box.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        let r = self.rect;
        x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
    }
}

/// Where the list of `view` goes over a pane at `tile` with cells of
/// `cell` size: in the middle, 64 columns wide and 12 items high at
/// most, scrolled to show the chosen item; `None` when it does not fit.
pub fn list_box(view: &ListView, tile: Rect, cell: (f32, f32)) -> Option<ListBox> {
    let (cw, ch) = (cell.0.max(1.0), cell.1.max(1.0));
    let pad = (ch / 2.0).round();
    let fit_cols = ((tile.width - 4.0 * pad) / cw).floor().max(0.0) as usize;
    let fit_rows = ((tile.height - 4.0 * pad) / ch).floor().max(0.0) as usize;
    let cols = fit_cols.min(LIST_COLS);
    // The title, a gap, then the items (or the empty text), the
    // command, then a gap and the footer.
    let footer = !view.footer.is_empty();
    let command = view.command.is_some() && !view.items.is_empty();
    let other = 2 + 2 * usize::from(footer) + usize::from(command);
    let rows = fit_rows.saturating_sub(other).min(LIST_ROWS);
    if cols < 8 || rows == 0 {
        return None;
    }
    let shown = view.items.len().clamp(1, rows);
    let width = cols as f32 * cw + 2.0 * pad;
    let height = (shown + other) as f32 * ch + 2.0 * pad;
    let x = (tile.x + (tile.width - width) / 2.0).round();
    let y = (tile.y + (tile.height - height) / 2.0).round();
    let selected = view.selected.min(view.items.len().saturating_sub(1));
    Some(ListBox {
        rect: Rect::new(x, y, width, height),
        text: (x + pad, y + pad),
        cell: (cw, ch),
        cols,
        shown,
        first: (selected + 1).saturating_sub(shown),
        command,
        footer,
        pad,
    })
}

/// The search bar as drawn.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FindView {
    /// The query.
    pub query: String,
    /// Text an input method is composing, after the query.
    pub preedit: Option<String>,
    /// The query is selected (typing replaces it).
    pub selected: bool,
    /// The query is not a valid regular expression.
    pub invalid: bool,
    /// Regular expressions are on.
    pub regex: bool,
    /// The case mode.
    pub case: CaseMode,
    /// The match counter ("3/17").
    pub counter: String,
    /// The bar takes the keys (draw the caret).
    pub focused: bool,
}

/// Copy mode's cursor and the label of its mode ("COPY", "VISUAL" …).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyCursor {
    /// The cell, an absolute line.
    pub point: Point,
    /// Shown at the bottom right of the pane.
    pub label: &'static str,
}

/// Widest search bar, in cells (padding excluded).
const FIND_COLS: usize = 44;

/// Widest list, in cells (padding excluded).
const LIST_COLS: usize = 64;

/// Most list items shown at once.
const LIST_ROWS: usize = 12;

/// Colour of an invalid query.
const ERROR: Rgb = Rgb {
    r: 0xe8,
    g: 0x5c,
    b: 0x5c,
};

/// `a` moved towards `b` by `t` (0–1).
pub(super) fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let channel = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Rgb {
        r: channel(a.r, b.r),
        g: channel(a.g, b.g),
        b: channel(a.b, b.b),
    }
}

/// The colours of a box over a pane.
#[derive(Debug, Clone, Copy)]
struct Palette {
    text: Rgb,
    dim: Rgb,
    fill: Rgb,
    border: Rgb,
    accent: Rgb,
    accent_text: Rgb,
    selection: Rgb,
}

impl Palette {
    fn new(colors: &SnapColors, marks: &MarkColors) -> Palette {
        let (fg, bg) = (colors.foreground, colors.background);
        Palette {
            text: fg,
            dim: mix(bg, fg, 0.55),
            fill: mix(bg, fg, 0.1),
            border: mix(bg, fg, 0.3),
            accent: marks.current_background,
            accent_text: marks.current_foreground,
            selection: marks.selection_background.unwrap_or(mix(bg, fg, 0.35)),
        }
    }
}

/// Text laid out in cells, drawn at a pixel origin.
pub(super) struct TextLine<'p, 'a> {
    pub painter: &'p mut CellPainter<'a>,
    pub glyphs: &'p mut Vec<GlyphInst>,
}

impl TextLine<'_, '_> {
    /// Lay out `text` from cell `col`; returns the column after it.
    pub fn text(&mut self, text: &str, col: usize, color: Rgb) -> Result<usize, AtlasReset> {
        let mut col = col;
        for g in text.graphemes(true) {
            let width = g.width().clamp(1, 2);
            self.painter
                .cluster_glyphs(g, col, width as u8, color, self.glyphs)?;
            col += width;
        }
        Ok(col)
    }

    /// Underline cells `cols`.
    pub fn underline(
        &mut self,
        cols: std::ops::Range<usize>,
        color: Rgb,
    ) -> Result<(), AtlasReset> {
        for col in cols {
            self.painter
                .decoration_glyph(Decoration::Underline, col, color, self.glyphs)?;
        }
        Ok(())
    }
}

/// Width of `text` in cells.
pub(super) fn cells(text: &str) -> usize {
    text.graphemes(true).map(|g| g.width().clamp(1, 2)).sum()
}

/// The first graphemes of `text` that fit in `cols` cells, with `…` at
/// the end if it was cut.
pub(super) fn head(text: &str, cols: usize) -> std::borrow::Cow<'_, str> {
    if cells(text) <= cols {
        return text.into();
    }
    let mut out = String::new();
    let mut width = 0;
    for g in text.graphemes(true) {
        let w = g.width().clamp(1, 2);
        if width + w + 1 > cols {
            break;
        }
        width += w;
        out.push_str(g);
    }
    out.push('…');
    out.into()
}

/// The last graphemes of `text` that fit in `cols` cells.
fn tail(text: &str, cols: usize) -> &str {
    let mut width = cells(text);
    let mut start = 0;
    for (i, g) in text.grapheme_indices(true) {
        if width <= cols {
            break;
        }
        width -= g.width().clamp(1, 2);
        start = i + g.len();
    }
    &text[start..]
}

/// Draw `overlay` over the pane at `tile`.
pub fn paint_overlay(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    overlay: &Overlay,
    tile: Rect,
    colors: &SnapColors,
    marks: &MarkColors,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    let palette = Palette::new(colors, marks);
    match overlay {
        Overlay::Find(view) => paint_find(layer, painter, view, tile, &palette, glyphs),
        Overlay::List(view) => paint_list(layer, painter, view, tile, &palette, glyphs),
    }
}

/// A list: a box in the middle of the pane with a title and one row per
/// item, the chosen one in the accent colour, and the command under them;
/// long lists scroll to keep the chosen item in view.
fn paint_list(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    view: &ListView,
    tile: Rect,
    palette: &Palette,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    let m = painter.metrics();
    let cell = (m.cell_width as f32, m.cell_height as f32);
    let Some(list) = list_box(view, tile, cell) else {
        return Ok(());
    };
    let thickness = m.box_thickness.max(1) as f32;
    let (pad, ch, cols) = (list.pad, list.cell.1, list.cols);
    let r = list.rect;
    layer.background_quad(
        Quad::new(r, rgb(palette.fill))
            .with_border(thickness, rgb(palette.border))
            .with_corner_radius(pad / 2.0),
    );
    let tx = list.text.0;
    let mut row_text = |layer: &mut Layer<'_>, row: usize, text: &str, color: Rgb| {
        glyphs.clear();
        let mut line = TextLine {
            painter: &mut *painter,
            glyphs: &mut *glyphs,
        };
        line.text(&head(text, cols), 0, color)?;
        let top = list.row_top(row);
        for g in glyphs.iter() {
            layer.glyph(tx + g.x, top + g.y, g.glyph, g.color);
        }
        Ok(())
    };
    let band = |layer: &mut Layer<'_>, row: usize| {
        let band = Rect::new(r.x + pad / 2.0, list.row_top(row), r.width - pad, ch);
        layer.background_quad(Quad::new(band, rgb(palette.accent)).with_corner_radius(pad / 4.0));
    };
    row_text(layer, 0, &view.title, palette.dim)?;
    // Rows of the items and the command.
    let below = list.shown + 2 + usize::from(list.command);
    if list.footer {
        row_text(layer, below + 1, &view.footer, palette.dim)?;
    }
    if view.items.is_empty() {
        return row_text(layer, 2, &view.empty, palette.dim);
    }
    let selected = view.selected.min(view.items.len());
    for (i, item) in view
        .items
        .iter()
        .enumerate()
        .skip(list.first)
        .take(list.shown)
    {
        let row = i - list.first + 2;
        let color = if i == selected {
            band(layer, row);
            palette.accent_text
        } else {
            palette.text
        };
        row_text(layer, row, item, color)?;
    }
    if let Some(command) = view.command.as_deref().filter(|_| list.command) {
        let row = list.shown + 2;
        // A line between the items and the command.
        let line = Rect::new(r.x + pad / 2.0, list.row_top(row), r.width - pad, thickness);
        layer.background(line, rgb(palette.border));
        let color = if selected == view.items.len() {
            band(layer, row);
            palette.accent_text
        } else {
            palette.dim
        };
        row_text(layer, row, command, color)?;
    }
    Ok(())
}

/// The search bar: a box at the top right of the pane with the query,
/// the counter and the case and regex toggles.
fn paint_find(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    view: &FindView,
    tile: Rect,
    palette: &Palette,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    let m = painter.metrics();
    let (cw, ch) = (m.cell_width.max(1) as f32, m.cell_height.max(1) as f32);
    let pad = (ch / 4.0).round();
    let margin = (ch / 3.0).round();
    let fit = ((tile.width - 2.0 * (margin + pad)) / cw).floor().max(0.0) as usize;
    let cols = fit.min(FIND_COLS);
    if cols < 4 {
        return Ok(());
    }
    let width = cols as f32 * cw + 2.0 * pad;
    let height = ch + 2.0 * pad;
    let x = tile.x + tile.width - margin - width;
    let y = tile.y + margin;
    let thickness = m.box_thickness.max(1) as f32;
    layer.background_quad(
        Quad::new(Rect::new(x, y, width, height), rgb(palette.fill))
            .with_border(thickness, rgb(palette.border))
            .with_corner_radius(pad),
    );
    let (tx, ty) = (x + pad, y + pad);
    let cell = |col: usize, n: usize| Rect::new(tx + col as f32 * cw, ty, n as f32 * cw, ch);

    // The right side: counter, case and regex toggles.
    let case_tag = match view.case {
        CaseMode::Smart | CaseMode::Sensitive => "Aa",
        CaseMode::Insensitive => "aa",
    };
    let toggles = [(case_tag, view.case != CaseMode::Smart), (".*", view.regex)];
    let counter_cols = cells(&view.counter);
    let right = counter_cols + 1 + 2 + 1 + 2;
    glyphs.clear();
    let mut line = TextLine { painter, glyphs };
    let mut col = cols.saturating_sub(right);
    // Narrow bars drop the counter first.
    let show_right = col >= 6;
    if show_right {
        col = line.text(&view.counter, col, palette.dim)? + 1;
        for (i, (tag, on)) in toggles.into_iter().enumerate() {
            if i > 0 {
                col += 1;
            }
            let color = if on {
                layer.background_quad(
                    Quad::new(cell(col, 2), rgb(palette.accent)).with_corner_radius(pad / 2.0),
                );
                palette.accent_text
            } else {
                palette.dim
            };
            col = line.text(tag, col, color)?;
        }
    }

    // The query and the input method's text, the end of it if long.
    let area = if show_right {
        cols.saturating_sub(right + 1)
    } else {
        cols
    };
    let preedit = view.preedit.as_deref().unwrap_or("");
    let room = area.saturating_sub(1);
    let preedit_shown = tail(preedit, room);
    let query_shown = tail(&view.query, room.saturating_sub(cells(preedit_shown)));
    let query_cols = cells(query_shown);
    if view.selected && query_cols > 0 {
        layer.background(cell(0, query_cols), rgb(palette.selection));
    }
    let color = if view.invalid { ERROR } else { palette.text };
    let mut end = line.text(query_shown, 0, color)?;
    if !preedit_shown.is_empty() {
        let start = end;
        end = line.text(preedit_shown, start, palette.text)?;
        line.underline(start..end, palette.text)?;
    }
    for g in line.glyphs.iter() {
        layer.glyph(tx + g.x, ty + g.y, g.glyph, g.color);
    }
    if view.focused {
        let bar = (cw / 8.0).round().max(1.0);
        layer.overlay(
            Rect::new(tx + end as f32 * cw, ty, bar, ch),
            rgb(palette.text),
        );
    }
    Ok(())
}

/// Copy mode: an outlined block on its cursor's cell (when in view), in
/// the accent colour, and its mode in a label at the bottom right.
#[allow(clippy::too_many_arguments)]
pub fn paint_copy_cursor(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    cursor: &CopyCursor,
    snap: &PaneSnapshot,
    origin: (f32, f32),
    tile: Rect,
    marks: &MarkColors,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    let palette = Palette::new(&snap.colors, marks);
    let m = painter.metrics();
    let (cw, ch) = (m.cell_width.max(1) as f32, m.cell_height.max(1) as f32);
    let thickness = (m.box_thickness.max(1) * 2) as f32;
    let row = cursor.point.line.checked_sub(snap.top_line());
    if let Some(row) = row.filter(|&r| r < snap.rows.len() as u64) {
        let col = cursor.point.col.min(snap.cols.saturating_sub(1));
        let wide = snap.rows[row as usize]
            .cells
            .get(col)
            .is_some_and(|c| c.flags.contains(CellFlags::WIDE));
        let width = if wide { 2.0 } else { 1.0 } * cw;
        let rect = Rect::new(
            origin.0 + col as f32 * cw,
            origin.1 + row as f32 * ch,
            width,
            ch,
        );
        let fill = rgb(palette.accent).with_opacity(0.35);
        layer.overlay_quad(Quad::new(rect, fill).with_border(thickness, rgb(palette.accent)));
    }
    // The label.
    let pad = (ch / 4.0).round();
    let margin = (ch / 3.0).round();
    let cols = cells(cursor.label);
    let width = cols as f32 * cw + 2.0 * pad;
    let height = ch + 2.0 * pad;
    let x = tile.x + tile.width - margin - width;
    let y = tile.y + tile.height - margin - height;
    if x < tile.x || y < tile.y {
        return Ok(());
    }
    layer.background_quad(
        Quad::new(Rect::new(x, y, width, height), rgb(palette.accent)).with_corner_radius(pad),
    );
    glyphs.clear();
    let mut line = TextLine { painter, glyphs };
    line.text(cursor.label, 0, palette.accent_text)?;
    for g in line.glyphs.iter() {
        layer.glyph(x + pad + g.x, y + pad + g.y, g.glyph, g.color);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(items: usize, selected: usize) -> ListView {
        ListView {
            title: "Paste history".into(),
            items: (0..items).map(|i| format!("text {i}")).collect(),
            selected,
            command: Some("Clear History".into()),
            ..ListView::default()
        }
    }

    #[test]
    fn lists_sit_in_the_middle_of_the_pane() {
        let tile = Rect::new(100.0, 50.0, 1000.0, 800.0);
        let cell = (10.0, 20.0);
        let b = list_box(&list(3, 0), tile, cell).unwrap();
        assert_eq!((b.cols, b.shown, b.first), (LIST_COLS, 3, 0));
        assert!(b.command && !b.footer);
        // Title, gap, three items, the command; padded by half a row.
        assert_eq!(b.rect.height, 6.0 * 20.0 + 20.0);
        assert_eq!(b.rect.width, 64.0 * 10.0 + 20.0);
        assert_eq!(b.rect.x, 100.0 + (1000.0 - 660.0) / 2.0);
        assert_eq!(b.rect.y, 50.0 + (800.0 - 140.0) / 2.0);
        let (x, y) = (b.rect.x + 30.0, b.text.1 + 2.0 * 20.0 + 5.0);
        assert_eq!(b.row_at(x, y, 3), Some(0), "the first item");
        assert_eq!(b.row_at(x, y + 40.0, 3), Some(2));
        assert_eq!(b.row_at(x, y + 60.0, 3), Some(3), "the command");
        assert_eq!(b.row_at(x, y + 80.0, 3), None, "under it");
        assert_eq!(b.row_at(x, y - 20.0, 3), None, "the gap");
        assert_eq!(b.row_at(b.rect.x - 1.0, y, 3), None, "beside it");
        assert!(b.contains(x, y) && !b.contains(x, b.rect.y - 1.0));
    }

    #[test]
    fn long_lists_scroll_to_the_chosen_item_and_keep_the_command() {
        let tile = Rect::new(0.0, 0.0, 1000.0, 800.0);
        let cell = (10.0, 20.0);
        let b = list_box(&list(20, 15), tile, cell).unwrap();
        assert_eq!((b.shown, b.first), (LIST_ROWS, 4));
        let (x, y) = (b.rect.x + 30.0, b.row_top(2) + 1.0);
        assert_eq!(b.row_at(x, y, 20), Some(4));
        assert_eq!(b.row_at(x, b.row_top(2 + LIST_ROWS) + 1.0, 20), Some(20));
        // On the command the items stay where they were at the last one.
        let b = list_box(&list(20, 20), tile, cell).unwrap();
        assert_eq!(b.first, 8);
        // A short pane: fewer rows, the command still shows.
        let b = list_box(&list(20, 0), Rect::new(0.0, 0.0, 1000.0, 200.0), cell).unwrap();
        assert_eq!(
            b.shown, 5,
            "8 rows, less the title, the gap and the command"
        );
        assert!(b.command);
        // Nothing to clear: no command.
        let b = list_box(&list(0, 0), tile, cell).unwrap();
        assert!(!b.command);
        assert_eq!(b.row_at(b.rect.x + 30.0, b.row_top(2) + 1.0, 0), None);
        // No room.
        assert_eq!(
            list_box(&list(3, 0), Rect::new(0.0, 0.0, 60.0, 400.0), cell),
            None
        );
    }

    #[test]
    fn heads_end_in_an_ellipsis_when_cut() {
        assert_eq!(head("short", 10), "short");
        assert_eq!(head("a longer text", 6), "a lon…");
        assert_eq!(head("日本語の文", 6), "日本…");
    }

    #[test]
    fn long_text_shows_its_end() {
        assert_eq!(tail("hello", 10), "hello");
        assert_eq!(tail("hello", 3), "llo");
        assert_eq!(tail("日本語", 4), "本語");
        assert_eq!(tail("日本語", 3), "語");
        assert_eq!(tail("abc", 0), "");
        assert_eq!(cells("a日"), 3);
    }

    #[test]
    fn mixing_colours() {
        let black = Rgb { r: 0, g: 0, b: 0 };
        let white = Rgb {
            r: 255,
            g: 255,
            b: 255,
        };
        assert_eq!(mix(black, white, 0.0), black);
        assert_eq!(mix(black, white, 1.0), white);
        assert_eq!(
            mix(white, black, 0.5),
            Rgb {
                r: 128,
                g: 128,
                b: 128
            }
        );
    }
}
