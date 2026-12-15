//! Reflow of grids holding multicell characters (kitty text sizing).
//!
//! Like kitty: the logical lines are rewrapped cell by cell into
//! destination rows, but a multicell character moves as a unit. When the
//! first row of a character is placed, its lower rows are copied into
//! the destination rows below at the same columns ("pending" rows, which
//! become the next destination rows); text placed later skips the cells
//! they occupy. The lower rows in the source are skipped. Characters that
//! are incomplete (rows scrolled out of the scrollback or off the bottom
//! of the screen) or wider than the new width are dropped.

use std::collections::VecDeque;

use super::resize::{Rewrapped, Tracked, place_cursor};
use crate::cell::{Cell, CellFlags};
use crate::row::{Row, RowFlags};

/// Whether the multicell character with its top-left cell at `(x, idx)`
/// of `lines` has all its cells.
fn is_complete(lines: &[Row], idx: usize, x: usize) -> bool {
    let reference = &lines[idx].cells[x];
    let Some(m) = reference.multicell() else {
        return false;
    };
    (0..m.rows()).all(|by| {
        lines.get(idx + by).is_some_and(|row| {
            row.cells.get(x..x + m.cols()).is_some_and(|cells| {
                cells.iter().enumerate().all(|(bx, c)| {
                    reference.same_multicell_char(c)
                        && c.multicell()
                            .is_some_and(|cm| usize::from(cm.x) == bx && usize::from(cm.y) == by)
                })
            })
        })
    })
}

/// The destination of the rewrap.
struct Dest {
    cols: usize,
    out: Vec<Row>,
    /// The row being filled; it becomes `out[out.len()]`.
    row: Row,
    /// The next column in `row`.
    x: usize,
    /// Rows after `row`, already holding lower rows of characters.
    pending: VecDeque<Row>,
    /// Row flags of the source row waiting for its first cell.
    flags: RowFlags,
}

impl Dest {
    /// Index of `row` in the output.
    fn y(&self) -> usize {
        self.out.len()
    }

    /// Finish `row` (soft-wrapped if `continued`) and start the next.
    fn next_row(&mut self, continued: bool) {
        if continued {
            self.row.flags.insert(RowFlags::WRAPPED);
        }
        let next = self
            .pending
            .pop_front()
            .unwrap_or_else(|| Row::new(self.cols));
        self.out.push(std::mem::replace(&mut self.row, next));
        self.x = 0;
    }

    /// Move to the first place, from the current one on, where `width`
    /// cells are free (`width` must fit in a row).
    fn find_space(&mut self, width: usize) {
        loop {
            while self.x + width <= self.cols {
                let taken = self.row.cells[self.x..self.x + width]
                    .iter()
                    .position(|c| c.multicell().is_some());
                match taken {
                    None => return,
                    Some(i) => {
                        let at = self.x + i;
                        let m = self.row.cells[at].multicell().unwrap_or_default();
                        self.x = at + m.cols().saturating_sub(usize::from(m.x)).max(1);
                    }
                }
            }
            // The rest of the row is not part of the text.
            let start = self.x.min(self.cols);
            for cell in self.row.cells_mut_range(start..self.cols) {
                if cell.is_default() {
                    cell.flags.insert(CellFlags::LEADING_WIDE_SPACER);
                }
            }
            self.next_row(true);
        }
    }

    /// Put `cell` at the current place (found with `find_space`).
    fn put(&mut self, cell: Cell) {
        let flags = std::mem::take(&mut self.flags);
        self.row.flags.insert(flags);
        *self.row.cell_mut(self.x) = cell;
        self.x += 1;
    }
}

