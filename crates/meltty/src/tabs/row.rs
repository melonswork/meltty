//! The unified title row (`window.decorations = "unified"`): one row at
//! the top of the window that is its title bar and its tab bar at once,
//! like iTerm2's compact themes. Physical pixels.
//!
//! From the left: the window buttons the system draws (macOS's traffic
//! lights; [`RowSpec::left`] keeps clear of them), the tabs, or without
//! tabs to show the window title, the "+" button that opens a tab, the
//! menu button (Linux, which has no menu bar) and, where meltty draws the
//! window frame itself (Linux), its minimise, maximise and close buttons. Pressing anywhere else moves the window;
//! a double click there zooms (or minimises, as the system says).

use std::time::{Duration, Instant};

use meltty_mux::{Point, Rect};

use super::bar::{self, BarLayout};

/// What a row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowSpec {
    /// Pixels at the left that the system's window buttons and the gap
    /// after them take (0 in fullscreen and where meltty draws them).
    pub left: u32,
    /// meltty draws minimise, maximise and close buttons at the right.
    pub window_buttons: bool,
    /// A menu button after "+".
    pub menu_button: bool,
    /// The tabs, `(count, active)`, or `None` to show the window title.
    pub tabs: Option<(usize, usize)>,
    /// Width of a cell, which sets the narrowest tab.
    pub cell_width: u32,
}

/// A button meltty draws in the row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RowButton {
    /// "+": open a tab.
    NewTab,
    /// Open the menus (Linux's stand-in for a menu bar).
    Menu,
    /// Minimise the window.
    Minimize,
    /// Maximise the window, or restore it.
    Maximize,
    /// Close the window.
    Close,
}

/// What is under a point of the row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowHit {
    /// A tab, by index.
    Tab(usize),
    /// A button.
    Button(RowButton),
    /// Empty space (or the title): it moves the window.
    Empty,
}

/// Where everything in a row is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowLayout {
    /// The whole row.
    pub rect: Rect,
    /// The tabs, when the row shows them: between the system's window
    /// buttons and "+".
    pub tabs: Option<BarLayout>,
    /// The room for the window title (or the tabs): between the system's
    /// window buttons and "+".
    pub title: Rect,
    /// The "+" button.
    pub new_tab: Rect,
    /// The menu button, when the row has one.
    pub menu: Option<Rect>,
    /// meltty's window buttons, left to right: minimise, maximise, close.
    pub window_buttons: Option<[Rect; 3]>,
}

impl RowLayout {
    /// The layout of a row in `rect` showing `spec`.
    pub fn new(rect: Rect, spec: RowSpec) -> RowLayout {
        // Square buttons as high as the row, from the right edge in.
        let side = rect.height.min(rect.width / 5);
        let right = rect.right();
        let side_i = i32::try_from(side).unwrap_or(i32::MAX);
        let at = |n: i32| Rect::new(right - n * side_i, rect.y, side, rect.height);
        let window_buttons = spec.window_buttons.then(|| [at(3), at(2), at(1)]);
        let mut next = if spec.window_buttons { 4 } else { 1 };
        let menu = spec.menu_button.then(|| {
            next += 1;
            at(next - 1)
        });
        let new_tab = at(next);
        let left = rect.x + i32::try_from(spec.left.min(rect.width)).unwrap_or(0);
        let title = Rect::new(
            left,
            rect.y,
            u32::try_from(new_tab.x - left).unwrap_or(0),
            rect.height,
        );
        let tabs = spec
            .tabs
            .map(|(count, active)| BarLayout::new(title, count, active, spec.cell_width));
        RowLayout {
            rect,
            tabs,
            title,
            new_tab,
            menu,
            window_buttons,
        }
    }

    /// What is at `point`, if it is in the row.
    pub fn hit(&self, point: Point) -> Option<RowHit> {
        if !self.rect.contains(point) {
            return None;
        }
        if self.new_tab.contains(point) {
            return Some(RowHit::Button(RowButton::NewTab));
        }
        if self.menu.is_some_and(|menu| menu.contains(point)) {
            return Some(RowHit::Button(RowButton::Menu));
        }
        if let Some([minimize, maximize, close]) = self.window_buttons {
            for (rect, button) in [
                (minimize, RowButton::Minimize),
                (maximize, RowButton::Maximize),
                (close, RowButton::Close),
            ] {
                if rect.contains(point) {
                    return Some(RowHit::Button(button));
                }
            }
        }
        let tab = self.tabs.as_ref().and_then(|tabs| tabs.tab_at(point));
        Some(tab.map_or(RowHit::Empty, RowHit::Tab))
    }

