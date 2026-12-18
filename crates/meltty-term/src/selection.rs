//! Text selection.
//!
//! A [`Selection`] is anchored to absolute lines (see [`Point`]), so it
//! stays on its text while output scrolls. It has an *anchor* (where the
//! mouse went down) and a *focus* (where it is now), each on the left or
//! right half of a cell ([`Side`]), and a [`SelectionType`]:
//!
//! - [`Simple`](SelectionType::Simple): a stream of text from one point
//!   to the other.
//! - [`Block`](SelectionType::Block): the rectangle between them.
//! - [`Semantic`](SelectionType::Semantic): like simple, extended to whole
//!   words. Words are runs of characters other than whitespace and the
//!   configured [separators](crate::TermConfig::word_separators), and
//!   continue across soft wraps.
//! - [`Lines`](SelectionType::Lines): whole logical lines (soft-wrapped
//!   rows count as one line).
//!
//! The [`Terminal`](crate::Terminal) owns the current selection:
//!
//! - it moves with its text on a resize (reflow included); if one of its
//!   ends is gone (scrolled out of history, cut off) it is cleared,
//! - it is cleared when the text under it changes: any write to a row it
//!   covers (row granularity, like kitty), a screen switch, a reset,
//! - lines that scroll out of the history are dropped from its start.

use std::ops::Range;

use crate::cell::{CellFlags, CellRef};
use crate::grid::Grid;
use crate::point::Point;

/// How a selection extends from its anchor to its focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SelectionType {
    /// A stream of text (click and drag).
    #[default]
    Simple,
    /// A rectangle (usually alt/option-drag).
    Block,
    /// Whole words (double click).
    Semantic,
    /// Whole logical lines (triple click).
    Lines,
}

/// Which half of a cell a point is on: a drag that ends on the left half
/// of a cell does not select it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum Side {
    /// The left half.
    #[default]
    Left,
    /// The right half.
    Right,
}

/// A selection: see the [module docs](self).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    ty: SelectionType,
    anchor: (Point, Side),
    focus: (Point, Side),
}

impl Selection {
    /// A selection of type `ty` starting (and, for now, ending) at
    /// `point`.
    pub fn new(ty: SelectionType, point: Point, side: Side) -> Selection {
        Selection {
            ty,
            anchor: (point, side),
            focus: (point, side),
        }
    }

    /// The selection type.
    pub fn ty(&self) -> SelectionType {
        self.ty
    }

    /// Change the selection type, keeping both ends.
    pub fn set_ty(&mut self, ty: SelectionType) {
        self.ty = ty;
    }

    /// Where the selection started.
    pub fn anchor(&self) -> Point {
        self.anchor.0
    }

    /// The moving end.
    pub fn focus(&self) -> Point {
        self.focus.0
    }

    /// Move the focus to `point`.
    pub fn update(&mut self, point: Point, side: Side) {
        self.focus = (point, side);
    }

    /// Both ends, to move them along on resize.
    pub(crate) fn points_mut(&mut self) -> [&mut Point; 2] {
        [&mut self.anchor.0, &mut self.focus.0]
    }

    /// The cells selected in `grid`, or `None` if nothing is (an empty
    /// simple selection, or one whose text is gone).
    pub(crate) fn range(&self, grid: &Grid, separators: &str) -> Option<SelectionRange> {
        let cols = grid.cols();
        let first = grid.first_line();
        let last = grid.end_line().checked_sub(1)?;
        let (mut start, mut end) = if self.anchor <= self.focus {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        };
        if end.0.line < first {
            return None;
        }
        let range = match self.ty {
            SelectionType::Simple => {
                if is_empty_simple(start, end) {
                    return None;
                }
                if end.1 == Side::Left && start.0 != end.0 {
                    end.0 = if end.0.col == 0 {
                        // Left of the first column: the end of the line above.
                        Point::new(end.0.line.checked_sub(1)?, cols - 1)
                    } else {
                        Point::new(end.0.line, end.0.col - 1)
                    };
                }
                if start.1 == Side::Right && start.0 != end.0 {
                    start.0.col = start.0.col.saturating_add(1);
                    if start.0.col >= cols {
                        start.0 = Point::new(start.0.line.saturating_add(1), 0);
                    }
                }
                SelectionRange::new(start.0, end.0, false)
            }
            SelectionType::Block => {
                let (mut left, mut right) = (start, end);
                if left.0.col > right.0.col {
                    std::mem::swap(&mut left.1, &mut right.1);
                    std::mem::swap(&mut left.0.col, &mut right.0.col);
                }
                if right.1 == Side::Left && left.0 != right.0 && right.0.col > 0 {
                    right.0.col -= 1;
                }
                if left.1 == Side::Right && left.0 != right.0 {
                    left.0.col = left.0.col.saturating_add(1);
                }
                if left.0.col > right.0.col {
                    return None;
                }
                SelectionRange::new(left.0, right.0, true)
            }
            SelectionType::Semantic => {
                let start = word_start(grid, clamp_start(start.0, first), separators);
                let end = word_end(grid, clamp_end(end.0, last, cols), separators);
                SelectionRange::new(start, end, false)
            }
            SelectionType::Lines => SelectionRange::new(
                Point::new(logical_line_start(grid, start.0.line.max(first)), 0),
                Point::new(logical_line_end(grid, end.0.line.min(last)), cols - 1),
                false,
            ),
        };
        range.clamped(grid)
    }
}

