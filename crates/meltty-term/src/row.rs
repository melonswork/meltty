//! Grid rows.

use std::ops::Range;

use bitflags::bitflags;

use crate::cell::{Cell, CellFlags};

bitflags! {
    /// Per-row state.
    ///
    /// Bits 8–15 are reserved for semantic prompt marks (OSC 133).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    pub struct RowFlags: u16 {
        /// The row was soft-wrapped: its text continues on the next row
        /// as one logical line. Reflow rejoins such rows.
        const WRAPPED = 1 << 0;
    }
}

/// One row of cells.
///
/// Rows always hold exactly as many cells as the grid has columns. Every
/// modification records the terminal's current generation, so a renderer
/// can skip rows whose `(line, generation)` it has already drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub(crate) cells: Vec<Cell>,
    pub(crate) flags: RowFlags,
    pub(crate) generation: u64,
}

impl Row {
    /// A row of `cols` default cells.
    pub fn new(cols: usize) -> Row {
        Row::filled(cols, &Cell::default())
    }

    /// A row of `cols` copies of `template`.
    pub fn filled(cols: usize, template: &Cell) -> Row {
        Row {
            cells: vec![template.clone(); cols],
            flags: RowFlags::empty(),
            generation: 0,
        }
    }

    /// The cells.
    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    /// Number of cells (the grid width).
    pub fn len(&self) -> usize {
        self.cells.len()
    }

    /// `true` for a zero-width row (never the case inside a grid).
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// Row flags.
    pub fn flags(&self) -> RowFlags {
        self.flags
    }

    /// `true` if the row is soft-wrapped onto the next one.
    pub fn is_wrapped(&self) -> bool {
        self.flags.contains(RowFlags::WRAPPED)
    }

    /// Generation of the last modification (see [`Row`]).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Index one past the last non-blank cell (0 for a blank row).
    pub fn content_len(&self) -> usize {
        self.cells
            .iter()
            .rposition(|c| !c.is_blank())
            .map_or(0, |i| i + 1)
    }

    /// `true` if every cell is blank.
    pub fn is_blank(&self) -> bool {
        self.content_len() == 0
    }

    /// The row's text with trailing blanks trimmed. Wide spacers are
    /// skipped; grapheme tails are included.
    pub fn text(&self) -> String {
        let mut s = String::with_capacity(self.cells.len());
        for cell in &self.cells[..self.content_len()] {
            cell.push_text(&mut s);
        }
        s
    }

    /// Mutable cells. Callers must keep the wide-character invariants: a
    /// `WIDE` cell is followed by a `WIDE_SPACER` and is never in the last
    /// column. The other editing methods keep them automatically.
    pub fn cells_mut(&mut self) -> &mut [Cell] {
        &mut self.cells
    }

    /// Reset to `cols` copies of `template` and clear the flags, reusing
    /// the allocation.
    pub fn reset(&mut self, cols: usize, template: &Cell) {
        if self.cells.len() == cols {
            self.cells.fill(template.clone());
        } else {
            self.cells.clear();
            self.cells.resize(cols, template.clone());
        }
        self.flags = RowFlags::empty();
    }

    /// Make column boundary `x` (between cells `x - 1` and `x`) clean: if
    /// a wide character straddles it, both halves become spaces.
    pub fn split_wide_at(&mut self, x: usize) {
        if x == 0 || x >= self.cells.len() {
            return;
        }
        if self.cells[x].flags.contains(CellFlags::WIDE_SPACER) {
            self.cells[x - 1].clear_text();
            self.cells[x].clear_text();
        }
    }

    /// Replace the cells in `range` with `template`, splitting wide
    /// characters cut by the range ends.
    pub fn erase(&mut self, range: Range<usize>, template: &Cell) {
        let end = range.end.min(self.cells.len());
        let start = range.start.min(end);
        if start == end {
            return;
        }
        self.split_wide_at(start);
        self.split_wide_at(end);
        self.cells[start..end].fill(template.clone());
    }

    /// Insert `n` copies of `template` at `x`, shifting cells up to `end`
    /// (exclusive) right; cells pushed past `end` are lost (ICH).
    pub fn insert_cells(&mut self, x: usize, n: usize, end: usize, template: &Cell) {
        let end = end.min(self.cells.len());
        if x >= end || n == 0 {
            return;
        }
        let n = n.min(end - x);
        self.split_wide_at(x);
        self.split_wide_at(end);
        self.cells[x..end].rotate_right(n);
        self.cells[x..x + n].fill(template.clone());
        // A wide character shifted against `end` lost its spacer.
        if self.cells[end - 1].flags.contains(CellFlags::WIDE) {
            self.cells[end - 1].clear_text();
        }
    }

