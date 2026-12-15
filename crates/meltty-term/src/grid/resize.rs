//! Resizing the grid, with reflow for the primary screen.
//!
//! # Reflow
//!
//! Rows joined by the [`WRAPPED`](RowFlags::WRAPPED) flag form one logical
//! line. On a width change every logical line (history and screen) is
//! rewrapped to the new width: trailing blanks are trimmed, leading wide
//! spacers are dropped and recreated where a wide character no longer fits
//! at the end of a row, and wide characters are never split. The cursor
//! stays on the same character.
//!
//! A narrower width takes more rows for the same lines: the history keeps
//! them all, up to its limit times the factor a row can grow by, and
//! [`history_limit`](Grid::history_limit) stays raised to what it holds,
//! so a pane made very narrow loses no scrollback. A wider width takes
//! the history back towards its limit: it keeps at most
//! [`WIDENING_SLACK`] times the cells it had (each line is rounded up to
//! whole rows), dropping the oldest lines that do not fit before
//! rewrapping them.
//!
//! # Height
//!
//! Blank rows below the cursor are dropped first. Then:
//!
//! - If the screen was *bottom-anchored* (the cursor or content reached
//!   the last row, the usual shell case), the screen shows the last rows of
//!   the text: shrinking pushes rows into history and growing pulls them
//!   back, so the prompt stays at the bottom.
//! - Otherwise (for example after `clear`) the screen keeps its top line
//!   and only scrolls if the cursor would fall off the bottom.
//!
//! The alternate screen is never reflowed: rows are truncated or padded.
//!
//! # Anchors
//!
//! Callers pass the [`Point`]s they keep (selection ends, command marks)
//! as anchors. A reflow moves each anchor with the character it is on;
//! an anchor in the blank part of a line stays that far past its text, up
//! to the last column. Without reflow anchors keep their line and are
//! clamped to the last column. Anchors whose text is gone (trimmed from
//! history, blank rows dropped below the cursor, or rows cut off the
//! bottom) become `None`.
//!
//! # Multicell characters
//!
//! Grids holding multicell characters (kitty text sizing) are rewrapped
//! by `reflow_multicell`, which keeps the characters whole. Without
//! reflow, characters cut by the new right edge or the new bottom are
//! erased.

use std::collections::VecDeque;

use super::Grid;
use crate::cell::{Cell, CellFlags};
use crate::point::Point;
use crate::row::{Row, RowFlags};

/// How many times the cells it had the history may take after a reflow
/// to a wider width: rounding each line up to whole rows of the new width
/// can take more cells than the old rows did, and a pane widened a column
/// at a time (a divider dragged) must not lose lines at every step.
const WIDENING_SLACK: usize = 2;

/// The cursor as the grid sees it: a screen position and the pending
/// wrap state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct GridCursor {
    pub x: usize,
    pub y: usize,
    pub pending_wrap: bool,
}

impl Grid {
    /// Resize to `cols` × `rows`, rewrapping logical lines if `reflow`,
    /// and move `cursor` and `anchors` along with their text.
    pub(crate) fn resize(
        &mut self,
        cols: usize,
        rows: usize,
        reflow: bool,
        cursor: &mut GridCursor,
        anchors: &mut [Option<Point>],
    ) {
        let cols = cols.max(1);
        let rows = rows.max(1);
        cursor.y = cursor.y.min(self.rows - 1);
        cursor.x = cursor.x.min(self.cols - 1);
        if cols == self.cols && rows == self.rows {
            return;
        }
        if reflow && cols != self.cols {
            self.reflow(cols, rows, cursor, anchors);
        } else {
            let rows_changed = rows != self.rows;
            self.resize_simple(cols, rows, reflow, cursor);
            // Multicell characters cut by the new edges cannot be drawn.
            self.nuke_cut_multicell(rows_changed);
        }
        for anchor in anchors.iter_mut() {
            *anchor = anchor
                .filter(|p| p.line >= self.first_line() && p.line < self.end_line())
                .map(|p| Point::new(p.line, p.col.min(cols - 1)));
        }
        let generation = self.generation;
        for row in &mut self.lines {
            row.generation = generation;
        }
    }

