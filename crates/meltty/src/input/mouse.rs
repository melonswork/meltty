//! Mouse input: what is under the pointer, which cell it is on, where
//! the wheel goes, and the pointer shape.
//!
//! The window (`window/pointer.rs`) feeds winit mouse events through
//! these pure functions:
//!
//! - [`hit_test`]: a divider (dragged to resize), a pane and the cell in it
//!   ([`cell_at`]), or nothing (padding).
//! - The wheel: [`Wheel`] turns line and pixel (trackpad) deltas into
//!   whole lines, and [`wheel_target`] decides whether they are reported to
//!   the program, become arrow keys (alternate scroll, mode 1007) or
//!   scroll the scrollback ([`vertical_lines`], also for Shift+wheel
//!   that macOS turned horizontal).
//! - Buttons and motion are reported with [`meltty_input::encode_mouse`]
//!   when the program asked ([`reports`]); holding Shift bypasses
//!   reporting. A right click that is not the program's opens the
//!   context menu ([`opens_context_menu`]).
//! - [`pointer_icon`]: a text cursor over panes, an arrow over panes whose
//!   program takes the mouse, the shape a program asked for (OSC 22), a
//!   resize cursor over dividers.
//! - [`resize_edge`]: the edge or corner an undecorated window is resized
//!   from where the window manager gives it none (Linux).

use meltty_input::{Modifiers, MouseButton, MouseModes, MouseProtocol, uses_alternate_scroll};
use meltty_mux::{Axis, Layout, Point, Rect, Size};
use meltty_term::PointerShape;
use winit::window::{CursorIcon, ResizeDirection};

use crate::pane::PaneId;

/// Extra pixels on each side of a divider that still grab it.
pub const DIVIDER_GRAB: u32 = 3;

/// A position in a pane's cell grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CellPos {
    /// 0-based column.
    pub col: u32,
    /// 0-based row.
    pub row: u32,
    /// Pixels from the left of the grid (for SGR-pixels reports).
    pub x: u32,
    /// Pixels from the top of the grid.
    pub y: u32,
}

/// What is under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    /// A divider between panes (a resize handle), with its split's axis.
    Divider(Axis),
    /// A pane, and the cell under the pointer (clamped to its grid).
    Pane(PaneId, CellPos),
    /// Window padding or nothing.
    Nothing,
}

/// The cell of a grid at `content` (`cols` × `rows` cells of `cell`
/// pixels) under `point`, clamped to the grid: a point in the padding
/// right of or below the text gives the last column or row.
pub fn cell_at(content: Rect, cols: u16, rows: u16, cell: Size, point: Point) -> CellPos {
    let clamp = |v: i32, start: i32, len: u32| -> u32 {
        let off = i64::from(v) - i64::from(start);
        off.clamp(0, i64::from(len.saturating_sub(1))) as u32
    };
    let x = clamp(point.x, content.x, content.width);
    let y = clamp(point.y, content.y, content.height);
    let col = x.checked_div(cell.width).unwrap_or(0);
    let row = y.checked_div(cell.height).unwrap_or(0);
    CellPos {
        col: col.min(u32::from(cols.max(1)) - 1),
        row: row.min(u32::from(rows.max(1)) - 1),
        x,
        y,
    }
}

/// What is at `point` in a tab's `layout`. Dividers win within
/// [`DIVIDER_GRAB`] pixels, so thin ones are easy to grab.
pub fn hit_test(layout: &Layout<PaneId>, point: Point, cell: Size) -> Hit {
    if let Some(divider) = layout.divider_at(point, DIVIDER_GRAB) {
        return Hit::Divider(divider.axis);
    }
    match layout.panes.iter().find(|p| p.rect.contains(point)) {
        Some(p) => Hit::Pane(p.pane, cell_at(p.content, p.cols, p.rows, cell, point)),
        None => Hit::Nothing,
    }
}

/// The cell of `pane` nearest to `point` (for drags that leave the pane
/// they started in).
pub fn cell_in(layout: &Layout<PaneId>, pane: PaneId, point: Point, cell: Size) -> Option<CellPos> {
    let p = layout.pane(pane)?;
    Some(cell_at(p.content, p.cols, p.rows, cell, point))
}