/// A simple selection with nothing in it: no movement, or from the right
/// half of a cell to the left half of the next.
fn is_empty_simple(start: (Point, Side), end: (Point, Side)) -> bool {
    start == end
        || (start.1 == Side::Right
            && end.1 == Side::Left
            && start.0.line == end.0.line
            && start.0.col + 1 == end.0.col)
}

fn clamp_start(p: Point, first: u64) -> Point {
    if p.line < first {
        Point::new(first, 0)
    } else {
        p
    }
}

fn clamp_end(p: Point, last: u64, cols: usize) -> Point {
    if p.line > last {
        Point::new(last, cols - 1)
    } else {
        Point::new(p.line, p.col.min(cols - 1))
    }
}

/// The selected cells: from `start` to `end`, both included, as a stream
/// of text, or the rectangle they span if `block`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SelectionRange {
    /// First selected cell (top left for a block).
    pub start: Point,
    /// Last selected cell (bottom right for a block).
    pub end: Point,
    /// A rectangle rather than a stream.
    pub block: bool,
}

impl SelectionRange {
    /// The range from `start` to `end`.
    pub fn new(start: Point, end: Point, block: bool) -> SelectionRange {
        SelectionRange { start, end, block }
    }

    /// `true` if the cell at `p` is selected.
    pub fn contains(&self, p: Point) -> bool {
        if p.line < self.start.line || p.line > self.end.line {
            return false;
        }
        if self.block {
            return p.col >= self.start.col && p.col <= self.end.col;
        }
        (p.line > self.start.line || p.col >= self.start.col)
            && (p.line < self.end.line || p.col <= self.end.col)
    }

    /// The selected columns of `line` in a grid `cols` wide, if any.
    pub fn columns(&self, line: u64, cols: usize) -> Option<Range<usize>> {
        if line < self.start.line || line > self.end.line || cols == 0 {
            return None;
        }
        let (from, to) = if self.block {
            (self.start.col, self.end.col)
        } else {
            (
                if line == self.start.line {
                    self.start.col
                } else {
                    0
                },
                if line == self.end.line {
                    self.end.col
                } else {
                    cols - 1
                },
            )
        };
        let to = to.min(cols - 1);
        (from <= to).then(|| from..to + 1)
    }

    /// Fit the range into `grid` and widen it to whole wide characters.
    /// `None` if nothing is left.
    fn clamped(mut self, grid: &Grid) -> Option<SelectionRange> {
        let cols = grid.cols();
        let first = grid.first_line();
        let last = grid.end_line().checked_sub(1)?;
        if self.end.line < first || self.start.line > last {
            return None;
        }
        if self.start.line < first {
            self.start = Point::new(first, if self.block { self.start.col } else { 0 });
        }
        if self.end.line > last {
            self.end = Point::new(last, if self.block { self.end.col } else { cols - 1 });
        }
        self.start.col = self.start.col.min(cols - 1);
        self.end.col = self.end.col.min(cols - 1);
        if !self.block {
            // Select a wide character whole.
            if cell(grid, self.start).is_some_and(|c| c.flags.contains(CellFlags::WIDE_SPACER))
                && self.start.col > 0
            {
                self.start.col -= 1;
            }
            if cell(grid, self.end).is_some_and(|c| c.flags.contains(CellFlags::WIDE))
                && self.end.col + 1 < cols
            {
                self.end.col += 1;
            }
            if self.start > self.end {
                return None;
            }
        }
        Some(self)
    }
}