    /// Resize without rewrapping: rows are truncated or padded. With
    /// `keep_history` the height changes as described in the module docs;
    /// otherwise rows are dropped below the cursor first, then above it.
    fn resize_simple(
        &mut self,
        cols: usize,
        rows: usize,
        keep_history: bool,
        cursor: &mut GridCursor,
    ) {
        let old_cols = self.cols;
        if cols != old_cols {
            let blank = Cell::default();
            for row in &mut self.lines {
                row.resize(cols, &blank);
                // Without reflow, soft wraps no longer line up.
                row.flags.remove(RowFlags::WRAPPED);
            }
            if cursor.pending_wrap && cols > old_cols {
                // The cursor was past the last character: it now sits in
                // the next column.
                cursor.x += 1;
            }
            cursor.x = cursor.x.min(cols - 1);
            cursor.pending_wrap = false;
            self.cols = cols;
        }

        let history = self.history_len();
        let cursor_idx = history + cursor.y;
        let viewport_top =
            (self.display_offset > 0).then(|| self.screen_top_line() - self.display_offset as u64);
        let old_rows = self.rows;
        if rows < old_rows {
            // Drop rows below the cursor: only blank ones when there is
            // history to keep text in.
            let mut excess = old_rows - rows;
            while excess > 0
                && self.lines.len() > cursor_idx + 1
                && (!keep_history || self.lines.back().is_some_and(Row::is_blank))
            {
                self.lines.pop_back();
                excess -= 1;
            }
            // Keep the cursor on screen even if that drops content below
            // it.
            let max_len = cursor_idx + rows;
            self.lines.truncate(max_len.max(rows));
            self.rows = rows;
            while self.lines.len() < rows {
                self.lines.push_back(Row::new(cols));
            }
        } else if rows > old_rows {
            let grow = rows - old_rows;
            let bottom_anchored = keep_history
                && (cursor.y == old_rows - 1 || self.lines.back().is_some_and(|r| !r.is_blank()));
            let pull = if bottom_anchored {
                grow.min(history)
            } else {
                0
            };
            for _ in pull..grow {
                self.lines.push_back(Row::new(cols));
            }
            self.rows = rows;
        }
        let screen_top = self.lines.len() - self.rows;
        cursor.y = cursor_idx - screen_top;
        self.trim_history();
        self.restore_viewport(viewport_top);
    }

    /// Put the viewport back on absolute line `top` (if it was scrolled
    /// into history), clamped to the history.
    fn restore_viewport(&mut self, top: Option<u64>) {
        self.display_offset = match top {
            Some(top) => {
                let offset = self.screen_top_line().saturating_sub(top);
                usize::try_from(offset)
                    .unwrap_or(usize::MAX)
                    .min(self.history_len())
            }
            None => 0,
        };
    }

