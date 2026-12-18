//! A copy of the visible screen for the painter.
//!
//! The painter holds the terminal lock only long enough to call
//! [`RenderSnapshot::update`], then builds its draw list from the snapshot
//! without the lock. The snapshot is reused from frame to frame: rows
//! whose content has not changed since the previous update are not copied
//! again, and are reported as undamaged so the painter can reuse what it
//! built for them.
//!
//! ```
//! use meltty_term::{RenderSnapshot, Terminal};
//!
//! let mut term = Terminal::default();
//! let mut snapshot = RenderSnapshot::new();
//! term.advance(b"hello");
//! snapshot.update(&term);
//! assert!(snapshot.is_fully_damaged(), "the first update copies everything");
//!
//! term.advance(b"\r\nworld");
//! snapshot.update(&term);
//! let damaged: Vec<usize> = snapshot.damaged_rows().collect();
//! assert_eq!(damaged, [1]);
//! let row = &snapshot.rows()[1];
//! let colors = snapshot.cell_colors(row.cell(0));
//! assert_eq!(colors.fg, snapshot.palette().foreground);
//! ```

use std::ops::Range;

use crate::cell::{Cell, CellFlags, CellRef};
use crate::color::{CellColors, Palette, Rgb};
use crate::cursor::CursorStyle;
use crate::modes::TermModes;
use crate::row::{Row, RowFlags};
use crate::term::Terminal;

/// One visible row of a [`RenderSnapshot`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RenderRow {
    line: u64,
    flags: RowFlags,
    generation: u64,
    time: u32,
    /// The row's cells (and their extra data).
    cells: Row,
    selection: Option<Range<usize>>,
    damaged: bool,
}

impl RenderRow {
    /// Absolute line index (see [`Grid`](crate::Grid)), for anchoring
    /// selections, search hits, images and marks.
    pub fn line(&self) -> u64 {
        self.line
    }

    /// Row flags (soft wrap, prompt marks).
    pub fn flags(&self) -> RowFlags {
        self.flags
    }

    /// `true` if the row's text continues on the next row.
    pub fn is_wrapped(&self) -> bool {
        self.flags.contains(RowFlags::WRAPPED)
    }

    /// The generation of the row's last change
    /// ([`Row::generation`](crate::Row::generation)).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// When text was last written into the row
    /// ([`Row::time`](crate::Row::time)); 0 if never.
    pub fn time(&self) -> u32 {
        self.time
    }

    /// The cells, one per column, without their extra data (see
    /// [`cell`](RenderRow::cell)).
    pub fn cells(&self) -> &[Cell] {
        self.cells.cells()
    }

    /// Cell `x` with its extra data. Panics if `x` is out of range.
    pub fn cell(&self, x: usize) -> CellRef<'_> {
        self.cells.cell(x)
    }

    /// The cells with their extra data.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = CellRef<'_>> + ExactSizeIterator {
        self.cells.iter()
    }

    /// The selected columns of this row, if any (draw them with the
    /// palette's selection colours).
    pub fn selection(&self) -> Option<Range<usize>> {
        self.selection.clone()
    }

    /// `true` if the row changed (or moved, or its selection changed)
    /// since the previous [`update`](RenderSnapshot::update), so its
    /// drawing must be rebuilt.
    pub fn is_damaged(&self) -> bool {
        self.damaged
    }
}

/// The cursor as the painter draws it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct RenderCursor {
    /// Column.
    pub col: usize,
    /// Row in the viewport; meaningful only when `in_viewport`.
    pub row: usize,
    /// The cursor's line is visible (the viewport is not scrolled away
    /// from it).
    pub in_viewport: bool,
    /// The cursor should be drawn: DECTCEM is set and it is in the
    /// viewport. Blinking is up to the painter.
    pub visible: bool,
    /// Shape and blinking.
    pub style: CursorStyle,
    /// The cursor is on a double-width character: draw it two cells wide.
    pub wide: bool,
}

/// Cursor and cursor-text colours (see [`RenderSnapshot::cursor_colors`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CursorColors {
    /// The cursor's colour.
    pub cursor: Rgb,
    /// The colour of the text under a block cursor.
    pub text: Rgb,
}

/// Damage marker of the last update: which epoch and which screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Epoch {
    damage_epoch: u64,
    alt_screen: bool,
}

/// A reusable copy of what the painter needs to draw a terminal: the
/// visible rows, cursor, palette and modes, plus damage information.
#[derive(Debug, Clone)]
pub struct RenderSnapshot {
    rows: Vec<RenderRow>,
    cols: usize,
    display_offset: usize,
    history_len: usize,
    cursor: RenderCursor,
    cursor_damaged: bool,
    palette: Palette,
    modes: TermModes,
    generation: u64,
    epoch: Option<Epoch>,
    full_damage: bool,
}

impl Default for RenderSnapshot {
    fn default() -> RenderSnapshot {
        RenderSnapshot::new()
    }
}

impl RenderSnapshot {
    /// An empty snapshot; the first [`update`](RenderSnapshot::update)
    /// fills it completely.
    pub fn new() -> RenderSnapshot {
        RenderSnapshot {
            rows: Vec::new(),
            cols: 0,
            display_offset: 0,
            history_len: 0,
            cursor: RenderCursor::default(),
            cursor_damaged: true,
            palette: Palette::default(),
            modes: TermModes::empty(),
            generation: 0,
            epoch: None,
            full_damage: true,
        }
    }