    /// Where `button` is, if the row has it.
    pub fn button(&self, button: RowButton) -> Option<Rect> {
        match (button, self.window_buttons) {
            (RowButton::NewTab, _) => Some(self.new_tab),
            (RowButton::Menu, _) => self.menu,
            (RowButton::Minimize, Some([r, _, _]))
            | (RowButton::Maximize, Some([_, r, _]))
            | (RowButton::Close, Some([_, _, r])) => Some(r),
            _ => None,
        }
    }

    /// Where the window title of `cells` cells `cell_width` wide starts:
    /// centred in the row like a system title bar, moved over to stay in
    /// [`title`](Self::title) when that would cover the buttons.
    pub fn title_x(&self, cells: u32, cell_width: u32) -> i32 {
        let width = i32::try_from(cells * cell_width).unwrap_or(i32::MAX);
        let centred = self.rect.x + (self.rect.width as i32 - width) / 2;
        let room = self.title;
        centred.min(room.right() - width).max(room.x)
    }
}

/// The height of a unified row over a title bar `titlebar` physical
/// pixels high (0: none, in fullscreen) with cells `cell_height` high:
/// the title bar's, so its buttons are in the middle of the row, while a
/// line of text fits in it with a little room; else as high as a tab bar.
pub fn height(titlebar: u32, cell_height: u32) -> u32 {
    if titlebar >= text_height(cell_height) {
        titlebar
    } else {
        bar::height(cell_height)
    }
}

/// The least height a row as high as the title bar needs for cells
/// `cell_height` pixels high: a line of text and two pixels above and
/// below it. A title bar lower than that makes the row as high as a tab
/// bar.
pub fn text_height(cell_height: u32) -> u32 {
    cell_height + 4
}

/// Tells double clicks on the row's empty space from single ones:
/// presses at most a system double-click interval apart that the
/// pointer has barely moved between.
#[derive(Debug, Default, Clone, Copy)]
pub struct RowClicks {
    last: Option<(Instant, Point)>,
}