    /// Rewrap every logical line to `cols` and fit the result into `rows`.
    fn reflow(
        &mut self,
        cols: usize,
        rows: usize,
        cursor: &mut GridCursor,
        anchors: &mut [Option<Point>],
    ) {
        let old_cols = self.cols;
        // History rows to keep (see the module docs): a row becomes at
        // most `ceil(old_cols / cols)` rows.
        let keep = if cols < old_cols {
            self.history_limit.saturating_mul(old_cols.div_ceil(cols))
        } else {
            let cells = self.history_len().saturating_mul(old_cols);
            let cells = cells.saturating_mul(WIDENING_SLACK);
            self.max_history.max(cells.div_ceil(cols))
        };
        if cols > old_cols && self.history_len() > keep {
            let overflow = history_overflow(&self.lines, self.history_len(), old_cols, cols, keep);
            self.lines.drain(..overflow);
            self.dropped += overflow as u64;
            self.display_offset = self.display_offset.min(self.history_len());
        }

        let history = self.history_len();
        let cursor_idx = history + cursor.y;

        let mut lines = std::mem::take(&mut self.lines);
        // Blank rows below the cursor are padding, not text.
        let full_len = lines.len();
        while lines.len() > cursor_idx + 1 && lines.back().is_some_and(Row::is_blank) {
            lines.pop_back();
        }
        let bottom_anchored = lines.len() == full_len;

        // Anchors as (row index, column, anchor index), in row order.
        let mut pending: Vec<(usize, usize, usize)> = anchors
            .iter_mut()
            .enumerate()
            .filter_map(|(i, anchor)| {
                let p = anchor.take()?;
                let idx = usize::try_from(p.line.checked_sub(self.dropped)?).ok()?;
                (idx < lines.len()).then_some((idx, p.col, i))
            })
            .collect();
        pending.sort_unstable();

        let tracked = Tracked {
            cursor: *cursor,
            cursor_idx,
            screen_top_idx: history,
            viewport_top_idx: (self.display_offset > 0).then(|| history - self.display_offset),
            anchors: &pending,
        };
        let Rewrapped {
            mut out,
            cursor: new_cursor,
            screen_top: new_screen_top,
            viewport_top: new_viewport_top,
            anchors: mapped_anchors,
        } = if self.multicell {
            super::reflow_multicell::rewrap_multicell(lines, cols, &tracked)
        } else {
            rewrap_lines(lines, cols, &tracked)
        };

        let (cy, cx, pending) = new_cursor.unwrap_or((out.len().saturating_sub(1), 0, false));
        let len = out.len();
        let top = if bottom_anchored {
            len.saturating_sub(rows).min(cy)
        } else {
            let top = new_screen_top.unwrap_or(0).min(cy);
            if cy >= top + rows { cy + 1 - rows } else { top }
        };
        out.truncate(top + rows);
        while out.len() < top + rows {
            out.push(Row::new(cols));
        }

        for (which, r, col) in mapped_anchors {
            if r < out.len() {
                anchors[which] = Some(Point::new(self.dropped + r as u64, col));
            }
        }
        self.lines = VecDeque::from(out);
        self.cols = cols;
        self.rows = rows;
        cursor.x = cx;
        cursor.y = cy - top;
        cursor.pending_wrap = pending;
        let viewport_top = new_viewport_top.map(|v| self.dropped + v as u64);
        self.trim_history_to(keep);
        self.history_limit = self.max_history.max(self.history_len());
        self.restore_viewport(viewport_top);
    }
}

/// How many rows to drop from the front of `lines`, whose first `history`
/// rows are the history, so that the history rewrapped from `old` to
/// `new` columns takes at most `keep` rows: whole logical lines, oldest
/// first. A line of `k` rows takes at most about `ceil(k × old / new)`
/// rows.
fn history_overflow(
    lines: &VecDeque<Row>,
    history: usize,
    old: usize,
    new: usize,
    keep: usize,
) -> usize {
    let mut total = 0usize;
    let mut end = history;
    while end > 0 {
        let mut start = end - 1;
        while start > 0 && lines[start - 1].is_wrapped() {
            start -= 1;
        }
        let rows = (end - start).saturating_mul(old).div_ceil(new);
        total = total.saturating_add(rows);
        if total > keep {
            return end;
        }
        end = start;
    }
    0
}

/// The positions reflow keeps track of, as indices into the old lines.
pub(super) struct Tracked<'a> {
    /// The cursor (screen position).
    pub cursor: GridCursor,
    /// The cursor's line.
    pub cursor_idx: usize,
    /// The first screen line.
    pub screen_top_idx: usize,
    /// The first line of the viewport, if scrolled into history.
    pub viewport_top_idx: Option<usize>,
    /// Caller anchors as `(line, col, anchor index)`, sorted by line.
    pub anchors: &'a [(usize, usize, usize)],
}

