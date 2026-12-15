//! A plain, colour-resolved copy of a pane's visible rows.
//!
//! The painter holds the terminal lock only for [`PaneSnapshot::update`]:
//! rows whose `(absolute line, generation)` did not change since the last
//! frame are kept (scrolling rotates them into place), the others are
//! copied with their colours resolved. Everything after that (shaping,
//! glyph lookups, building instances) works on the snapshot without the
//! lock. Each row also carries the painter's cached instances
//! ([`RowCache`]), which move with the row when it scrolls.

use std::cell::Cell as Memo;
use std::sync::Arc;

use meltty_term::graphics::PLACEHOLDER;
use meltty_term::{
    Cell, CellExtra, CellFlags, Color, CursorShape, Multicell, Rgb, Row, RowFlags, TermModes,
    Terminal, UnderlineStyle,
};

use super::cells::RowCache;
use super::contrast;
use super::highlight::{self, Highlights, Mark, MarkColors};

/// How much dim (faint, SGR 2) text is mixed towards the background.
const DIM_AMOUNT: f32 = 0.4;

/// One cell, ready to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct SnapCell {
    /// The first code point (`' '` for an empty cell).
    pub ch: char,
    /// Text colour, after inverse, dim and hidden are applied.
    pub fg: Rgb,
    /// Background; `None` is the pane's default background, which the
    /// painter does not draw cell by cell.
    pub bg: Option<Rgb>,
    /// Underline colour (SGR 58, else the text colour).
    pub decoration: Rgb,
    /// Attributes (bold, italic, wide, hidden, strikethrough, overline …).
    pub flags: CellFlags,
    /// Underline style.
    pub underline: UnderlineStyle,
    /// The cell's extra data when it has a grapheme cluster tail
    /// (combining marks, ZWJ sequences, variation selectors) or is part
    /// of a multicell character.
    pub tail: Option<Arc<CellExtra>>,
}

impl Default for SnapCell {
    fn default() -> SnapCell {
        SnapCell {
            ch: ' ',
            fg: Rgb::default(),
            bg: None,
            decoration: Rgb::default(),
            flags: CellFlags::empty(),
            underline: UnderlineStyle::None,
            tail: None,
        }
    }
}

impl SnapCell {
    /// The grapheme cluster tail, empty for most cells.
    pub fn tail(&self) -> &str {
        self.tail
            .as_deref()
            .map_or("", |e| e.grapheme_tail.as_str())
    }

    /// kitty text sizing: the multicell character the cell is part of.
    /// Every cell of it carries its text (`ch` and the tail).
    pub fn multicell(&self) -> Option<Multicell> {
        self.tail.as_deref().and_then(|e| e.multicell)
    }

    /// Cells the character covers: 2 for wide characters, else 1.
    pub fn width(&self) -> u8 {
        if self.flags.contains(CellFlags::WIDE) {
            2
        } else {
            1
        }
    }

    /// Whether the cell is the right half of a wide character or a
    /// placeholder left by one that did not fit (draws no text).
    pub fn is_spacer(&self) -> bool {
        self.flags
            .intersects(CellFlags::WIDE_SPACER | CellFlags::LEADING_WIDE_SPACER)
    }

    /// Whether the cell draws a glyph.
    pub fn has_text(&self) -> bool {
        !self.is_spacer()
            && !self.flags.contains(CellFlags::HIDDEN)
            && (self.ch != ' ' || !self.tail().is_empty())
    }
}

/// One visible row.
#[derive(Debug, Default)]
pub struct SnapRow {
    /// Absolute line index of the copied row.
    line: u64,
    /// The terminal row's generation when it was copied.
    generation: u64,
    /// Unique id of this copy: changes every time the row is copied.
    pub serial: u64,
    /// The row's flags (prompt marks, failed commands).
    pub flags: RowFlags,
    /// When text was last written into the row (seconds since the Unix
    /// epoch, 0 if never), for timestamps.
    pub time: u32,
    /// The cells.
    pub cells: Vec<SnapCell>,
    /// The painter's instances built from this copy.
    pub cache: RowCache,
    /// The highlights applied to this copy (selection, search matches).
    marks: Vec<Mark>,
}

