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
//!
//! Caller anchors move like in `rewrap_lines`: with the cell they are on
//! (anchors on any row of a character move with it), to the next placed
//! cell from a cell that is not placed, or as far past the end of the
//! text as they were.

use std::collections::VecDeque;
use std::ops::Range;

use super::resize::{Rewrapped, Tracked, place_cursor};
use crate::cell::{Cell, CellFlags, OwnedCell};
use crate::row::{Row, RowFlags};

/// Whether the multicell character with its top-left cell at `(x, idx)`
/// of `lines` has all its cells.
fn is_complete(lines: &[Row], idx: usize, x: usize) -> bool {
    let reference = lines[idx].cell(x);
    let Some(m) = reference.multicell() else {
        return false;
    };
    (0..m.rows()).all(|by| {
        lines.get(idx + by).is_some_and(|row| {
            x + m.cols() <= row.len()
                && (0..m.cols()).all(|bx| {
                    let c = row.cell(x + bx);
                    reference.same_multicell_char(c)
                        && c.multicell()
                            .is_some_and(|cm| usize::from(cm.x) == bx && usize::from(cm.y) == by)
                })
        })
    })
}

/// Caller anchors during the rewrap.
struct Anchors<'a> {
    /// `(line, col, anchor index)`, sorted.
    sorted: &'a [(usize, usize, usize)],
    /// Whether each of `sorted` has its new place (or is waiting for it).
    done: Vec<bool>,
    /// Indices into `sorted` waiting for the next placed cell.
    waiting: Vec<usize>,
    /// New places, `(anchor index, row, col)`.
    out: Vec<(usize, usize, usize)>,
}

impl<'a> Anchors<'a> {
    fn new(sorted: &'a [(usize, usize, usize)]) -> Self {
        Anchors {
            sorted,
            done: vec![false; sorted.len()],
            waiting: Vec::new(),
            out: Vec::new(),
        }
    }

    /// Indices into `sorted` of the anchors on `line` in `cols`.
    fn on(&self, line: usize, cols: Range<usize>) -> Range<usize> {
        let at = |col| {
            self.sorted
                .partition_point(|&(l, c, _)| (l, c) < (line, col))
        };
        at(cols.start)..at(cols.end)
    }

    /// Move the anchors on `line` in `cols` that have no new place yet to
    /// the same columns from `(row, col)` on.
    fn place(&mut self, line: usize, cols: Range<usize>, row: usize, col: usize) {
        for i in self.on(line, cols.clone()) {
            if !self.done[i] {
                self.done[i] = true;
                let (_, c, which) = self.sorted[i];
                self.out.push((which, row, col + c - cols.start));
            }
        }
    }

    /// The anchors on `(line, col)` go to the next placed cell.
    fn wait(&mut self, line: usize, col: usize) {
        for i in self.on(line, col..col + 1) {
            if !self.done[i] {
                self.done[i] = true;
                self.waiting.push(i);
            }
        }
    }

    /// Place the waiting anchors at `(row, col)`.
    fn arrive(&mut self, row: usize, col: usize) {
        for i in self.waiting.drain(..) {
            self.out.push((self.sorted[i].2, row, col));
        }
    }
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
    /// When the logical line being placed was last written to: every
    /// row it takes gets it.
    time: u32,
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
        self.row.time = self.time;
        self.out.push(std::mem::replace(&mut self.row, next));
        self.x = 0;
    }

    /// Move to the first place, from the current one on, where `width`
    /// cells are free (`width` must fit in a row).
    fn find_space(&mut self, width: usize) {
        loop {
            while self.x + width <= self.cols {
                let taken = (self.x..self.x + width).find(|&x| {
                    self.row.cells[x].has_extra() && self.row.cell(x).multicell().is_some()
                });
                match taken {
                    None => return,
                    Some(at) => {
                        let m = self.row.cell(at).multicell().unwrap_or_default();
                        self.x = at + m.cols().saturating_sub(usize::from(m.x)).max(1);
                    }
                }
            }
            // The rest of the row is not part of the text.
            // (Cells of the characters placed below keep their data.)
            for x in self.x.min(self.cols)..self.cols {
                if self.row.cells[x].is_default() {
                    self.row
                        .cell_flags_mut(x)
                        .insert(CellFlags::LEADING_WIDE_SPACER);
                }
            }
            self.next_row(true);
        }
    }

    /// Put `cell` at the current place (found with `find_space`).
    fn put(&mut self, cell: OwnedCell) {
        let flags = std::mem::take(&mut self.flags);
        self.row.flags.insert(flags);
        self.row.put(self.x, cell);
        self.x += 1;
    }
}