/// The rewrapped lines and where the tracked positions went.
pub(super) struct Rewrapped {
    pub out: Vec<Row>,
    /// `(row, col, pending_wrap)`.
    pub cursor: Option<(usize, usize, bool)>,
    pub screen_top: Option<usize>,
    pub viewport_top: Option<usize>,
    /// The anchors' new places, `(anchor index, row, col)`. Anchors
    /// missing here are gone.
    pub anchors: Vec<(usize, usize, usize)>,
}

/// Rewrap the logical lines of `lines` to `cols`, one at a time.
fn rewrap_lines(lines: VecDeque<Row>, cols: usize, tracked: &Tracked<'_>) -> Rewrapped {
    let Tracked {
        cursor,
        cursor_idx,
        screen_top_idx,
        viewport_top_idx,
        anchors: pending,
    } = *tracked;
    let mut next_anchor = 0;
    let mut line_anchors: Vec<LineAnchor> = Vec::new();
    let mut mapped_anchors: Vec<(usize, usize, usize)> = Vec::new();

    let mut out: Vec<Row> = Vec::with_capacity(lines.len());
    let mut new_cursor = None;
    let mut new_screen_top = None;
    let mut new_viewport_top = None;
    let mut group: Vec<Row> = Vec::new();
    let mut scratch: Vec<Cell> = Vec::new();

    let mut start = 0;
    for (idx, row) in lines.into_iter().enumerate() {
        let continued = row.is_wrapped();
        group.push(row);
        if continued {
            continue;
        }
        line_anchors.clear();
        while let Some(&(a_idx, col, which)) = pending.get(next_anchor)
            && a_idx <= idx
        {
            line_anchors.push(LineAnchor {
                row: a_idx - start,
                col,
                which,
            });
            next_anchor += 1;
        }
        let points = LinePoints {
            cursor: (cursor_idx >= start && cursor_idx <= idx).then_some(cursor),
            cursor_row: cursor_idx.wrapping_sub(start),
            screen_top: (screen_top_idx >= start && screen_top_idx <= idx)
                .then(|| screen_top_idx - start),
            viewport_top: viewport_top_idx
                .filter(|&v| v >= start && v <= idx)
                .map(|v| v - start),
            anchors: &line_anchors,
        };
        let mapped = rewrap_line(
            &mut group,
            cols,
            &points,
            &mut out,
            &mut scratch,
            &mut mapped_anchors,
        );
        if let Some(c) = mapped.cursor {
            new_cursor = Some(c);
        }
        new_screen_top = new_screen_top.or(mapped.screen_top);
        new_viewport_top = new_viewport_top.or(mapped.viewport_top);
        group.clear();
        start = idx + 1;
    }
    // A trailing wrapped row with nothing after it (cannot normally
    // happen, as the last row ends any line).
    if !group.is_empty() {
        line_anchors.clear();
        line_anchors.extend(
            pending[next_anchor..]
                .iter()
                .map(|&(a_idx, col, which)| LineAnchor {
                    row: a_idx - start,
                    col,
                    which,
                }),
        );
        let points = LinePoints {
            cursor: (cursor_idx >= start).then_some(cursor),
            cursor_row: cursor_idx.wrapping_sub(start),
            screen_top: (screen_top_idx >= start).then(|| screen_top_idx - start),
            viewport_top: viewport_top_idx.filter(|&v| v >= start).map(|v| v - start),
            anchors: &line_anchors,
        };
        let mapped = rewrap_line(
            &mut group,
            cols,
            &points,
            &mut out,
            &mut scratch,
            &mut mapped_anchors,
        );
        new_cursor = new_cursor.or(mapped.cursor);
        new_screen_top = new_screen_top.or(mapped.screen_top);
        new_viewport_top = new_viewport_top.or(mapped.viewport_top);
    }
    Rewrapped {
        out,
        cursor: new_cursor,
        screen_top: new_screen_top,
        viewport_top: new_viewport_top,
        anchors: mapped_anchors,
    }
}

