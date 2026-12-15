//! Grid rows.

use std::ops::Range;

use bitflags::bitflags;

use crate::cell::{Cell, CellFlags};

bitflags! {
    /// Per-row state.
    ///
    /// Bits 8–15 are semantic marks (OSC 133 prompts, OSC 1337 marks).
    /// Reflow keeps them on the row where the marked text starts.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    pub struct RowFlags: u16 {
        /// The row was soft-wrapped: its text continues on the next row
        /// as one logical line. Reflow rejoins such rows.
        const WRAPPED = 1 << 0;
        /// A shell prompt starts on this row (OSC 133 `A`, `P`, `N`).
        const PROMPT = 1 << 8;
        /// A continuation or secondary prompt starts on this row (OSC 133
        /// `A` with `k=c` or `k=s`).
        const PROMPT_CONTINUATION = 1 << 9;
        /// The command line starts on this row (OSC 133 `B`).
        const INPUT = 1 << 10;
        /// Command output starts on this row (OSC 133 `C`).
        const OUTPUT = 1 << 11;
        /// A navigation mark set by the application (OSC 1337 `SetMark`).
        const MARK = 1 << 12;
        /// The command whose prompt starts on this row failed: OSC 133 `D`
        /// reported a non-zero exit status.
        const FAILED = 1 << 13;
    }
}

/// One row of cells.
///
/// Rows always hold exactly as many cells as the grid has columns. Every
/// modification records the terminal's current generation, so a renderer
/// can skip rows whose `(line, generation)` it has already drawn.
#[derive(Debug, Clone)]
pub struct Row {
    pub(crate) cells: Vec<Cell>,
    pub(crate) flags: RowFlags,
    pub(crate) generation: u64,
    /// Occupancy bound: every cell from this index on is
    /// `Cell::default()`. Lets resetting a row (the hot path of scrolling)
    /// and finding its content skip the untouched tail. Writers raise it;
    /// it may overestimate.
    pub(crate) occ: usize,
    /// The row may hold cells of multicell characters (kitty text
    /// sizing): set by whatever puts them there, cleared by
    /// [`reset`](Row::reset). The multicell bookkeeping skips rows
    /// without it.
    pub(crate) multicell: bool,
    /// When text was last written into the row, in seconds since the
    /// Unix epoch; 0 if never (see [`time`](Row::time)).
    pub(crate) time: u32,
}

impl PartialEq for Row {
    fn eq(&self, other: &Row) -> bool {
        self.cells == other.cells
            && self.flags == other.flags
            && self.generation == other.generation
    }
}

impl Eq for Row {}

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
            occ: if template.is_default() { 0 } else { cols },
            multicell: template.multicell().is_some(),
            time: 0,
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

    /// When text was last written into the row (printed, not erased or
    /// moved), in seconds since the Unix epoch; 0 if it never was since
    /// it was cleared. Reflow gives the rows of a logical line the newest
    /// time of the rows it joined.
    pub fn time(&self) -> u32 {
        self.time
    }

    /// Index one past the last non-blank cell (0 for a blank row).
    pub fn content_len(&self) -> usize {
        self.debug_check_occupancy();
        self.cells[..self.occ.min(self.cells.len())]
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
        self.occ = self.cells.len();
        &mut self.cells
    }

    /// Mutable cells `range` (see [`cells_mut`](Row::cells_mut)), only
    /// marking that range as possibly occupied.
    #[inline]
    pub(crate) fn cells_mut_range(&mut self, range: Range<usize>) -> &mut [Cell] {
        self.occ = self.occ.max(range.end);
        &mut self.cells[range]
    }

    /// Mutable cell `x` (see [`cells_mut_range`](Row::cells_mut_range)).
    #[inline]
    pub(crate) fn cell_mut(&mut self, x: usize) -> &mut Cell {
        self.occ = self.occ.max(x + 1);
        &mut self.cells[x]
    }

    /// Reset to `cols` copies of `template` and clear the flags, reusing
    /// the allocation. Resetting to default cells only touches the
    /// occupied part of the row.
    pub fn reset(&mut self, cols: usize, template: &Cell) {
        self.debug_check_occupancy();
        let default = template.is_default();
        if self.cells.len() == cols {
            let end = if default { self.occ.min(cols) } else { cols };
            fill(&mut self.cells[..end], template);
        } else {
            self.cells.clear();
            if roomy(self.cells.capacity(), cols) {
                // A recycled wider row: give the memory back.
                self.cells = Vec::with_capacity(cols);
            }
            self.cells.reserve_exact(cols);
            self.cells.resize(cols, template.clone());
        }
        self.occ = if default { 0 } else { cols };
        self.flags = RowFlags::empty();
        self.multicell = template.multicell().is_some();
        self.time = 0;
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
        if template.is_default() {
            // Nothing to do past the occupied part.
            let occ_end = end.min(self.occ);
            if start < occ_end {
                fill(&mut self.cells[start..occ_end], template);
            }
        } else {
            fill(&mut self.cells[start..end], template);
            self.occ = self.occ.max(end);
        }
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
        if self.occ > x {
            // Occupied cells move right, up to `end`.
            self.occ = self.occ.max((self.occ + n).min(end));
        }
        if !template.is_default() {
            self.occ = self.occ.max(x + n);
        }
        self.cells[x..end].rotate_right(n);
        fill(&mut self.cells[x..x + n], template);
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
        fill(&mut self.cells[end - n..end], template);
        if !template.is_default() {
            self.occ = self.occ.max(end);
        }
    }

    /// Debug builds check that nothing past the occupancy bound was
    /// written.
    #[inline]
    fn debug_check_occupancy(&self) {
        debug_assert!(
            self.cells
                .get(self.occ..)
                .is_none_or(|tail| tail.iter().all(Cell::is_default)),
            "row cells written past the occupancy bound"
        );
    }

    /// Change the width to `cols`, truncating or padding with `template`.
    /// A wide character cut in half by truncation becomes a space.
    ///
    /// The allocation fits the new width: growing reserves exactly the
    /// cells needed (reflow sends every history row through here, and
    /// `Vec`'s doubling would double the scrollback's memory for one
    /// more column), and shrinking well below the capacity gives the
    /// memory back.
    pub fn resize(&mut self, cols: usize, template: &Cell) {
        if cols < self.cells.len() {
            self.cells.truncate(cols);
            if roomy(self.cells.capacity(), cols) {
                self.cells.shrink_to_fit();
            }
            self.occ = self.occ.min(cols);
            if let Some(last) = self.cells.last_mut()
                && last
                    .flags
                    .intersects(CellFlags::WIDE | CellFlags::LEADING_WIDE_SPACER)
            {
                last.clear_text();
            }
        } else {
            self.cells.reserve_exact(cols - self.cells.len());
            self.cells.resize(cols, template.clone());
            if !template.is_default() {
                self.occ = cols;
            }
        }
    }
}

