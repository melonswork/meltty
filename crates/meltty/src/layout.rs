//! Window geometry and the window's split and tab model.
//!
//! - Where a tab's panes go in a window, in physical pixels, and how mux
//!   rectangles become render rectangles and terminal sizes.
//! - [`LayoutCommand`]s (split, focus, resize, zoom, tabs …) applied to a
//!   window's [`meltty_mux::Window`] by [`apply`], which only changes the
//!   model and says what the window must do about it ([`Outcome`]):
//!   start a pane, close panes, lay out again.
//!
//! Everything here is pure, so the window and the headless snapshot mode
//! lay panes out the same way, and the commands are tested without a
//! window system.

use meltty_config::Config;
use meltty_config::schema::TabBarPosition;
use meltty_font::CellMetrics;
use meltty_mux::{Axis, Direction, LayoutParams, PaneLayout, Size, Tab};
use meltty_render::Rect;
use meltty_term::TermSize;

use crate::pane::PaneId;

/// A window's tabs and splits, keyed by pane.
pub type Mux = meltty_mux::Window<PaneId>;

/// What a window has at its top besides a tab bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TopChrome {
    /// Nothing over the content: the system's title bar is outside it, or
    /// there is none.
    None,
    /// A transparent title bar over the content, this many logical points
    /// high: the panes, and a tab bar at the top, start below it, out of
    /// the window buttons' way.
    Inset(f32),
}

/// Where a window's chrome goes, in physical pixels: what is kept from
/// the panes at the top and the bottom, and where the tab bar is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChromeLayout {
    /// The tab bar, while it is shown: across the whole width, at the top
    /// (below a transparent title bar) or at the bottom, as
    /// `tabs.position` says.
    pub tab_bar: Option<meltty_mux::Rect>,
    /// What is above a tab bar at the top, painted like it: the strip
    /// under a transparent title bar.
    pub above: Option<meltty_mux::Rect>,
    /// Pixels at the top that are not pane area (padding not counted).
    pub top: u32,
    /// Pixels at the bottom that are not pane area (padding not counted).
    pub bottom: u32,
    /// The part of the window pane tiles may cover (see [`tile_in`]): all
    /// of it but the tab bar and what is above a bar at the top.
    pub bounds: meltty_mux::Rect,
}

impl ChromeLayout {
    /// The chrome of a window `size` physical pixels big at display
    /// `scale`, with `top` over its content and a tab bar `tab_bar`
    /// physical pixels high (0: hidden).
    pub fn new(
        config: &Config,
        size: (u32, u32),
        scale: f32,
        top: TopChrome,
        tab_bar: u32,
    ) -> ChromeLayout {
        let (width, height) = size;
        let inset = match top {
            TopChrome::None => 0,
            TopChrome::Inset(points) => px(points, scale),
        };
        let whole = meltty_mux::Rect::new(0, 0, width, height);
        let y = |v: u32| i32::try_from(v).unwrap_or(i32::MAX);
        if tab_bar == 0 {
            return ChromeLayout {
                tab_bar: None,
                above: None,
                top: inset,
                bottom: 0,
                bounds: whole,
            };
        }
        match config.tabs.position {
            TabBarPosition::Top => {
                let bar = meltty_mux::Rect::new(0, y(inset), width, tab_bar.min(height));
                let below = bar.bottom().clamp(0, y(height)) as u32;
                ChromeLayout {
                    tab_bar: Some(bar),
                    above: (inset > 0).then(|| meltty_mux::Rect::new(0, 0, width, inset)),
                    top: inset + tab_bar,
                    bottom: 0,
                    bounds: meltty_mux::Rect::new(0, y(below), width, height - below),
                }
            }
            TabBarPosition::Bottom => {
                let bar_y = height.saturating_sub(tab_bar);
                ChromeLayout {
                    tab_bar: Some(meltty_mux::Rect::new(
                        0,
                        y(bar_y),
                        width,
                        tab_bar.min(height),
                    )),
                    above: None,
                    top: inset,
                    bottom: tab_bar,
                    bounds: meltty_mux::Rect::new(0, 0, width, bar_y),
                }
            }
        }
    }
}

