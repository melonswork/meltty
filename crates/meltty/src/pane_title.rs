//! Pane handles (`panes.handles`): the grab handle in a pane's corner or
//! Terminator-style title bars, and their colours with Terminator's
//! meaning (see `[colors.pane_title]`): the focused pane, panes that get
//! broadcast input, the rest.
//!
//! The window shows the corner handle while the pointer is near its
//! corner (`window/pointer.rs`) and paints it on the UI layer
//! (`paint/ui.rs`). Title bars are laid out by the mux
//! ([`meltty_mux::LayoutParams::title_bar`], [`bar_height`] high: the
//! terminal grid shrinks by as much) and painted with the chrome
//! (`paint/tab_bar.rs`). Pressing either picks the pane up
//! (`window/pane_drag.rs`).

use meltty_config::Config;
use meltty_mux::{Point, Rect, Size};
use meltty_term::Rgb;

use crate::config::term_rgb;

/// How many handle sides the corner where the pointer shows the handle
/// reaches to the left of the pane's right edge.
const ZONE_WIDTH: u32 = 3;

/// How many handle sides it reaches down from the pane's top edge.
const ZONE_HEIGHT: u32 = 2;

/// The height of pane title bars for cells `cell_height` pixels high:
/// a line of text with a little room above and below.
pub fn bar_height(cell_height: u32) -> u32 {
    cell_height + 2 * (cell_height / 8).max(2)
}

/// Whose colours a pane's handle has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleState {
    /// The focused pane of its tab (Terminator's "transmit").
    Active,
    /// A pane that gets the focused pane's broadcast input ("receive").
    Receiving,
    /// Any other pane.
    Inactive,
}

impl TitleState {
    /// The state of a pane that is (or is not) `focused` in its tab, in a
    /// tab that is (or is not) `broadcasting`.
    pub fn of(focused: bool, broadcasting: bool) -> TitleState {
        match (focused, broadcasting) {
            (true, _) => TitleState::Active,
            (false, true) => TitleState::Receiving,
            (false, false) => TitleState::Inactive,
        }
    }
}

/// Handle colours from `[colors.pane_title]`: background and text by
/// state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TitleColors {
    active: (Rgb, Rgb),
    receiving: (Rgb, Rgb),
    inactive: (Rgb, Rgb),
}

impl TitleColors {
    /// The colours of `config`.
    pub fn new(config: &Config) -> TitleColors {
        let c = &config.colors.pane_title;
        TitleColors {
            active: (term_rgb(c.active_background), term_rgb(c.active_foreground)),
            receiving: (
                term_rgb(c.receiving_background),
                term_rgb(c.receiving_foreground),
            ),
            inactive: (
                term_rgb(c.inactive_background),
                term_rgb(c.inactive_foreground),
            ),
        }
    }

    /// Background and text colour of a handle in `state`.
    pub fn of(&self, state: TitleState) -> (Rgb, Rgb) {
        match state {
            TitleState::Active => self.active,
            TitleState::Receiving => self.receiving,
            TitleState::Inactive => self.inactive,
        }
    }
}

/// The side of a corner handle and its distance from the pane's edges,
/// for cells `cell` big: a line high, a sixth of that in.
fn handle_side(cell: Size) -> (u32, u32) {
    let side = cell.height.max(8);
    (side, (side / 6).max(2))
}

/// The grab handle of a pane whose tile is `tile`, for cells `cell` big:
/// a square a line high in its top-right corner, a little in from the
/// edges.
pub fn corner_handle(tile: Rect, cell: Size) -> Rect {
    let (side, inset) = handle_side(cell);
    let side = side.min(tile.width).min(tile.height);
    let right = tile.right() - to_i32(inset);
    Rect::new(
        (right - to_i32(side)).max(tile.x),
        tile.y + to_i32(inset),
        side,
        side,
    )
}

/// The corner of a pane whose tile is `tile` where the pointer shows its
/// handle: a few handles wide and high around it.
pub fn corner_zone(tile: Rect, cell: Size) -> Rect {
    let (side, inset) = handle_side(cell);
    let width = (ZONE_WIDTH * side + inset).min(tile.width);
    let height = (ZONE_HEIGHT * side + inset).min(tile.height);
    Rect::new(tile.right() - to_i32(width), tile.y, width, height)
}

/// Whether `point` is on the handle of a pane whose tile is `tile`: the
/// handle and a pixel or two around it, so its edge is easy to hit.
pub fn on_handle(tile: Rect, cell: Size, point: Point) -> bool {
    let handle = corner_handle(tile, cell);
    let (_, inset) = handle_side(cell);
    let slack = to_i32(inset / 2);
    let grown = Rect::new(
        handle.x - slack,
        handle.y - slack,
        handle.width + inset,
        handle.height + inset,
    );
    grown.contains(point)
}

fn to_i32(v: u32) -> i32 {
    i32::try_from(v).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: Size = Size::new(10, 24);

    #[test]
    fn the_handle_sits_in_the_top_right_corner() {
        let tile = Rect::new(100, 50, 400, 300);
        let handle = corner_handle(tile, CELL);
        assert_eq!(handle, Rect::new(500 - 4 - 24, 54, 24, 24));
        let zone = corner_zone(tile, CELL);
        assert_eq!(zone, Rect::new(500 - 76, 50, 76, 52));
        assert!(zone.contains(Point::new(handle.x, handle.y)));
        assert!(zone.contains(Point::new(handle.right() - 1, handle.bottom() - 1)));
    }

    #[test]
    fn pressing_near_the_handle_hits_it() {
        let tile = Rect::new(0, 0, 400, 300);
        let handle = corner_handle(tile, CELL);
        assert!(on_handle(
            tile,
            CELL,
            Point::new(handle.x + 5, handle.y + 5)
        ));
        assert!(on_handle(tile, CELL, Point::new(handle.x - 2, handle.y)));
        assert!(!on_handle(tile, CELL, Point::new(handle.x - 10, handle.y)));
        assert!(!on_handle(tile, CELL, Point::new(10, 200)));
    }

    #[test]
    fn a_tiny_pane_keeps_its_handle_inside() {
        let tile = Rect::new(0, 0, 12, 10);
        let handle = corner_handle(tile, CELL);
        assert!(handle.x >= tile.x && handle.right() <= tile.right() + 4);
        assert!(handle.width <= 12 && handle.height <= 10);
        let zone = corner_zone(tile, CELL);
        assert_eq!(zone, tile);
    }

    #[test]
    fn colours_follow_focus_and_broadcast() {
        let mut config = Config::default();
        let c = &mut config.colors.pane_title;
        c.active_background = meltty_config::Rgb::new(0xc8, 0, 3);
        c.receiving_background = meltty_config::Rgb::new(0, 0x76, 0xc9);
        c.inactive_background = meltty_config::Rgb::new(0xc0, 0xbe, 0xbf);
        let colors = TitleColors::new(&config);
        let bg = |focused, broadcasting| colors.of(TitleState::of(focused, broadcasting)).0;
        assert_eq!(bg(true, false), Rgb::new(0xc8, 0, 3));
        assert_eq!(bg(true, true), Rgb::new(0xc8, 0, 3), "the one sending");
        assert_eq!(bg(false, true), Rgb::new(0, 0x76, 0xc9));
        assert_eq!(bg(false, false), Rgb::new(0xc0, 0xbe, 0xbf));
    }
}
