//! Grid rows.

use std::ops::Range;
use std::sync::Arc;

use bitflags::bitflags;

use crate::cell::{Cell, CellExtra, CellFlags, CellRef, OwnedCell};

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
///
/// The row keeps the [`CellExtra`] of its cells, by column: exactly the
/// cells with [`has_extra`](Cell::has_extra) have an entry.
#[derive(Debug)]
pub struct Row {
    pub(crate) cells: Vec<Cell>,
    /// The extra data of the cells that have it, sorted by column.
    extras: Vec<(usize, Arc<CellExtra>)>,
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

impl Clone for Row {
    fn clone(&self) -> Row {
        Row {
            cells: self.cells.clone(),
            extras: self.extras.clone(),
            flags: self.flags,
            generation: self.generation,
            occ: self.occ,
            multicell: self.multicell,
            time: self.time,
        }
    }

    /// Reuses the allocations.
    fn clone_from(&mut self, source: &Row) {
        self.cells.clone_from(&source.cells);
        self.extras.clone_from(&source.extras);
        self.flags = source.flags;
        self.generation = source.generation;
        self.occ = source.occ;
        self.multicell = source.multicell;
        self.time = source.time;
    }
}

impl PartialEq for Row {
    fn eq(&self, other: &Row) -> bool {
        self.cells == other.cells
            && self.extras == other.extras
            && self.flags == other.flags
            && self.generation == other.generation
    }
}

impl Eq for Row {}

impl Default for Row {
    /// A row without cells.
    fn default() -> Row {
        Row::new(0)
    }
}

impl Row {
    /// A row of `cols` default cells.
    pub fn new(cols: usize) -> Row {
        Row::filled(cols, &Cell::default())
    }

    /// A row of `cols` copies of `template` (which brings no extra data).
    pub fn filled(cols: usize, template: &Cell) -> Row {
        let template = plain(template);
        Row {
            cells: vec![template; cols],
            extras: Vec::new(),
            flags: RowFlags::empty(),
            generation: 0,
            occ: if template.is_default() { 0 } else { cols },
            multicell: false,
            time: 0,
        }
    }

    /// The cells, without their extra data (see [`cell`](Row::cell)).
    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    /// Cell `x` with its extra data. Panics if `x` is out of range.
    #[inline]
    pub fn cell(&self, x: usize) -> CellRef<'_> {
        let cell = &self.cells[x];
        CellRef::new(cell, self.extra_of(x, cell))
    }