impl RowClicks {
    /// A press at `point` at `now`: whether it is the second click of a
    /// double click (within `interval` of the first). A double click is
    /// used up: the next press starts over.
    pub fn press(&mut self, now: Instant, point: Point, interval: Duration) -> bool {
        let double = self.last.is_some_and(|(at, from)| {
            now.checked_duration_since(at)
                .is_some_and(|d| d <= interval)
                && (point.x - from.x).abs() < bar::DRAG_THRESHOLD
                && (point.y - from.y).abs() < bar::DRAG_THRESHOLD
        });
        self.last = (!double).then_some((now, point));
        double
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row 1000 px wide and 64 high with 10 px cells, the system's
    /// buttons taking 156 px at the left.
    fn row(tabs: Option<(usize, usize)>, window_buttons: bool) -> RowLayout {
        RowLayout::new(
            Rect::new(0, 0, 1000, 64),
            RowSpec {
                left: 156,
                window_buttons,
                menu_button: false,
                tabs,
                cell_width: 10,
            },
        )
    }

    #[test]
    fn the_row_is_as_high_as_the_title_bar_while_the_text_fits() {
        assert_eq!(height(64, 30), 64, "the system's title bar");
        assert_eq!(height(80, 60), 80, "a big font in a taller title bar");
        assert_eq!(height(80, 76), 80, "two pixels above and below");
        assert_eq!(height(80, 77), bar::height(77), "too big: a tab bar's");
        assert_eq!(height(0, 20), bar::height(20), "no title bar");
    }

    #[test]
    fn tabs_go_between_the_window_buttons_and_plus() {
        let layout = row(Some((3, 1)), false);
        assert_eq!(layout.new_tab, Rect::new(936, 0, 64, 64));
        assert_eq!(layout.title, Rect::new(156, 0, 780, 64));
        let tabs = layout.tabs.as_ref().expect("tabs");
        assert_eq!(tabs.tab(0).map(|r| r.x), Some(156), "right of the buttons");
        assert_eq!(tabs.tab(2).map(|r| r.right()), Some(936), "up to +");
        assert_eq!(layout.window_buttons, None);
        assert_eq!(layout.button(RowButton::Close), None);
    }

    #[test]
    fn hit_testing_finds_tabs_buttons_and_empty_space() {
        let layout = row(Some((3, 1)), false);
        assert_eq!(layout.hit(Point::new(20, 30)), Some(RowHit::Empty));
        assert_eq!(layout.hit(Point::new(160, 30)), Some(RowHit::Tab(0)));
        assert_eq!(layout.hit(Point::new(935, 63)), Some(RowHit::Tab(2)));
        assert_eq!(
            layout.hit(Point::new(936, 0)),
            Some(RowHit::Button(RowButton::NewTab))
        );
        assert_eq!(layout.hit(Point::new(500, 64)), None, "below the row");
        assert_eq!(layout.hit(Point::new(1000, 10)), None, "past its end");
    }

    #[test]
    fn without_tabs_the_title_is_centred_in_the_row() {
        let layout = row(None, false);
        assert_eq!(layout.tabs, None);
        assert_eq!(layout.hit(Point::new(500, 30)), Some(RowHit::Empty));
        assert_eq!(
            layout.hit(Point::new(990, 30)),
            Some(RowHit::Button(RowButton::NewTab)),
            "+ is still there"
        );
        assert_eq!(layout.title_x(10, 10), 450, "centred in the row");
        assert_eq!(layout.title_x(75, 10), 156, "clear of the buttons");
    }

    #[test]
    fn drawn_window_buttons_end_the_row() {
        let layout = row(Some((2, 0)), true);
        let [minimize, maximize, close] = layout.window_buttons.expect("buttons");
        assert_eq!(close, Rect::new(936, 0, 64, 64));
        assert_eq!(maximize.x, 872);
        assert_eq!(minimize.x, 808);
        assert_eq!(layout.new_tab.x, 744);
        assert_eq!(layout.title.right(), 744);
        assert_eq!(layout.title_x(50, 10), 244, "a title clear of +");
        for (x, button) in [
            (900, RowButton::Maximize),
            (999, RowButton::Close),
            (810, RowButton::Minimize),
            (750, RowButton::NewTab),
        ] {
            assert_eq!(layout.hit(Point::new(x, 5)), Some(RowHit::Button(button)));
            assert!(
                layout
                    .button(button)
                    .expect("drawn")
                    .contains(Point::new(x, 5))
            );
        }
    }

    #[test]
    fn the_menu_button_comes_after_plus() {
        let spec = RowSpec {
            left: 0,
            window_buttons: true,
            menu_button: true,
            tabs: Some((2, 0)),
            cell_width: 10,
        };
        let layout = RowLayout::new(Rect::new(0, 0, 1000, 64), spec);
        assert_eq!(layout.window_buttons.map(|b| b[0].x), Some(808));
        assert_eq!(layout.menu, Some(Rect::new(744, 0, 64, 64)));
        assert_eq!(layout.new_tab.x, 680);
        assert_eq!(layout.title.right(), 680, "the tabs end at +");
        assert_eq!(
            layout.hit(Point::new(750, 5)),
            Some(RowHit::Button(RowButton::Menu))
        );
        assert_eq!(layout.button(RowButton::Menu), layout.menu);
        // Without drawn window buttons it ends the row.
        let layout = RowLayout::new(
            Rect::new(0, 0, 1000, 64),
            RowSpec {
                window_buttons: false,
                ..spec
            },
        );
        assert_eq!(layout.menu, Some(Rect::new(936, 0, 64, 64)));
        assert_eq!(layout.new_tab.x, 872);
        assert_eq!(layout.button(RowButton::Close), None);
        assert_eq!(row(None, false).button(RowButton::Menu), None);
    }

    #[test]
    fn a_fullscreen_row_has_no_gap_for_the_buttons() {
        let layout = RowLayout::new(
            Rect::new(0, 0, 1000, 40),
            RowSpec {
                left: 0,
                window_buttons: false,
                menu_button: false,
                tabs: Some((2, 0)),
                cell_width: 10,
            },
        );
        assert_eq!(layout.tabs.and_then(|t| t.tab(0)).map(|r| r.x), Some(0));
    }

    #[test]
    fn a_narrow_row_keeps_its_buttons() {
        let layout = RowLayout::new(
            Rect::new(0, 0, 100, 64),
            RowSpec {
                left: 156,
                window_buttons: false,
                menu_button: false,
                tabs: Some((1, 0)),
                cell_width: 10,
            },
        );
        assert_eq!(layout.new_tab, Rect::new(80, 0, 20, 64));
        assert_eq!(layout.title.width, 0, "no room left for tabs");
        assert_eq!(layout.hit(Point::new(50, 5)), Some(RowHit::Empty));
    }

    #[test]
    fn double_clicks_are_quick_and_in_place() {
        let t0 = Instant::now();
        let interval = Duration::from_millis(500);
        let at = |x| Point::new(x, 10);
        let mut clicks = RowClicks::default();
        assert!(!clicks.press(t0, at(100), interval));
        assert!(clicks.press(t0 + Duration::from_millis(200), at(102), interval));
        assert!(
            !clicks.press(t0 + Duration::from_millis(300), at(102), interval),
            "a third click starts over"
        );
        assert!(
            !clicks.press(t0 + Duration::from_secs(2), at(102), interval),
            "too slow"
        );
        assert!(
            !clicks.press(t0 + Duration::from_millis(2100), at(200), interval),
            "moved"
        );
    }
}