/// Whether mouse events go to the program: it enabled reporting and
/// Shift (the bypass) is not held.
pub fn reports(modes: &MouseModes, shift: bool) -> bool {
    modes.protocol != MouseProtocol::Off && !shift
}

/// Whether a press of `button` with `mods` asks for a menu: a right
/// click, or a Control-click (plain Control: Ctrl+Shift selects) where
/// `control_click` says it is one (macOS). The same over a pane, a pane's
/// title bar and a tab.
pub fn is_menu_click(mods: Modifiers, button: MouseButton, control_click: bool) -> bool {
    button == MouseButton::Right
        || (control_click && button == MouseButton::Left && mods == Modifiers::CTRL)
}

/// Whether a press of `button` with `mods` over a pane whose program has
/// `modes` opens the context menu: a menu click ([`is_menu_click`]) that
/// is not the program's. A program that reports the mouse gets the
/// click, unless Shift (the reporting bypass) is held.
pub fn opens_context_menu(
    modes: &MouseModes,
    mods: Modifiers,
    button: MouseButton,
    control_click: bool,
) -> bool {
    !reports(modes, mods.contains(Modifiers::SHIFT)) && is_menu_click(mods, button, control_click)
}

/// Where wheel scrolling goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WheelTarget {
    /// Wheel button presses reported to the program.
    Report,
    /// Arrow keys, for programs on the alternate screen that did not ask
    /// for the mouse (mode 1007).
    AlternateScroll,
    /// The pane's scrollback.
    Scrollback,
}

/// Where the wheel goes for a pane with `modes`, on the alternate screen
/// or not, with Shift held or not.
pub fn wheel_target(modes: &MouseModes, alt_screen: bool, shift: bool) -> WheelTarget {
    if reports(modes, shift) {
        WheelTarget::Report
    } else if uses_alternate_scroll(modes, alt_screen) {
        WheelTarget::AlternateScroll
    } else {
        WheelTarget::Scrollback
    }
}

/// The pane the wheel acts on, and the cell to report it at: the pane
/// under the pointer, else the focused pane without a cell. Over the tab
/// bar, a divider or the padding there is no cell to report the wheel
/// at.
pub fn wheel_pane(hit: Hit, focused: PaneId) -> (PaneId, Option<CellPos>) {
    match hit {
        Hit::Pane(pane, pos) => (pane, Some(pos)),
        Hit::Divider(_) | Hit::Nothing => (focused, None),
    }
}

/// The lines a wheel turn of `dx`, `dy` whole lines scrolls up (into the
/// scrollback) when it is not reported: `dy`, or with Shift held and no
/// vertical motion `dx`. macOS turns Shift+wheel into horizontal
/// scrolling, and Shift is how the wheel reaches the scrollback over a
/// program that takes the mouse.
pub fn vertical_lines(dx: i32, dy: i32, shift: bool) -> i32 {
    if shift && dy == 0 { dx } else { dy }
}

/// Turns wheel and trackpad deltas into whole lines, keeping the
/// fractions for the next event. Positive is up (into the scrollback) and
/// left.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Wheel {
    x: f64,
    y: f64,
}

impl Wheel {
    /// Forget fractions (a new trackpad gesture starts).
    pub fn reset(&mut self) {
        *self = Wheel::default();
    }

    /// Add a delta in lines (mouse wheels); returns whole lines to scroll.
    pub fn add_lines(&mut self, dx: f64, dy: f64) -> (i32, i32) {
        (take(&mut self.x, dx), take(&mut self.y, dy))
    }

    /// Add a delta in pixels (trackpads) with cells of `cell` pixels.
    pub fn add_pixels(&mut self, dx: f64, dy: f64, cell: Size) -> (i32, i32) {
        let per = |len: u32| f64::from(len.max(1));
        self.add_lines(dx / per(cell.width), dy / per(cell.height))
    }
}

/// Add `delta` to `acc` and take the whole lines out of it. A change of
/// direction drops the fraction left from the other one.
fn take(acc: &mut f64, delta: f64) -> i32 {
    if !delta.is_finite() {
        return 0;
    }
    if delta != 0.0 && acc.signum() != delta.signum() {
        *acc = 0.0;
    }
    *acc += delta;
    let whole = acc.trunc().clamp(-1e6, 1e6);
    *acc -= whole;
    whole as i32
}

