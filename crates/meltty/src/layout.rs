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

use meltty_config::schema::TabBarPosition;
use meltty_config::{Config, PaneHandles};
use meltty_font::CellMetrics;
use meltty_mux::{Axis, Direction, LayoutParams, PaneLayout, Size, Tab};
use meltty_render::Rect;
use meltty_term::TermSize;

use crate::pane::PaneId;
use crate::pane_title;
use crate::tabs::row;

/// A window's tabs and splits, keyed by pane.
pub type Mux = meltty_mux::Window<PaneId>;

/// The title bar a window has (`window.decorations`, as far as the
/// platform has it), as the layout sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TitleBar {
    /// The system's title bar outside the content, or none.
    Native,
    /// A transparent title bar over the content, this many logical points
    /// high.
    Transparent(f32),
    /// The unified title row: the title bar and the tab bar in one. The
    /// row is at least as high as the system's title bar under it, this
    /// many logical points.
    Unified(f32),
}

impl TitleBar {
    /// What is at the top of a window with `tabs` tabs, fullscreen or not,
    /// at display `scale` with cells `cell_height` physical pixels high.
    /// Fullscreen hides title bars, and with them a unified row with no
    /// tabs to show; one with tabs is only as high as the tab bar there.
    pub fn top(
        self,
        config: &Config,
        tabs: usize,
        fullscreen: bool,
        scale: f32,
        cell_height: u32,
    ) -> TopChrome {
        match self {
            TitleBar::Native => TopChrome::None,
            TitleBar::Transparent(_) if fullscreen => TopChrome::None,
            TitleBar::Transparent(points) => TopChrome::Inset(points),
            TitleBar::Unified(_) if fullscreen && !tabs_in_row(config, tabs) => TopChrome::None,
            TitleBar::Unified(points) => {
                let titlebar = if fullscreen { 0 } else { px(points, scale) };
                TopChrome::Row(row::height(titlebar, cell_height))
            }
        }
    }
}

/// Whether a unified row shows the tabs of a window with `tabs` tabs
/// (else the window title): when the tab bar would show, at the top.
pub fn tabs_in_row(config: &Config, tabs: usize) -> bool {
    config.tabs.position == TabBarPosition::Top && config.tabs.visibility.is_visible(tabs)
}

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
    /// The unified title row, this many physical pixels high: the title
    /// bar, and the tab bar too when the tabs are at the top.
    Row(u32),
}

/// Where a window's chrome goes, in physical pixels: what is kept from
/// the panes at the top and the bottom, and where the tab bar is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChromeLayout {
    /// The unified title row, across the top.
    pub row: Option<meltty_mux::Rect>,
    /// The tab bar, while it is shown on its own: across the whole width,
    /// at the top (below a transparent title bar) or at the bottom, as
    /// `tabs.position` says. Tabs in a unified row are not in it.
    pub tab_bar: Option<meltty_mux::Rect>,
    /// What is above a tab bar at the top, painted like it: the strip
    /// under a transparent title bar.
    pub above: Option<meltty_mux::Rect>,
    /// Pixels at the top that are not pane area (padding not counted).
    pub top: u32,
    /// Pixels at the bottom that are not pane area (padding not counted).
    pub bottom: u32,
    /// The part of the window pane tiles may cover (see [`tile_in`]): all
    /// of it but the unified row, the tab bar and what is above a bar at
    /// the top.
    pub bounds: meltty_mux::Rect,
}