impl SnapRow {
    /// Absolute line of the copied row.
    pub fn line(&self) -> u64 {
        self.line
    }

    /// The terminal row's generation when it was copied.
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

/// The cursor, as visible in the viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapCursor {
    /// Column of the cell under the cursor (the left half of a wide
    /// character, the first column of a multicell character).
    pub col: usize,
    /// Viewport row.
    pub row: usize,
    /// Shape.
    pub shape: CursorShape,
    /// Whether the application asked for blinking.
    pub blinking: bool,
    /// Columns the cursor covers from `col`: the width of the character
    /// under it (the whole block of a multicell character).
    pub cols: usize,
    /// First viewport row the cursor covers: `row`, or the first visible
    /// row of a multicell character under it.
    pub top: usize,
    /// Rows the cursor covers from `top`.
    pub rows: usize,
}

/// The colours a frame needs besides the cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SnapColors {
    /// Default text colour (swapped with the background in reverse video).
    pub foreground: Rgb,
    /// Default background colour.
    pub background: Rgb,
    /// Cursor colour; `None` uses the text colour of the cell.
    pub cursor: Option<Rgb>,
    /// Text under a block cursor; `None` uses the cell's background.
    pub cursor_text: Option<Rgb>,
    /// Palette red (marks of failed commands).
    pub red: Rgb,
    /// Palette yellow (trigger highlights).
    pub yellow: Rgb,
}

/// What a pane looks like, copied out of its terminal.
#[derive(Debug, Default)]
pub struct PaneSnapshot {
    /// Columns.
    pub cols: usize,
    /// Visible rows, top to bottom.
    pub rows: Vec<SnapRow>,
    /// Pane colours.
    pub colors: SnapColors,
    /// The cursor, if it is shown and inside the viewport.
    pub cursor: Option<SnapCursor>,
    /// Lines the view is scrolled back.
    pub display_offset: usize,
    /// Absolute line of the first row.
    top_line: u64,
    /// Everything is copied again when this changes.
    epoch: (u64, u64, usize),
    /// `colors.minimum_contrast` (off at 1.0 or less).
    minimum_contrast: f32,
    /// Source of [`SnapRow::serial`].
    next_serial: u64,
    /// The colours highlights were applied in.
    mark_colors: MarkColors,
    /// Scratch buffer for a row's marks.
    marks: Vec<Mark>,
}

impl PaneSnapshot {
    /// The absolute line of the first row.
    pub fn top_line(&self) -> u64 {
        self.top_line
    }

    /// Copy what changed since the last update from `term`. `instance`
    /// identifies the terminal object: a new one (after a resize that
    /// replaced it) invalidates everything. Returns whether anything
    /// visible changed.
    pub fn update(&mut self, term: &Terminal, instance: u64) -> bool {
        self.update_with(term, instance, &Highlights::default())
    }

