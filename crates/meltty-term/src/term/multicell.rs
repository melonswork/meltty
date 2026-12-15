//! Keeping multicell characters (kitty text sizing, OSC 66) whole.
//!
//! The rules come from the protocol
//! (<https://sw.kovidgoyal.net/kitty/text-sizing-protocol/#wrapping-and-overwriting-behavior>
//! and the section on interaction with other terminal controls) and
//! from kitty, the reference implementation:
//!
//! - Text written over the first row of a character removes the whole
//!   character (all its rows). Text that would land on a lower row of a
//!   character is moved past it instead (`make_room`), wrapping if
//!   needed, whatever DECAWM says.
//! - Erasing any cell of a character erases the character.
//! - Inserting and deleting characters (ICH, DCH, insert mode) remove
//!   the multi-row characters right of the cursor and the characters
//!   split by the shift.
//! - Scrolling (and IL, DL) keeps characters that are only cut by the
//!   edge of the screen (partially scrolled off the bottom, or continued
//!   in the scrollback) and removes those that would be torn: rows of
//!   one character ending up next to unrelated lines.
//!
//! All hooks cost one flag check until a multicell character has been
//! written to the active screen, and one more per row after that: only
//! rows that held a multicell character (and were not reset since) are
//! scanned.

use std::ops::Range;

use super::{Terminal, grid_mut};
use crate::cell::{CellFlags, Multicell};
use crate::modes::TermModes;

/// Any multicell character.
fn any(_: &Multicell) -> bool {
    true
}

/// Characters of more than one row.
fn multi_row(m: &Multicell) -> bool {
    m.rows() > 1
}

/// Cells of a character's rows after the first.
fn lower_row(m: &Multicell) -> bool {
    m.y > 0
}

/// Cells of rows with more rows of the character below.
fn extends_below(m: &Multicell) -> bool {
    usize::from(m.y) + 1 < m.rows()
}

impl Terminal {
    /// `true` once the active screen may hold multicell characters.
    #[inline]
    pub(crate) fn multicell_active(&self) -> bool {
        self.grid().may_have_multicell()
    }

    /// `true` if columns `cols` of screen row `y` hold any part of a
    /// multicell character.
    #[inline]
    pub(crate) fn span_has_multicell(&self, y: usize, cols: Range<usize>) -> bool {
        self.grid().has_multicell_in(y, cols, any)
    }

    /// One past the last column a character `width` cells wide can use
    /// on the cursor row: the right margin when the cursor is inside the
    /// margins and the character fits between them, else the screen edge.
    fn room_limit(&self, width: usize) -> usize {
        let limit = self.right_limit();
        let first = if self.cursor.x >= self.margin_left && limit == self.margin_right + 1 {
            self.margin_left
        } else {
            0
        };
        if limit - first >= width {
            limit
        } else {
            self.cols()
        }
    }

    /// `true` if a line feed at the cursor goes to another line (it
    /// scrolls at the bottom margin, else moves down unless on the last
    /// row).
    fn linefeed_moves_to_new_line(&self) -> bool {
        self.cursor.y == self.scroll_bottom || self.cursor.y + 1 < self.rows()
    }

    /// Move the cursor to the first place at or after it where `width`
    /// cells are free of the lower rows of multi-row characters, wrapping
    /// to the next line when the rest of the line has no such place
    /// (with DECAWM, or always when the line ends in lower rows), and
    /// remove the characters in those cells. Afterwards the cursor is not
    /// in the pending wrap state and `width` cells fit right of it.
    /// `width` must not exceed the number of columns.
    pub(crate) fn make_room(&mut self, width: usize) {
        let autowrap = self.modes.contains(TermModes::AUTOWRAP);
        if self.cursor.pending_wrap {
            if autowrap {
                self.wrap_line();
            } else {
                self.cursor.pending_wrap = false;
            }
        }
        // Every wrap moves to another line, the screen has a bounded
        // number of lines blocked by lower rows: this ends.
        let mut wraps_left = self.rows() + 1;
        loop {
            let limit = self.room_limit(width);
            let y = self.cursor.y;
            let start = self.cursor.x;
            while self.cursor.x + width <= limit {
                let span = self.cursor.x..self.cursor.x + width;
                if !self.grid().has_multicell_in(y, span.clone(), lower_row) {
                    grid_mut!(self).nuke_multicell_in(y, span, any);
                    return;
                }
                self.cursor.x += 1;
            }
            let blocked =
                self.grid()
                    .has_multicell_in(y, limit.saturating_sub(width)..limit, lower_row);
            if wraps_left > 0 && (autowrap || blocked) && self.linefeed_moves_to_new_line() {
                wraps_left -= 1;
                self.mark_skipped_cells(start, limit);
                self.wrap_line();
                continue;
            }
            self.cursor.x = limit.saturating_sub(width);
            let x = self.cursor.x;
            grid_mut!(self).nuke_multicell_in(y, x..x + width, any);
            return;
        }
    }