impl ChromeLayout {
    /// The chrome of a window `size` physical pixels big at display
    /// `scale`, with `top` over its content and a tab bar `tab_bar`
    /// physical pixels high (0: hidden; at the top of a unified row, the
    /// tabs are in the row).
    pub fn new(
        config: &Config,
        size: (u32, u32),
        scale: f32,
        top: TopChrome,
        tab_bar: u32,
    ) -> ChromeLayout {
        let (width, height) = size;
        let (inset, tab_bar) = extent(config, scale, top, tab_bar);
        let (row, inset) = match top {
            TopChrome::None | TopChrome::Inset(_) => (None, inset),
            TopChrome::Row(_) => {
                let row = inset.min(height);
                (Some(meltty_mux::Rect::new(0, 0, width, row)), row)
            }
        };
        let y = |v: u32| i32::try_from(v).unwrap_or(i32::MAX);
        // Panes reach under a transparent title bar, not under the row.
        let start = if row.is_some() { inset } else { 0 };
        if tab_bar == 0 {
            return ChromeLayout {
                row,
                tab_bar: None,
                above: None,
                top: inset,
                bottom: 0,
                bounds: meltty_mux::Rect::new(0, y(start), width, height - start),
            };
        }
        match config.tabs.position {
            TabBarPosition::Top => {
                let bar = meltty_mux::Rect::new(0, y(inset), width, tab_bar.min(height));
                let below = bar.bottom().clamp(0, y(height)) as u32;
                ChromeLayout {
                    row,
                    tab_bar: Some(bar),
                    above: (inset > 0).then(|| meltty_mux::Rect::new(0, 0, width, inset)),
                    top: inset + tab_bar,
                    bottom: 0,
                    bounds: meltty_mux::Rect::new(0, y(below), width, height - below),
                }
            }
            TabBarPosition::Bottom => {
                let bar_y = height.saturating_sub(tab_bar).max(start);
                ChromeLayout {
                    row,
                    tab_bar: Some(meltty_mux::Rect::new(
                        0,
                        y(bar_y),
                        width,
                        tab_bar.min(height - bar_y),
                    )),
                    above: None,
                    top: inset,
                    bottom: tab_bar,
                    bounds: meltty_mux::Rect::new(0, y(start), width, bar_y - start),
                }
            }
        }
    }

    /// The size of a window at display `scale` whose chrome (`top` and a
    /// tab bar `tab_bar` physical pixels high, as for [`ChromeLayout::new`])
    /// leaves `content` physical pixels to the panes and their padding,
    /// however low the content is.
    pub fn window_size(
        config: &Config,
        content: (u32, u32),
        scale: f32,
        top: TopChrome,
        tab_bar: u32,
    ) -> (u32, u32) {
        let (top, tab_bar) = extent(config, scale, top, tab_bar);
        let height = content.1.saturating_add(top).saturating_add(tab_bar);
        (content.0, height)
    }
}

