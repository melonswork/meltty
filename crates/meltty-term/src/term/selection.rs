//! The terminal's selection (see [`crate::selection`]).

use super::Terminal;
use crate::point::Point;
use crate::selection::{self, Selection, SelectionRange, SelectionType, Side};

/// The selection and the generation it was last checked against.
#[derive(Debug, Clone)]
pub(crate) struct ActiveSelection {
    pub selection: Selection,
    /// Rows changed after this generation invalidate the selection.
    pub generation: u64,
}

impl Terminal {
    /// The point under viewport cell (`col`, `row`): what a mouse
    /// position maps to.
    pub fn viewport_point(&self, col: usize, row: usize) -> Point {
        let grid = self.grid();
        Point::new(
            grid.viewport_top_line() + row.min(grid.rows() - 1) as u64,
            col.min(grid.cols() - 1),
        )
    }

    /// Start a new selection at `point`, replacing the current one.
    pub fn start_selection(&mut self, ty: SelectionType, point: Point, side: Side) {
        self.selection = Some(ActiveSelection {
            selection: Selection::new(ty, point, side),
            generation: self.generation,
        });
    }

    /// Move the current selection's focus to `point`. Does nothing
    /// without a selection.
    pub fn update_selection(&mut self, point: Point, side: Side) {
        if let Some(active) = &mut self.selection {
            active.selection.update(point, side);
        }
    }

    /// Select from `start` to `end`, both included.
    pub fn select(&mut self, ty: SelectionType, start: Point, end: Point) {
        let (start, end) = (start.min(end), start.max(end));
        self.start_selection(ty, start, Side::Left);
        self.update_selection(end, Side::Right);
    }

    /// Select everything on the active screen, scrollback included, up
    /// to the last line with text. Returns `false` (and clears the
    /// selection) if there is no text.
    pub fn select_all(&mut self) -> bool {
        let grid = self.grid();
        let (first, end) = (grid.first_line(), grid.end_line());
        let last = (first..end)
            .rev()
            .find(|&line| grid.line(line).is_some_and(|row| !row.is_blank()));
        match last {
            Some(last) => {
                let cols = grid.cols();
                self.select(
                    SelectionType::Simple,
                    Point::new(first, 0),
                    Point::new(last, cols - 1),
                );
                true
            }
            None => {
                self.selection = None;
                false
            }
        }
    }

    /// Drop the selection.
    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    /// The current selection, if any.
    pub fn selection(&self) -> Option<&Selection> {
        self.selection.as_ref().map(|a| &a.selection)
    }

    /// The cells the current selection covers, if any.
    pub fn selection_range(&self) -> Option<SelectionRange> {
        let active = self.selection.as_ref()?;
        active
            .selection
            .range(self.grid(), &self.config.word_separators)
    }

    /// The selected text: rows joined with newlines except where they are
    /// soft-wrapped (block selections always break), trailing blanks
    /// trimmed, wide characters and grapheme clusters whole. `None`
    /// without a selection.
    pub fn selection_text(&self) -> Option<String> {
        let range = self.selection_range()?;
        Some(selection::text(self.grid(), range))
    }

    /// The text from `start` to `end` (both included), as
    /// [`selection_text`](Terminal::selection_text) would copy it.
    pub fn text_between(&self, start: Point, end: Point) -> String {
        let range = SelectionRange::new(start.min(end), start.max(end), false);
        selection::text(self.grid(), range)
    }

    /// After output: clear the selection if a row it covers changed.
    pub(crate) fn check_selection(&mut self) {
        let Some(active) = &self.selection else {
            return;
        };
        let grid = self.grid();
        let (a, f) = (active.selection.anchor(), active.selection.focus());
        let (top, bottom) = (a.line.min(f.line), a.line.max(f.line));
        let (top, bottom) = match active.selection.ty() {
            // Words and lines can extend past the ends' rows.
            SelectionType::Semantic | SelectionType::Lines => (
                selection::logical_line_start(grid, top),
                selection::logical_line_end(grid, bottom),
            ),
            SelectionType::Simple | SelectionType::Block => (top, bottom),
        };
        let from = top.max(grid.screen_top_line());
        let changed = (from..=bottom)
            .take(grid.rows())
            .filter_map(|line| grid.line(line))
            .any(|row| row.generation() > active.generation);
        if changed || bottom < grid.first_line() {
            self.selection = None;
        }
    }

    /// The selection's ends, to move them on resize.
    pub(crate) fn selection_anchors(&self) -> Vec<Option<Point>> {
        self.selection
            .iter()
            .flat_map(|a| [Some(a.selection.anchor()), Some(a.selection.focus())])
            .collect()
    }

    /// Put the selection's ends back after a resize; clear it if one is
    /// gone.
    pub(crate) fn restore_selection_anchors(&mut self, anchors: &[Option<Point>]) {
        let generation = self.generation;
        let Some(active) = &mut self.selection else {
            return;
        };
        match anchors {
            [Some(a), Some(f)] => {
                let [anchor, focus] = active.selection.points_mut();
                *anchor = *a;
                *focus = *f;
                active.generation = generation;
            }
            _ => self.selection = None,
        }
    }
}
