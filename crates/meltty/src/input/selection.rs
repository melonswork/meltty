//! Selecting text with the mouse: the pure decisions.
//!
//! - [`ClickCounter`] turns presses into single, double and triple clicks
//!   (fast presses on the same cell of the same pane).
//! - [`gesture`] picks what a press does: start a simple, block
//!   (Alt/Option held), word (double click) or line (triple click)
//!   selection, or extend the current one (Shift).
//! - [`side`] says which half of its cell the pointer is on, so a drag
//!   that ends on the left half of a cell does not select it.
//! - [`autoscroll_lines`] scrolls the view while a drag is above or below
//!   the pane, faster the further away the pointer is.
//! - [`cursor_steps`]: an Alt/Option click without a drag moves the
//!   cursor there with arrow keys (iTerm2's "Option-click moves cursor"),
//!   within the line it is on.
//!
//! The window (`window/select.rs`) carries the decisions out on the
//! terminal's selection.

use std::time::{Duration, Instant};

use meltty_input::Modifiers;
use meltty_term::{CellFlags, Grid, Point, SelectionType, Side};

use crate::pane::PaneId;

/// Presses at most this far apart count as one double or triple click.
pub const MULTI_CLICK: Duration = Duration::from_millis(500);

/// How often the view scrolls while a selection drag is outside its pane.
pub const AUTOSCROLL_INTERVAL: Duration = Duration::from_millis(40);

/// Most lines scrolled per [`AUTOSCROLL_INTERVAL`].
const MAX_AUTOSCROLL: u32 = 20;

/// Counts clicks: presses on the same cell of the same pane within
/// [`MULTI_CLICK`] of each other make double and triple clicks; a fourth
/// starts over.
#[derive(Debug, Default, Clone, Copy)]
pub struct ClickCounter {
    last: Option<(Instant, PaneId, Point, u8)>,
}

impl ClickCounter {
    /// A press at `point` of `pane` at `now`: 1 for a single click, 2 for
    /// a double click, 3 for a triple click.
    pub fn press(&mut self, now: Instant, pane: PaneId, point: Point) -> u8 {
        let count = match self.last {
            Some((at, p, q, n))
                if p == pane
                    && q == point
                    && n < 3
                    && now
                        .checked_duration_since(at)
                        .is_some_and(|d| d <= MULTI_CLICK) =>
            {
                n + 1
            }
            _ => 1,
        };
        self.last = Some((now, pane, point, count));
        count
    }

    /// Forget earlier clicks (the next press is a single click).
    pub fn reset(&mut self) {
        self.last = None;
    }
}

/// What a left press does to the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    /// Start a new selection of this type at the press.
    Start(SelectionType),
    /// A double click: select the unit under the pointer (a URL, a path,
    /// a quoted string or a word) and extend by words when dragged.
    Word,
    /// Move the end of the current selection to the press.
    Extend,
}

/// The gesture for a press that is click number `clicks` (see
/// [`ClickCounter`]) with `mods` held, when the pane `has_selection`.
pub fn gesture(clicks: u8, mods: Modifiers, has_selection: bool) -> Gesture {
    match clicks {
        2 => Gesture::Word,
        3 => Gesture::Start(SelectionType::Lines),
        _ if mods.contains(Modifiers::SHIFT) && has_selection => Gesture::Extend,
        _ if mods.contains(Modifiers::ALT) => Gesture::Start(SelectionType::Block),
        _ => Gesture::Start(SelectionType::Simple),
    }
}

/// The half of its cell a pointer `x` pixels from the left of the grid is
/// on, with cells `cell_width` pixels wide.
pub fn side(x: u32, cell_width: u32) -> Side {
    let cell_width = cell_width.max(1);
    if x % cell_width < cell_width.div_ceil(2) {
        Side::Left
    } else {
        Side::Right
    }
}

/// Longest line, in rows, an Alt/Option click moves the cursor along.
const MAX_CLICK_ROWS: u64 = 1000;

/// Whether a press that is click number `clicks` with `mods` held can
/// move the cursor when it is released without a drag (Alt/Option alone:
/// a drag selects a block instead).
pub fn click_moves_cursor(clicks: u8, mods: Modifiers) -> bool {
    clicks == 1 && mods.contains(Modifiers::ALT) && !mods.contains(Modifiers::SHIFT)
}