/// Physical pixels `top` and a tab bar `tab_bar` high take from a window
/// at display `scale`, before a window lower than them cuts them short:
/// the title bar inset or the unified row at the top, and the tab bar
/// (none of its own when a unified row holds the tabs).
fn extent(config: &Config, scale: f32, top: TopChrome, tab_bar: u32) -> (u32, u32) {
    match top {
        TopChrome::None => (0, tab_bar),
        TopChrome::Inset(points) => (px(points, scale), tab_bar),
        TopChrome::Row(row) => match config.tabs.position {
            TabBarPosition::Top => (row, 0),
            TabBarPosition::Bottom => (row, tab_bar),
        },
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
        title_bar: match config.panes.handles {
            PaneHandles::TitleBars => pane_title::bar_height(metrics.cell_height),
            PaneHandles::Corner | PaneHandles::None => 0,
        },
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
    rect(tile_rect(r, area, bounds))
}

/// The dividers of `layout` (laid out in `area`), extended over the
/// window padding up to `bounds` as the pane tiles on either side are,
/// so title bars and pane backgrounds that reach into the padding stay
/// apart there too.
pub fn dividers(
    layout: &meltty_mux::Layout<PaneId>,
    area: meltty_mux::Rect,
    bounds: meltty_mux::Rect,
) -> Vec<Rect> {
    layout
        .dividers
        .iter()
        .map(|d| tile_in(d.rect, area, bounds))
        .collect()
}

/// [`tile_in`] in whole pixels.
pub fn tile_rect(
    r: meltty_mux::Rect,
    area: meltty_mux::Rect,
    bounds: meltty_mux::Rect,
) -> meltty_mux::Rect {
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
    let extent = |from: i32, to: i32| u32::try_from(to - from).unwrap_or(0);
    meltty_mux::Rect::new(left, top, extent(left, right), extent(top, bottom))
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
    /// Close every tab but the active one.
    CloseOtherTabs,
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
    /// Swap the focused pane with its neighbour in a direction; the
    /// focus moves with it.
    Swap(Direction),
    /// Turn the active tab's layout a quarter turn (Terminator's rotate).
    Rotate {
        /// Clockwise: panes side by side end up stacked, the left one on
        /// top.
        clockwise: bool,
    },
    /// Move the focused pane into a tab of its own, right of the active
    /// one.
    MovePaneToNewTab,
    /// Send input to every pane of the tab, or only the focused one.
    ToggleBroadcast,
    /// Start or stop broadcasting to every pane of every tab.
    ToggleBroadcastAll,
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
    /// These tabs (their panes) must be closed one after the other, in
    /// this order: the last first, so the places of those still to close
    /// stay as they were, and undoing brings them back where they were.
    CloseTabs(Vec<Vec<PaneId>>),
}

/// The panes of every tab of `mux` but the active one, a tab at a time,
/// the last tab first (see [`Outcome::CloseTabs`]).
pub fn other_tabs(mux: &Mux) -> Vec<Vec<PaneId>> {
    let active = mux.active();
    (0..mux.len())
        .rev()
        .filter(|&index| index != active)
        .filter_map(|index| mux.tab(index).map(Tab::panes))
        .collect()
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
        LayoutCommand::CloseOtherTabs => {
            let others = other_tabs(mux);
            if others.is_empty() {
                Outcome::Unchanged
            } else {
                Outcome::CloseTabs(others)
            }
        }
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
        LayoutCommand::Swap(direction) => changed(
            mux.active_tab_mut()
                .swap_direction(direction, params)
                .is_some(),
        ),
        LayoutCommand::Rotate { clockwise } => changed(mux.active_tab_mut().rotate(clockwise)),
        LayoutCommand::MovePaneToNewTab => {
            if mux.active_tab().len() < 2 {
                return Outcome::Unchanged;
            }
            changed(mux.move_pane_to_new_tab(focused, mux.active() + 1).is_ok())
        }
        LayoutCommand::ToggleBroadcast => {
            let on = mux.active_tab_mut().toggle_broadcast();
            log::info!("broadcast input {}", if on { "on" } else { "off" });
            Outcome::Changed
        }
        LayoutCommand::ToggleBroadcastAll => {
            let on = mux.toggle_broadcast_all();
            log::info!(
                "broadcast input to all tabs {}",
                if on { "on" } else { "off" }
            );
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
    fn title_bars_take_their_height_from_the_terminals() {
        let metrics = test_metrics();
        let mut config = Config::default();
        config.window.padding.x = 0.0;
        config.window.padding.y = 0.0;
        let size = (1000, 800);
        let chrome = ChromeLayout::new(&config, size, 2.0, TopChrome::None, 0);
        let plain = layout_params(&config, &metrics, size, 2.0, &chrome);
        assert_eq!(plain.title_bar, 0, "corner handles take no room");
        config.panes.handles = PaneHandles::TitleBars;
        let p = layout_params(&config, &metrics, size, 2.0, &chrome);
        assert_eq!(p.title_bar, pane_title::bar_height(20));
        assert_eq!(p.title_bar, 24, "a line and a little");
        let mut mux = Mux::new(Tab::new(PaneId::next()));
        let top = mux.focused_pane();
        let Outcome::Spawn(bottom) = apply(&mut mux, LayoutCommand::Split(Direction::Down), &p)
        else {
            panic!("split");
        };
        let layout = mux.active_tab().layout(&p);
        let (top, bottom) = (layout.pane(top).unwrap(), layout.pane(bottom).unwrap());
        assert_eq!(top.title_bar.map(|b| b.height), Some(24));
        assert_eq!(top.content.y, 24, "the grid starts under the bar");
        // 800 px less two bars and a 2 px divider, in rows of 20 px: the
        // terminals (and their PTYs) get the rows the bars leave.
        let rows = top.rows + bottom.rows;
        assert_eq!(u32::from(rows), (800 - 2 * 24 - 2) / 20);
        assert_eq!(term_size(top, &metrics).rows, top.rows);
        // A lone pane has none.
        let lone = Mux::new(Tab::new(PaneId::next()));
        let layout = lone.active_tab().layout(&p);
        assert_eq!(layout.panes[0].title_bar, None);
        assert_eq!(layout.panes[0].rows, 40);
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
    fn a_unified_row_is_the_title_bar_and_holds_the_tabs() {
        let mut config = Config::default();
        config.window.padding.x = 5.0;
        config.window.padding.y = 4.0;
        let metrics = test_metrics();
        let size = (1000, 800);
        // Tabs in the row: no tab bar of its own, panes below the row.
        let chrome = ChromeLayout::new(&config, size, 2.0, TopChrome::Row(64), 30);
        assert_eq!(chrome.row, Some(meltty_mux::Rect::new(0, 0, 1000, 64)));
        assert_eq!(chrome.tab_bar, None);
        assert_eq!((chrome.top, chrome.bottom), (64, 0));
        assert_eq!(chrome.bounds, meltty_mux::Rect::new(0, 64, 1000, 736));
        let p = layout_params(&config, &metrics, size, 2.0, &chrome);
        assert_eq!(p.area, meltty_mux::Rect::new(10, 72, 980, 720));
        // The title alone: the same row, so a second tab moves nothing.
        let title = ChromeLayout::new(&config, size, 2.0, TopChrome::Row(64), 0);
        assert_eq!(layout_params(&config, &metrics, size, 2.0, &title), p);
        assert_eq!(title.bounds, chrome.bounds);

        // Tabs at the bottom: the title on top, the tab bar below the panes.
        config.tabs.position = TabBarPosition::Bottom;
        let chrome = ChromeLayout::new(&config, size, 2.0, TopChrome::Row(64), 30);
        assert_eq!(chrome.row, Some(meltty_mux::Rect::new(0, 0, 1000, 64)));
        assert_eq!(
            chrome.tab_bar,
            Some(meltty_mux::Rect::new(0, 770, 1000, 30))
        );
        assert_eq!((chrome.top, chrome.bottom), (64, 30));
        assert_eq!(chrome.bounds, meltty_mux::Rect::new(0, 64, 1000, 706));
        let p = layout_params(&config, &metrics, size, 2.0, &chrome);
        assert_eq!(p.area, meltty_mux::Rect::new(10, 72, 980, 690));
    }

    #[test]
    fn a_window_sized_for_its_content_leaves_all_of_it_to_the_panes() {
        let mut config = Config::default();
        let tops = [TopChrome::None, TopChrome::Inset(28.0), TopChrome::Row(64)];
        for position in [TabBarPosition::Top, TabBarPosition::Bottom] {
            config.tabs.position = position;
            for top in tops {
                for tab_bar in [0, 30] {
                    // Content lower than the row too: two lines of a
                    // small font.
                    for content in [(1000, 800), (464, 58), (100, 1)] {
                        let size = ChromeLayout::window_size(&config, content, 2.0, top, tab_bar);
                        let chrome = ChromeLayout::new(&config, size, 2.0, top, tab_bar);
                        assert_eq!(size.0, content.0);
                        assert_eq!(
                            size.1 - chrome.top - chrome.bottom,
                            content.1,
                            "{position:?}, {top:?}, tab bar {tab_bar}, {content:?}"
                        );
                    }
                }
            }
        }
        config.tabs.position = TabBarPosition::Top;
        let row = ChromeLayout::window_size(&config, (464, 58), 2.0, TopChrome::Row(64), 30);
        assert_eq!(row, (464, 122), "the whole row over the content");
        let inset = ChromeLayout::window_size(&config, (464, 58), 2.0, TopChrome::Inset(28.0), 30);
        assert_eq!(inset, (464, 144), "the title bar and the tab bar");
    }

    #[test]
    fn the_unified_row_follows_the_title_bar_and_the_font() {
        let config = Config::default();
        let unified = TitleBar::Unified(32.0);
        // At least the system's title bar (64 px at 2×), with one tab too.
        assert_eq!(unified.top(&config, 1, false, 2.0, 20), TopChrome::Row(64));
        assert_eq!(unified.top(&config, 3, false, 2.0, 20), TopChrome::Row(64));
        // A font too big for the title bar makes it as high as a tab bar.
        let tall = crate::tabs::bar::height(70);
        assert_eq!(
            unified.top(&config, 3, false, 2.0, 70),
            TopChrome::Row(tall)
        );
        assert!(tall > 64);
        // Over a taller title bar (macOS's compact toolbar's), its height.
        let taller = TitleBar::Unified(40.0);
        assert_eq!(taller.top(&config, 3, false, 2.0, 70), TopChrome::Row(80));
        // Fullscreen: only with tabs to show, as high as the tab bar.
        assert_eq!(unified.top(&config, 1, true, 2.0, 20), TopChrome::None);
        assert_eq!(
            unified.top(&config, 2, true, 2.0, 20),
            TopChrome::Row(crate::tabs::bar::height(20))
        );
        let mut never = config.clone();
        never.tabs.visibility = meltty_config::schema::TabBarVisibility::Never;
        assert_eq!(unified.top(&never, 4, false, 2.0, 20), TopChrome::Row(64));
        assert_eq!(unified.top(&never, 4, true, 2.0, 20), TopChrome::None);
        let mut bottom = config.clone();
        bottom.tabs.position = TabBarPosition::Bottom;
        assert!(!tabs_in_row(&bottom, 3));
        assert_eq!(unified.top(&bottom, 3, true, 2.0, 20), TopChrome::None);
        // The other title bars.
        assert_eq!(
            TitleBar::Transparent(32.0).top(&config, 1, false, 2.0, 20),
            TopChrome::Inset(32.0)
        );
        assert_eq!(
            TitleBar::Transparent(32.0).top(&config, 1, true, 2.0, 20),
            TopChrome::None
        );
        assert_eq!(
            TitleBar::Native.top(&config, 3, false, 2.0, 20),
            TopChrome::None
        );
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
    fn broadcast_to_all_tabs_sends_to_every_pane_of_the_window() {
        let p = params();
        let first = PaneId::next();
        let mut mux = Mux::new(Tab::new(first));
        let second = spawned(apply(&mut mux, LayoutCommand::NewTab, &p));
        assert_eq!(mux.input_panes(), [second]);
        apply(&mut mux, LayoutCommand::ToggleBroadcastAll, &p);
        assert_eq!(mux.input_panes(), [first, second]);
        apply(&mut mux, LayoutCommand::ToggleBroadcastAll, &p);
        assert_eq!(mux.input_panes(), [second]);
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
        assert_eq!(
            apply(&mut mux, LayoutCommand::CloseOtherTabs, &p),
            Outcome::CloseTabs(vec![vec![third], vec![first]]),
            "the last tab first"
        );
        for pane in [third, first] {
            mux.close_pane(pane).unwrap();
        }
        assert_eq!(
            apply(&mut mux, LayoutCommand::CloseOtherTabs, &p),
            Outcome::Unchanged
        );
    }

    #[test]
    fn swap_and_rotate_rearrange_the_active_tab() {
        let p = params();
        let first = PaneId::next();
        let mut mux = Mux::new(Tab::new(first));
        let right = spawned(apply(&mut mux, LayoutCommand::Split(Direction::Right), &p));
        let swap = |mux: &mut Mux, d| apply(mux, LayoutCommand::Swap(d), &p);
        assert_eq!(swap(&mut mux, Direction::Right), Outcome::Unchanged);
        assert_eq!(swap(&mut mux, Direction::Left), Outcome::Changed);
        assert_eq!(mux.active_tab().panes(), [right, first]);
        assert_eq!(mux.focused_pane(), right);
        let rotate = |mux: &mut Mux, clockwise| apply(mux, LayoutCommand::Rotate { clockwise }, &p);
        assert_eq!(rotate(&mut mux, true), Outcome::Changed);
        let layout = mux.active_tab().layout(&p);
        // Side by side turned into stacked, the left one on top.
        assert_eq!(layout.pane(right).unwrap().rect.y, 0);
        assert!(layout.pane(first).unwrap().rect.y > 0);
        assert_eq!(layout.pane(first).unwrap().rect.x, 0);
        assert_eq!(rotate(&mut mux, false), Outcome::Changed);
        assert_eq!(mux.active_tab().panes(), [right, first]);
        let mut single = Mux::new(Tab::new(PaneId::next()));
        assert_eq!(rotate(&mut single, true), Outcome::Unchanged);
        assert_eq!(swap(&mut single, Direction::Up), Outcome::Unchanged);
    }

    #[test]
    fn move_pane_to_new_tab_goes_right_of_the_active_tab() {
        let p = params();
        let first = PaneId::next();
        let mut mux = Mux::new(Tab::new(first));
        let last = spawned(apply(&mut mux, LayoutCommand::NewTab, &p));
        mux.select(0).unwrap();
        let right = spawned(apply(&mut mux, LayoutCommand::Split(Direction::Right), &p));
        let outcome = apply(&mut mux, LayoutCommand::MovePaneToNewTab, &p);
        assert_eq!(outcome, Outcome::Changed);
        let order: Vec<_> = mux.tabs().iter().map(Tab::panes).collect();
        assert_eq!(order, [vec![first], vec![right], vec![last]]);
        assert_eq!(mux.active(), 1);
        assert_eq!(mux.focused_pane(), right);
        // A pane alone in its tab stays.
        let outcome = apply(&mut mux, LayoutCommand::MovePaneToNewTab, &p);
        assert_eq!(outcome, Outcome::Unchanged);
        assert_eq!(mux.len(), 3);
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
    fn dividers_reach_over_the_padding_like_the_panes() {
        // A pane right of another, and one under the right one, in a
        // 400×300 area with 10 px of padding under a 30 px tab bar.
        let area = meltty_mux::Rect::new(10, 40, 400, 300);
        let bounds = meltty_mux::Rect::new(0, 30, 420, 320);
        let (left, right, below) = (PaneId::next(), PaneId::next(), PaneId::next());
        let mut tab = Tab::new(left);
        tab.split(left, Direction::Right, right).unwrap();
        tab.split(right, Direction::Down, below).unwrap();
        let params = LayoutParams {
            divider: 2,
            ..LayoutParams::new(area)
        };
        let layout = tab.layout(&params);
        let lines = dividers(&layout, area, bounds);
        let [vertical, horizontal] = [Axis::Horizontal, Axis::Vertical].map(|axis| {
            let i = layout.dividers.iter().position(|d| d.axis == axis).unwrap();
            (layout.dividers[i].rect, lines[i])
        });
        let (laid, drawn) = vertical;
        assert_eq!((drawn.x, drawn.width), (laid.x as f32, 2.0));
        assert_eq!((drawn.y, drawn.height), (30.0, 320.0), "top to bottom");
        let (laid, drawn) = horizontal;
        assert_eq!((drawn.y, drawn.height), (laid.y as f32, 2.0));
        assert_eq!(drawn.x, laid.x as f32, "from the other divider");
        assert_eq!(drawn.x + drawn.width, 420.0, "to the window's edge");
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
