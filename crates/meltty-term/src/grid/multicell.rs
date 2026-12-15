//! Multicell characters (kitty text sizing, OSC 66) in the grid.
//!
//! A multicell character covers a block of cells, possibly over several
//! rows, every cell carrying the character's [`Multicell`] data with its
//! own position in the block. The rows of a character are found by
//! walking up and down from a cell while the rows continue the same
//! character (same text and metadata, consecutive `y`), never by trusting
//! `y` and `scale` alone: characters can be partially scrolled off the
//! screen or out of history.
//!
//! Removing ("nuking") a character turns every cell of it into a blank
//! that keeps its colours, in all of its rows, history included. The
//! terminal does that whenever an operation would otherwise tear a
//! character apart (overwriting, erasing, shifting, scrolling).

use std::ops::Range;

use super::Grid;
use crate::cell::{Cell, Multicell};

/// Where a multicell character is: see [`Grid::multicell_block`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MulticellBlock {
    /// Absolute line of the first row of the character still stored.
    pub top_line: u64,
    /// Row of the block (`0..data.rows()`) that `top_line` shows; above 0
    /// when the top of the character was dropped from history.
    pub first_row: usize,
    /// Number of the character's rows still stored, from `top_line` on.
    pub rows: usize,
    /// First column (the block may extend past the right edge after a
    /// resize without reflow).
    pub left: usize,
    /// The character's metadata, as stored in its top-left cell.
    pub data: Multicell,
}

impl MulticellBlock {
    /// One past the last column, clamped to `cols`.
    pub fn right(&self, cols: usize) -> usize {
        (self.left + self.data.cols()).min(cols)
    }

    /// `true` if the block covers the cell at `(line, col)`.
    pub fn contains(&self, line: u64, col: usize) -> bool {
        line >= self.top_line
            && line < self.top_line + self.rows as u64
            && col >= self.left
            && col < self.left + self.data.cols()
    }
}

/// Whether `cell` is row `y` of the same character as `reference`, in the
/// same column of the block.
fn continues(cell: &Cell, reference: &Cell, x: u8, y: usize) -> bool {
    reference.same_multicell_char(cell)
        && cell
            .multicell()
            .is_some_and(|m| m.x == x && usize::from(m.y) == y)
}

impl Grid {
    /// `true` once a multicell character has been written to this grid:
    /// operations skip all multicell bookkeeping until then.
    pub(crate) fn may_have_multicell(&self) -> bool {
        self.multicell
    }

    /// Note that a multicell character was written.
    pub(crate) fn set_has_multicell(&mut self) {
        self.multicell = true;
    }

    /// The multicell character with a cell at `(line, col)`, if any.
    pub fn multicell_block(&self, line: u64, col: usize) -> Option<MulticellBlock> {
        let index = usize::try_from(line.checked_sub(self.dropped)?).ok()?;
        let cell = self.lines.get(index)?.cells.get(col)?;
        let data = cell.multicell()?;
        let rows = self.block_rows(index, col);
        let first_row = usize::from(data.y) - (index - rows.start);
        Some(MulticellBlock {
            top_line: self.dropped + rows.start as u64,
            first_row,
            rows: rows.len(),
            left: col.saturating_sub(usize::from(data.x)),
            data: data.at(0, 0),
        })
    }

    /// The rows (indices into `lines`) of the multicell character with a
    /// cell at `(index, x)`; just `index` for other cells.
    fn block_rows(&self, index: usize, x: usize) -> Range<usize> {
        let Some(reference) = self.lines.get(index).and_then(|r| r.cells.get(x)) else {
            return index..index;
        };
        let Some(m) = reference.multicell() else {
            return index..index + 1;
        };
        let mut start = index;
        let mut y = usize::from(m.y);
        while y > 0
            && start > 0
            && self.lines[start - 1]
                .cells
                .get(x)
                .is_some_and(|c| continues(c, reference, m.x, y - 1))
        {
            start -= 1;
            y -= 1;
        }
        let mut end = index + 1;
        let mut y = usize::from(m.y) + 1;
        while y < m.rows()
            && end < self.lines.len()
            && self.lines[end]
                .cells
                .get(x)
                .is_some_and(|c| continues(c, reference, m.x, y))
        {
            end += 1;
            y += 1;
        }
        start..end
    }