/// The arrow key presses that move the cursor at `cursor` to `target`
/// in `grid`: negative for Left, positive for Right, counting characters
/// (a wide character is one press). `None` unless `target` is on the
/// cursor's line, soft-wrapped rows included, so a click elsewhere does
/// nothing. A target past the end of the text moves to its end, one in
/// the prompt before `input` (where the shell's command line starts,
/// OSC 133 B) to its start.
pub fn cursor_steps(
    grid: &Grid,
    cursor: Point,
    target: Point,
    input: Option<Point>,
) -> Option<isize> {
    let wrapped = |line: u64| grid.line(line).is_some_and(|r| r.is_wrapped());
    let mut first = cursor.line;
    while first > grid.first_line() && wrapped(first - 1) {
        first -= 1;
        if cursor.line - first > MAX_CLICK_ROWS {
            return None;
        }
    }
    let mut last = cursor.line;
    while wrapped(last) {
        last += 1;
        if last - cursor.line > MAX_CLICK_ROWS {
            return None;
        }
    }
    if !(first..=last).contains(&target.line) {
        return None;
    }
    let mut target = target;
    if target.line == last {
        let end = grid.line(last)?.content_len();
        target.col = target.col.min(end.max(cursor.col));
    }
    if let Some(input) = input.filter(|p| p.line >= first && *p <= cursor) {
        target = target.max(input);
    }
    let (from, to, sign) = if target < cursor {
        (target, cursor, -1)
    } else {
        (cursor, target, 1)
    };
    let mut steps = 0isize;
    for line in from.line..=to.line {
        let row = grid.line(line)?;
        let cells = row.cells();
        let start = if line == from.line { from.col } else { 0 };
        let end = if line == to.line { to.col } else { cells.len() };
        let spacer = CellFlags::WIDE_SPACER | CellFlags::LEADING_WIDE_SPACER;
        steps += cells
            .get(start..end.min(cells.len()))
            .unwrap_or_default()
            .iter()
            .filter(|c| !c.flags.intersects(spacer))
            .count() as isize;
    }
    Some(sign * steps)
}

