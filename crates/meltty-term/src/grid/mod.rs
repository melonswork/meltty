//! The grid: screen rows plus scrollback history.
//!
//! Rows live in one ring buffer (`VecDeque`): the oldest history line
//! first, the screen (the last [`Grid::rows`] entries) at the end. Lines
//! scrolled off the top of the screen become history without copying;
//! when history is full, the oldest line is dropped and its allocation
//! reused for the new bottom row.
//!
//! # Absolute line indices
//!
//! Every stored line has an absolute index that never changes while the
//! line exists: the oldest stored line is [`Grid::first_line`] (the number
//! of lines ever dropped from history), and indices increase downwards.
//! Images, marks, selections and search hits anchor to these indices; a
//! line whose index is below `first_line` is gone. Reflow on resize is the
//! only operation that renumbers lines.

mod multicell;
mod reflow_multicell;
mod resize;

use std::collections::VecDeque;

use crate::cell::Cell;
use crate::row::Row;

pub use multicell::MulticellBlock;
pub(crate) use resize::GridCursor;

/// A request to move the viewport through history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scroll {
    /// Scroll by this many lines; positive values go up into history.
    Delta(isize),
    /// One screen up.
    PageUp,
    /// One screen down.
    PageDown,
    /// To the oldest history line.
    Top,
    /// Back to the live screen.
    Bottom,
}

/// Which way [`Grid::rotate_rows`] moves rows.
#[derive(Debug, Clone, Copy)]
enum Rotate {
    /// Towards the top: row `n` becomes the first.
    Up,
    /// Towards the bottom: the first row becomes row `n`.
    Down,
}

/// Screen rows and scrollback.
#[derive(Debug, Clone)]
pub struct Grid {
    /// History followed by the screen.
    lines: VecDeque<Row>,
    cols: usize,
    rows: usize,
    max_history: usize,
    /// Most history lines kept now: `max_history`, or more after a reflow
    /// to a narrower width (see `resize.rs`).
    history_limit: usize,
    /// Lines dropped from the top of history so far.
    dropped: u64,
    /// How many lines the viewport is scrolled up into history.
    display_offset: usize,
    /// Stamped on every row handed out for modification.
    generation: u64,
    /// Stamped on rows text is written to ([`Row::time`]).
    write_time: u32,
    /// A multicell character (kitty text sizing) was written at some
    /// point: see `multicell.rs`.
    multicell: bool,
}

impl Grid {
    /// A blank grid of `cols` × `rows` keeping up to `max_history` lines
    /// of scrollback.
    pub fn new(cols: usize, rows: usize, max_history: usize) -> Grid {
        let cols = cols.max(1);
        let rows = rows.max(1);
        Grid {
            lines: (0..rows).map(|_| Row::new(cols)).collect(),
            cols,
            rows,
            max_history,
            history_limit: max_history,
            dropped: 0,
            display_offset: 0,
            generation: 0,
            write_time: 0,
            multicell: false,
        }
    }

    /// Number of columns.
    pub fn cols(&self) -> usize {
        self.cols
    }

    /// Number of screen rows.
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Number of history (scrollback) lines currently stored.
    pub fn history_len(&self) -> usize {
        self.lines.len() - self.rows
    }

    /// Maximum number of history lines (the configured scrollback).
    pub fn max_history(&self) -> usize {
        self.max_history
    }

    /// Most history lines kept now: [`max_history`](Grid::max_history),
    /// or more after a narrower width rewrapped the history into more
    /// rows, which are all kept (until the width grows again, the history
    /// is cleared or the limit changes).
    pub fn history_limit(&self) -> usize {
        self.history_limit
    }

    /// Number of lines dropped from the top of history so far (scrolled
    /// past the limit or cleared). Anything anchored to a line below this
    /// index can be pruned.
    pub fn dropped_lines(&self) -> u64 {
        self.dropped
    }

    /// Absolute index of the oldest stored line.
    pub fn first_line(&self) -> u64 {
        self.dropped
    }

    /// Absolute index of screen row 0.
    pub fn screen_top_line(&self) -> u64 {
        self.dropped + self.history_len() as u64
    }