/// For each row, the newest [`Row::time`] of the logical line it is in.
fn line_times(lines: &[Row]) -> Vec<u32> {
    let mut times = vec![0; lines.len()];
    let mut start = 0;
    for (i, row) in lines.iter().enumerate() {
        if !row.is_wrapped() || i + 1 == lines.len() {
            let newest = lines[start..=i].iter().map(Row::time).max().unwrap_or(0);
            times[start..=i].fill(newest);
            start = i + 1;
        }
    }
    times
}

/// Rewrap `lines` (holding multicell characters) to `cols`.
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
        time: 0,
    };
    let line_times = line_times(&lines);
    let mut cursor = None;
    let mut screen_top = None;
    let mut viewport_top = None;
    let c = tracked.cursor;
    // Where the last wide character went, for the cursor on its spacer.
    let mut wide_at = (0, 0);
    let mut anchors = Anchors::new(tracked.anchors);

    let mut continued = false;
    for (idx, row) in lines.iter().enumerate() {
        if idx > 0 && !continued {
            d.next_row(false);
        }
        if idx == 0 || !continued {
            d.time = line_times[idx];
        }
        continued = row.is_wrapped();
        d.flags = row.flags - RowFlags::WRAPPED;
        // Trailing blanks and lower rows of characters are not text to
        // flow: lower rows go with their first row.
        let mut limit = if continued {
            row.len()
        } else {
            row.iter()
                .take(row.content_len())
                .rposition(|c| !c.is_blank() && !c.multicell().is_some_and(|m| m.y > 0))
                .map_or(0, |i| i + 1)
        };
        let cursor_here = idx == tracked.cursor_idx;
        if cursor_here {
            limit = limit.max(c.x + 1).min(row.len());
        }
        let anchored = !anchors.on(idx, 0..usize::MAX).is_empty();
        // The first cell of the row decides where the row starts.
        let mut start_pending = true;
        let mut x = 0;
        while x < limit {
            let cell = row.cell(x);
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
                    if anchored {
                        anchors.wait(idx, x);
                    }
                    x += 1;
                    continue;
                }
                d.find_space(width);
                if anchored || !anchors.waiting.is_empty() {
                    anchors.arrive(d.y(), d.x);
                    anchors.place(idx, x..x + width, d.y(), d.x);
                }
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
                    let lower = &mut d.pending[by - 1];
                    lower.multicell = true;
                    lower.copy_from(dx, &lines[idx + by], x..x + width);
                    if idx + by == tracked.cursor_idx && (x..x + width).contains(&c.x) {
                        cursor = Some(place_cursor(d.y() + by, dx + c.x - x, c.pending_wrap, cols));
                    }
                    anchors.place(idx + by, x..x + width, d.y() + by, dx);
                }
                if cursor_here && (x..x + width).contains(&c.x) {
                    cursor = Some(place_cursor(d.y(), dx + c.x - x, c.pending_wrap, cols));
                }
                d.row.multicell = true;
                for col in x..x + width {
                    d.put(row.cell(col).detach());
                }
                x += width;
                continue;
            }
            if cell.flags.contains(CellFlags::LEADING_WIDE_SPACER) {
                if skipped_cursor {
                    cursor = Some(place_cursor(d.y(), d.x, false, cols));
                }
                if anchored {
                    anchors.wait(idx, x);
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
                if anchored {
                    let (wy, wx) = wide_at;
                    anchors.place(idx, x..x + 1, wy, (wx + 1).min(cols - 1));
                }
                x += 1;
                continue;
            }
            let mut cell = cell.detach();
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
            if anchored || !anchors.waiting.is_empty() {
                anchors.arrive(d.y(), d.x);
                anchors.place(idx, x..x + 1, d.y(), d.x);
            }
            if width == 2 {
                wide_at = (d.y(), d.x);
                let spacer = Cell {
                    c: ' ',
                    fg: cell.fg,
                    bg: cell.bg,
                    flags: (cell.flags - CellFlags::WIDE) | CellFlags::WIDE_SPACER,
                    underline: cell.underline,
                    has_extra: false,
                };
                d.put(cell);
                d.put(spacer.into());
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
        // At the end of a line, waiting anchors go just past the text;
        // anchors past the text stay that far past it.
        if !continued || idx + 1 == lines.len() {
            anchors.arrive(d.y(), d.x.min(cols - 1));
        }
        if anchored {
            for i in anchors.on(idx, 0..usize::MAX) {
                if !anchors.done[i] {
                    anchors.done[i] = true;
                    let (_, col, which) = anchors.sorted[i];
                    let past = col.saturating_sub(limit);
                    anchors.out.push((which, d.y(), (d.x + past).min(cols - 1)));
                }
            }
        }
    }
    // The last row and the lower rows of characters below it.
    while !d.pending.is_empty() {
        d.next_row(false);
    }
    d.row.time = d.time;
    d.out.push(d.row);
    Rewrapped {
        out: d.out,
        cursor,
        screen_top,
        viewport_top,
        anchors: anchors.out,
    }
}
