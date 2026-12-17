//! Pane handles (`panes.handles`): the grab handle in a pane's corner or
//! Terminator-style title bars, and their colours with Terminator's
//! meaning (see `[colors.pane_title]`): the focused pane, panes that get
//! broadcast input, the rest. A pane's own colour (`pane_color`, or its
//! program's OSC 6) takes the place of those, faded unless it has the
//! focus; [`color_choices`] are what `pane_color` offers.
//!
//! The window shows the corner handle while the pointer is near its
//! corner (`window/pointer.rs`) and paints it on the UI layer
//! (`paint/ui.rs`), as it paints the ring that marks a watched pane
//! without a title bar in the same corner ([`watch_badge`]). Title bars are laid out by the mux
//! ([`meltty_mux::LayoutParams::title_bar`], [`bar_height`] high: the
//! terminal grid shrinks by as much) and painted with the chrome
//! (`paint/tab_bar.rs`). Pressing either picks the pane up
//! (`window/pane_drag.rs`).

use meltty_config::{Colors, Config};
use meltty_mux::{Point, Rect, Size};
use meltty_term::Rgb;

use crate::config::term_rgb;
use crate::tabs::readable_on;

/// How much the title bar or handle of a pane with its own colour fades
/// into its state's background while the pane does not have the focus.
const COLOR_FADE: f32 = 0.45;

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
    /// The terminal's text and background colours: one reads on a pane's
    /// own colour.
    text: [Rgb; 2],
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
            text: [
                term_rgb(config.colors.foreground),
                term_rgb(config.colors.background),
            ],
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

    /// Background and text colour of a handle in `state` of a pane with
    /// its own `color`: that colour, faded into the state's background
    /// unless the pane has the focus, with the terminal's text or
    /// background colour, whichever reads better on it. Without one,
    /// [`TitleColors::of`].
    pub fn tinted(&self, state: TitleState, color: Option<Rgb>) -> (Rgb, Rgb) {
        let (background, foreground) = self.of(state);
        let Some(color) = color else {
            return (background, foreground);
        };
        let fill = match state {
            TitleState::Active => color,
            TitleState::Receiving | TitleState::Inactive => color.mix(background, COLOR_FADE),
        };
        (fill, readable_on(fill, self.text))
    }
}

/// The colours `pane_color` offers, from the theme's `colors`: none (the
/// pane goes back to its state's colours), then red, orange, yellow,
/// green, blue, purple, pink and grey as the theme has them.
pub fn color_choices(colors: &Colors) -> [(&'static str, Option<meltty_config::Rgb>); 9] {
    let (n, b) = (&colors.normal, &colors.bright);
    [
        ("None", None),
        ("Red", Some(n.red)),
        ("Orange", Some(n.red.mix(n.yellow, 0.5))),
        ("Yellow", Some(n.yellow)),
        ("Green", Some(n.green)),
        ("Blue", Some(n.blue)),
        ("Purple", Some(n.magenta)),
        (
            "Pink",
            Some(n.magenta.mix(n.red, 0.4).mix(colors.foreground, 0.35)),
        ),
        ("Grey", Some(b.black)),
    ]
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

/// Where the ring of a watched pane without a title bar is, in a pane
/// whose tile is `tile` (see [`corner_handle`]): in the handle's place,
/// or left of it while the handle shows (`beside_handle`).
pub fn watch_badge(tile: Rect, cell: Size, beside_handle: bool) -> Rect {
    let handle = corner_handle(tile, cell);
    if !beside_handle {
        return handle;
    }
    let (_, inset) = handle_side(cell);
    let step = to_i32(handle.width.saturating_add(inset));
    Rect::new(
        (handle.x - step).max(tile.x),
        handle.y,
        handle.width,
        handle.height,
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
    fn a_watched_panes_ring_makes_room_for_the_handle() {
        let tile = Rect::new(100, 50, 400, 300);
        let handle = corner_handle(tile, CELL);
        assert_eq!(watch_badge(tile, CELL, false), handle);
        let beside = watch_badge(tile, CELL, true);
        assert_eq!(beside.y, handle.y);
        assert_eq!(beside.right() + 4, handle.x, "left of it, a gap between");
        // A pane too narrow for both keeps the ring inside.
        let narrow = Rect::new(0, 0, 30, 300);
        assert_eq!(watch_badge(narrow, CELL, true).x, 0);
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

    #[test]
    fn a_pane_colour_shows_full_only_while_focused() {
        let colors = TitleColors::new(&Config::default());
        let red = Rgb::new(0xc8, 0, 3);
        let (active, text) = colors.tinted(TitleState::Active, Some(red));
        assert_eq!(active, red);
        let config = Config::default();
        assert_eq!(
            text,
            term_rgb(config.colors.foreground),
            "light text on red"
        );
        let green = Rgb::new(0x98, 0xc3, 0x79);
        let (_, text) = colors.tinted(TitleState::Active, Some(green));
        assert_eq!(
            text,
            term_rgb(config.colors.background),
            "dark on light green"
        );
        let (inactive, _) = colors.tinted(TitleState::Inactive, Some(red));
        let background = colors.of(TitleState::Inactive).0;
        assert_eq!(inactive, red.mix(background, COLOR_FADE));
        let (receiving, _) = colors.tinted(TitleState::Receiving, Some(red));
        assert_ne!(receiving, inactive, "broadcast still shows");
        assert_eq!(
            colors.tinted(TitleState::Inactive, None),
            colors.of(TitleState::Inactive)
        );
    }

    #[test]
    fn colour_choices_come_from_the_theme() {
        let colors = Colors::default();
        let choices = color_choices(&colors);
        assert_eq!(choices[0], ("None", None));
        assert_eq!(choices[1], ("Red", Some(colors.normal.red)));
        assert_eq!(choices[8], ("Grey", Some(colors.bright.black)));
        let names: Vec<_> = choices.iter().map(|c| c.0).collect();
        assert_eq!(
            names,
            [
                "None", "Red", "Orange", "Yellow", "Green", "Blue", "Purple", "Pink", "Grey"
            ]
        );
    }
}