/// The mux layout parameters of a window `size` physical pixels big at
/// display `scale` with `chrome`: the window minus its padding and the
/// chrome, dividers of the configured width, panes at least 2×1 cells,
/// splits snapped to the cell grid.
pub fn layout_params(
    config: &Config,
    metrics: &CellMetrics,
    size: (u32, u32),
    scale: f32,
    chrome: &ChromeLayout,
) -> LayoutParams {
    let (width, height) = size;
    let pad_x = px(config.window.padding.x, scale);
    let pad_y = px(config.window.padding.y, scale);
    let top = pad_y + chrome.top;
    LayoutParams {
        area: meltty_mux::Rect::new(
            pad_x as i32,
            top as i32,
            width.saturating_sub(2 * pad_x),
            height.saturating_sub(top + pad_y + chrome.bottom),
        ),
        divider: px(config.panes.divider_width, scale),
        min_pane: Size::new(metrics.cell_width * 2, metrics.cell_height),
        cell: Some(Size::new(metrics.cell_width, metrics.cell_height)),
        padding: 0,
    }
}

/// The terminal size of a laid out pane (at least 2×1 cells).
pub fn term_size<P>(pane: &PaneLayout<P>, metrics: &CellMetrics) -> TermSize {
    TermSize {
        cols: pane.cols.max(2),
        rows: pane.rows.max(1),
        cell_width: u16::try_from(metrics.cell_width).unwrap_or(u16::MAX),
        cell_height: u16::try_from(metrics.cell_height).unwrap_or(u16::MAX),
    }
}

/// Logical pixels → physical pixels.
pub fn px(logical: f32, scale: f32) -> u32 {
    (logical.max(0.0) * scale).round() as u32
}

/// A mux rectangle for the renderer.
pub fn rect(r: meltty_mux::Rect) -> Rect {
    Rect::new(r.x as f32, r.y as f32, r.width as f32, r.height as f32)
}

/// A pane's tile, extended over the window padding where it touches the
/// edge of the pane area, so a pane background reaches the window edge.
pub fn tile(r: meltty_mux::Rect, area: meltty_mux::Rect, width: u32, height: u32) -> Rect {
    tile_in(r, area, meltty_mux::Rect::new(0, 0, width, height))
}

/// A pane's tile, extended over the window padding up to `bounds` where
/// it touches the edge of the pane area (see [`pane_bounds`]).
pub fn tile_in(r: meltty_mux::Rect, area: meltty_mux::Rect, bounds: meltty_mux::Rect) -> Rect {
    let left = if r.x <= area.x { bounds.x } else { r.x };
    let top = if r.y <= area.y { bounds.y } else { r.y };
    let right = if r.right() >= area.right() {
        bounds.right()
    } else {
        r.right()
    };
    let bottom = if r.bottom() >= area.bottom() {
        bounds.bottom()
    } else {
        r.bottom()
    };
    Rect::new(
        left as f32,
        top as f32,
        (right - left).max(0) as f32,
        (bottom - top).max(0) as f32,
    )
}

/// A change to a window's tabs and splits. Commands act on the focused
/// pane and the active tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutCommand {
    /// Split the focused pane; the new pane goes on that side and gets
    /// the focus.
    Split(Direction),
    /// Close the focused pane.
    ClosePane,
    /// Open a tab after the last one and activate it.
    NewTab,
    /// Close the active tab with all its panes.
    CloseTab,
    /// Focus the neighbour of the focused pane in a direction.
    Focus(Direction),
    /// Focus the next pane of the tab (wrapping).
    FocusNext,
    /// Focus the previous pane of the tab (wrapping).
    FocusPrevious,
    /// Move the focused pane's nearest divider on that axis one cell in
    /// that direction.
    Resize(Direction),
    /// Maximize the focused pane in its tab, or restore the layout.
    ToggleZoom,
    /// Give all panes of the tab equal space.
    Equalize,
    /// Send input to every pane of the tab, or only the focused one.
    ToggleBroadcast,
    /// Activate the next tab (wrapping).
    NextTab,
    /// Activate the previous tab (wrapping).
    PreviousTab,
    /// Activate tab N, counting from 1; past the last tab nothing happens.
    GotoTab(u16),
    /// Move the active tab one place left (wrapping).
    MoveTabLeft,
    /// Move the active tab one place right (wrapping).
    MoveTabRight,
}