    /// Before wrapping because a character did not fit in columns
    /// `start..limit` of the cursor row: if they are all blank and reach
    /// the right edge, mark them as not part of the text (like the blank
    /// left by a wide character that wrapped), so copying and reflow skip
    /// them.
    fn mark_skipped_cells(&mut self, start: usize, limit: usize) {
        if limit != self.cols() || start >= limit {
            return;
        }
        let y = self.cursor.y;
        let row = grid_mut!(self).row_mut(y);
        if row.cells()[start..limit].iter().all(|c| c.is_blank()) {
            for cell in row.cells_mut_range(start..limit) {
                cell.flags.insert(CellFlags::LEADING_WIDE_SPACER);
            }
        }
    }

    /// Before writing text `width` cells wide at the cursor (not in the
    /// pending wrap state): text over a lower row of a character is moved
    /// past it, text over a first row removes the character.
    pub(crate) fn clear_multicell_for_text(&mut self, width: usize) {
        let (x, y) = (self.cursor.x, self.cursor.y);
        let end = (x + width).min(self.cols());
        if !self.span_has_multicell(y, x..end) {
            return;
        }
        if self.grid().has_multicell_in(y, x..end, lower_row) {
            self.make_room(width);
        } else {
            grid_mut!(self).nuke_multicell_in(y, x..end, any);
        }
    }

    /// Add combining character `c` to the multicell character in column
    /// `x` of the cursor row. Returns `false` if the cell is not part of
    /// a multicell character; such a character in a lower row of one
    /// drops `c`.
    pub(crate) fn append_to_multicell(&mut self, x: usize, c: char) -> bool {
        let y = self.cursor.y;
        let is_multicell = self
            .grid()
            .row(y)
            .cells()
            .get(x)
            .is_some_and(|cell| cell.multicell().is_some());
        if is_multicell {
            grid_mut!(self).append_to_multicell(y, x, c);
        }
        is_multicell
    }

    /// Before shifting the cells of `region` in screen row `y` (ICH,
    /// DCH, insert mode): remove the multi-row characters in the region
    /// (their rows would no longer line up) and the characters split at
    /// the column boundaries `cuts` (a boundary `c` lies between columns
    /// `c - 1` and `c`).
    pub(crate) fn multicell_before_shift(
        &mut self,
        y: usize,
        region: Range<usize>,
        cuts: &[usize],
    ) {
        if !self.multicell_active() {
            return;
        }
        let cols = self.cols();
        let grid = grid_mut!(self);
        grid.nuke_multicell_in(y, region, multi_row);
        for &cut in cuts {
            if cut > 0 && cut < cols {
                grid.nuke_multicell_in(y, cut..cut + 1, |m| m.x > 0);
            }
        }
    }

    /// Before erasing columns `cols` of screen row `y`: remove the
    /// characters intersecting them.
    pub(crate) fn multicell_before_erase(&mut self, y: usize, cols: Range<usize>) {
        if self.multicell_active() {
            grid_mut!(self).nuke_multicell_in(y, cols, any);
        }
    }