/// The mouse button for a winit button (`None` for unknown extra buttons).
pub fn button(button: winit::event::MouseButton) -> Option<MouseButton> {
    use winit::event::MouseButton as W;
    Some(match button {
        W::Left => MouseButton::Left,
        W::Right => MouseButton::Right,
        W::Middle => MouseButton::Middle,
        W::Back => MouseButton::Back,
        W::Forward => MouseButton::Forward,
        W::Other(_) => return None,
    })
}

/// The pointer shape for what is under it: `reporting` says whether the
/// program in the pane takes the mouse, `requested` is the shape it asked
/// for with OSC 22 (which wins).
pub fn pointer_icon(hit: Hit, reporting: bool, requested: Option<PointerShape>) -> CursorIcon {
    match hit {
        Hit::Divider(Axis::Horizontal) => CursorIcon::ColResize,
        Hit::Divider(Axis::Vertical) => CursorIcon::RowResize,
        Hit::Pane(..) if requested.is_some() => requested.map_or(CursorIcon::Default, program_icon),
        Hit::Pane(..) if !reporting => CursorIcon::Text,
        Hit::Pane(..) | Hit::Nothing => CursorIcon::Default,
    }
}

/// The resize cursor while dragging a divider of a split along `axis`.
pub fn drag_icon(axis: Axis) -> CursorIcon {
    pointer_icon(Hit::Divider(axis), false, None)
}

/// The edge or corner of a `width` × `height` window that `point` is on:
/// within `border` pixels of an edge, and within twice that of a corner
/// (easier to hit). `None` inside.
pub fn resize_edge(width: u32, height: u32, point: Point, border: i32) -> Option<ResizeDirection> {
    let (w, h) = (i64::from(width), i64::from(height));
    let (x, y, border) = (
        i64::from(point.x),
        i64::from(point.y),
        i64::from(border.max(1)),
    );
    if x < 0 || y < 0 || x >= w || y >= h {
        return None;
    }
    let low = |v: i64, d: i64| v < d;
    let high = |v: i64, len: i64, d: i64| v >= len - d;
    let on_x = low(x, border) || high(x, w, border);
    let on_y = low(y, border) || high(y, h, border);
    if !on_x && !on_y {
        return None;
    }
    // Along an edge, the last `2 × border` pixels belong to the corner.
    let corner = 2 * border;
    let west = low(x, border) || (on_y && low(x, corner));
    let east = !west && (high(x, w, border) || (on_y && high(x, w, corner)));
    let north = low(y, border) || (on_x && low(y, corner));
    let south = !north && (high(y, h, border) || (on_x && high(y, h, corner)));
    Some(match (north, south, west, east) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (true, _, _, true) => ResizeDirection::NorthEast,
        (_, true, true, _) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        (true, ..) => ResizeDirection::North,
        (_, true, ..) => ResizeDirection::South,
        (_, _, true, _) => ResizeDirection::West,
        _ => ResizeDirection::East,
    })
}

/// The pointer over an edge or corner the window is resized from.
pub fn resize_icon(direction: ResizeDirection) -> CursorIcon {
    match direction {
        ResizeDirection::North => CursorIcon::NResize,
        ResizeDirection::South => CursorIcon::SResize,
        ResizeDirection::West => CursorIcon::WResize,
        ResizeDirection::East => CursorIcon::EResize,
        ResizeDirection::NorthWest => CursorIcon::NwResize,
        ResizeDirection::NorthEast => CursorIcon::NeResize,
        ResizeDirection::SouthWest => CursorIcon::SwResize,
        ResizeDirection::SouthEast => CursorIcon::SeResize,
    }
}

/// The system pointer for a shape a program asked for: both are named
/// after the CSS `cursor` values.
pub fn program_icon(shape: PointerShape) -> CursorIcon {
    shape.name().parse().unwrap_or_default()
}

/// The mouse buttons held, as a small set.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Buttons(u16);