    /// [`update`](PaneSnapshot::update) with `highlights` (refreshed from
    /// `term`) applied: a row whose marks change is copied again.
    pub fn update_with(&mut self, term: &Terminal, instance: u64, highlights: &Highlights) -> bool {
        let grid = term.grid();
        let rows = grid.rows();
        let cols = grid.cols();
        let epoch = (term.damage_epoch(), instance, cols);
        let mut changed = false;

        let modes = term.modes();
        let palette = term.palette();
        let reverse = modes.contains(TermModes::REVERSE_VIDEO);
        let (foreground, background) = if reverse {
            (palette.background, palette.foreground)
        } else {
            (palette.foreground, palette.background)
        };
        let colors = SnapColors {
            foreground,
            background,
            cursor: palette.cursor,
            cursor_text: palette.cursor_text,
            red: palette.color(1),
            yellow: palette.color(3),
        };
        let mark_colors = highlights.colors;
        let full = epoch != self.epoch
            || rows != self.rows.len()
            || colors != self.colors
            || mark_colors != self.mark_colors;
        if full {
            self.epoch = epoch;
            self.colors = colors;
            self.mark_colors = mark_colors;
            self.cols = cols;
            self.rows.resize_with(rows, SnapRow::default);
            for row in &mut self.rows {
                row.line = u64::MAX;
            }
            changed = true;
        }

        // Rows that scrolled keep their copy (and cached instances).
        let top = grid.viewport_top_line();
        if top != self.top_line {
            let shift = top.abs_diff(self.top_line);
            if shift < rows as u64 {
                if top > self.top_line {
                    self.rows.rotate_left(shift as usize);
                } else {
                    self.rows.rotate_right(shift as usize);
                }
            }
            self.top_line = top;
            changed = true;
        }

        let resolver = Resolver {
            palette,
            foreground,
            background,
            minimum_contrast: (self.minimum_contrast > 1.0).then_some(self.minimum_contrast),
            last_contrast: Memo::new(None),
        };
        let mut marks = std::mem::take(&mut self.marks);
        for ((line, row), snap) in grid.viewport().zip(&mut self.rows) {
            highlights.row_marks(line, cols, &mut marks);
            if snap.line == line && snap.generation == row.generation() && snap.marks == marks {
                continue;
            }
            snap.line = line;
            snap.generation = row.generation();
            snap.serial = self.next_serial;
            snap.flags = row.flags();
            snap.time = row.time();
            self.next_serial += 1;
            resolver.copy_row(row, &mut snap.cells);
            highlight::apply(&marks, &mut snap.cells, &mark_colors, background);
            std::mem::swap(&mut snap.marks, &mut marks);
            changed = true;
        }
        self.marks = marks;

        let display_offset = grid.display_offset();
        let cursor = cursor(term, display_offset, &self.rows);
        if cursor != self.cursor || display_offset != self.display_offset {
            self.cursor = cursor;
            self.display_offset = display_offset;
            changed = true;
        }
        changed
    }

    /// Raise text colours to at least this contrast ratio against their
    /// background (`colors.minimum_contrast`; 1.0 or less is off). A
    /// change copies every row again.
    pub fn set_minimum_contrast(&mut self, ratio: f32) {
        if ratio != self.minimum_contrast {
            self.minimum_contrast = ratio;
            self.epoch = (u64::MAX, u64::MAX, usize::MAX);
        }
    }

    /// Forget every row's cached instances (the glyph atlas was reset or
    /// the font changed).
    pub fn clear_caches(&mut self) {
        for row in &mut self.rows {
            row.cache = RowCache::default();
        }
    }
}

/// The visible cursor, if any.
fn cursor(term: &Terminal, display_offset: usize, rows: &[SnapRow]) -> Option<SnapCursor> {
    let state = term.cursor();
    if !state.visible {
        return None;
    }
    let row = state.row.checked_add(display_offset)?;
    let cells = &rows.get(row)?.cells;
    let mut col = state.col.min(cells.len().checked_sub(1)?);
    // On the right half of a wide character: the cursor covers it whole.
    if col > 0 && cells[col].flags.contains(CellFlags::WIDE_SPACER) {
        col -= 1;
    }
    let mut cursor = SnapCursor {
        col,
        row,
        shape: state.style.shape,
        blinking: state.style.blinking,
        cols: usize::from(cells[col].width()),
        top: row,
        rows: 1,
    };
    if cells[col].multicell().is_some() {
        cover_multicell(&mut cursor, rows);
    }
    Some(cursor)
}

/// Make `cursor`, on a cell of a multicell character, cover the visible
/// cells of the whole character.
fn cover_multicell(cursor: &mut SnapCursor, rows: &[SnapRow]) {
    let reference = &rows[cursor.row].cells[cursor.col];
    let Some(m) = reference.multicell() else {
        return;
    };
    // Row `r` shows row `y` of the character, in the cursor's column.
    let continues = |r: usize, y: usize| {
        rows[r].cells.get(cursor.col).is_some_and(|c| {
            c.ch == reference.ch
                && c.tail() == reference.tail()
                && c.multicell()
                    .is_some_and(|o| o.x == m.x && usize::from(o.y) == y && o.same_metadata(&m))
        })
    };
    let (mut top, mut y) = (cursor.row, usize::from(m.y));
    while y > 0 && top > 0 && continues(top - 1, y - 1) {
        top -= 1;
        y -= 1;
    }
    let (mut bottom, mut y) = (cursor.row + 1, usize::from(m.y) + 1);
    while y < m.rows() && bottom < rows.len() && continues(bottom, y) {
        bottom += 1;
        y += 1;
    }
    let left = cursor.col.saturating_sub(usize::from(m.x));
    let width = rows[cursor.row].cells.len();
    cursor.col = left;
    cursor.cols = m.cols().min(width - left).max(1);
    cursor.top = top;
    cursor.rows = bottom - top;
}