/// The tracked positions inside one logical line, relative to its first
/// row.
struct LinePoints<'a> {
    /// The cursor, if it is on this line.
    cursor: Option<GridCursor>,
    /// The cursor's row within the line (meaningful with `cursor`).
    cursor_row: usize,
    /// Row within the line that was the old screen top.
    screen_top: Option<usize>,
    /// Row within the line that was the old viewport top.
    viewport_top: Option<usize>,
    /// Caller anchors on this line.
    anchors: &'a [LineAnchor],
}

/// A caller anchor on a logical line.
#[derive(Debug, Clone, Copy)]
struct LineAnchor {
    /// Row within the line.
    row: usize,
    col: usize,
    /// Index into the caller's anchors.
    which: usize,
}

/// Where the tracked positions of a line went, as indices into the output
/// rows.
#[derive(Default)]
struct MappedPoints {
    /// `(row, col, pending_wrap)`.
    cursor: Option<(usize, usize, bool)>,
    screen_top: Option<usize>,
    viewport_top: Option<usize>,
}

/// Rewrap the logical line made of `group` (consumed) to `cols`, appending
/// the new rows to `out` and the new positions of the line's anchors,
/// `(anchor index, row in out, col)`, to `anchors_out`.
fn rewrap_line(
    group: &mut [Row],
    cols: usize,
    points: &LinePoints<'_>,
    out: &mut Vec<Row>,
    scratch: &mut Vec<Cell>,
    anchors_out: &mut Vec<(usize, usize, usize)>,
) -> MappedPoints {
    let mut mapped = MappedPoints::default();

    // Fast path: a single row whose text fits the new width is kept as is.
    if let [row] = group {
        let mut need = row.content_len();
        if let Some(c) = points.cursor {
            need = need.max(c.x + 1);
        }
        if need <= cols {
            let mut row = std::mem::replace(row, Row::new(0));
            row.resize(cols, &Cell::default());
            row.flags.remove(RowFlags::WRAPPED);
            let r = out.len();
            out.push(row);
            mapped.screen_top = points.screen_top.map(|_| r);
            mapped.viewport_top = points.viewport_top.map(|_| r);
            mapped.cursor = points
                .cursor
                .map(|c| place_cursor(r, c.x, c.pending_wrap, cols));
            for a in points.anchors {
                anchors_out.push((a.which, r, a.col.min(cols - 1)));
            }
            return mapped;
        }
    }

    // Every row of the line shows when it was last written to.
    let time = group.iter().map(Row::time).max().unwrap_or(0);

    // Collect the line's cells. Offsets count the collected cells.
    scratch.clear();
    let mut cursor_off = None;
    let mut screen_top_off = None;
    let mut viewport_top_off = None;
    // Extra row flags (beyond WRAPPED) and the offset of their row start.
    let mut row_flags: Vec<(usize, RowFlags)> = Vec::new();
    // Anchors on collected cells: (offset, anchor index); anchors past
    // the text: (columns past it, anchor index).
    let mut anchor_offs: Vec<(usize, usize)> = Vec::new();
    let mut anchors_past: Vec<(usize, usize)> = Vec::new();
    let last = group.len() - 1;
    for (k, row) in group.iter_mut().enumerate() {
        let mut take = if k == last {
            row.content_len()
        } else {
            row.len()
        };
        let cursor_here = points.cursor.filter(|_| points.cursor_row == k);
        if let Some(c) = cursor_here {
            take = take.max(c.x + 1).min(row.len());
        }
        let start = scratch.len();
        if points.screen_top == Some(k) {
            screen_top_off = Some(start);
        }
        if points.viewport_top == Some(k) {
            viewport_top_off = Some(start);
        }
        let extra = row.flags - RowFlags::WRAPPED;
        if !extra.is_empty() {
            row_flags.push((start, extra));
        }
        for a in points.anchors.iter().filter(|a| a.row == k) {
            if a.col < take {
                // The offset of the cell, or of the next collected one for
                // a skipped leading wide spacer.
                let skipped = row.cells[..a.col]
                    .iter()
                    .filter(|c| c.flags.contains(CellFlags::LEADING_WIDE_SPACER))
                    .count();
                anchor_offs.push((start + a.col - skipped, a.which));
            } else {
                anchors_past.push((a.col - take, a.which));
            }
        }
        let cells = std::mem::take(&mut row.cells);
        for (x, cell) in cells.into_iter().take(take).enumerate() {
            if let Some(c) = cursor_here
                && c.x == x
            {
                cursor_off = Some(scratch.len());
            }
            if cell.flags.contains(CellFlags::LEADING_WIDE_SPACER) {
                continue;
            }
            scratch.push(cell);
        }
    }
    // Anchors on the last cells (leading spacers at the very end) map
    // past the text.
    let total = scratch.len();
    anchor_offs.retain(|&(off, which)| {
        if off >= total {
            anchors_past.push((off - total, which));
        }
        off < total
    });

    // Lay them out at the new width.
    let first = out.len();
    let mut row = Row::new(cols);
    let mut x = 0;
    let mut wide_col = 0;
    let mut flag_index = 0;
    let mut cursor_at = None;
    let mut map = |off: usize, r: usize, col: usize, mapped: &mut MappedPoints| {
        if screen_top_off == Some(off) {
            mapped.screen_top = Some(r);
        }
        if viewport_top_off == Some(off) {
            mapped.viewport_top = Some(r);
        }
        if cursor_off == Some(off) {
            cursor_at = Some((r, col));
        }
        for &(a_off, which) in &anchor_offs {
            if a_off == off {
                anchors_out.push((which, r, col));
            }
        }
    };
    for (off, mut cell) in scratch.drain(..).enumerate() {
        if cell.flags.contains(CellFlags::WIDE_SPACER) {
            // Recreated next to its wide character; only map positions.
            let col = (wide_col + 1).min(cols - 1);
            map(off, out.len(), col, &mut mapped);
            continue;
        }
        let mut width = if cell.flags.contains(CellFlags::WIDE) {
            2
        } else {
            1
        };
        if width > cols {
            // Only possible with a one-column grid.
            cell.clear_text();
            width = 1;
        }
        if x + width > cols {
            if x < cols {
                *row.cell_mut(x) = Cell {
                    flags: CellFlags::LEADING_WIDE_SPACER,
                    ..Cell::default()
                };
            }
            row.flags.insert(RowFlags::WRAPPED);
            out.push(std::mem::replace(&mut row, Row::new(cols)));
            x = 0;
        }
        while flag_index < row_flags.len() && row_flags[flag_index].0 <= off {
            row.flags.insert(row_flags[flag_index].1);
            flag_index += 1;
        }
        map(off, out.len(), x, &mut mapped);
        if width == 2 {
            *row.cell_mut(x + 1) = Cell {
                c: ' ',
                fg: cell.fg,
                bg: cell.bg,
                flags: (cell.flags - CellFlags::WIDE) | CellFlags::WIDE_SPACER,
                underline: cell.underline,
                extra: None,
            };
            wide_col = x;
        }
        *row.cell_mut(x) = cell;
        x += width;
    }
    for &(_, flags) in &row_flags[flag_index..] {
        row.flags.insert(flags);
    }
    let last_row = out.len();
    out.push(row);
    for row in &mut out[first..] {
        row.time = time;
    }

    // Positions past the collected text (blank rows) land on the last row.
    mapped.screen_top = mapped.screen_top.or(points.screen_top.map(|_| last_row));
    mapped.viewport_top = mapped
        .viewport_top
        .or(points.viewport_top.map(|_| last_row));
    if let Some(c) = points.cursor {
        let (r, col) = cursor_at.unwrap_or((last_row, x.min(cols - 1)));
        mapped.cursor = Some(place_cursor(r, col, c.pending_wrap, cols));
    }
    for (past, which) in anchors_past {
        anchors_out.push((which, last_row, (x + past).min(cols - 1)));
    }
    debug_assert!(out.len() > first);
    mapped
}