    /// Copy the visible state of `term` (call with the terminal locked).
    ///
    /// Only rows that changed since the previous update are copied; the
    /// others keep their cells and are marked undamaged. Everything is
    /// copied and damaged after a resize, a screen switch, a palette or
    /// reverse video change and a reset (see
    /// [`Terminal::damage_epoch`]).
    pub fn update(&mut self, term: &Terminal) {
        let grid = term.grid();
        let epoch = Epoch {
            damage_epoch: term.damage_epoch(),
            alt_screen: term.is_alt_screen(),
        };
        let full =
            self.epoch != Some(epoch) || self.cols != grid.cols() || self.rows.len() != grid.rows();
        self.epoch = Some(epoch);
        self.full_damage = full;
        self.cols = grid.cols();
        self.display_offset = grid.display_offset();
        self.history_len = grid.history_len();
        self.generation = term.generation();
        self.modes = term.modes();
        self.palette.clone_from(term.palette());

        let selection = term.selection_range();
        self.rows.resize_with(grid.rows(), RenderRow::default);
        for ((line, row), out) in grid.viewport().zip(&mut self.rows) {
            let changed = full || out.line != line || out.generation != row.generation();
            if changed {
                out.line = line;
                out.flags = row.flags();
                out.generation = row.generation();
                out.time = row.time();
                out.cells.clone_from(row);
            }
            let selected = selection.and_then(|s| s.columns(line, self.cols));
            out.damaged = changed || out.selection != selected;
            out.selection = selected;
        }

        let state = term.cursor();
        let row = state.row + self.display_offset;
        let in_viewport = row < self.rows.len();
        let wide = in_viewport
            && self.rows[row]
                .cells()
                .get(state.col)
                .is_some_and(|c| c.flags.contains(CellFlags::WIDE));
        let cursor = RenderCursor {
            col: state.col,
            row,
            in_viewport,
            visible: in_viewport && state.visible,
            style: state.style,
            wide,
        };
        self.cursor_damaged = full || cursor != self.cursor;
        self.cursor = cursor;
    }

    /// The visible rows, top to bottom.
    pub fn rows(&self) -> &[RenderRow] {
        &self.rows
    }

    /// Number of columns.
    pub fn cols(&self) -> usize {
        self.cols
    }

    /// Lines the viewport is scrolled up into history (0 = live screen).
    pub fn display_offset(&self) -> usize {
        self.display_offset
    }

    /// Lines of history above the screen (for a scrollbar).
    pub fn history_len(&self) -> usize {
        self.history_len
    }

    /// The cursor.
    pub fn cursor(&self) -> &RenderCursor {
        &self.cursor
    }

    /// The terminal's palette at the last update.
    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    /// The terminal's modes at the last update.
    pub fn modes(&self) -> TermModes {
        self.modes
    }

    /// The terminal's generation at the last update
    /// ([`Terminal::generation`]).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// `true` if the last update invalidated everything (first update,
    /// resize, screen switch, palette change, reset): redraw all rows.
    pub fn is_fully_damaged(&self) -> bool {
        self.full_damage
    }

    /// Indices of the rows that changed in the last update.
    pub fn damaged_rows(&self) -> impl Iterator<Item = usize> + '_ {
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.damaged)
            .map(|(i, _)| i)
    }

    /// `true` if the cursor moved or changed appearance in the last
    /// update.
    pub fn is_cursor_damaged(&self) -> bool {
        self.cursor_damaged
    }

    /// `true` if anything visible changed in the last update.
    pub fn is_damaged(&self) -> bool {
        self.full_damage || self.cursor_damaged || self.rows.iter().any(|r| r.damaged)
    }

    /// The colours `cell` is drawn with (see [`Palette::cell_colors`]).
    pub fn cell_colors(&self, cell: CellRef<'_>) -> CellColors {
        self.palette.cell_colors(cell, self.reverse_video())
    }

    /// The colour to clear the background with: the default background,
    /// or the default foreground in reverse video mode.
    pub fn background(&self) -> Rgb {
        self.palette.defaults(self.reverse_video()).1
    }

    /// Cursor colours: the configured cursor colour, else the text colour
    /// of the cell under the cursor; the text under a block cursor uses
    /// the configured cursor text colour, else the cell's background.
    pub fn cursor_colors(&self) -> CursorColors {
        let cell = self
            .cursor
            .in_viewport
            .then(|| self.rows[self.cursor.row].cells.get(self.cursor.col))
            .flatten();
        let under = match cell {
            Some(cell) => {
                let c = self.cell_colors(cell);
                (c.fg, c.bg)
            }
            None => self.palette.defaults(self.reverse_video()),
        };
        CursorColors {
            cursor: self.palette.cursor.unwrap_or(under.0),
            text: self.palette.cursor_text.unwrap_or(under.1),
        }
    }

    fn reverse_video(&self) -> bool {
        self.modes.contains(TermModes::REVERSE_VIDEO)
    }
}