/// The cell at `p`, if it exists.
pub(crate) fn cell(grid: &Grid, p: Point) -> Option<CellRef<'_>> {
    grid.line(p.line).and_then(|row| row.get(p.col))
}

/// `true` if `line` exists and continues on the next line.
pub(crate) fn is_wrapped(grid: &Grid, line: u64) -> bool {
    grid.line(line).is_some_and(|row| row.is_wrapped())
}

/// The first line of the logical line containing `line`.
pub(crate) fn logical_line_start(grid: &Grid, mut line: u64) -> u64 {
    while line > grid.first_line() && is_wrapped(grid, line - 1) {
        line -= 1;
    }
    line
}

/// The last line of the logical line containing `line`.
pub(crate) fn logical_line_end(grid: &Grid, mut line: u64) -> u64 {
    while line + 1 < grid.end_line() && is_wrapped(grid, line) {
        line += 1;
    }
    line
}

/// How a cell behaves when looking for word boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    /// Part of a word.
    Word,
    /// Ends a word.
    Separator,
    /// Belongs to the cell before it (wide spacers).
    Skip,
}

fn class(cell: CellRef<'_>, separators: &str) -> Class {
    if cell
        .flags
        .intersects(CellFlags::WIDE_SPACER | CellFlags::LEADING_WIDE_SPACER)
    {
        Class::Skip
    } else if cell.c.is_whitespace() || separators.contains(cell.c) {
        Class::Separator
    } else {
        Class::Word
    }
}

/// The cell before `p`, following soft wraps back.
fn prev_point(grid: &Grid, p: Point) -> Option<Point> {
    if p.col > 0 {
        Some(Point::new(p.line, p.col - 1))
    } else if p.line > grid.first_line() && is_wrapped(grid, p.line - 1) {
        Some(Point::new(p.line - 1, grid.cols() - 1))
    } else {
        None
    }
}

/// The cell after `p`, following soft wraps.
fn next_point(grid: &Grid, p: Point) -> Option<Point> {
    if p.col + 1 < grid.cols() {
        Some(Point::new(p.line, p.col + 1))
    } else if is_wrapped(grid, p.line) && p.line + 1 < grid.end_line() {
        Some(Point::new(p.line + 1, 0))
    } else {
        None
    }
}

/// The start of the word at `p` (`p` itself on a separator).
pub(crate) fn word_start(grid: &Grid, mut p: Point, separators: &str) -> Point {
    // From a wide spacer to its character.
    while let Some(c) = cell(grid, p)
        && class(c, separators) == Class::Skip
        && p.col > 0
    {
        p.col -= 1;
    }
    if cell(grid, p).is_none_or(|c| class(c, separators) == Class::Separator) {
        return p;
    }
    let mut start = p;
    let mut cur = p;
    while let Some(prev) = prev_point(grid, cur) {
        match cell(grid, prev).map(|c| class(c, separators)) {
            Some(Class::Word) => start = prev,
            Some(Class::Skip) => {}
            _ => break,
        }
        cur = prev;
    }
    start
}

/// The end of the word at `p` (`p` itself on a separator).
pub(crate) fn word_end(grid: &Grid, mut p: Point, separators: &str) -> Point {
    while let Some(c) = cell(grid, p)
        && class(c, separators) == Class::Skip
        && p.col > 0
        && !c.flags.contains(CellFlags::LEADING_WIDE_SPACER)
    {
        p.col -= 1;
    }
    if cell(grid, p).is_none_or(|c| class(c, separators) == Class::Separator) {
        return p;
    }
    let mut end = p;
    let mut cur = p;
    while let Some(next) = next_point(grid, cur) {
        match cell(grid, next).map(|c| class(c, separators)) {
            Some(Class::Word) => end = next,
            Some(Class::Skip) => {}
            _ => break,
        }
        cur = next;
    }
    end
}

/// Most cells passed over looking for the next or previous word, so a
/// screen of blanks costs little.
const MAX_WORD_GAP: usize = 4096;

/// The cell after `p`, on the next line after the last column.
fn next_cell(grid: &Grid, p: Point) -> Option<Point> {
    if p.col + 1 < grid.cols() {
        Some(Point::new(p.line, p.col + 1))
    } else if p.line + 1 < grid.end_line() {
        Some(Point::new(p.line + 1, 0))
    } else {
        None
    }
}

/// The cell before `p`, on the line before at the first column.
fn prev_cell(grid: &Grid, p: Point) -> Option<Point> {
    if p.col > 0 {
        Some(Point::new(p.line, p.col - 1))
    } else if p.line > grid.first_line() {
        Some(Point::new(p.line - 1, grid.cols().saturating_sub(1)))
    } else {
        None
    }
}

