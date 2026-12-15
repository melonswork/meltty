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

use std::collections::VecDeque;

use super::Grid;
use crate::cell::{Cell, CellFlags};
use crate::row::{Row, RowFlags};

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
    /// and move `cursor` along with its text.
    pub(crate) fn resize(
        &mut self,
        cols: usize,
        rows: usize,
        reflow: bool,
        cursor: &mut GridCursor,
    ) {
        self.resize_with_anchors(cols, rows, reflow, cursor, &mut []);
    }

    /// [`resize`](Grid::resize), also moving `anchors` (absolute lines that
    /// things such as image placements are anchored to) with their text.
    /// Only a reflow renumbers lines; anchors on lines that are not stored
    /// are left alone.
    pub(crate) fn resize_with_anchors(
        &mut self,
        cols: usize,
        rows: usize,
        reflow: bool,
        cursor: &mut GridCursor,
        anchors: &mut [u64],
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
            self.resize_simple(cols, rows, reflow, cursor);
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
    fn reflow(&mut self, cols: usize, rows: usize, cursor: &mut GridCursor, anchors: &mut [u64]) {
        let history = self.history_len();
        let cursor_idx = history + cursor.y;
        let screen_top_idx = history;
        let viewport_top_idx = (self.display_offset > 0).then(|| history - self.display_offset);

        let mut lines = std::mem::take(&mut self.lines);
        // Blank rows below the cursor are padding, not text.
        let full_len = lines.len();
        while lines.len() > cursor_idx + 1 && lines.back().is_some_and(Row::is_blank) {
            lines.pop_back();
        }
        let bottom_anchored = lines.len() == full_len;
        // Anchors on stored lines, as (index, slot in `anchors`), in order.
        let mut tracked: Vec<(usize, usize)> = anchors
            .iter()
            .enumerate()
            .filter_map(|(slot, &line)| {
                let idx = usize::try_from(line.checked_sub(self.dropped)?).ok()?;
                (idx < full_len).then_some((idx, slot))
            })
            .collect();
        tracked.sort_unstable();
        let mut next_tracked = 0;
        let mut line_anchors: Vec<(usize, usize)> = Vec::new();
        // (slot, new index) of every tracked anchor.
        let mut moved: Vec<(usize, usize)> = Vec::new();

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
            while let Some(&(i, slot)) = tracked.get(next_tracked)
                && i <= idx
            {
                line_anchors.push((i - start, slot));
                next_tracked += 1;
            }
            let points = LinePoints {
                cursor: (cursor_idx >= start && cursor_idx <= idx).then_some(*cursor),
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
                &mut moved,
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
            let end = start + group.len();
            while let Some(&(i, slot)) = tracked.get(next_tracked)
                && i < end
            {
                line_anchors.push((i - start, slot));
                next_tracked += 1;
            }
            let points = LinePoints {
                cursor: (cursor_idx >= start).then_some(*cursor),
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
                &mut moved,
            );
            new_cursor = new_cursor.or(mapped.cursor);
            new_screen_top = new_screen_top.or(mapped.screen_top);
            new_viewport_top = new_viewport_top.or(mapped.viewport_top);
            start = end;
        }
        // Anchors on the blank rows dropped below the cursor keep their
        // distance to the last line.
        let rewrapped = out.len();
        for &(i, slot) in &tracked[next_tracked..] {
            let below = i.saturating_sub(start.saturating_sub(1));
            moved.push((slot, (rewrapped.saturating_sub(1)).saturating_add(below)));
        }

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

        let last = out.len() - 1;
        for (slot, idx) in moved {
            anchors[slot] = self.dropped + idx.min(last) as u64;
        }
        self.lines = VecDeque::from(out);
        self.cols = cols;
        self.rows = rows;
        cursor.x = cx;
        cursor.y = cy - top;
        cursor.pending_wrap = pending;
        let viewport_top = new_viewport_top.map(|v| self.dropped + v as u64);
        self.trim_history();
        self.restore_viewport(viewport_top);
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
    /// Anchored rows: (row within the line, slot).
    anchors: &'a [(usize, usize)],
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
/// the new rows to `out` and the (slot, new index) of anchored rows to
/// `moved`.
fn rewrap_line(
    group: &mut [Row],
    cols: usize,
    points: &LinePoints<'_>,
    out: &mut Vec<Row>,
    scratch: &mut Vec<Cell>,
    moved: &mut Vec<(usize, usize)>,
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
            moved.extend(points.anchors.iter().map(|&(_, slot)| (slot, r)));
            mapped.screen_top = points.screen_top.map(|_| r);
            mapped.viewport_top = points.viewport_top.map(|_| r);
            mapped.cursor = points
                .cursor
                .map(|c| place_cursor(r, c.x, c.pending_wrap, cols));
            return mapped;
        }
    }

    // Collect the line's cells. Offsets count the collected cells.
    scratch.clear();
    let mut cursor_off = None;
    let mut screen_top_off = None;
    let mut viewport_top_off = None;
    // Anchored rows: (slot, offset of the row start, new row once known).
    let mut anchor_offs: Vec<(usize, usize, Option<usize>)> = Vec::new();
    // Extra row flags (beyond WRAPPED) and the offset of their row start.
    let mut row_flags: Vec<(usize, RowFlags)> = Vec::new();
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
        for &(_, slot) in points.anchors.iter().filter(|a| a.0 == k) {
            anchor_offs.push((slot, start, None));
        }
        let extra = row.flags - RowFlags::WRAPPED;
        if !extra.is_empty() {
            row_flags.push((start, extra));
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
        for anchor in &mut anchor_offs {
            if anchor.1 == off && anchor.2.is_none() {
                anchor.2 = Some(r);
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

    // Positions past the collected text (blank rows) land on the last row.
    moved.extend(
        anchor_offs
            .iter()
            .map(|&(slot, _, r)| (slot, r.unwrap_or(last_row))),
    );
    mapped.screen_top = mapped.screen_top.or(points.screen_top.map(|_| last_row));
    mapped.viewport_top = mapped
        .viewport_top
        .or(points.viewport_top.map(|_| last_row));
    if let Some(c) = points.cursor {
        let (r, col) = cursor_at.unwrap_or((last_row, x.min(cols - 1)));
        mapped.cursor = Some(place_cursor(r, col, c.pending_wrap, cols));
    }
    debug_assert!(out.len() > first);
    mapped
}

/// The cursor on the cell at `(row, col)`; with a pending wrap it was
/// past that cell.
fn place_cursor(row: usize, col: usize, pending_wrap: bool, cols: usize) -> (usize, usize, bool) {
    if !pending_wrap {
        (row, col.min(cols - 1), false)
    } else if col + 1 >= cols {
        (row, cols - 1, true)
    } else {
        (row, col + 1, false)
    }
}