/// Whether a row of `cols` cells with `capacity` keeps too much spare
/// room: more than a quarter of its width. Narrowing a little keeps the
/// allocation (a window being dragged narrower does not reallocate every
/// row on every step); narrowing a lot gives the memory back.
fn roomy(capacity: usize, cols: usize) -> bool {
    capacity.saturating_sub(cols) > cols / 4
}

/// Set every cell of `cells` to `template`. Without extra data (the
/// usual erase template) the cells are written field by field, without
/// reference counting.
#[inline]
fn fill(cells: &mut [Cell], template: &Cell) {
    if template.extra.is_none() {
        let (c, fg, bg, flags, underline) = (
            template.c,
            template.fg,
            template.bg,
            template.flags,
            template.underline,
        );
        for cell in cells {
            *cell = Cell {
                c,
                fg,
                bg,
                flags,
                underline,
                extra: None,
            };
        }
    } else {
        for cell in cells {
            cell.clone_from(template);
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
        for (cell, ch) in r.cells_mut().iter_mut().zip(s.chars()) {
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

    /// Every operation keeps the cells past the occupancy bound default.
    #[test]
    fn occupancy_bound_holds() {
        let check = |r: &Row| {
            assert!(r.cells[r.occ.min(r.len())..].iter().all(Cell::is_default));
        };
        let red = Cell::blank(Color::Indexed(1));
        let x = Cell {
            c: 'x',
            ..Cell::default()
        };
        let mut r = Row::new(10);
        assert_eq!(r.occ, 0);
        r.cells_mut_range(2..4).fill(x.clone());
        check(&r);
        assert_eq!(r.content_len(), 4);
        r.insert_cells(1, 5, 10, &Cell::default());
        check(&r);
        assert_eq!(r.text(), "       xx");
        r.delete_cells(0, 3, 10, &red);
        check(&r);
        r.reset(10, &Cell::default());
        check(&r);
        assert_eq!(r.occ, 0);
        r.erase(6..8, &red);
        check(&r);
        r.resize(12, &red);
        check(&r);
        r.resize(4, &Cell::default());
        check(&r);
        r.reset(6, &red);
        check(&r);
        *r.cell_mut(5) = x;
        check(&r);
        assert_eq!(Row::filled(3, &red).occ, 3);
        assert_eq!(Row::new(3).occ, 0);
    }

    /// Widening by one column must not double the row's memory (`Vec`
    /// growth), and narrowing a lot gives memory back.
    #[test]
    fn resize_and_reset_keep_the_allocation_tight() {
        let blank = Cell::default();
        let mut r = Row::new(100);
        r.resize(101, &blank);
        assert!(r.cells.capacity() <= 101, "{}", r.cells.capacity());
        r.resize(100, &blank);
        assert!(r.cells.capacity() <= 101, "a small shrink keeps it");
        r.resize(40, &blank);
        assert!(r.cells.capacity() <= 50, "{}", r.cells.capacity());
        assert_eq!(r.len(), 40);

        let mut r = Row::new(200);
        r.reset(80, &blank);
        assert_eq!(r.len(), 80);
        assert!(r.cells.capacity() <= 100, "{}", r.cells.capacity());
        r.reset(81, &blank);
        assert!(r.cells.capacity() <= 81, "{}", r.cells.capacity());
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