/// The last cell of the next word after `p`: of the word `p` is in if
/// it goes on after `p`, else of the first word after the blanks and
/// separators that follow (on the next lines too). The spacer of a wide
/// character ends it. `None` without one.
pub(crate) fn next_word_end(grid: &Grid, p: Point, separators: &str) -> Option<Point> {
    let mut cur = next_cell(grid, p)?;
    for _ in 0..MAX_WORD_GAP {
        if cell(grid, cur).is_some_and(|c| class(c, separators) == Class::Word) {
            let mut end = word_end(grid, cur, separators);
            if cell(grid, end).is_some_and(|c| c.flags.contains(CellFlags::WIDE))
                && end.col + 1 < grid.cols()
            {
                end.col += 1;
            }
            return Some(end);
        }
        cur = next_cell(grid, cur)?;
    }
    None
}

/// The first cell of the word before `p`: of the word `p` is in if it
/// starts before `p`, else of the last word before the blanks and
/// separators in front of it (on the lines before too). `None` without
/// one.
pub(crate) fn previous_word_start(grid: &Grid, p: Point, separators: &str) -> Option<Point> {
    let mut cur = prev_cell(grid, p)?;
    for _ in 0..MAX_WORD_GAP {
        if cell(grid, cur).is_some_and(|c| class(c, separators) == Class::Word) {
            return Some(word_start(grid, cur, separators));
        }
        cur = prev_cell(grid, cur)?;
    }
    None
}

/// The text of `range` in `grid`: rows joined with `\n` except where they
/// are soft-wrapped (not for blocks), trailing blanks of each row
/// trimmed, wide spacers skipped, grapheme clusters whole.
pub(crate) fn text(grid: &Grid, range: SelectionRange) -> String {
    let cols = grid.cols();
    let mut out = String::new();
    for line in range.start.line..=range.end.line {
        let Some(row) = grid.line(line) else {
            continue;
        };
        let Some(columns) = range.columns(line, cols) else {
            if line != range.end.line {
                out.push('\n');
            }
            continue;
        };
        let end = columns.end.min(row.len());
        let start = columns.start.min(end);
        let cells = || row.iter().take(end).skip(start);
        let continues =
            !range.block && line != range.end.line && row.is_wrapped() && columns.end == cols;
        let text_end = if continues {
            end - start
        } else {
            cells()
                .rposition(|c| c.c != ' ' || !c.grapheme_tail().is_empty())
                .map_or(0, |i| i + 1)
        };
        for c in cells().take(text_end) {
            c.push_text(&mut out);
        }
        if line != range.end.line && !continues {
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(line: u64, col: usize) -> Point {
        Point::new(line, col)
    }

    #[test]
    fn range_contains() {
        let r = SelectionRange::new(p(1, 3), p(3, 2), false);
        assert!(!r.contains(p(1, 2)));
        assert!(r.contains(p(1, 3)));
        assert!(r.contains(p(2, 0)));
        assert!(r.contains(p(2, 99)));
        assert!(r.contains(p(3, 2)));
        assert!(!r.contains(p(3, 3)));
        assert!(!r.contains(p(4, 0)));
        let b = SelectionRange::new(p(1, 3), p(3, 5), true);
        assert!(!b.contains(p(2, 2)));
        assert!(b.contains(p(2, 4)));
        assert!(!b.contains(p(2, 6)));
    }

    #[test]
    fn range_columns() {
        let r = SelectionRange::new(p(1, 3), p(3, 2), false);
        assert_eq!(r.columns(0, 10), None);
        assert_eq!(r.columns(1, 10), Some(3..10));
        assert_eq!(r.columns(2, 10), Some(0..10));
        assert_eq!(r.columns(3, 10), Some(0..3));
        let b = SelectionRange::new(p(1, 3), p(3, 5), true);
        assert_eq!(b.columns(2, 10), Some(3..6));
        assert_eq!(b.columns(2, 4), Some(3..4));
    }

    #[test]
    fn empty_simple_selections() {
        let l = |c| (p(0, c), Side::Left);
        let r = |c| (p(0, c), Side::Right);
        assert!(is_empty_simple(l(2), l(2)));
        assert!(is_empty_simple(r(2), l(3)));
        assert!(!is_empty_simple(l(2), r(2)));
        assert!(!is_empty_simple(r(2), r(3)));
    }
}