/// Lines to scroll per [`AUTOSCROLL_INTERVAL`] while a drag is at pixel
/// `y` and the pane's text spans `top..bottom`: positive scrolls up into
/// the history (above the pane), negative down, 0 inside.
pub fn autoscroll_lines(y: i32, top: i32, bottom: i32, cell_height: u32) -> i32 {
    let cell = i64::from(cell_height.max(1));
    let speed = |distance: i64| (1 + distance / cell).min(i64::from(MAX_AUTOSCROLL)) as i32;
    let y = i64::from(y);
    if y < i64::from(top) {
        speed(i64::from(top) - y)
    } else if y >= i64::from(bottom) {
        -speed(y - i64::from(bottom))
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_clicks_on_one_cell_count_up_to_three() {
        let pane = PaneId::next();
        let p = Point::new(5, 3);
        let t0 = Instant::now();
        let mut clicks = ClickCounter::default();
        let ms = |n| t0 + Duration::from_millis(n);
        assert_eq!(clicks.press(t0, pane, p), 1);
        assert_eq!(clicks.press(ms(200), pane, p), 2);
        assert_eq!(clicks.press(ms(400), pane, p), 3);
        assert_eq!(clicks.press(ms(500), pane, p), 1, "a fourth starts over");
        assert_eq!(clicks.press(ms(600), pane, p), 2);
    }

    #[test]
    fn slow_moved_or_other_pane_clicks_are_single() {
        let pane = PaneId::next();
        let p = Point::new(5, 3);
        let t0 = Instant::now();
        let mut clicks = ClickCounter::default();
        assert_eq!(clicks.press(t0, pane, p), 1);
        let late = t0 + MULTI_CLICK + Duration::from_millis(1);
        assert_eq!(clicks.press(late, pane, p), 1, "too slow");
        assert_eq!(clicks.press(late, pane, Point::new(5, 4)), 1, "moved");
        assert_eq!(clicks.press(late, PaneId::next(), Point::new(5, 4)), 1);
        let mut clicks = ClickCounter::default();
        clicks.press(t0, pane, p);
        clicks.reset();
        assert_eq!(clicks.press(t0, pane, p), 1, "reset");
        // A clock going backwards is not a double click.
        let mut clicks = ClickCounter::default();
        clicks.press(late, pane, p);
        assert_eq!(clicks.press(t0, pane, p), 1);
    }

    #[test]
    fn selection_kinds_from_clicks_and_modifiers() {
        let none = Modifiers::empty();
        assert_eq!(
            gesture(1, none, false),
            Gesture::Start(SelectionType::Simple)
        );
        assert_eq!(
            gesture(1, Modifiers::ALT, false),
            Gesture::Start(SelectionType::Block)
        );
        assert_eq!(gesture(2, none, false), Gesture::Word);
        assert_eq!(gesture(2, Modifiers::ALT, false), Gesture::Word);
        assert_eq!(gesture(3, none, true), Gesture::Start(SelectionType::Lines));
        assert_eq!(gesture(1, Modifiers::SHIFT, true), Gesture::Extend);
        assert_eq!(
            gesture(1, Modifiers::SHIFT, false),
            Gesture::Start(SelectionType::Simple),
            "nothing to extend"
        );
        assert_eq!(gesture(2, Modifiers::SHIFT, true), Gesture::Word);
    }

    #[test]
    fn only_a_plain_alt_click_moves_the_cursor() {
        assert!(click_moves_cursor(1, Modifiers::ALT));
        assert!(!click_moves_cursor(2, Modifiers::ALT));
        assert!(!click_moves_cursor(1, Modifiers::empty()));
        assert!(!click_moves_cursor(1, Modifiers::ALT | Modifiers::SHIFT));
    }

    /// A terminal `cols` wide after `text`, and its cursor as a point.
    fn term_after(cols: u16, text: &str) -> (meltty_term::Terminal, Point) {
        let mut term = meltty_term::Terminal::new(
            meltty_term::TermSize::new(cols, 4),
            meltty_term::TermConfig::default(),
        );
        term.advance(text.as_bytes());
        let c = term.cursor();
        let cursor = Point::new(term.grid().screen_top_line() + c.row as u64, c.col);
        (term, cursor)
    }

    #[test]
    fn alt_click_steps_along_the_cursor_line() {
        let (term, cursor) = term_after(20, "$ echo abc");
        let top = term.grid().screen_top_line();
        let steps = |col| cursor_steps(term.grid(), cursor, Point::new(top, col), None);
        assert_eq!(steps(2), Some(-8), "to the start of `echo`");
        assert_eq!(steps(0), Some(-10), "no prompt mark");
        assert_eq!(steps(10), Some(0));
        assert_eq!(steps(15), Some(0), "past the end of the text");
        assert_eq!(
            cursor_steps(term.grid(), cursor, Point::new(top + 1, 0), None),
            None,
            "another line"
        );
        // A click in the prompt goes to the start of the command line.
        let input = Some(Point::new(top, 2));
        assert_eq!(
            cursor_steps(term.grid(), cursor, Point::new(top, 0), input),
            Some(-8)
        );
    }

    #[test]
    fn alt_click_steps_across_wrapped_rows_and_wide_characters() {
        // `$ ` then 12 characters wrapped at 10 columns: the cursor is on
        // the second row, after `ab`.
        let (term, cursor) = term_after(10, "$ 0123456789ab");
        let top = term.grid().screen_top_line();
        assert_eq!(cursor, Point::new(top + 1, 4));
        let steps = |line, col| cursor_steps(term.grid(), cursor, Point::new(line, col), None);
        assert_eq!(steps(top, 2), Some(-12));
        assert_eq!(steps(top + 1, 0), Some(-4));
        // Wide characters count once.
        let (term, cursor) = term_after(20, "$ 日本x");
        let top = term.grid().screen_top_line();
        assert_eq!(cursor.col, 7);
        assert_eq!(
            cursor_steps(term.grid(), cursor, Point::new(top, 2), None),
            Some(-3)
        );
    }

    #[test]
    fn halves_of_a_cell() {
        assert_eq!(side(0, 10), Side::Left);
        assert_eq!(side(4, 10), Side::Left);
        assert_eq!(side(5, 10), Side::Right);
        assert_eq!(side(19, 10), Side::Right);
        assert_eq!(side(20, 10), Side::Left);
        assert_eq!(side(1, 3), Side::Left);
        assert_eq!(side(2, 3), Side::Right);
        assert_eq!(side(7, 0), Side::Left, "no division by zero");
    }

    #[test]
    fn autoscroll_speeds_up_with_distance() {
        assert_eq!(autoscroll_lines(50, 10, 110, 20), 0);
        assert_eq!(autoscroll_lines(10, 10, 110, 20), 0);
        assert_eq!(autoscroll_lines(9, 10, 110, 20), 1);
        assert_eq!(autoscroll_lines(-30, 10, 110, 20), 3);
        assert_eq!(autoscroll_lines(110, 10, 110, 20), -1);
        assert_eq!(autoscroll_lines(150, 10, 110, 20), -3);
        assert_eq!(
            autoscroll_lines(i32::MAX, 0, 10, 1),
            -(MAX_AUTOSCROLL as i32)
        );
        assert_eq!(autoscroll_lines(i32::MIN, 0, 10, 0), MAX_AUTOSCROLL as i32);
    }
}