    /// Before clearing screen rows `rows` entirely: remove the characters
    /// that also have rows outside them (the ones inside go anyway).
    pub(crate) fn multicell_before_clear_rows(&mut self, rows: Range<usize>) {
        if !self.multicell_active() || rows.is_empty() {
            return;
        }
        let cols = self.cols();
        let grid = grid_mut!(self);
        grid.nuke_multicell_in(rows.start, 0..cols, multi_row);
        grid.nuke_multicell_in(rows.end - 1, 0..cols, multi_row);
    }

    /// Before ED `mode` with the cursor at `(x, y)`.
    pub(crate) fn multicell_before_erase_display(&mut self, mode: u16) {
        if !self.multicell_active() {
            return;
        }
        let (x, y) = (self.cursor.x, self.cursor.y);
        let (cols, rows) = (self.cols(), self.rows());
        match mode {
            0 => {
                self.multicell_before_erase(y, x..cols);
                self.multicell_before_clear_rows(y + 1..rows);
            }
            1 => {
                self.multicell_before_clear_rows(0..y);
                self.multicell_before_erase(y, 0..x + 1);
            }
            // The primary screen's content goes into the scrollback first,
            // whole.
            2 if !self.alt_active => {
                grid_mut!(self).nuke_multicell_in(rows - 1, 0..cols, extends_below);
            }
            // ED 3 goes through `clear_scrollback_from_app`, which calls
            // `multicell_before_clear_history`.
            _ => {}
        }
    }

    /// Before dropping the scrollback: remove the characters that
    /// continue from the top screen row into it.
    pub(crate) fn multicell_before_clear_history(&mut self) {
        if self.primary.may_have_multicell() {
            let cols = self.cols();
            self.primary.nuke_multicell_in(0, 0..cols, lower_row);
        }
    }

    /// Before scrolling screen rows `top..=bottom` up by `n` (full
    /// width). `top_is_edge`: the lines leaving the top go into the
    /// scrollback (or, on the alternate screen, off its edge), where they
    /// stay next to the rest of their characters.
    pub(crate) fn multicell_before_scroll_up(
        &mut self,
        top: usize,
        bottom: usize,
        n: usize,
        top_is_edge: bool,
    ) {
        if !self.multicell_active() || top > bottom {
            return;
        }
        let n = n.min(bottom + 1 - top);
        let cols = self.cols();
        let grid = grid_mut!(self);
        if !top_is_edge {
            // Characters crossing into the removed lines are torn.
            grid.nuke_multicell_in(top, 0..cols, multi_row);
            if top + n <= bottom {
                grid.nuke_multicell_in(top + n, 0..cols, lower_row);
            }
        }
        // New lines come in at the bottom, below characters extending
        // past it.
        grid.nuke_multicell_in(bottom, 0..cols, extends_below);
    }

    /// Before scrolling screen rows `top..=bottom` down by `n` (full
    /// width).
    pub(crate) fn multicell_before_scroll_down(&mut self, top: usize, bottom: usize, n: usize) {
        if !self.multicell_active() || top > bottom {
            return;
        }
        let n = n.min(bottom + 1 - top);
        let cols = self.cols();
        let rows = self.rows();
        let grid = grid_mut!(self);
        // Lines leaving the bottom of the screen cut characters off, which
        // are drawn partially; above it they tear them.
        if bottom + 1 < rows {
            grid.nuke_multicell_in(bottom, 0..cols, multi_row);
            grid.nuke_multicell_in(bottom + 1 - n, 0..cols, multi_row);
        }
        // New lines come in at the top, below characters extending above
        // it (from the scrollback, too).
        grid.nuke_multicell_in(top, 0..cols, lower_row);
    }

    /// Before scrolling the rectangle `top..=bottom` × `cols` (left/right
    /// margins set): remove every character intersecting it.
    pub(crate) fn multicell_before_scroll_rect(
        &mut self,
        top: usize,
        bottom: usize,
        cols: Range<usize>,
    ) {
        if !self.multicell_active() {
            return;
        }
        let grid = grid_mut!(self);
        for y in top..=bottom.min(grid.rows() - 1) {
            grid.nuke_multicell_in(y, cols.clone(), any);
        }
    }
}