impl Buttons {
    const ORDER: [MouseButton; 5] = [
        MouseButton::Left,
        MouseButton::Middle,
        MouseButton::Right,
        MouseButton::Back,
        MouseButton::Forward,
    ];

    fn bit(button: MouseButton) -> u16 {
        Self::ORDER
            .iter()
            .position(|&b| b == button)
            .map_or(0, |i| 1 << i)
    }

    /// Mark `button` held or released.
    pub fn set(&mut self, button: MouseButton, held: bool) {
        if held {
            self.0 |= Self::bit(button);
        } else {
            self.0 &= !Self::bit(button);
        }
    }

    /// The lowest button held (what motion reports carry, like xterm).
    pub fn lowest(self) -> Option<MouseButton> {
        Self::ORDER
            .into_iter()
            .find(|&b| self.0 & Self::bit(b) != 0)
    }

    /// Whether no button is held.
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_edges_and_corners() {
        use ResizeDirection::*;
        let at = |x, y| resize_edge(200, 100, Point::new(x, y), 5);
        assert_eq!(at(100, 50), None);
        assert_eq!(at(5, 5), None);
        assert_eq!(at(0, 50), Some(West));
        assert_eq!(at(4, 50), Some(West));
        assert_eq!(at(199, 50), Some(East));
        assert_eq!(at(195, 50), Some(East));
        assert_eq!(at(100, 0), Some(North));
        assert_eq!(at(100, 99), Some(South));
        assert_eq!(at(0, 0), Some(NorthWest));
        assert_eq!(at(199, 99), Some(SouthEast));
        // Corners reach twice the border along each edge.
        assert_eq!(at(9, 0), Some(NorthWest));
        assert_eq!(at(10, 0), Some(North));
        assert_eq!(at(199, 9), Some(NorthEast));
        assert_eq!(at(0, 90), Some(SouthWest));
        // Outside the window, or a window narrower than two borders.
        assert_eq!(at(-1, 50), None);
        assert_eq!(at(200, 50), None);
        assert_eq!(resize_edge(6, 6, Point::new(3, 3), 5), Some(NorthWest));
        assert_eq!(resize_edge(0, 0, Point::new(0, 0), 5), None);
    }
    use meltty_mux::{Direction, LayoutParams, Tab};

    const CELL: Size = Size::new(10, 20);

    #[test]
    fn cells_are_clamped_to_the_grid() {
        let content = Rect::new(100, 50, 800, 400);
        let at = |x, y| cell_at(content, 80, 20, CELL, Point::new(x, y));
        assert_eq!(at(100, 50), CellPos::default());
        let p = at(135, 95);
        assert_eq!((p.col, p.row, p.x, p.y), (3, 2, 35, 45));
        let p = at(5000, 5000);
        assert_eq!((p.col, p.row, p.x, p.y), (79, 19, 799, 399));
        let p = at(-20, -20);
        assert_eq!((p.col, p.row), (0, 0));
    }

    /// Two panes side by side, 100×50 cells in all, 1 px divider.
    fn two_panes() -> (Layout<PaneId>, PaneId, PaneId) {
        let params = LayoutParams {
            divider: 1,
            min_pane: Size::new(20, 20),
            cell: Some(CELL),
            ..LayoutParams::new(Rect::new(0, 0, 1001, 1000))
        };
        let (left, right) = (PaneId::next(), PaneId::next());
        let mut tab = Tab::new(left);
        tab.split(left, Direction::Right, right).unwrap();
        (tab.layout(&params), left, right)
    }

    #[test]
    fn dividers_are_grabbed_near_them() {
        let (layout, left, right) = two_panes();
        let x = layout.dividers[0].rect.x;
        for dx in [-(DIVIDER_GRAB as i32), 0, DIVIDER_GRAB as i32] {
            assert_eq!(
                hit_test(&layout, Point::new(x + dx, 300), CELL),
                Hit::Divider(Axis::Horizontal),
                "{dx}"
            );
        }
        let far = DIVIDER_GRAB as i32 + 1;
        assert!(matches!(
            hit_test(&layout, Point::new(x - far, 300), CELL),
            Hit::Pane(p, _) if p == left
        ));
        let Hit::Pane(p, cell) = hit_test(&layout, Point::new(x + far + 25, 45), CELL) else {
            panic!("expected the right pane");
        };
        assert_eq!(p, right);
        assert_eq!((cell.col, cell.row), (2, 2));
    }

