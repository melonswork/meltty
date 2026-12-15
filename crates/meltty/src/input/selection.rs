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
//!
//! The window (`window/select.rs`) carries the decisions out on the
//! terminal's selection.

use std::time::{Duration, Instant};

use meltty_input::Modifiers;
use meltty_term::{Point, SelectionType, Side};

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