    /// Cell `x` with its extra data, if `x` is in range.
    #[inline]
    pub fn get(&self, x: usize) -> Option<CellRef<'_>> {
        let cell = self.cells.get(x)?;
        Some(CellRef::new(cell, self.extra_of(x, cell)))
    }

    /// The cells with their extra data.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = CellRef<'_>> + ExactSizeIterator {
        self.cells
            .iter()
            .enumerate()
            .map(|(x, cell)| CellRef::new(cell, self.extra_of(x, cell)))
    }

    /// The extra data of the cells that have it, with their columns, in
    /// column order.
    pub fn extras(&self) -> impl DoubleEndedIterator<Item = (usize, &Arc<CellExtra>)> {
        self.extras.iter().map(|(x, e)| (*x, e))
    }

    /// The extra data of `cell`, cell `x` of this row.
    #[inline]
    fn extra_of(&self, x: usize, cell: &Cell) -> Option<&Arc<CellExtra>> {
        if !cell.has_extra {
            return None;
        }
        let i = self.find_extra(x).ok()?;
        Some(&self.extras[i].1)
    }

    /// The index in `extras` of the entry for column `x`, or where it
    /// would go. Text is mostly written at the end of a row: the last
    /// entry is tried first.
    #[inline]
    fn find_extra(&self, x: usize) -> Result<usize, usize> {
        match self.extras.last() {
            None => Err(0),
            Some(&(last, _)) if last < x => Err(self.extras.len()),
            Some(&(last, _)) if last == x => Ok(self.extras.len() - 1),
            Some(_) => self.extras.binary_search_by_key(&x, |e| e.0),
        }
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
        self.debug_check_extras();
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
        for cell in self.iter().take(self.content_len()) {
            cell.push_text(&mut s);
        }
        s
    }

    /// Mutable cells, for writing plain cells: whatever extra data they
    /// had is dropped. Callers must keep the wide-character invariants: a
    /// `WIDE` cell is followed by a `WIDE_SPACER` and is never in the last
    /// column. The other editing methods keep them automatically.
    #[cfg(test)]
    pub(crate) fn cells_mut(&mut self) -> &mut [Cell] {
        self.occ = self.cells.len();
        self.drop_extras(0..self.cells.len());
        &mut self.cells
    }

    /// Mutable cells `range` (see [`cells_mut`](Row::cells_mut)), only
    /// marking that range as possibly occupied.
    #[inline]
    pub(crate) fn cells_mut_range(&mut self, range: Range<usize>) -> &mut [Cell] {
        self.occ = self.occ.max(range.end);
        self.drop_extras(range.clone());
        &mut self.cells[range]
    }

    /// Mutable cell `x` (see [`cells_mut_range`](Row::cells_mut_range)).
    #[inline]
    pub(crate) fn cell_mut(&mut self, x: usize) -> &mut Cell {
        self.occ = self.occ.max(x + 1);
        self.drop_extra(x);
        &mut self.cells[x]
    }

    /// Put `cell` with `extra` in column `x`.
    #[inline]
    pub(crate) fn set(&mut self, x: usize, mut cell: Cell, extra: Option<Arc<CellExtra>>) {
        cell.has_extra = false;
        *self.cell_mut(x) = cell;
        if let Some(extra) = extra {
            self.attach(x, extra);
        }
    }

    /// Put `cell` (with its extra) in column `x`.
    pub(crate) fn put(&mut self, x: usize, cell: OwnedCell) {
        let (cell, extra) = cell.into_parts();
        self.set(x, cell, extra);
    }

    /// Give every cell in `range` except wide spacers the extra data
    /// `extra` (shared), replacing any they have.
    pub(crate) fn share_extra(&mut self, range: Range<usize>, extra: &Arc<CellExtra>) {
        self.drop_extras(range.clone());
        self.occ = self.occ.max(range.end);
        let at = self.extras.partition_point(|e| e.0 < range.start);
        let cells = &mut self.cells[range.clone()];
        let shared = range.zip(cells).filter_map(|(x, cell)| {
            if cell
                .flags
                .intersects(CellFlags::WIDE_SPACER | CellFlags::LEADING_WIDE_SPACER)
            {
                return None;
            }
            cell.has_extra = true;
            Some((x, extra.clone()))
        });
        self.extras.splice(at..at, shared);
    }

    /// Mutable flags of cell `x`, which keeps its extra data.
    #[inline]
    pub(crate) fn cell_flags_mut(&mut self, x: usize) -> &mut CellFlags {
        self.occ = self.occ.max(x + 1);
        &mut self.cells[x].flags
    }

    /// Give cell `x` the extra data `extra` (replacing any it has), or
    /// none.
    pub(crate) fn set_extra(&mut self, x: usize, extra: Option<Arc<CellExtra>>) {
        self.drop_extra(x);
        if let Some(extra) = extra {
            self.occ = self.occ.max(x + 1);
            self.attach(x, extra);
        }
    }

    /// Mutable access to the extra data of cell `x`, creating it if
    /// needed (copy on write if it is shared with other cells).
    pub(crate) fn extra_mut(&mut self, x: usize) -> &mut CellExtra {
        self.occ = self.occ.max(x + 1);
        let i = match self.find_extra(x) {
            Ok(i) => i,
            Err(i) => {
                self.cells[x].has_extra = true;
                self.extras.insert(i, (x, Arc::default()));
                i
            }
        };
        Arc::make_mut(&mut self.extras[i].1)
    }

    /// Turn cell `x` into a space that keeps its colours: see
    /// [`Cell::clear_text`].
    pub(crate) fn clear_text(&mut self, x: usize) {
        self.drop_extra(x);
        self.cells[x].clear_text();
    }

    /// Cell `x` with its extra, which the cell no longer has (its other
    /// fields stay).
    pub(crate) fn take(&mut self, x: usize) -> OwnedCell {
        let cell = self.cell(x).detach();
        self.drop_extra(x);
        cell
    }

    /// Copy cells `src` of `from` (another row) to the cells from `dst`
    /// on, with their extra data.
    pub(crate) fn copy_from(&mut self, dst: usize, from: &Row, src: Range<usize>) {
        let end = dst + src.len();
        self.cells_mut_range(dst..end)
            .copy_from_slice(&from.cells[src.clone()]);
        let lo = from.extras.partition_point(|e| e.0 < src.start);
        let hi = from.extras.partition_point(|e| e.0 < src.end);
        if lo < hi {
            let at = self.extras.partition_point(|e| e.0 < dst);
            let moved = from.extras[lo..hi]
                .iter()
                .map(|(x, e)| (x - src.start + dst, e.clone()));
            self.extras.splice(at..at, moved);
        }
    }

    /// Give cell `x` (which has none) the extra data `extra`.
    fn attach(&mut self, x: usize, extra: Arc<CellExtra>) {
        self.cells[x].has_extra = true;
        let (Ok(at) | Err(at)) = self.find_extra(x);
        self.extras.insert(at, (x, extra));
    }

    /// Drop the extra data of the cells in `range`.
    #[inline]
    fn drop_extras(&mut self, range: Range<usize>) {
        // Nothing at or past `range` (writing at the end of the text).
        if self.extras.last().is_none_or(|e| e.0 < range.start) {
            return;
        }
        self.drop_extras_in(range);
    }

    /// Drop the extra data of cell `x`.
    #[inline]
    fn drop_extra(&mut self, x: usize) {
        if self.cells[x].has_extra {
            self.drop_extras_in(x..x + 1);
        }
    }

    #[inline(never)]
    fn drop_extras_in(&mut self, range: Range<usize>) {
        let lo = self.extras.partition_point(|e| e.0 < range.start);
        if self.extras.get(lo).is_none_or(|e| e.0 >= range.end) {
            return;
        }
        let hi = lo + self.extras[lo..].partition_point(|e| e.0 < range.end);
        for (x, _) in self.extras.drain(lo..hi) {
            self.cells[x].has_extra = false;
        }
    }

    /// Move the extra data of the cells from `start` on by `by` columns,
    /// dropping what lands outside `start..end` (cells moved within the
    /// row by inserting or deleting).
    fn shift_extras(&mut self, start: usize, end: usize, by: isize) {
        if self.extras.is_empty() {
            return;
        }
        let lo = self.extras.partition_point(|e| e.0 < start);
        let hi = self.extras.partition_point(|e| e.0 < end);
        // Move the entries that stay in range to the front of `lo..hi`,
        // in order (shifting keeps it), and drop the rest.
        let mut kept = lo;
        for i in lo..hi {
            let to = self.extras[i].0.checked_add_signed(by);
            if let Some(to) = to.filter(|to| (start..end).contains(to)) {
                self.extras[i].0 = to;
                self.extras.swap(kept, i);
                kept += 1;
            }
        }
        self.extras.drain(kept..hi);
        // The cells in `start..end` keep their flag only where data lands.
        for cell in &mut self.cells[start..end] {
            cell.has_extra = false;
        }
        for &(x, _) in &self.extras[lo..kept] {
            self.cells[x].has_extra = true;
        }
    }

    /// Reset to `cols` copies of `template` and clear the flags, reusing
    /// the allocation. Resetting to default cells only touches the
    /// occupied part of the row.
    pub fn reset(&mut self, cols: usize, template: &Cell) {
        self.debug_check_occupancy();
        let template = plain(template);
        let default = template.is_default();
        self.extras.clear();
        if self.cells.len() == cols {
            let end = if default { self.occ.min(cols) } else { cols };
            fill_cells(&mut self.cells[..end], template);
        } else {
            self.cells.clear();
            if roomy(self.cells.capacity(), cols) {
                // A recycled wider row: give the memory back.
                self.cells = Vec::with_capacity(cols);
            }
            self.cells.reserve_exact(cols);
            self.cells.resize(cols, template);
        }
        self.occ = if default { 0 } else { cols };
        self.flags = RowFlags::empty();
        self.multicell = false;
        self.time = 0;
    }

    /// Make column boundary `x` (between cells `x - 1` and `x`) clean: if
    /// a wide character straddles it, both halves become spaces.
    pub fn split_wide_at(&mut self, x: usize) {
        if x == 0 || x >= self.cells.len() {
            return;
        }
        if self.cells[x].flags.contains(CellFlags::WIDE_SPACER) {
            self.clear_text(x - 1);
            self.clear_text(x);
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
        self.drop_extras(start..end);
        let template = plain(template);
        if template.is_default() {
            // Nothing to do past the occupied part.
            let occ_end = end.min(self.occ);
            if start < occ_end {
                fill_cells(&mut self.cells[start..occ_end], template);
            }
        } else {
            fill_cells(&mut self.cells[start..end], template);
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
        let template = plain(template);
        if !template.is_default() {
            self.occ = self.occ.max(x + n);
        }
        self.cells[x..end].rotate_right(n);
        self.shift_extras(x, end, n as isize);
        fill_cells(&mut self.cells[x..x + n], template);
        // A wide character shifted against `end` lost its spacer.
        if self.cells[end - 1].flags.contains(CellFlags::WIDE) {
            self.clear_text(end - 1);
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
        self.shift_extras(x, end, -(n as isize));
        let template = plain(template);
        fill_cells(&mut self.cells[end - n..end], template);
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

    /// Debug builds check that exactly the cells with `has_extra` have
    /// an entry in `extras`, in column order.
    #[inline]
    fn debug_check_extras(&self) {
        debug_assert!(
            self.extras.windows(2).all(|w| w[0].0 < w[1].0)
                && self
                    .extras
                    .iter()
                    .all(|e| self.cells.get(e.0).is_some_and(|c| c.has_extra))
                && self.cells.iter().filter(|c| c.has_extra).count() == self.extras.len(),
            "row extras out of step with the cells"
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
        let template = plain(template);
        if cols < self.cells.len() {
            self.drop_extras(cols..self.cells.len());
            self.cells.truncate(cols);
            if roomy(self.cells.capacity(), cols) {
                self.cells.shrink_to_fit();
            }
            self.occ = self.occ.min(cols);
            if self.cells.last().is_some_and(|last| {
                last.flags
                    .intersects(CellFlags::WIDE | CellFlags::LEADING_WIDE_SPACER)
            }) {
                self.clear_text(cols - 1);
            }
        } else {
            self.cells.reserve_exact(cols - self.cells.len());
            self.cells.resize(cols, template);
            if !template.is_default() {
                self.occ = cols;
            }
        }
    }

    /// Empty the row (width 0) and hand out its cells with their extra
    /// data (reflow).
    pub(crate) fn take_cells(&mut self) -> impl Iterator<Item = OwnedCell> + use<> {
        let cells = std::mem::take(&mut self.cells);
        let mut extras = std::mem::take(&mut self.extras).into_iter();
        self.occ = 0;
        cells.into_iter().enumerate().map(move |(x, cell)| {
            let extra = if cell.has_extra {
                extras.find(|e| e.0 == x).map(|e| e.1)
            } else {
                None
            };
            OwnedCell::new(cell, extra)
        })
    }
}

/// `template` without extra data: templates for filling bring none.
#[inline]
fn plain(template: &Cell) -> Cell {
    template.plain()
}

/// Whether a row of `cols` cells with `capacity` keeps too much spare
/// room: more than a quarter of its width. Narrowing a little keeps the
/// allocation (a window being dragged narrower does not reallocate every
/// row on every step); narrowing a lot gives the memory back.
fn roomy(capacity: usize, cols: usize) -> bool {
    capacity.saturating_sub(cols) > cols / 4
}

/// Set every cell of `cells` to `template`.
///
/// Copies a block of cells rather than assigning them one by one:
/// assigning a cell compiles to a store per field (the colours have
/// padding), a block copy to wide stores.
#[inline]
pub(crate) fn fill_cells(cells: &mut [Cell], template: Cell) {
    const BLOCK: usize = 8;
    if cells.len() < 2 * BLOCK {
        // Too few to pay for building the block.
        for cell in cells {
            *cell = template;
        }
        return;
    }
    let block = [template; BLOCK];
    let (chunks, rest) = cells.as_chunks_mut::<BLOCK>();
    for chunk in chunks {
        chunk.copy_from_slice(&block);
    }
    // (A loop here makes LLVM turn the copies above back into a store
    // per field.)
    rest.copy_from_slice(&block[..rest.len()]);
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
        r.cells_mut_range(2..4).fill(x);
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

    /// The text of each cell's extra (its grapheme tail), '.' for none,
    /// after checking the table matches the cells' flags.
    fn tails(r: &Row) -> String {
        r.debug_check_extras();
        r.iter()
            .map(|c| c.grapheme_tail().chars().next().unwrap_or('.'))
            .collect()
    }

    fn tailed(s: &str) -> Row {
        let mut r = Row::new(s.chars().count());
        for (x, ch) in s.chars().enumerate() {
            if ch != '.' {
                r.extra_mut(x).grapheme_tail.push(ch);
            }
        }
        r
    }

    #[test]
    fn extras_follow_their_cells() {
        let mut r = tailed("a.b.c.");
        r.insert_cells(1, 2, 6, &Cell::default());
        assert_eq!(tails(&r), "a...b.", "c pushed out");
        r.delete_cells(0, 2, 6, &Cell::default());
        assert_eq!(tails(&r), "..b...");
        let mut r = tailed("abcdef");
        r.erase(1..3, &Cell::default());
        assert_eq!(tails(&r), "a..def");
        *r.cell_mut(3) = Cell::default();
        r.clear_text(4);
        assert_eq!(tails(&r), "a....f");
        r.resize(3, &Cell::default());
        assert_eq!(tails(&r), "a..");
        r.resize(5, &Cell::default());
        assert_eq!(tails(&r), "a....");

        let from = tailed("xy.z");
        let mut r = tailed("abcdef");
        r.copy_from(2, &from, 1..4);
        assert_eq!(tails(&r), "aby.zf");
        let cells: Vec<_> = r
            .take_cells()
            .map(|c| c.grapheme_tail().to_owned())
            .collect();
        assert_eq!(cells.concat(), "abyzf");
        assert!(r.is_empty() && r.extras.is_empty());

        let shared = Arc::new(CellExtra {
            grapheme_tail: "s".to_owned(),
            ..CellExtra::default()
        });
        let mut r = tailed("abcd");
        r.cells_mut_range(1..3)[1].flags = CellFlags::WIDE_SPACER;
        r.share_extra(0..3, &shared);
        assert_eq!(tails(&r), "ss.d", "wide spacers get none");
        r.reset(4, &Cell::default());
        assert_eq!(tails(&r), "....");
    }

    #[test]
    fn fill_cells_any_length() {
        let red = Cell::blank(Color::Indexed(1));
        for len in 0..40 {
            let mut cells = vec![Cell::default(); len];
            fill_cells(&mut cells, red);
            assert!(cells.iter().all(|c| *c == red), "{len}");
        }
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