/// What the window must do after [`apply`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing changed.
    Unchanged,
    /// The focus, the layout or the active tab changed: lay out and draw
    /// again.
    Changed,
    /// A pane was added (split or new tab) and focused: start its program.
    Spawn(PaneId),
    /// These panes must be closed (their programs hung up). The model is
    /// not changed yet: closing a pane removes it.
    Close(Vec<PaneId>),
}

/// Apply `command` to `mux` laid out with `params`. New panes get fresh
/// ids from [`PaneId::next`].
pub fn apply(mux: &mut Mux, command: LayoutCommand, params: &LayoutParams) -> Outcome {
    let changed = |c: bool| {
        if c {
            Outcome::Changed
        } else {
            Outcome::Unchanged
        }
    };
    let focused = mux.focused_pane();
    match command {
        LayoutCommand::Split(direction) => {
            if !mux.active_tab().can_split(focused, direction, params) {
                log::info!("{focused} is too small to split");
                return Outcome::Unchanged;
            }
            let pane = PaneId::next();
            match mux.split(focused, direction, pane) {
                Ok(_) => Outcome::Spawn(pane),
                Err(e) => {
                    log::warn!("cannot split {focused}: {e}");
                    Outcome::Unchanged
                }
            }
        }
        LayoutCommand::ClosePane => Outcome::Close(vec![focused]),
        LayoutCommand::NewTab => {
            let pane = PaneId::next();
            match mux.add_tab(Tab::new(pane)) {
                Ok(_) => Outcome::Spawn(pane),
                Err(e) => {
                    log::warn!("cannot open a tab: {e}");
                    Outcome::Unchanged
                }
            }
        }
        LayoutCommand::CloseTab => Outcome::Close(mux.active_tab().panes()),
        LayoutCommand::Focus(direction) => changed(
            mux.active_tab_mut()
                .focus_direction(direction, params)
                .is_some(),
        ),
        LayoutCommand::FocusNext => changed(mux.active_tab_mut().focus_next() != focused),
        LayoutCommand::FocusPrevious => changed(mux.active_tab_mut().focus_previous() != focused),
        LayoutCommand::Resize(direction) => {
            let cell = params.cell.unwrap_or(Size::new(1, 1));
            let amount = match direction.axis() {
                Axis::Horizontal => cell.width,
                Axis::Vertical => cell.height,
            };
            changed(
                mux.active_tab_mut()
                    .resize_focused(direction, amount.max(1), params)
                    > 0,
            )
        }
        LayoutCommand::ToggleZoom => {
            let tab = mux.active_tab_mut();
            if tab.len() > 1 {
                tab.toggle_zoom();
            }
            changed(tab.len() > 1)
        }
        LayoutCommand::Equalize => {
            mux.active_tab_mut().equalize();
            Outcome::Changed
        }
        LayoutCommand::ToggleBroadcast => {
            let on = mux.active_tab_mut().toggle_broadcast();
            log::info!("broadcast input {}", if on { "on" } else { "off" });
            Outcome::Changed
        }
        LayoutCommand::NextTab => {
            let before = mux.active();
            changed(mux.select_next() != before)
        }
        LayoutCommand::PreviousTab => {
            let before = mux.active();
            changed(mux.select_previous() != before)
        }
        LayoutCommand::GotoTab(n) => {
            let index = usize::from(n.max(1)) - 1;
            if index >= mux.len() || index == mux.active() {
                return Outcome::Unchanged;
            }
            changed(mux.select(index).is_ok())
        }
        LayoutCommand::MoveTabLeft => {
            let before = mux.active();
            changed(mux.move_active_left() != before)
        }
        LayoutCommand::MoveTabRight => {
            let before = mux.active();
            changed(mux.move_active_right() != before)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 100×50-cell area of 10×20 px cells with 1 px dividers.
    fn params() -> LayoutParams {
        LayoutParams {
            divider: 1,
            min_pane: Size::new(20, 20),
            cell: Some(Size::new(10, 20)),
            ..LayoutParams::new(meltty_mux::Rect::new(0, 0, 1000, 1000))
        }
    }

    fn test_metrics() -> CellMetrics {
        CellMetrics {
            cell_width: 10,
            cell_height: 20,
            baseline: 15,
            underline_position: 17,
            underline_thickness: 1,
            strikeout_position: 10,
            strikeout_thickness: 1,
            box_thickness: 1,
            font_size: 16.0,
            ascent: 14.0,
            descent: 4.0,
            advance: 10.0,
        }
    }

    #[test]
    fn padding_and_title_bar_inset_the_panes() {
        let metrics = test_metrics();
        let mut config = Config::default();
        config.window.padding.x = 5.0;
        config.window.padding.y = 4.0;
        let size = (1000, 800);
        let chrome = ChromeLayout::new(&config, size, 2.0, TopChrome::None, 0);
        let p = layout_params(&config, &metrics, size, 2.0, &chrome);
        assert_eq!(p.area, meltty_mux::Rect::new(10, 8, 980, 784));
        let chrome = ChromeLayout::new(&config, size, 2.0, TopChrome::Inset(28.0), 0);
        let p = layout_params(&config, &metrics, size, 2.0, &chrome);
        assert_eq!(p.area, meltty_mux::Rect::new(10, 64, 980, 728));
        assert_eq!(p.cell, Some(Size::new(10, 20)));
        assert_eq!(chrome.above, None, "nothing to paint without a tab bar");
        assert_eq!(
            chrome.bounds,
            meltty_mux::Rect::new(0, 0, 1000, 800),
            "the panes reach under a transparent title bar"
        );
    }

    #[test]
    fn the_tab_bar_takes_its_height_at_the_top_or_bottom() {
        let mut config = Config::default();
        config.window.padding.x = 5.0;
        config.window.padding.y = 4.0;
        let metrics = CellMetrics {
            cell_width: 10,
            cell_height: 20,
            ..test_metrics()
        };
        let size = (1000, 800);
        let chrome = ChromeLayout::new(&config, size, 2.0, TopChrome::Inset(28.0), 30);
        let p = layout_params(&config, &metrics, size, 2.0, &chrome);
        assert_eq!(p.area, meltty_mux::Rect::new(10, 94, 980, 698));
        assert_eq!(chrome.tab_bar, Some(meltty_mux::Rect::new(0, 56, 1000, 30)));
        assert_eq!(chrome.above, Some(meltty_mux::Rect::new(0, 0, 1000, 56)));
        assert_eq!(chrome.bounds, meltty_mux::Rect::new(0, 86, 1000, 714));
        let hidden = ChromeLayout::new(&config, size, 2.0, TopChrome::Inset(28.0), 0);
        assert_eq!(hidden.tab_bar, None);

        config.tabs.position = TabBarPosition::Bottom;
        let chrome = ChromeLayout::new(&config, size, 2.0, TopChrome::None, 30);
        let p = layout_params(&config, &metrics, size, 2.0, &chrome);
        assert_eq!(p.area, meltty_mux::Rect::new(10, 8, 980, 754));
        let chrome = ChromeLayout::new(&config, size, 2.0, TopChrome::Inset(28.0), 30);
        assert_eq!(
            chrome.tab_bar,
            Some(meltty_mux::Rect::new(0, 770, 1000, 30))
        );
        assert_eq!(chrome.above, None);
        assert_eq!(chrome.bounds, meltty_mux::Rect::new(0, 0, 1000, 770));
    }

    #[test]
    fn tiles_stop_at_the_tab_bar() {
        let area = meltty_mux::Rect::new(10, 94, 980, 698);
        let bounds = meltty_mux::Rect::new(0, 86, 1000, 714);
        let t = tile_in(area, area, bounds);
        assert_eq!((t.x, t.y, t.width, t.height), (0.0, 86.0, 1000.0, 714.0));
    }

    fn spawned(outcome: Outcome) -> PaneId {
        match outcome {
            Outcome::Spawn(pane) => pane,
            other => panic!("expected a new pane, got {other:?}"),
        }
    }

    #[test]
    fn split_adds_a_focused_pane_on_that_side() {
        let p = params();
        let first = PaneId::next();
        let mut mux = Mux::new(Tab::new(first));
        let right = spawned(apply(&mut mux, LayoutCommand::Split(Direction::Right), &p));
        assert_eq!(mux.focused_pane(), right);
        let layout = mux.active_tab().layout(&p);
        assert!(layout.pane(right).unwrap().rect.x > layout.pane(first).unwrap().rect.x);
        let below = spawned(apply(&mut mux, LayoutCommand::Split(Direction::Down), &p));
        let layout = mux.active_tab().layout(&p);
        assert!(layout.pane(below).unwrap().rect.y > layout.pane(right).unwrap().rect.y);
        assert_eq!(mux.active_tab().panes(), [first, right, below]);
    }

    #[test]
    fn tiny_panes_are_not_split() {
        let p = LayoutParams {
            area: meltty_mux::Rect::new(0, 0, 30, 20),
            ..params()
        };
        let mut mux = Mux::new(Tab::new(PaneId::next()));
        let outcome = apply(&mut mux, LayoutCommand::Split(Direction::Right), &p);
        assert_eq!(outcome, Outcome::Unchanged);
        assert_eq!(mux.panes().len(), 1);
    }

    #[test]
    fn focus_moves_by_direction_and_order() {
        let p = params();
        let left = PaneId::next();
        let mut mux = Mux::new(Tab::new(left));
        let right = spawned(apply(&mut mux, LayoutCommand::Split(Direction::Right), &p));
        let outcome = apply(&mut mux, LayoutCommand::Focus(Direction::Left), &p);
        assert_eq!((outcome, mux.focused_pane()), (Outcome::Changed, left));
        let outcome = apply(&mut mux, LayoutCommand::Focus(Direction::Up), &p);
        assert_eq!(outcome, Outcome::Unchanged, "nothing above");
        apply(&mut mux, LayoutCommand::FocusNext, &p);
        assert_eq!(mux.focused_pane(), right);
        apply(&mut mux, LayoutCommand::FocusNext, &p);
        assert_eq!(mux.focused_pane(), left, "wraps around");
        apply(&mut mux, LayoutCommand::FocusPrevious, &p);
        assert_eq!(mux.focused_pane(), right);
    }

    #[test]
    fn resize_moves_the_divider_one_cell() {
        let p = params();
        let left = PaneId::next();
        let mut mux = Mux::new(Tab::new(left));
        apply(&mut mux, LayoutCommand::Split(Direction::Right), &p);
        let width = |mux: &Mux| mux.active_tab().layout(&p).pane(left).unwrap().rect.width;
        let before = width(&mux);
        let outcome = apply(&mut mux, LayoutCommand::Resize(Direction::Right), &p);
        assert_eq!(outcome, Outcome::Changed);
        assert_eq!(width(&mux), before + 10);
        apply(&mut mux, LayoutCommand::Resize(Direction::Left), &p);
        apply(&mut mux, LayoutCommand::Resize(Direction::Left), &p);
        assert_eq!(width(&mux), before - 10);
        let outcome = apply(&mut mux, LayoutCommand::Resize(Direction::Up), &p);
        assert_eq!(outcome, Outcome::Unchanged, "no split on that axis");
    }

    #[test]
    fn zoom_shows_only_the_focused_pane() {
        let p = params();
        let mut mux = Mux::new(Tab::new(PaneId::next()));
        assert_eq!(
            apply(&mut mux, LayoutCommand::ToggleZoom, &p),
            Outcome::Unchanged,
            "a single pane does not zoom"
        );
        let right = spawned(apply(&mut mux, LayoutCommand::Split(Direction::Right), &p));
        apply(&mut mux, LayoutCommand::ToggleZoom, &p);
        let layout = mux.active_tab().layout(&p);
        assert_eq!(layout.panes.len(), 1);
        assert_eq!(layout.panes[0].pane, right);
        assert_eq!(layout.panes[0].rect, p.area);
        apply(&mut mux, LayoutCommand::ToggleZoom, &p);
        assert_eq!(mux.active_tab().layout(&p).panes.len(), 2);
    }

    #[test]
    fn broadcast_sends_to_every_pane_of_the_tab() {
        let p = params();
        let first = PaneId::next();
        let mut mux = Mux::new(Tab::new(first));
        let second = spawned(apply(&mut mux, LayoutCommand::Split(Direction::Down), &p));
        assert_eq!(mux.active_tab().input_panes(), [second]);
        apply(&mut mux, LayoutCommand::ToggleBroadcast, &p);
        assert_eq!(mux.active_tab().input_panes(), [first, second]);
        apply(&mut mux, LayoutCommand::ToggleBroadcast, &p);
        assert_eq!(mux.active_tab().input_panes(), [second]);
    }

    #[test]
    fn tabs_open_switch_move_and_close() {
        let p = params();
        let first = PaneId::next();
        let mut mux = Mux::new(Tab::new(first));
        let second = spawned(apply(&mut mux, LayoutCommand::NewTab, &p));
        let third = spawned(apply(&mut mux, LayoutCommand::NewTab, &p));
        assert_eq!((mux.len(), mux.active(), mux.focused_pane()), (3, 2, third));
        apply(&mut mux, LayoutCommand::NextTab, &p);
        assert_eq!(mux.focused_pane(), first, "wraps around");
        apply(&mut mux, LayoutCommand::PreviousTab, &p);
        assert_eq!(mux.focused_pane(), third);
        assert_eq!(
            apply(&mut mux, LayoutCommand::GotoTab(2), &p),
            Outcome::Changed
        );
        assert_eq!(mux.focused_pane(), second);
        assert_eq!(
            apply(&mut mux, LayoutCommand::GotoTab(9), &p),
            Outcome::Unchanged
        );
        apply(&mut mux, LayoutCommand::MoveTabLeft, &p);
        assert_eq!((mux.active(), mux.tab(1).unwrap().focused()), (0, first));
        apply(&mut mux, LayoutCommand::MoveTabRight, &p);
        assert_eq!(mux.active(), 1);
        let split = spawned(apply(&mut mux, LayoutCommand::Split(Direction::Right), &p));
        assert_eq!(
            apply(&mut mux, LayoutCommand::CloseTab, &p),
            Outcome::Close(vec![second, split])
        );
        assert_eq!(
            apply(&mut mux, LayoutCommand::ClosePane, &p),
            Outcome::Close(vec![split])
        );
    }

    #[test]
    fn a_single_tab_does_not_switch() {
        let p = params();
        let mut mux = Mux::new(Tab::new(PaneId::next()));
        for command in [
            LayoutCommand::NextTab,
            LayoutCommand::PreviousTab,
            LayoutCommand::MoveTabLeft,
            LayoutCommand::MoveTabRight,
            LayoutCommand::GotoTab(1),
            LayoutCommand::FocusNext,
        ] {
            assert_eq!(
                apply(&mut mux, command, &p),
                Outcome::Unchanged,
                "{command:?}"
            );
        }
    }

    #[test]
    fn tiles_reach_the_window_edges() {
        let area = meltty_mux::Rect::new(10, 8, 100, 50);
        let t = tile(area, area, 120, 66);
        assert_eq!((t.x, t.y, t.width, t.height), (0.0, 0.0, 120.0, 66.0));
        let left = meltty_mux::Rect::new(10, 8, 40, 50);
        let t = tile(left, area, 120, 66);
        assert_eq!((t.x, t.width), (0.0, 50.0));
    }

    #[test]
    fn logical_to_physical() {
        assert_eq!(px(6.0, 2.0), 12);
        assert_eq!(px(-1.0, 2.0), 0);
        assert_eq!(px(1.3, 1.5), 2);
    }
}