    #[test]
    fn drags_map_to_the_pane_they_started_in() {
        let (layout, left, _) = two_panes();
        let cell = cell_in(&layout, left, Point::new(900, 10), CELL).unwrap();
        let cols = layout.pane(left).unwrap().cols;
        assert_eq!(cell.col, u32::from(cols) - 1, "clamped to the left pane");
    }

    #[test]
    fn the_wheel_goes_to_the_program_the_keys_or_the_scrollback() {
        let off = MouseModes {
            alternate_scroll: true,
            ..MouseModes::default()
        };
        let on = MouseModes {
            protocol: MouseProtocol::Normal,
            ..off
        };
        assert_eq!(wheel_target(&on, false, false), WheelTarget::Report);
        assert_eq!(wheel_target(&on, true, false), WheelTarget::Report);
        assert_eq!(
            wheel_target(&on, false, true),
            WheelTarget::Scrollback,
            "shift"
        );
        assert_eq!(
            wheel_target(&off, true, false),
            WheelTarget::AlternateScroll
        );
        assert_eq!(wheel_target(&off, false, false), WheelTarget::Scrollback);
        let no_1007 = MouseModes {
            alternate_scroll: false,
            ..off
        };
        assert_eq!(wheel_target(&no_1007, true, false), WheelTarget::Scrollback);
    }

    #[test]
    fn a_menu_click_is_a_right_click_or_a_plain_control_click_on_macos() {
        use MouseButton::{Left, Middle, Right};
        let ctrl = Modifiers::CTRL;
        assert!(is_menu_click(Modifiers::empty(), Right, false));
        assert!(is_menu_click(ctrl | Modifiers::SHIFT, Right, true));
        assert!(is_menu_click(ctrl, Left, true));
        assert!(!is_menu_click(ctrl, Left, false), "not on Linux");
        assert!(!is_menu_click(Modifiers::empty(), Left, true));
        assert!(!is_menu_click(ctrl | Modifiers::SHIFT, Left, true));
        assert!(!is_menu_click(ctrl, Middle, true));
    }

    #[test]
    fn right_clicks_open_the_context_menu_unless_the_program_takes_them() {
        use MouseButton::{Left, Middle, Right};
        let none = Modifiers::empty();
        let shift = Modifiers::SHIFT;
        let ctrl = Modifiers::CTRL;
        let off = MouseModes::default();
        let reporting = MouseModes {
            protocol: MouseProtocol::Normal,
            ..off
        };
        let opens = |modes, mods, button, control_click| {
            opens_context_menu(&modes, mods, button, control_click)
        };
        // No mouse reporting: a right click (with Shift too) is the menu's.
        assert!(opens(off, none, Right, false));
        assert!(opens(off, shift, Right, false));
        assert!(opens(off, ctrl, Right, false));
        assert!(!opens(off, none, Left, false));
        assert!(!opens(off, none, Middle, true));
        // vim, htop, tmux: their click, unless Shift bypasses reporting.
        assert!(!opens(reporting, none, Right, false));
        assert!(opens(reporting, shift, Right, false));
        // macOS: a Control-click is a right click, the program's when it
        // reports the mouse; only plain Control (Ctrl+Shift selects).
        assert!(opens(off, ctrl, Left, true));
        assert!(!opens(off, ctrl, Left, false), "not on Linux");
        assert!(!opens(reporting, ctrl, Left, true));
        assert!(!opens(off, ctrl | shift, Left, true));
        assert!(!opens(off, ctrl | Modifiers::ALT, Left, true));
    }

    #[test]
    fn the_wheel_off_the_panes_has_no_cell() {
        let (focused, other) = (PaneId::next(), PaneId::next());
        let cell = CellPos {
            col: 4,
            row: 2,
            ..CellPos::default()
        };
        assert_eq!(
            wheel_pane(Hit::Pane(other, cell), focused),
            (other, Some(cell))
        );
        assert_eq!(wheel_pane(Hit::Nothing, focused), (focused, None));
        assert_eq!(
            wheel_pane(Hit::Divider(Axis::Horizontal), focused),
            (focused, None)
        );
    }