/// The cursor on the cell at `(row, col)`; with a pending wrap it was
/// past that cell.
pub(super) fn place_cursor(
    row: usize,
    col: usize,
    pending_wrap: bool,
    cols: usize,
) -> (usize, usize, bool) {
    if !pending_wrap {
        (row, col.min(cols - 1), false)
    } else if col + 1 >= cols {
        (row, cols - 1, true)
    } else {
        (row, col + 1, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Write `s` at the start of screen row `y`; `>` marks a wide
    /// character's spacer, `<` a leading wide spacer.
    fn write(grid: &mut Grid, y: usize, s: &str, wrapped: bool) {
        let row = grid.row_mut(y);
        for (cell, c) in row.cells_mut().iter_mut().zip(s.chars()) {
            match c {
                '>' => {
                    cell.c = ' ';
                    cell.flags = CellFlags::WIDE_SPACER;
                }
                '<' => cell.flags = CellFlags::LEADING_WIDE_SPACER,
                c => {
                    cell.c = c;
                    if !c.is_ascii() {
                        cell.flags = CellFlags::WIDE;
                    }
                }
            }
        }
        row.flags.set(RowFlags::WRAPPED, wrapped);
    }

    fn resize(
        grid: &mut Grid,
        cols: usize,
        rows: usize,
        cursor_y: usize,
        anchors: &mut [Option<Point>],
    ) {
        let mut cursor = GridCursor {
            x: 0,
            y: cursor_y,
            pending_wrap: false,
        };
        grid.resize(cols, rows, true, &mut cursor, anchors);
    }

    fn char_at(grid: &Grid, p: Point) -> char {
        grid.line(p.line).map_or('?', |r| r.cells()[p.col].c)
    }

    #[test]
    fn anchors_follow_text_when_narrowing() {
        let mut g = Grid::new(10, 3, 100);
        write(&mut g, 0, "abcdefgh", false);
        let mut anchors = [Some(Point::new(0, 6)), Some(Point::new(0, 1))];
        resize(&mut g, 4, 3, 0, &mut anchors);
        assert_eq!(anchors, [Some(Point::new(1, 2)), Some(Point::new(0, 1))]);
        assert_eq!(char_at(&g, anchors[0].unwrap()), 'g');
    }

    #[test]
    fn anchors_follow_text_when_widening() {
        let mut g = Grid::new(4, 3, 100);
        write(&mut g, 0, "abcd", true);
        write(&mut g, 1, "efgh", false);
        write(&mut g, 2, "ij", false);
        let mut anchors = [Some(Point::new(1, 1)), Some(Point::new(2, 1))];
        resize(&mut g, 8, 3, 2, &mut anchors);
        assert_eq!(char_at(&g, anchors[0].unwrap()), 'f');
        assert_eq!(char_at(&g, anchors[1].unwrap()), 'j');
        let top = g.screen_top_line();
        assert_eq!(anchors[1], Some(Point::new(top + 1, 1)));
    }

    #[test]
    fn anchors_past_the_text_stay_past_it() {
        let mut g = Grid::new(10, 3, 100);
        write(&mut g, 0, "abcdef", false);
        let mut anchors = [Some(Point::new(0, 8)), Some(Point::new(0, 9))];
        resize(&mut g, 4, 3, 0, &mut anchors);
        // "abcd" / "ef": two columns past "f" is column 4, clamped.
        assert_eq!(anchors, [Some(Point::new(1, 3)), Some(Point::new(1, 3))]);
        let mut g = Grid::new(10, 3, 100);
        write(&mut g, 0, "abcdef", false);
        let mut anchors = [Some(Point::new(0, 7))];
        resize(&mut g, 5, 3, 0, &mut anchors);
        assert_eq!(anchors, [Some(Point::new(1, 2))]);
    }

    #[test]
    fn anchors_on_wide_characters() {
        let mut g = Grid::new(5, 3, 100);
        write(&mut g, 0, "abcd<", true);
        write(&mut g, 1, "漢>x", false);
        let mut anchors = [
            Some(Point::new(0, 4)),
            Some(Point::new(1, 0)),
            Some(Point::new(1, 1)),
            Some(Point::new(1, 2)),
        ];
        resize(&mut g, 10, 3, 1, &mut anchors);
        let line = anchors[1].unwrap().line;
        assert_eq!(
            anchors,
            [
                Some(Point::new(line, 4)),
                Some(Point::new(line, 4)),
                Some(Point::new(line, 5)),
                Some(Point::new(line, 6)),
            ]
        );
        assert_eq!(char_at(&g, anchors[3].unwrap()), 'x');
    }

    #[test]
    fn anchors_on_dropped_rows_are_cleared() {
        let mut g = Grid::new(10, 3, 1);
        write(&mut g, 0, "abc", false);
        // Blank rows below the cursor are dropped.
        let mut anchors = [Some(Point::new(2, 3)), Some(Point::new(0, 1))];
        resize(&mut g, 5, 3, 0, &mut anchors);
        assert_eq!(anchors, [None, Some(Point::new(0, 1))]);
    }

    #[test]
    fn anchors_trimmed_from_history_are_cleared() {
        let mut g = Grid::new(4, 2, 0);
        write(&mut g, 0, "abcd", false);
        write(&mut g, 1, "efgh", false);
        let mut anchors = [Some(Point::new(0, 0)), Some(Point::new(1, 1))];
        resize(&mut g, 2, 2, 1, &mut anchors);
        // "ab" "cd" "ef" "gh": without history only "ef" "gh" are left.
        assert_eq!(anchors[0], None);
        assert_eq!(char_at(&g, anchors[1].unwrap()), 'f');
    }

    #[test]
    fn anchors_without_reflow_are_clamped() {
        let mut g = Grid::new(10, 3, 100);
        write(&mut g, 0, "abcdefgh", false);
        let mut anchors = [Some(Point::new(0, 8)), Some(Point::new(7, 0))];
        let mut cursor = GridCursor::default();
        g.resize(4, 3, false, &mut cursor, &mut anchors);
        assert_eq!(anchors, [Some(Point::new(0, 3)), None]);
    }

    /// Reflow keeps history rows as they are when their text fits: one
    /// more column must not double the scrollback's memory, and going
    /// back to a much narrower width gives it back.
    #[test]
    fn reflow_keeps_row_memory_tight() {
        let mut g = Grid::new(100, 4, 1000);
        for _ in 0..1000 {
            write(&mut g, 3, "some text", false);
            g.scroll_up(0, 3, 1, &Cell::default(), true);
        }
        let capacity = |g: &Grid| -> usize { g.lines.iter().map(|r| r.cells.capacity()).sum() };
        let lines = g.lines.len();
        assert_eq!(capacity(&g), lines * 100);
        resize(&mut g, 101, 4, 3, &mut []);
        assert!(capacity(&g) <= lines * 101, "{}", capacity(&g));
        resize(&mut g, 100, 4, 3, &mut []);
        resize(&mut g, 40, 4, 3, &mut []);
        assert!(capacity(&g) <= lines * 50, "{}", capacity(&g));
    }

    #[test]
    fn anchors_survive_height_changes() {
        let mut g = Grid::new(4, 3, 100);
        write(&mut g, 0, "a", false);
        write(&mut g, 1, "b", false);
        write(&mut g, 2, "c", false);
        let mut anchors = [Some(Point::new(0, 0)), Some(Point::new(2, 0))];
        let mut cursor = GridCursor {
            x: 0,
            y: 2,
            pending_wrap: false,
        };
        g.resize(4, 2, true, &mut cursor, &mut anchors);
        assert_eq!(anchors, [Some(Point::new(0, 0)), Some(Point::new(2, 0))]);
        assert_eq!(char_at(&g, Point::new(0, 0)), 'a');
    }
}