    /// Remove the multicell character with a cell at `(index, x)` (an
    /// index into `lines`): all its cells become blanks that keep their
    /// colours, in every row of it.
    fn nuke_index(&mut self, index: usize, x: usize) {
        let Some(reference) = self.lines.get(index).and_then(|r| r.cells.get(x)) else {
            return;
        };
        let Some(m) = reference.multicell() else {
            return;
        };
        let reference = reference.clone();
        let rows = self.block_rows(index, x);
        let left = x.saturating_sub(usize::from(m.x));
        let right = (left + m.cols()).min(self.cols);
        let generation = self.generation;
        for r in rows {
            // The block row this line shows.
            let y = (usize::from(m.y) + r).wrapping_sub(index);
            let row = &mut self.lines[r];
            row.generation = generation;
            for (bx, cell) in row.cells[left..right].iter_mut().enumerate() {
                let bx = u8::try_from(bx).unwrap_or(u8::MAX);
                if continues(cell, &reference, bx, y) {
                    cell.clear_text();
                }
            }
        }
        // Whatever happens above, the cell asked about is gone.
        let cell = &mut self.lines[index].cells[x];
        if cell.multicell().is_some() {
            cell.clear_text();
        }
    }

    /// Remove the multicell character with a cell at screen `(x, y)`.
    pub(crate) fn nuke_multicell(&mut self, y: usize, x: usize) {
        if y < self.rows {
            self.nuke_index(self.history_len() + y, x);
        }
    }

    /// Remove every multicell character with a cell in columns `cols` of
    /// screen row `y` for which `which` returns `true`.
    pub(crate) fn nuke_multicell_in(
        &mut self,
        y: usize,
        cols: Range<usize>,
        which: impl Fn(&Multicell) -> bool,
    ) {
        if !self.multicell || y >= self.rows {
            return;
        }
        let index = self.history_len() + y;
        if !self.lines[index].multicell {
            return;
        }
        let end = cols.end.min(self.cols);
        for x in cols.start..end {
            if let Some(m) = self.lines[index].cells[x].multicell()
                && which(&m)
            {
                self.nuke_index(index, x);
            }
        }
    }

    /// `true` if a cell in columns `cols` of screen row `y` belongs to a
    /// multicell character matching `which`.
    pub(crate) fn has_multicell_in(
        &self,
        y: usize,
        cols: Range<usize>,
        which: impl Fn(&Multicell) -> bool,
    ) -> bool {
        if !self.multicell || y >= self.rows {
            return false;
        }
        let row = self.row(y);
        if !row.multicell {
            return false;
        }
        let end = cols.end.min(self.cols);
        row.cells[cols.start.min(end)..end]
            .iter()
            .any(|c| c.extra.is_some() && c.multicell().is_some_and(|m| which(&m)))
    }

    /// Add `c` (a combining character) to the text of the multicell
    /// character with a cell at screen `(x, y)`, in every cell of it.
    /// Returns `false` (and changes nothing) if the cell is not in the
    /// character's first row or the text is full
    /// ([`MAX_GRAPHEME_TAIL`](crate::MAX_GRAPHEME_TAIL)).
    pub(crate) fn append_to_multicell(&mut self, y: usize, x: usize, c: char) -> bool {
        if y >= self.rows || x >= self.cols {
            return false;
        }
        let index = self.history_len() + y;
        let reference = self.lines[index].cells[x].clone();
        let Some(m) = reference.multicell() else {
            return false;
        };
        if m.y > 0 || reference.grapheme_tail().len() + c.len_utf8() > crate::MAX_GRAPHEME_TAIL {
            return false;
        }
        let rows = self.block_rows(index, x);
        let left = x.saturating_sub(usize::from(m.x));
        let right = (left + m.cols()).min(self.cols);
        let (generation, time) = (self.generation, self.write_time);
        for (by, r) in rows.enumerate() {
            let row = &mut self.lines[r];
            row.generation = generation;
            row.time = time;
            for (bx, cell) in row.cells[left..right].iter_mut().enumerate() {
                let bx = u8::try_from(bx).unwrap_or(u8::MAX);
                if continues(cell, &reference, bx, by) {
                    cell.extra_mut().grapheme_tail.push(c);
                }
            }
        }
        true
    }