    #[test]
    fn shift_wheel_turned_horizontal_scrolls_vertically() {
        assert_eq!(vertical_lines(0, 3, false), 3);
        assert_eq!(vertical_lines(0, -3, true), -3);
        // macOS: Shift+wheel up arrives as a turn to the left.
        assert_eq!(vertical_lines(3, 0, true), 3);
        assert_eq!(vertical_lines(-2, 0, true), -2);
        // A horizontal scroll without Shift does not scroll the lines.
        assert_eq!(vertical_lines(3, 0, false), 0);
        assert_eq!(vertical_lines(5, 1, true), 1);
    }

    #[test]
    fn trackpad_pixels_accumulate_into_lines() {
        let mut wheel = Wheel::default();
        assert_eq!(wheel.add_pixels(0.0, 15.0, CELL), (0, 0));
        assert_eq!(wheel.add_pixels(0.0, 15.0, CELL), (0, 1), "30 px");
        assert_eq!(wheel.add_pixels(0.0, 50.0, CELL), (0, 3), "10 + 50 px");
        assert_eq!(wheel.add_pixels(0.0, -5.0, CELL), (0, 0));
        assert_eq!(
            wheel.add_pixels(0.0, -15.0, CELL),
            (0, -1),
            "direction change"
        );
        assert_eq!(wheel.add_pixels(25.0, 0.0, CELL), (2, 0));
        wheel.reset();
        assert_eq!(wheel.add_lines(0.0, 2.5), (0, 2));
        assert_eq!(wheel.add_lines(0.0, 0.5), (0, 1));
        assert_eq!(wheel.add_lines(f64::NAN, f64::INFINITY), (0, 0));
    }

    #[test]
    fn pointer_shapes() {
        let cell = CellPos::default();
        let pane = Hit::Pane(PaneId::next(), cell);
        assert_eq!(pointer_icon(pane, false, None), CursorIcon::Text);
        assert_eq!(pointer_icon(pane, true, None), CursorIcon::Default);
        let hand = Some(PointerShape::Pointer);
        assert_eq!(pointer_icon(pane, true, hand), CursorIcon::Pointer);
        assert_eq!(
            pointer_icon(Hit::Divider(Axis::Vertical), false, hand),
            CursorIcon::RowResize,
            "dividers keep theirs"
        );
        assert_eq!(
            pointer_icon(Hit::Divider(Axis::Horizontal), false, None),
            CursorIcon::ColResize
        );
        assert_eq!(drag_icon(Axis::Vertical), CursorIcon::RowResize);
        assert_eq!(pointer_icon(Hit::Nothing, false, None), CursorIcon::Default);
    }

    #[test]
    fn every_program_shape_has_a_system_pointer() {
        let names = [
            "alias",
            "cell",
            "copy",
            "crosshair",
            "e-resize",
            "ew-resize",
            "grab",
            "grabbing",
            "help",
            "move",
            "n-resize",
            "ne-resize",
            "nesw-resize",
            "no-drop",
            "not-allowed",
            "ns-resize",
            "nw-resize",
            "nwse-resize",
            "pointer",
            "progress",
            "s-resize",
            "se-resize",
            "sw-resize",
            "text",
            "vertical-text",
            "w-resize",
            "wait",
            "zoom-in",
            "zoom-out",
        ];
        for name in names {
            let shape = PointerShape::from_name(name).expect(name);
            assert_ne!(program_icon(shape), CursorIcon::Default, "{name}");
        }
        assert_eq!(program_icon(PointerShape::Default), CursorIcon::Default);
    }

    #[test]
    fn held_buttons() {
        let mut held = Buttons::default();
        assert!(held.is_empty());
        held.set(MouseButton::Right, true);
        held.set(MouseButton::Middle, true);
        assert_eq!(held.lowest(), Some(MouseButton::Middle));
        held.set(MouseButton::Middle, false);
        assert_eq!(held.lowest(), Some(MouseButton::Right));
        held.set(MouseButton::Right, false);
        assert!(held.is_empty());
    }
}