    /// One past the absolute index of the last screen row.
    pub fn end_line(&self) -> u64 {
        self.dropped + self.lines.len() as u64
    }

    /// Lines the viewport is scrolled up into history (0 = live screen).
    pub fn display_offset(&self) -> usize {
        self.display_offset
    }

    /// Absolute index of the first visible row.
    pub fn viewport_top_line(&self) -> u64 {
        self.screen_top_line() - self.display_offset as u64
    }

    /// The line with absolute index `line`, if it is still stored.
    pub fn line(&self, line: u64) -> Option<&Row> {
        let index = line.checked_sub(self.dropped)?;
        self.lines.get(usize::try_from(index).ok()?)
    }

    /// Screen row `y` (0 = top), if in range.
    pub fn screen_row(&self, y: usize) -> Option<&Row> {
        if y < self.rows {
            Some(&self.lines[self.history_len() + y])
        } else {
            None
        }
    }

    /// The visible rows, top to bottom, with their absolute indices. The
    /// viewport always has [`rows`](Grid::rows) rows.
    pub fn viewport(&self) -> impl ExactSizeIterator<Item = (u64, &Row)> + '_ {
        let start = self.history_len() - self.display_offset;
        let top = self.viewport_top_line();
        self.lines
            .range(start..start + self.rows)
            .enumerate()
            .map(move |(i, row)| (top + i as u64, row))
    }

    /// The screen rows (ignoring the display offset) with their absolute
    /// indices.
    pub fn screen(&self) -> impl ExactSizeIterator<Item = (u64, &Row)> + '_ {
        let start = self.history_len();
        let top = self.screen_top_line();
        self.lines
            .range(start..)
            .enumerate()
            .map(move |(i, row)| (top + i as u64, row))
    }

    /// Every stored line, history first, with absolute indices.
    pub fn lines(&self) -> impl ExactSizeIterator<Item = (u64, &Row)> + '_ {
        let first = self.dropped;
        self.lines
            .iter()
            .enumerate()
            .map(move |(i, row)| (first + i as u64, row))
    }

    // ----- crate-internal mutation ------------------------------------------

    /// Set the generation stamped on rows modified from now on.
    pub(crate) fn set_generation(&mut self, generation: u64) {
        self.generation = generation;
    }

    /// Set the time stamped on rows text is written to from now on
    /// ([`Row::time`]).
    pub(crate) fn set_write_time(&mut self, time: u32) {
        self.write_time = time;
    }

    /// Screen row `y`, marked as modified and as written to now (text is
    /// about to be put into it). `y` must be below `rows`.
    #[inline]
    pub(crate) fn row_written(&mut self, y: usize) -> &mut Row {
        let time = self.write_time;
        let row = self.row_mut(y);
        row.time = time;
        row
    }

    /// Screen row `y`, marked as modified. `y` must be below `rows`.
    pub(crate) fn row_mut(&mut self, y: usize) -> &mut Row {
        let index = self.history_len() + y.min(self.rows - 1);
        let row = &mut self.lines[index];
        row.generation = self.generation;
        row
    }

    /// The line with absolute index `line`, marked as modified, if it is
    /// still stored.
    pub(crate) fn line_mut(&mut self, line: u64) -> Option<&mut Row> {
        let index = usize::try_from(line.checked_sub(self.dropped)?).ok()?;
        let generation = self.generation;
        let row = self.lines.get_mut(index)?;
        row.generation = generation;
        Some(row)
    }

    /// Screen row `y` without marking it modified.
    pub(crate) fn row(&self, y: usize) -> &Row {
        &self.lines[self.history_len() + y.min(self.rows - 1)]
    }

    /// Index of the last screen row with content, if any.
    pub(crate) fn last_content_row(&self) -> Option<usize> {
        (0..self.rows).rev().find(|&y| !self.row(y).is_blank())
    }

    /// Reset screen rows `range` to `template`.
    pub(crate) fn clear_rows(&mut self, range: std::ops::Range<usize>, template: &Cell) {
        let cols = self.cols;
        for y in range.start..range.end.min(self.rows) {
            self.row_mut(y).reset(cols, template);
        }
    }

    /// Scroll screen rows `top..=bottom` up by `n`, filling the bottom
    /// with `template` rows.
    ///
    /// With `into_history` and `top == 0`, the rows scrolled off become
    /// history (like kitty and xterm, also when the bottom margin is above
    /// the last row); otherwise they are discarded.
    pub(crate) fn scroll_up(
        &mut self,
        top: usize,
        bottom: usize,
        n: usize,
        template: &Cell,
        into_history: bool,
    ) {
        let bottom = bottom.min(self.rows - 1);
        if top > bottom {
            return;
        }
        let n = n.min(bottom + 1 - top);
        if n == 0 {
            return;
        }
        if into_history && top == 0 {
            // Rows below the region stay at the end of the buffer.
            let below = self.rows - 1 - bottom;
            for _ in 0..n {
                let mut row = if self.history_len() >= self.history_limit {
                    // At capacity (or no history at all): recycle the
                    // oldest line, which is the top screen row when there
                    // is no history.
                    self.dropped += 1;
                    match self.lines.pop_front() {
                        Some(row) => row,
                        None => Row::new(self.cols),
                    }
                } else {
                    Row::new(self.cols)
                };
                row.reset(self.cols, template);
                row.generation = self.generation;
                let at = self.lines.len() - below;
                self.lines.insert(at, row);
            }
            if self.display_offset > 0 {
                // Keep the viewport on the same text.
                self.display_offset = (self.display_offset + n).min(self.history_len());
            }
            // Rows below the region moved to new absolute indices.
            for y in bottom + 1..self.rows {
                self.row_mut(y);
            }
        } else {
            self.rotate_rows(top..bottom + 1, n, Rotate::Up);
            self.clear_rows(bottom + 1 - n..bottom + 1, template);
        }
    }

    /// Scroll screen rows `top..=bottom` down by `n`, filling the top with
    /// `template` rows. Rows pushed past `bottom` are discarded.
    pub(crate) fn scroll_down(&mut self, top: usize, bottom: usize, n: usize, template: &Cell) {
        let bottom = bottom.min(self.rows - 1);
        if top > bottom {
            return;
        }
        let n = n.min(bottom + 1 - top);
        if n == 0 {
            return;
        }
        self.rotate_rows(top..bottom + 1, n, Rotate::Down);
        self.clear_rows(top..top + n, template);
    }

    /// Move screen rows `range` up or down by `n` (at most the length of
    /// the range), the rows moved past one end coming back in at the
    /// other, and mark them modified.
    ///
    /// The hot path of scrolling a region: the rows are almost always
    /// contiguous in the ring buffer, where this is one move of the row
    /// structs instead of a ring buffer swap per row.
    fn rotate_rows(&mut self, range: std::ops::Range<usize>, n: usize, rotate: Rotate) {
        let generation = self.generation;
        let base = self.history_len();
        let (start, end) = (base + range.start, base + range.end);
        let (front, back) = self.lines.as_mut_slices();
        let split = front.len();
        let rows = if end <= split {
            Some(&mut front[start..end])
        } else if start >= split {
            Some(&mut back[start - split..end - split])
        } else {
            None
        };
        if let Some(rows) = rows {
            match rotate {
                Rotate::Up => rows.rotate_left(n),
                Rotate::Down => rows.rotate_right(n),
            }
            for row in rows {
                row.generation = generation;
            }
            return;
        }
        // The rows wrap around the end of the ring buffer (now and then,
        // as full history recycles its oldest line).
        match rotate {
            Rotate::Up => (start..end - n).for_each(|i| self.lines.swap(i, i + n)),
            Rotate::Down => (start + n..end)
                .rev()
                .for_each(|i| self.lines.swap(i, i - n)),
        }
        for row in self.lines.range_mut(start..end) {
            row.generation = generation;
        }
    }

    /// Scroll the rectangle `top..=bottom` × `left..=right` up by `n`
    /// (left/right margins are set).
    pub(crate) fn scroll_rect_up(
        &mut self,
        top: usize,
        bottom: usize,
        left: usize,
        right: usize,
        n: usize,
        template: &Cell,
    ) {
        let bottom = bottom.min(self.rows - 1);
        let right = right.min(self.cols - 1);
        if top > bottom || left > right {
            return;
        }
        let n = n.min(bottom + 1 - top);
        for y in top..=bottom {
            if y + n <= bottom {
                self.copy_rect_row(y + n, y, left, right);
            } else {
                self.row_mut(y).erase(left..right + 1, template);
            }
        }
    }

    /// Scroll the rectangle `top..=bottom` × `left..=right` down by `n`.
    pub(crate) fn scroll_rect_down(
        &mut self,
        top: usize,
        bottom: usize,
        left: usize,
        right: usize,
        n: usize,
        template: &Cell,
    ) {
        let bottom = bottom.min(self.rows - 1);
        let right = right.min(self.cols - 1);
        if top > bottom || left > right {
            return;
        }
        let n = n.min(bottom + 1 - top);
        for y in (top..=bottom).rev() {
            if y >= top + n {
                self.copy_rect_row(y - n, y, left, right);
            } else {
                self.row_mut(y).erase(left..right + 1, template);
            }
        }
    }

    /// Copy cells `left..=right` of screen row `src` into row `dst`.
    fn copy_rect_row(&mut self, src: usize, dst: usize, left: usize, right: usize) {
        let end = right + 1;
        let src_row = self.row_mut(src);
        src_row.split_wide_at(left);
        src_row.split_wide_at(end);
        let cells: Vec<Cell> = src_row.cells()[left..end].to_vec();
        let multicell = src_row.multicell;
        let dst_row = self.row_mut(dst);
        dst_row.split_wide_at(left);
        dst_row.split_wide_at(end);
        dst_row.multicell |= multicell;
        dst_row.cells_mut_range(left..end).clone_from_slice(&cells);
    }

    /// Drop all history lines.
    pub(crate) fn clear_history(&mut self) {
        let n = self.history_len();
        self.lines.drain(..n);
        self.dropped += n as u64;
        self.display_offset = 0;
        self.history_limit = self.max_history;
    }

    /// Change the history limit, dropping the oldest lines if needed.
    /// The same limit again changes nothing (a reflow may have kept more).
    pub(crate) fn set_max_history(&mut self, max_history: usize) {
        if max_history == self.max_history {
            return;
        }
        self.max_history = max_history;
        self.history_limit = max_history;
        self.trim_history();
    }

    /// Drop the oldest history lines beyond the limit.
    pub(crate) fn trim_history(&mut self) {
        self.trim_history_to(self.history_limit);
    }

    /// Drop the oldest history lines beyond `keep`.
    fn trim_history_to(&mut self, keep: usize) {
        let excess = self.history_len().saturating_sub(keep);
        if excess > 0 {
            self.lines.drain(..excess);
            self.dropped += excess as u64;
        }
        self.display_offset = self.display_offset.min(self.history_len());
    }

    /// Return the viewport to the live screen.
    pub(crate) fn reset_display_offset(&mut self) {
        self.display_offset = 0;
    }

    /// Move the viewport. Returns `true` if the offset changed.
    pub(crate) fn scroll_display(&mut self, scroll: Scroll) -> bool {
        let max = self.history_len();
        let page = self.rows.saturating_sub(1).max(1);
        let new = match scroll {
            Scroll::Delta(d) if d >= 0 => self.display_offset.saturating_add(d.unsigned_abs()),
            Scroll::Delta(d) => self.display_offset.saturating_sub(d.unsigned_abs()),
            Scroll::PageUp => self.display_offset.saturating_add(page),
            Scroll::PageDown => self.display_offset.saturating_sub(page),
            Scroll::Top => max,
            Scroll::Bottom => 0,
        }
        .min(max);
        let changed = new != self.display_offset;
        self.display_offset = new;
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(grid: &mut Grid, y: usize, s: &str) {
        let row = grid.row_mut(y);
        for (cell, c) in row.cells_mut().iter_mut().zip(s.chars()) {
            cell.c = c;
        }
    }

    fn screen(grid: &Grid) -> Vec<String> {
        grid.screen().map(|(_, r)| r.text()).collect()
    }

    fn history(grid: &Grid) -> Vec<String> {
        grid.lines()
            .take(grid.history_len())
            .map(|(_, r)| r.text())
            .collect()
    }

    fn grid_abc(max_history: usize) -> Grid {
        let mut g = Grid::new(4, 3, max_history);
        write(&mut g, 0, "a");
        write(&mut g, 1, "b");
        write(&mut g, 2, "c");
        g
    }

    #[test]
    fn new_grid() {
        let g = Grid::new(4, 3, 10);
        assert_eq!(g.cols(), 4);
        assert_eq!(g.rows(), 3);
        assert_eq!(g.history_len(), 0);
        assert_eq!(g.screen_top_line(), 0);
        assert_eq!(g.end_line(), 3);
        assert_eq!(g.viewport().len(), 3);
    }

    #[test]
    fn scroll_into_history_keeps_absolute_indices() {
        let mut g = grid_abc(10);
        let line_of_b = g.screen_top_line() + 1;
        g.scroll_up(0, 2, 1, &Cell::default(), true);
        assert_eq!(screen(&g), ["b", "c", ""]);
        assert_eq!(history(&g), ["a"]);
        assert_eq!(g.line(line_of_b).map(Row::text).as_deref(), Some("b"));
        assert_eq!(g.line(0).map(Row::text).as_deref(), Some("a"));
        assert_eq!(g.screen_top_line(), 1);
    }

    #[test]
    fn history_limit_drops_oldest() {
        let mut g = grid_abc(2);
        for _ in 0..3 {
            g.scroll_up(0, 2, 1, &Cell::default(), true);
        }
        assert_eq!(history(&g), ["b", "c"]);
        assert_eq!(g.dropped_lines(), 1);
        assert_eq!(g.first_line(), 1);
        assert!(g.line(0).is_none());
        assert_eq!(g.line(1).map(Row::text).as_deref(), Some("b"));
    }

    #[test]
    fn no_history_discards() {
        let mut g = grid_abc(0);
        g.scroll_up(0, 2, 2, &Cell::default(), true);
        assert_eq!(screen(&g), ["c", "", ""]);
        assert_eq!(g.history_len(), 0);
        assert_eq!(g.dropped_lines(), 2);
        assert_eq!(g.screen_top_line(), 2);
    }

    #[test]
    fn region_scroll_without_history() {
        let mut g = grid_abc(10);
        g.scroll_up(1, 2, 1, &Cell::default(), true);
        assert_eq!(screen(&g), ["a", "c", ""]);
        assert_eq!(g.history_len(), 0, "top margin set: no history");
        g.scroll_down(0, 1, 1, &Cell::default());
        assert_eq!(screen(&g), ["", "a", ""]);
    }

    #[test]
    fn region_scroll_across_the_end_of_the_ring_buffer() {
        // Full history recycles its oldest line, moving where the ring
        // buffer starts: scroll a region at each offset, so that some
        // regions wrap around the buffer's end.
        let mut wrapped = false;
        for scrolls in 0..12 {
            let mut g = Grid::new(1, 4, 3);
            for _ in 0..scrolls {
                g.scroll_up(0, 3, 1, &Cell::default(), true);
            }
            for (y, s) in ["a", "b", "c", "d"].into_iter().enumerate() {
                write(&mut g, y, s);
            }
            let start = g.history_len() + 1;
            let front = g.lines.as_slices().0.len();
            wrapped |= start < front && start + 3 > front;
            g.set_generation(9);
            g.scroll_up(1, 3, 1, &Cell::default(), false);
            assert_eq!(screen(&g), ["a", "c", "d", ""], "after {scrolls} scrolls");
            assert!(
                (1..4).all(|y| g.row(y).generation() == 9),
                "region rows are modified"
            );
            g.scroll_down(1, 3, 2, &Cell::default());
            assert_eq!(screen(&g), ["a", "", "", "c"], "after {scrolls} scrolls");
        }
        assert!(wrapped, "no region wrapped around the end of the buffer");
    }

    #[test]
    fn top_region_scroll_feeds_history_and_keeps_bottom() {
        let mut g = grid_abc(10);
        g.scroll_up(0, 1, 1, &Cell::default(), true);
        assert_eq!(screen(&g), ["b", "", "c"]);
        assert_eq!(history(&g), ["a"]);
    }

    #[test]
    fn scroll_count_is_clamped() {
        let mut g = grid_abc(10);
        g.scroll_up(0, 2, 100, &Cell::default(), false);
        assert_eq!(screen(&g), ["", "", ""]);
        let mut g = grid_abc(10);
        g.scroll_down(0, 2, 100, &Cell::default());
        assert_eq!(screen(&g), ["", "", ""]);
    }

    #[test]
    fn scroll_fills_with_template() {
        let mut g = grid_abc(10);
        let blank = Cell::blank(crate::Color::Indexed(4));
        g.scroll_up(0, 2, 1, &blank, true);
        assert_eq!(g.row(2).cells()[0].bg, crate::Color::Indexed(4));
    }

    #[test]
    fn rect_scroll() {
        let mut g = Grid::new(4, 3, 10);
        write(&mut g, 0, "abcd");
        write(&mut g, 1, "efgh");
        write(&mut g, 2, "ijkl");
        g.scroll_rect_up(0, 2, 1, 2, 1, &Cell::default());
        assert_eq!(screen(&g), ["afgd", "ejkh", "i  l"]);
        g.scroll_rect_down(0, 2, 1, 2, 1, &Cell::default());
        assert_eq!(screen(&g), ["a  d", "efgh", "ijkl"]);
        assert_eq!(g.history_len(), 0);
    }

    #[test]
    fn display_offset_is_stable_while_output_arrives() {
        let mut g = grid_abc(10);
        for _ in 0..3 {
            g.scroll_up(0, 2, 1, &Cell::default(), true);
        }
        assert!(g.scroll_display(Scroll::Delta(2)));
        let top = g.viewport().next().map(|(_, r)| r.text());
        g.scroll_up(0, 2, 1, &Cell::default(), true);
        assert_eq!(g.display_offset(), 3);
        assert_eq!(g.viewport().next().map(|(_, r)| r.text()), top);
    }

    #[test]
    fn display_offset_clamps() {
        let mut g = grid_abc(10);
        g.scroll_up(0, 2, 2, &Cell::default(), true);
        g.scroll_display(Scroll::Delta(100));
        assert_eq!(g.display_offset(), 2);
        g.scroll_display(Scroll::Delta(-1));
        assert_eq!(g.display_offset(), 1);
        g.scroll_display(Scroll::Bottom);
        assert_eq!(g.display_offset(), 0);
        g.scroll_display(Scroll::Top);
        assert_eq!(g.display_offset(), 2);
        let vp: Vec<_> = g.viewport().map(|(l, r)| (l, r.text())).collect();
        assert_eq!(vp, [(0, "a".into()), (1, "b".into()), (2, "c".into())]);
    }

    #[test]
    fn clear_history_counts_as_dropped() {
        let mut g = grid_abc(10);
        g.scroll_up(0, 2, 2, &Cell::default(), true);
        g.scroll_display(Scroll::Top);
        let top = g.screen_top_line();
        g.clear_history();
        assert_eq!(g.history_len(), 0);
        assert_eq!(g.dropped_lines(), 2);
        assert_eq!(g.screen_top_line(), top);
        assert_eq!(g.display_offset(), 0);
    }

    #[test]
    fn set_max_history_trims() {
        let mut g = grid_abc(10);
        g.scroll_up(0, 2, 3, &Cell::default(), true);
        g.set_max_history(1);
        assert_eq!(history(&g), ["c"]);
        assert_eq!(g.dropped_lines(), 2);
    }

    #[test]
    fn row_mut_stamps_generation() {
        let mut g = grid_abc(10);
        g.set_generation(7);
        assert_eq!(g.row(1).generation(), 0);
        g.row_mut(1);
        assert_eq!(g.row(1).generation(), 7);
        g.set_generation(8);
        g.scroll_up(0, 2, 1, &Cell::default(), true);
        assert_eq!(g.row(2).generation(), 8, "new row");
        assert_eq!(g.row(0).generation(), 7, "moved rows keep their stamp");
    }
}