    /// After a resize without reflow: remove multicell characters cut by
    /// the right edge and, if the height changed (`bottom`), those
    /// extending below the last screen row, which now has other lines
    /// below it or lost the rows that were.
    pub(crate) fn nuke_cut_multicell(&mut self, bottom: bool) {
        if !self.multicell {
            return;
        }
        let cols = self.cols;
        for index in 0..self.lines.len() {
            if !self.lines[index].multicell {
                continue;
            }
            let last = &self.lines[index].cells[cols - 1];
            if last
                .multicell()
                .is_some_and(|m| usize::from(m.x) + 1 < m.cols())
            {
                self.nuke_index(index, cols - 1);
            }
        }
        if bottom {
            let last = self.rows - 1;
            self.nuke_multicell_in(last, 0..cols, |m| usize::from(m.y) + 1 < m.rows());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::cell::CellExtra;

    /// A `w`×`s` multicell character `c` written at screen `(x, y)`.
    fn put(grid: &mut Grid, x: usize, y: usize, c: char, scale: u8, width: u8) {
        for by in 0..usize::from(scale) {
            put_row(grid, x, y + by, c, scale, width, by);
        }
    }

    /// Row `by` of a multicell character written at screen `(x, y)`.
    fn put_row(grid: &mut Grid, x: usize, y: usize, c: char, scale: u8, width: u8, by: usize) {
        let m = Multicell {
            scale,
            width,
            ..Multicell::default()
        };
        grid.set_has_multicell();
        let row = grid.row_mut(y);
        row.multicell = true;
        for bx in 0..m.cols() {
            *row.cell_mut(x + bx) = Cell {
                c,
                extra: Some(Arc::new(CellExtra {
                    multicell: Some(m.at(bx, by)),
                    ..CellExtra::default()
                })),
                ..Cell::default()
            };
        }
    }

    fn show(grid: &Grid) -> Vec<String> {
        grid.screen()
            .map(|(_, r)| {
                r.cells()
                    .iter()
                    .map(|c| match c.multicell() {
                        Some(m) if m.is_origin() => c.c,
                        Some(_) => '+',
                        None => c.c,
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn nuking_removes_all_rows() {
        let mut g = Grid::new(6, 3, 10);
        put(&mut g, 1, 0, 'A', 2, 1);
        put(&mut g, 4, 1, 'B', 2, 1);
        assert_eq!(show(&g), [" A+   ", " ++ B+", "    ++"]);
        g.nuke_multicell(1, 2);
        assert_eq!(show(&g), ["      ", "    B+", "    ++"]);
    }

    #[test]
    fn block_extent() {
        let mut g = Grid::new(6, 3, 10);
        put(&mut g, 2, 1, 'A', 2, 1);
        let top = g.screen_top_line();
        let b = g.multicell_block(top + 2, 3).expect("block");
        assert_eq!(
            (b.top_line, b.first_row, b.rows, b.left),
            (top + 1, 0, 2, 2)
        );
        assert!(b.contains(top + 1, 2) && !b.contains(top, 2) && !b.contains(top + 1, 4));
        assert_eq!(g.multicell_block(top, 0), None);
    }

    #[test]
    fn rows_of_other_characters_are_not_followed() {
        let mut g = Grid::new(4, 4, 0);
        put(&mut g, 0, 0, 'A', 2, 1);
        // Another character's second row right below the first one.
        put(&mut g, 0, 2, 'B', 2, 1);
        g.nuke_multicell(1, 0);
        assert_eq!(show(&g), ["    ", "    ", "B+  ", "++  "]);
    }

    /// Only rows that held a character are looked at: once it is gone
    /// with its rows, text and scrolling cost what they cost before.
    #[test]
    fn rows_forget_characters_when_recycled() {
        let mut g = Grid::new(4, 2, 1);
        put(&mut g, 0, 0, 'A', 1, 1);
        assert!(g.row(0).multicell && !g.row(1).multicell);
        assert!(g.has_multicell_in(0, 0..4, |_| true));
        for _ in 0..3 {
            g.scroll_up(0, 1, 1, &Cell::default(), true);
        }
        assert!(g.may_have_multicell());
        assert!(g.lines.iter().all(|r| !r.multicell));
    }

    #[test]
    fn cut_characters_are_removed() {
        let mut g = Grid::new(5, 3, 0);
        put(&mut g, 3, 0, 'A', 2, 1);
        put_row(&mut g, 0, 2, 'B', 2, 1, 0);
        g.nuke_cut_multicell(false);
        assert_eq!(show(&g)[2], "B+   ", "cut off at the bottom: kept");
        g.nuke_cut_multicell(true);
        assert_eq!(show(&g)[2], "     ", "extends below the screen");
        g.row_mut(0).resize(4, &Cell::default());
        g.row_mut(1).resize(4, &Cell::default());
        g.row_mut(2).resize(4, &Cell::default());
        g.cols = 4;
        g.nuke_cut_multicell(false);
        assert_eq!(show(&g), ["    ", "    ", "    "]);
    }
}