    /// Delete `n` cells at `x`, shifting cells up to `end` (exclusive) left
    /// and filling the gap at `end` with `template` (DCH).
    pub fn delete_cells(&mut self, x: usize, n: usize, end: usize, template: &Cell) {
        let end = end.min(self.cells.len());
        if x >= end || n == 0 {
            return;
        }
        let n = n.min(end - x);
        self.split_wide_at(x);
        self.split_wide_at(x + n);
        self.split_wide_at(end);
        self.cells[x..end].rotate_left(n);
        self.cells[end - n..end].fill(template.clone());
    }

    /// Change the width to `cols`, truncating or padding with `template`.
    /// A wide character cut in half by truncation becomes a space.
    pub fn resize(&mut self, cols: usize, template: &Cell) {
        if cols < self.cells.len() {
            self.cells.truncate(cols);
            if let Some(last) = self.cells.last_mut()
                && last
                    .flags
                    .intersects(CellFlags::WIDE | CellFlags::LEADING_WIDE_SPACER)
            {
                last.clear_text();
            }
        } else {
            self.cells.resize(cols, template.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Color;

    fn row(s: &str) -> Row {
        // '<' marks a wide character, '>' its spacer.
        let mut r = Row::new(s.chars().count());
        for (cell, ch) in r.cells.iter_mut().zip(s.chars()) {
            match ch {
                '<' => {
                    cell.c = 'W';
                    cell.flags = CellFlags::WIDE;
                }
                '>' => cell.flags = CellFlags::WIDE_SPACER,
                c => cell.c = c,
            }
        }
        r
    }

    fn show(r: &Row) -> String {
        r.cells
            .iter()
            .map(|c| {
                if c.flags.contains(CellFlags::WIDE) {
                    '<'
                } else if c.flags.contains(CellFlags::WIDE_SPACER) {
                    '>'
                } else {
                    c.c
                }
            })
            .collect()
    }

    #[test]
    fn content_len_and_text() {
        assert_eq!(row("ab  ").content_len(), 2);
        assert_eq!(row("    ").content_len(), 0);
        assert!(row("    ").is_blank());
        assert_eq!(row("a<> ").text(), "aW");
    }

    #[test]
    fn split_wide_clears_both_halves() {
        let mut r = row("a<>b");
        r.split_wide_at(2);
        assert_eq!(show(&r), "a  b");
        let mut r = row("a<>b");
        r.split_wide_at(1);
        r.split_wide_at(3);
        assert_eq!(show(&r), "a<>b", "clean boundaries are untouched");
    }

    #[test]
    fn erase_splits_wide_at_edges() {
        let mut r = row("<><><>");
        r.erase(1..3, &Cell::default());
        assert_eq!(show(&r), "    <>");
        let mut r = row("ab<>cd");
        r.erase(0..2, &Cell::blank(Color::Indexed(1)));
        assert_eq!(show(&r), "  <>cd");
        assert_eq!(r.cells[0].bg, Color::Indexed(1));
    }

    #[test]
    fn insert_cells() {
        let mut r = row("abcdef");
        r.insert_cells(1, 2, 6, &Cell::default());
        assert_eq!(show(&r), "a  bcd");
        let mut r = row("abcdef");
        r.insert_cells(1, 2, 4, &Cell::default());
        assert_eq!(show(&r), "a  bef", "only up to the margin");
        let mut r = row("ab<>ef");
        r.insert_cells(0, 1, 4, &Cell::default());
        assert_eq!(show(&r), " ab ef", "wide pushed against margin is cleared");
        let mut r = row("a<>def");
        r.insert_cells(2, 1, 6, &Cell::default());
        assert_eq!(show(&r), "a   de", "inserting inside a wide char splits it");
        let mut r = row("abc");
        r.insert_cells(0, 99, 3, &Cell::default());
        assert_eq!(show(&r), "   ");
    }

    #[test]
    fn delete_cells() {
        let mut r = row("abcdef");
        r.delete_cells(1, 2, 6, &Cell::default());
        assert_eq!(show(&r), "adef  ");
        let mut r = row("abcdef");
        r.delete_cells(1, 1, 4, &Cell::default());
        assert_eq!(show(&r), "acd ef");
        let mut r = row("a<>d<>");
        r.delete_cells(0, 2, 6, &Cell::default());
        assert_eq!(show(&r), " d<>  ", "deleting half a wide char splits it");
        let mut r = row("abc");
        r.delete_cells(1, 99, 3, &Cell::default());
        assert_eq!(show(&r), "a  ");
    }

    #[test]
    fn resize_truncates_wide() {
        let mut r = row("ab<>");
        r.resize(3, &Cell::default());
        assert_eq!(show(&r), "ab ");
        r.resize(5, &Cell::default());
        assert_eq!(show(&r), "ab   ");
    }

    #[test]
    fn reset_reuses() {
        let mut r = row("abc");
        r.flags = RowFlags::WRAPPED;
        r.reset(3, &Cell::default());
        assert_eq!(show(&r), "   ");
        assert!(!r.is_wrapped());
        r.reset(5, &Cell::default());
        assert_eq!(r.len(), 5);
    }
}