/// Resolves cell colours against a palette.
struct Resolver<'a> {
    palette: &'a meltty_term::Palette,
    foreground: Rgb,
    background: Rgb,
    /// `colors.minimum_contrast`, when on.
    minimum_contrast: Option<f32>,
    /// The last `(fg, bg) → fg` contrast adjustment: neighbouring cells
    /// mostly share their colours.
    last_contrast: Memo<Option<(Rgb, Rgb, Rgb)>>,
}

impl Resolver<'_> {
    fn copy_row(&self, row: &Row, out: &mut Vec<SnapCell>) {
        out.clear();
        out.extend(row.cells().iter().map(|cell| self.cell(cell)));
    }

    fn cell(&self, cell: &Cell) -> SnapCell {
        let flags = cell.flags;
        let mut fg = self.palette.resolve(cell.fg, self.foreground);
        let mut bg = match cell.bg {
            Color::Default => None,
            c => Some(self.palette.resolve(c, self.background)),
        };
        if flags.contains(CellFlags::INVERSE) {
            let old_fg = fg;
            fg = bg.unwrap_or(self.background);
            bg = Some(old_fg);
        }
        let effective_bg = bg.unwrap_or(self.background);
        if flags.contains(CellFlags::DIM) {
            fg = fg.mix(effective_bg, DIM_AMOUNT);
        }
        if flags.contains(CellFlags::HIDDEN) {
            fg = effective_bg;
        } else if let Some(min) = self.minimum_contrast {
            fg = self.readable(fg, effective_bg, min);
        }
        let decoration = cell
            .underline_color()
            .map_or(fg, |c| self.palette.resolve(c, self.foreground));
        // Unicode placeholders show part of an image (drawn with the
        // images), not text: their character and diacritics are blank.
        let placeholder = cell.c == PLACEHOLDER;
        let tail = cell
            .extra
            .as_ref()
            .filter(|e| (!e.grapheme_tail.is_empty() || e.multicell.is_some()) && !placeholder)
            .cloned();
        SnapCell {
            ch: if placeholder { ' ' } else { cell.c },
            fg,
            bg,
            decoration,
            flags,
            underline: cell.underline,
            tail,
        }
    }

    /// `fg` with at least the contrast `min` against `bg`.
    fn readable(&self, fg: Rgb, bg: Rgb, min: f32) -> Rgb {
        if let Some((f, b, out)) = self.last_contrast.get()
            && (f, b) == (fg, bg)
        {
            return out;
        }
        let out = contrast::ensure(fg, bg, min);
        self.last_contrast.set(Some((fg, bg, out)));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meltty_term::{Palette, Scroll, TermConfig, TermSize};

    fn term(cols: u16, rows: u16) -> Terminal {
        Terminal::new(TermSize::new(cols, rows), TermConfig::default())
    }

    fn text(row: &SnapRow) -> String {
        row.cells.iter().map(|c| c.ch).collect::<String>()
    }

    #[test]
    fn copies_rows_and_resolves_colours() {
        let mut t = term(10, 3);
        t.advance(b"\x1b[31mred\x1b[0m \x1b[7minv\x1b[0m \x1b[48;2;1;2;3mbg");
        let mut s = PaneSnapshot::default();
        assert!(s.update(&t, 0));
        let p = Palette::default();
        let row = &s.rows[0].cells;
        assert_eq!(row[0].fg, p.color(1));
        assert_eq!(row[0].bg, None);
        assert_eq!(row[4].fg, p.background, "inverse");
        assert_eq!(row[4].bg, Some(p.foreground));
        assert_eq!(row[8].bg, Some(Rgb::new(1, 2, 3)));
        assert_eq!(
            s.cursor.map(|c| (c.col, c.row)),
            Some((9, 0)),
            "pending wrap in the last column"
        );
    }

    #[test]
    fn minimum_contrast_raises_faint_text() {
        let mut t = term(10, 2);
        // Palette black on the default background, and hidden text.
        t.advance(b"\x1b[30mab\x1b[8mc");
        let mut s = PaneSnapshot::default();
        s.update(&t, 0);
        let p = Palette::default();
        assert_eq!(s.rows[0].cells[0].fg, p.color(0), "off by default");
        s.set_minimum_contrast(4.5);
        assert!(s.update(&t, 0), "a change copies everything");
        let cells = &s.rows[0].cells;
        let raised = cells[0].fg;
        assert_ne!(raised, p.color(0));
        assert_eq!(cells[1].fg, raised);
        assert!(contrast::luminance(raised) > contrast::luminance(p.color(0)));
        assert_eq!(cells[2].fg, p.background, "hidden text stays hidden");
    }

    #[test]
    fn rows_carry_their_prompt_flags() {
        let mut t = term(10, 3);
        t.advance(b"\x1b]133;A\x07$ \x1b]133;B\x07false\r\n\x1b]133;C\x07");
        let mut s = PaneSnapshot::default();
        s.update(&t, 0);
        assert!(s.rows[0].flags.contains(RowFlags::PROMPT));
        assert!(!s.rows[0].flags.contains(RowFlags::FAILED));
        assert!(!s.rows[1].flags.contains(RowFlags::PROMPT));
        t.advance(b"\x1b]133;D;1\x07");
        assert!(s.update(&t, 0), "the failure is a change");
        assert!(
            s.rows[0]
                .flags
                .contains(RowFlags::PROMPT | RowFlags::FAILED)
        );
    }

    #[test]
    fn unicode_placeholders_are_blank() {
        let mut t = term(10, 3);
        t.advance("\x1b[38;5;42m\u{10EEEE}\u{305}\u{30D}x".as_bytes());
        let mut s = PaneSnapshot::default();
        s.update(&t, 0);
        let row = &s.rows[0].cells;
        assert_eq!(row[0].ch, ' ');
        assert!(row[0].tail.is_none());
        assert_eq!(row[1].ch, 'x');
    }

    #[test]
    fn unchanged_rows_are_not_copied_again() {
        let mut t = term(10, 3);
        t.advance(b"a\r\nb");
        let mut s = PaneSnapshot::default();
        s.update(&t, 0);
        let serials: Vec<u64> = s.rows.iter().map(|r| r.serial).collect();
        t.advance(b"c");
        assert!(s.update(&t, 0));
        assert_eq!(s.rows[0].serial, serials[0], "row 0 kept");
        assert_ne!(s.rows[1].serial, serials[1], "row 1 copied");
        assert_eq!(text(&s.rows[1]).trim_end(), "bc");
        assert!(!s.update(&t, 0), "nothing changed");
    }

    #[test]
    fn scrolled_rows_move_with_their_copy() {
        let mut t = term(10, 3);
        t.advance(b"1\r\n2\r\n3");
        let mut s = PaneSnapshot::default();
        s.update(&t, 0);
        let serial_of_2 = s.rows[1].serial;
        t.advance(b"\r\n4");
        s.update(&t, 0);
        assert_eq!(text(&s.rows[0]).trim_end(), "2");
        assert_eq!(s.rows[0].serial, serial_of_2);
        assert_eq!(text(&s.rows[2]).trim_end(), "4");
        t.scroll_display(Scroll::Delta(1));
        s.update(&t, 0);
        assert_eq!(text(&s.rows[0]).trim_end(), "1");
        assert_eq!(s.rows[1].serial, serial_of_2);
        assert_eq!(s.cursor.map(|c| c.row), None, "cursor scrolled out");
    }

    #[test]
    fn rows_whose_highlights_change_are_copied_again() {
        let mut t = term(10, 3);
        t.advance(b"a\r\nb\r\nc");
        let mut s = PaneSnapshot::default();
        let mut h = Highlights::default();
        h.refresh(&t);
        s.update_with(&t, 0, &h);
        let serials: Vec<u64> = s.rows.iter().map(|r| r.serial).collect();
        let p = meltty_term::Point::new(1, 0);
        t.select(meltty_term::SelectionType::Simple, p, p);
        h.refresh(&t);
        assert!(s.update_with(&t, 0, &h));
        assert_eq!(s.rows[0].serial, serials[0]);
        assert_ne!(s.rows[1].serial, serials[1], "selected row copied");
        assert_eq!(s.rows[2].serial, serials[2]);
        // No selection colour in the palette: the colours swap.
        let palette = Palette::default();
        assert_eq!(s.rows[1].cells[0].bg, Some(palette.foreground));
        assert!(!s.update_with(&t, 0, &h), "nothing changed");
        t.clear_selection();
        h.refresh(&t);
        assert!(s.update_with(&t, 0, &h));
        assert_eq!(s.rows[1].cells[0].bg, None);
    }

    #[test]
    fn new_instance_copies_everything() {
        let mut t = term(10, 2);
        t.advance(b"x");
        let mut s = PaneSnapshot::default();
        s.update(&t, 0);
        let serial = s.rows[0].serial;
        assert!(s.update(&t, 1));
        assert_ne!(s.rows[0].serial, serial);
    }

    #[test]
    fn wide_characters_and_tails() {
        let mut t = term(10, 2);
        t.advance("中e\u{301}".as_bytes());
        let mut s = PaneSnapshot::default();
        s.update(&t, 0);
        let cells = &s.rows[0].cells;
        assert_eq!(cells[0].width(), 2);
        assert!(cells[1].is_spacer());
        assert_eq!(cells[2].ch, 'e');
        assert_eq!(cells[2].tail(), "\u{301}");
        // The cursor after a wide character at the left edge of the next.
        t.advance(b"\x1b[1;2H");
        s.update(&t, 0);
        assert_eq!(s.cursor.map(|c| c.col), Some(0));
    }

    #[test]
    fn dim_hidden_and_underline_colour() {
        let mut t = term(10, 2);
        t.advance(b"\x1b[2ma\x1b[0;8mb\x1b[0;4;58;5;2mc");
        let mut s = PaneSnapshot::default();
        s.update(&t, 0);
        let p = Palette::default();
        let cells = &s.rows[0].cells;
        assert_eq!(cells[0].fg, p.foreground.mix(p.background, DIM_AMOUNT));
        assert_eq!(cells[1].fg, p.background);
        assert!(!cells[1].has_text());
        assert_eq!(cells[2].decoration, p.color(2));
        assert_eq!(cells[2].underline, UnderlineStyle::Single);
    }

    #[test]
    fn reverse_video_swaps_defaults() {
        let mut t = term(10, 2);
        t.advance(b"\x1b[?5hx");
        let mut s = PaneSnapshot::default();
        s.update(&t, 0);
        let p = Palette::default();
        assert_eq!(s.colors.background, p.foreground);
        assert_eq!(s.rows[0].cells[0].fg, p.background);
    }

    #[test]
    fn cursor_covers_multicell_characters() {
        let mut t = term(10, 4);
        // A 2×2 character in columns 1–2 of rows 1–2, cursor on its
        // bottom-right cell.
        t.advance(b"\r\nx\x1b]66;s=2;A\x07\x1b[3;3H");
        let mut s = PaneSnapshot::default();
        s.update(&t, 0);
        let c = s.cursor.expect("cursor");
        assert_eq!((c.col, c.row, c.cols, c.top, c.rows), (1, 2, 2, 1, 2));
        let m = s.rows[1].cells[1].multicell().expect("multicell");
        assert_eq!((m.scale, m.x, m.y), (2, 0, 0));
        // After the character: a normal cell.
        t.advance(b"\x1b[2;4H");
        s.update(&t, 0);
        let c = s.cursor.expect("cursor");
        assert_eq!((c.col, c.row, c.cols, c.top, c.rows), (3, 1, 1, 1, 1));
        // Only the visible rows of a character scrolled half out of view.
        t.advance(b"\x1b[4;1H\n\n\x1b[1;2H");
        s.update(&t, 0);
        let c = s.cursor.expect("cursor");
        assert_eq!((c.col, c.row, c.cols, c.top, c.rows), (1, 0, 2, 0, 1));
    }

    #[test]
    fn hidden_cursor() {
        let mut t = term(10, 2);
        t.advance(b"\x1b[?25l");
        let mut s = PaneSnapshot::default();
        s.update(&t, 0);
        assert_eq!(s.cursor, None);
    }
}