/// Rewrap `lines` (holding multicell characters) to `cols`. Caller
/// anchors are not mapped: they are dropped.
pub(super) fn rewrap_multicell(
    lines: VecDeque<Row>,
    cols: usize,
    tracked: &Tracked<'_>,
) -> Rewrapped {
    let lines = Vec::from(lines);
    let mut d = Dest {
        cols,
        out: Vec::with_capacity(lines.len()),
        row: Row::new(cols),
        x: 0,
        pending: VecDeque::new(),
        flags: RowFlags::empty(),
    };
    let mut cursor = None;
    let mut screen_top = None;
    let mut viewport_top = None;
    let c = tracked.cursor;
    // Where the last wide character went, for the cursor on its spacer.
    let mut wide_at = (0, 0);

    let mut continued = false;
    for (idx, row) in lines.iter().enumerate() {
        if idx > 0 && !continued {
            d.next_row(false);
        }
        continued = row.is_wrapped();
        d.flags = row.flags - RowFlags::WRAPPED;
        // Trailing blanks and lower rows of characters are not text to
        // flow: lower rows go with their first row.
        let mut limit = if continued {
            row.len()
        } else {
            row.cells[..row.content_len()]
                .iter()
                .rposition(|c| !c.is_blank() && !c.multicell().is_some_and(|m| m.y > 0))
                .map_or(0, |i| i + 1)
        };
        let cursor_here = idx == tracked.cursor_idx;
        if cursor_here {
            limit = limit.max(c.x + 1).min(row.len());
        }
        // The first cell of the row decides where the row starts.
        let mut start_pending = true;
        let mut x = 0;
        while x < limit {
            let cell = &row.cells[x];
            let skipped_cursor = cursor_here && c.x == x && cursor.is_none();
            if let Some(m) = cell.multicell() {
                let width = m.cols();
                let placeable = m.is_origin() && width <= cols && is_complete(&lines, idx, x);
                if !placeable {
                    // Lower rows were placed with their first row; the rest
                    // is dropped.
                    if skipped_cursor {
                        cursor = Some(place_cursor(d.y(), d.x, false, cols));
                    }
                    x += 1;
                    continue;
                }
                d.find_space(width);
                if start_pending {
                    start_pending = false;
                    screen_top = screen_top.or((idx == tracked.screen_top_idx).then(|| d.y()));
                    viewport_top =
                        viewport_top.or((Some(idx) == tracked.viewport_top_idx).then(|| d.y()));
                }
                let dx = d.x;
                for by in 1..m.rows() {
                    while d.pending.len() < by {
                        d.pending.push_back(Row::new(cols));
                    }
                    let src = &lines[idx + by].cells[x..x + width];
                    d.pending[by - 1]
                        .cells_mut_range(dx..dx + width)
                        .clone_from_slice(src);
                    if idx + by == tracked.cursor_idx && (x..x + width).contains(&c.x) {
                        cursor = Some(place_cursor(d.y() + by, dx + c.x - x, c.pending_wrap, cols));
                    }
                }
                if cursor_here && (x..x + width).contains(&c.x) {
                    cursor = Some(place_cursor(d.y(), dx + c.x - x, c.pending_wrap, cols));
                }
                for cell in &row.cells[x..x + width] {
                    d.put(cell.clone());
                }
                x += width;
                continue;
            }
            if cell.flags.contains(CellFlags::LEADING_WIDE_SPACER) {
                if skipped_cursor {
                    cursor = Some(place_cursor(d.y(), d.x, false, cols));
                }
                x += 1;
                continue;
            }
            if cell.flags.contains(CellFlags::WIDE_SPACER) {
                // Recreated next to its wide character.
                if skipped_cursor {
                    let (wy, wx) = wide_at;
                    cursor = Some(place_cursor(
                        wy,
                        (wx + 1).min(cols - 1),
                        c.pending_wrap,
                        cols,
                    ));
                }
                x += 1;
                continue;
            }
            let mut cell = cell.clone();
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
            d.find_space(width);
            if start_pending {
                start_pending = false;
                screen_top = screen_top.or((idx == tracked.screen_top_idx).then(|| d.y()));
                viewport_top =
                    viewport_top.or((Some(idx) == tracked.viewport_top_idx).then(|| d.y()));
            }
            if cursor_here && c.x == x {
                cursor = Some(place_cursor(d.y(), d.x, c.pending_wrap, cols));
            }
            if width == 2 {
                wide_at = (d.y(), d.x);
                let spacer = Cell {
                    c: ' ',
                    fg: cell.fg,
                    bg: cell.bg,
                    flags: (cell.flags - CellFlags::WIDE) | CellFlags::WIDE_SPACER,
                    underline: cell.underline,
                    extra: None,
                };
                d.put(cell);
                d.put(spacer);
            } else {
                d.put(cell);
            }
            x += 1;
        }
        // Rows without cells of their own.
        if start_pending {
            screen_top = screen_top.or((idx == tracked.screen_top_idx).then(|| d.y()));
            viewport_top = viewport_top.or((Some(idx) == tracked.viewport_top_idx).then(|| d.y()));
        }
        let flags = std::mem::take(&mut d.flags);
        d.row.flags.insert(flags);
        if cursor_here && cursor.is_none() {
            cursor = Some(place_cursor(d.y(), d.x.min(cols - 1), false, cols));
        }
    }
    // The last row and the lower rows of characters below it.
    while !d.pending.is_empty() {
        d.next_row(false);
    }
    d.out.push(d.row);
    Rewrapped {
        out: d.out,
        cursor,
        screen_top,
        viewport_top,
        anchors: Vec::new(),
    }
}
