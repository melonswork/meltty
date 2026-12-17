//! Moving a pane with the mouse: a left press anywhere in a pane with
//! `mouse.move_pane_modifiers` held, then a drag. Past
//! [`DRAG_THRESHOLD`] the pane is dimmed and a translucent box shows
//! where it lands; releasing the button moves it there, Escape cancels.
//!
//! Where it lands ([`target`]):
//!
//! - another pane of the tab: an edge quarter splits that pane on that
//!   side, the middle swaps the two (see [`DropZone`]); the window padding
//!   counts as the edge of the pane next to it;
//! - a tab in the tab bar (or the title row): into that tab, right of its
//!   focused pane; its own tab: a tab of its own right of it;
//! - "+", or the tab bar or title row where it has no tab (all of the
//!   title row while it shows the window title): a tab of its own at the
//!   end;
//! - outside the window: a window of its own where it was dropped.
//!
//! A tab left without panes closes. Only panes that have somewhere to go
//! are picked up: not the window's only pane. A zoomed tab is unzoomed
//! when the drag starts, so its other panes can take the pane; a drag
//! that is cancelled (or dropped where nothing takes it) zooms it again.
//!
//! With `panes.handles = "corner"` a handle shows in the corner of the
//! pane under the pointer (see [`crate::pane_title`]); a press on it
//! picks the pane up without modifiers.

use meltty_config::PaneHandles;
use meltty_input::{Key, KeyState, NamedKey};
use meltty_mux::{Direction, DropZone, Layout, MuxError, Point, Rect, Tab};
use winit::window::CursorIcon;

use super::TermWindow;
use crate::actions::Request;
use crate::app::Shared;
use crate::config;
use crate::input::keyboard::Keystroke;
use crate::layout;
use crate::paint::ui::{CornerHandlePaint, PaneDragPaint};
use crate::pane::PaneId;
use crate::pane_title::{TitleColors, TitleState, corner_handle, corner_zone, on_handle};
use crate::tabs::bar::{BarLayout, DRAG_THRESHOLD};

/// Where a dragged pane lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DropTarget {
    /// Next to a pane of the active tab, or in its place.
    Pane(PaneId, DropZone),
    /// Into another tab, right of its focused pane.
    Tab(usize),
    /// Into a tab of its own at this index.
    NewTab(usize),
    /// Into a window of its own.
    NewWindow,
}

/// Where a dragged pane lands and what shows it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Landing {
    /// Where it lands.
    pub target: DropTarget,
    /// The box that shows it, physical pixels; `None` outside the window.
    pub preview: Option<meltty_render::Rect>,
}

/// A pane held with the mouse.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct PaneDrag {
    /// The pane.
    pane: PaneId,
    /// Where the button went down.
    press: Point,
    /// Where the pointer is (also outside the window).
    at: Point,
    /// Moved past the threshold: it is being dragged.
    moving: bool,
    /// Where it would land now.
    drop: Option<Landing>,
    /// A frame has been asked for since it started moving.
    drawn: bool,
    /// Its tab was zoomed: the drag ended the zoom, and a cancelled drag
    /// zooms it again.
    unzoomed: bool,
}

impl PaneDrag {
    /// `pane` pressed at `point`.
    fn new(pane: PaneId, point: Point) -> PaneDrag {
        PaneDrag {
            pane,
            press: point,
            at: point,
            moving: false,
            drop: None,
            drawn: false,
            unzoomed: false,
        }
    }

    /// It is being dragged and no frame has shown that yet.
    fn starting(&self) -> bool {
        self.moving && !self.drawn
    }

    /// The pointer moved to `point`. Returns whether the pane is being
    /// dragged: the pointer went [`DRAG_THRESHOLD`] from the press.
    fn follow(&mut self, point: Point) -> bool {
        self.at = point;
        let far = (point.x - self.press.x)
            .abs()
            .max((point.y - self.press.y).abs());
        self.moving |= far >= DRAG_THRESHOLD;
        self.moving
    }

    /// It would land at `drop` now. Returns whether a frame must show
    /// that: the first time, as the pane dims when the drag starts even
    /// over itself (where it lands nowhere), and when `drop` changed.
    fn land(&mut self, drop: Option<Landing>) -> bool {
        let redraw = !self.drawn || drop != self.drop;
        self.drawn = true;
        self.drop = drop;
        redraw
    }
}

/// What of a window a pane can be dropped on.
#[derive(Debug, Clone, Copy)]
pub(super) struct Drops<'a> {
    /// The active tab's layout.
    pub layout: &'a Layout<PaneId>,
    /// The panes' area (without the window padding).
    pub area: Rect,
    /// The panes' room: the area with the padding around it.
    pub bounds: Rect,
    /// The window's size.
    pub size: (u32, u32),
    /// The tabs, while the tab bar or the title row shows them.
    pub tabs: Option<&'a BarLayout>,
    /// The "+" of the title row.
    pub new_tab: Option<Rect>,
    /// The title row, or the tab bar with what is above it: where it has
    /// no tab or button it takes a pane as "+" does.
    pub bar: Option<Rect>,
    /// Where a tab added at the end shows, if the tabs then show where
    /// they do now (or in the title row).
    pub slot: Option<Rect>,
    /// The number of tabs.
    pub count: usize,
    /// The active tab.
    pub active: usize,
    /// The dragged pane is alone in its tab.
    pub alone: bool,
}

/// Where a pane `dragged` from the active tab lands at `point`; `None`
/// where nothing takes it (itself, a divider, a tab of its own it is
/// alone in).
pub(super) fn target(drops: &Drops<'_>, dragged: PaneId, point: Point) -> Option<Landing> {
    let (width, height) = drops.size;
    if !Rect::new(0, 0, width, height).contains(point) {
        return Some(Landing {
            target: DropTarget::NewWindow,
            preview: None,
        });
    }
    let at = |target, rect| {
        Some(Landing {
            target,
            preview: Some(layout::rect(rect)),
        })
    };
    // A tab of its own at the end, shown by `preview`.
    let at_end = |preview| {
        let last = drops.count.saturating_sub(1);
        if drops.alone && drops.active == last {
            // Already the last tab, and all of it.
            return None;
        }
        at(DropTarget::NewTab(drops.count), preview)
    };
    if let Some(plus) = drops.new_tab.filter(|r| r.contains(point)) {
        return at_end(plus);
    }
    if let Some(index) = drops.tabs.and_then(|bar| bar.tab_at(point)) {
        let rect = drops.tabs.and_then(|bar| bar.tab(index))?;
        if index != drops.active {
            return at(DropTarget::Tab(index), rect);
        }
        // Its own tab: out of it, next to it.
        return (!drops.alone)
            .then_some(())
            .and_then(|()| at(DropTarget::NewTab(drops.active + 1), rect));
    }
    if let Some(bar) = drops.bar.filter(|r| r.contains(point)) {
        // The bar's empty room: as "+", shown where the new tab goes.
        return at_end(drops.slot.or(drops.new_tab).unwrap_or(bar));
    }
    if !drops.bounds.contains(point) {
        return None;
    }
    // The padding counts as the edge of the pane next to it.
    let area = drops.area;
    let clamp = |v: i32, start: i32, len: u32| {
        let end = start.saturating_add(i32::try_from(len).unwrap_or(i32::MAX));
        v.clamp(start, (end - 1).max(start))
    };
    let point = Point::new(
        clamp(point.x, area.x, area.width),
        clamp(point.y, area.y, area.height),
    );
    let (pane, zone) = drops.layout.drop_target(point, dragged)?;
    let rect = zone.preview(drops.layout.pane(pane)?.rect);
    Some(Landing {
        target: DropTarget::Pane(pane, zone),
        preview: Some(layout::tile_in(rect, area, drops.bounds)),
    })
}

/// End the zoom of `tab` as one of its panes is dragged, so the others
/// show and can take it. Returns whether it was zoomed.
fn unzoom_for_drag(tab: &mut Tab<PaneId>) -> bool {
    let zoomed = tab.zoomed().is_some();
    tab.unzoom();
    zoomed
}

/// Zoom `pane` again after a drag that ended its tab's zoom was
/// cancelled, if it is still the tab's focused pane. Returns whether it
/// did.
fn rezoom(tab: &mut Tab<PaneId>, pane: PaneId) -> bool {
    tab.contains(pane) && tab.focused() == pane && tab.zoomed().is_none() && tab.toggle_zoom()
}

impl TermWindow {
    /// Whether a left press with `mods` held picks a pane up.
    pub(super) fn moves_panes(&self, mods: meltty_input::Modifiers, shared: &Shared) -> bool {
        let wanted = shared.settings.config.mouse.move_pane_modifiers;
        !wanted.is_empty() && mods == wanted
    }

    /// The pointer moved to `point` over the panes of `layout` (`area`
    /// laid out), no button held (`idle`): show the handle of the pane
    /// whose corner it is in, a hand over the handle and an arrow over
    /// title bars.
    pub(super) fn hover_corner(
        &mut self,
        layout: &Layout<PaneId>,
        area: Rect,
        point: Point,
        idle: bool,
        shared: &Shared,
    ) {
        let config = &shared.settings.config;
        let bounds = self.chrome_layout(config).bounds;
        let cell = self.cell_size();
        let tile =
            |place: &meltty_mux::PaneLayout<PaneId>| layout::tile_rect(place.rect, area, bounds);
        let corner = layout
            .panes
            .iter()
            .filter(|_| idle && config.panes.handles == PaneHandles::Corner)
            .find(|place| corner_zone(tile(place), cell).contains(point))
            .filter(|place| self.can_give_pane(place.pane));
        let pane = corner.map(|place| place.pane);
        if pane != self.pointer.corner {
            self.pointer.corner = pane;
            self.window.request_redraw();
        }
        if let Some(place) = corner
            && on_handle(tile(place), cell, point)
        {
            self.set_pointer_icon(CursorIcon::Grab);
        } else if layout.panes.iter().any(|place| {
            place
                .title_bar
                .is_some_and(|bar| layout::tile_rect(bar, area, bounds).contains(point))
        }) {
            // Title bars are not text.
            self.set_pointer_icon(CursorIcon::Default);
        }
    }

    /// The pane whose corner handle is at `point`, while it is shown.
    pub(super) fn handle_at(&self, point: Point, shared: &Shared) -> Option<PaneId> {
        let pane = self.pointer.corner?;
        let config = &shared.settings.config;
        let params = self.layout_params(config);
        let layout = self.mux.active_tab().layout(&params);
        let bounds = self.chrome_layout(config).bounds;
        let place = layout.pane(pane)?;
        let tile = layout::tile_rect(place.rect, params.area, bounds);
        on_handle(tile, self.cell_size(), point).then_some(pane)
    }

    /// What a frame shows of the corner handle: the handle of the pane
    /// whose corner the pointer is in, in the colours of its state, while
    /// no pane is being dragged.
    pub(super) fn corner_handle_paint(
        &self,
        layout: &Layout<PaneId>,
        area: Rect,
        bounds: Rect,
        config: &meltty_config::Config,
    ) -> Option<CornerHandlePaint> {
        let pane = self.pointer.corner?;
        if self.pointer.pane_drag.is_some_and(|d| d.moving)
            || config.panes.handles != PaneHandles::Corner
        {
            return None;
        }
        let tile = layout::tile_rect(layout.pane(pane)?.rect, area, bounds);
        let cell = self.cell_size();
        let tab = self.mux.active_tab();
        let state = TitleState::of(pane == tab.focused(), self.mux.is_receiving(tab));
        let color = self.panes.get(&pane).and_then(|p| p.chrome.tab_color);
        let (background, foreground) = TitleColors::new(config).tinted(state, color);
        let hot = self
            .pointer
            .position()
            .is_some_and(|point| on_handle(tile, cell, point));
        Some(CornerHandlePaint {
            rect: layout::rect(corner_handle(tile, cell)),
            background,
            foreground,
            hot,
        })
    }

    /// Pick `pane` up with a press at `point`, if it has somewhere to go.
    /// Returns whether it was.
    pub(super) fn begin_pane_drag(&mut self, pane: PaneId, point: Point) -> bool {
        if !self.can_give_pane(pane) || !self.mux.active_tab().contains(pane) {
            return false;
        }
        self.pointer.corner = None;
        self.pointer.pane_drag = Some(PaneDrag::new(pane, point));
        true
    }

    /// The pointer moved to `point` with a pane held: past the threshold,
    /// find where it lands. Returns whether a pane is held (and took the
    /// motion).
    pub(super) fn drag_pane(&mut self, point: Point, shared: &Shared) -> bool {
        let Some(mut drag) = self.pointer.pane_drag else {
            return false;
        };
        if !self.mux.active_tab().contains(drag.pane) {
            // Gone, or its tab is no longer shown.
            self.cancel_pane_drag();
            return false;
        }
        if !drag.follow(point) {
            self.pointer.pane_drag = Some(drag);
            return true;
        }
        if drag.starting() && unzoom_for_drag(self.mux.active_tab_mut()) {
            drag.unzoomed = true;
            self.relayout();
        }
        let config = &shared.settings.config;
        let params = self.layout_params(config);
        let layout = self.mux.active_tab().layout(&params);
        let bar = self.tab_bar_layout(config);
        let (strip, slot) = self.bar_drops(config);
        let tab = self.mux.active_tab();
        let drops = Drops {
            layout: &layout,
            area: params.area,
            bounds: self.chrome_layout(config).bounds,
            size: self.surface.size(),
            tabs: bar.as_ref(),
            new_tab: self.row_layout(config).map(|row| row.new_tab),
            bar: strip,
            slot,
            count: self.mux.len(),
            active: self.mux.active(),
            alone: tab.len() == 1,
        };
        let drop = target(&drops, drag.pane, point);
        if drag.land(drop) {
            self.window.request_redraw();
        }
        self.pointer.pane_drag = Some(drag);
        self.set_pointer_icon(if drop.is_some() {
            CursorIcon::Grabbing
        } else {
            CursorIcon::NotAllowed
        });
        true
    }

    /// The bar a pane can be dropped on for a tab of its own (see
    /// [`Drops::bar`]): the title row, or the tab bar with what is above
    /// it; and where a tab added at the end would show.
    fn bar_drops(&self, config: &meltty_config::Config) -> (Option<Rect>, Option<Rect>) {
        let chrome = self.chrome_layout(config);
        let bar = chrome.row.or_else(|| {
            let bar = chrome.tab_bar?;
            Some(chrome.above.map_or(bar, |above| {
                Rect::new(bar.x, above.y, bar.width, bar.height + above.height)
            }))
        });
        let count = self.mux.len();
        let room = match self.row_layout(config) {
            Some(row) if layout::tabs_in_row(config, count + 1) => Some(row.title),
            _ => chrome.tab_bar,
        };
        let cell_width = self.fonts.metrics().cell_width;
        let slot =
            room.and_then(|room| BarLayout::new(room, count + 1, count, cell_width).tab(count));
        (bar, slot)
    }

    /// Put a held pane back where it was. Returns whether one was held.
    pub(super) fn cancel_pane_drag(&mut self) -> bool {
        let Some(drag) = self.pointer.pane_drag.take() else {
            return false;
        };
        if drag.moving {
            self.window.request_redraw();
            self.set_pointer_icon(CursorIcon::Default);
        }
        self.zoom_back(&drag);
        true
    }

    /// A drag that ended its tab's zoom was cancelled: zoom it again.
    fn zoom_back(&mut self, drag: &PaneDrag) {
        if drag.unzoomed && rezoom(self.mux.active_tab_mut(), drag.pane) {
            self.relayout();
        }
    }

    /// Escape puts a held pane back; the pane's program does not get it.
    /// Returns whether the key was taken.
    pub(super) fn pane_drag_key(&mut self, stroke: &Keystroke) -> bool {
        if self.pointer.pane_drag.is_none() || stroke.key.key != Key::Named(NamedKey::Escape) {
            return false;
        }
        if stroke.key.state == KeyState::Press {
            self.cancel_pane_drag();
        }
        true
    }

    /// The left button was released: move a held pane where it landed.
    /// `None` when no pane is held; else what to ask of the application.
    pub(super) fn end_pane_drag(&mut self) -> Option<Option<Request>> {
        let drag = self.pointer.pane_drag.take()?;
        if !drag.moving {
            // A click: the pane has the focus already.
            return Some(None);
        }
        self.window.request_redraw();
        self.set_pointer_icon(CursorIcon::Default);
        let Some(drop) = drag.drop else {
            // Nothing takes it there: as if cancelled.
            self.zoom_back(&drag);
            return Some(None);
        };
        Some(self.drop_pane(drag.pane, drop.target, drag.at))
    }

    /// Move `pane` to `target`; `at` is where it was dropped.
    fn drop_pane(&mut self, pane: PaneId, target: DropTarget, at: Point) -> Option<Request> {
        let moved = match target {
            DropTarget::Pane(other, DropZone::Side(side)) => {
                self.mux.move_pane(pane, other, side).map(|_| ())
            }
            DropTarget::Pane(other, DropZone::Swap) => self
                .mux
                .active_tab_mut()
                .swap(pane, other)
                .and_then(|()| self.mux.focus_pane(pane)),
            DropTarget::Tab(index) => match self.mux.tab(index).map(|t| t.focused()) {
                Some(other) => self
                    .mux
                    .move_pane(pane, other, Direction::Right)
                    .map(|_| ()),
                None => Err(MuxError::NoSuchTab),
            },
            DropTarget::NewTab(index) => self.mux.move_pane_to_new_tab(pane, index).map(|_| ()),
            DropTarget::NewWindow => {
                return self
                    .can_give_pane(pane)
                    .then(|| Request::MovePaneToNewWindow {
                        pane,
                        at: self.screen_position(at),
                        pointer: self
                            .window
                            .inner_position()
                            .ok()
                            .map(|o| (o.x.saturating_add(at.x), o.y.saturating_add(at.y))),
                    });
            }
        };
        match moved {
            Ok(()) => {
                log::info!("{pane}: dropped on {target:?}");
                self.relayout();
                self.update_title();
            }
            Err(e) => log::debug!("{pane}: cannot drop it on {target:?}: {e}"),
        }
        None
    }

    /// Where on the desktop a new window dropped at `point` (a position
    /// in this window) goes: its corner a little up and left of the
    /// pointer, so the pointer is on its title bar. `None` where windows
    /// cannot tell (Wayland).
    fn screen_position(&self, point: Point) -> Option<(i32, i32)> {
        let origin = self.window.inner_position().ok()?;
        let nudge = (16.0 * self.window.scale_factor()).round() as i32;
        Some((
            origin.x.saturating_add(point.x).saturating_sub(nudge),
            origin.y.saturating_add(point.y).saturating_sub(nudge / 2),
        ))
    }

    /// What a frame shows of a pane being dragged: the pane dimmed, and
    /// where it lands.
    pub(super) fn pane_drag_paint(
        &self,
        layout: &Layout<PaneId>,
        area: Rect,
        bounds: Rect,
        config: &meltty_config::Config,
    ) -> Option<PaneDragPaint> {
        let drag = self.pointer.pane_drag.filter(|d| d.moving)?;
        let place = layout.pane(drag.pane)?;
        Some(PaneDragPaint {
            source: layout::tile_in(place.rect, area, bounds),
            preview: drag.drop.and_then(|d| d.preview),
            color: config::term_rgb(config.colors.progress.normal),
        })
    }
}

#[cfg(test)]
mod tests {
    use meltty_mux::{LayoutParams, Tab};

    use super::*;

    /// Two panes side by side in a 400×300 area at (10, 40) of a 420×350
    /// window, a 30 px tab bar of three tabs above, "+" right of it.
    struct World {
        layout: Layout<PaneId>,
        bar: BarLayout,
        left: PaneId,
        right: PaneId,
    }

    const AREA: Rect = Rect::new(10, 40, 400, 300);
    const BOUNDS: Rect = Rect::new(0, 30, 420, 320);
    const PLUS: Rect = Rect::new(390, 0, 30, 30);
    const BAR: Rect = Rect::new(0, 0, 420, 30);

    fn world() -> World {
        let left = PaneId::next();
        let right = PaneId::next();
        let mut tab = Tab::new(left);
        tab.split(left, Direction::Right, right).unwrap();
        let layout = tab.layout(&LayoutParams::new(AREA));
        let bar = BarLayout::new(Rect::new(0, 0, 390, 30), 3, 1, 10);
        World {
            layout,
            bar,
            left,
            right,
        }
    }

    fn drops(world: &World) -> Drops<'_> {
        Drops {
            layout: &world.layout,
            area: AREA,
            bounds: BOUNDS,
            size: (420, 350),
            tabs: Some(&world.bar),
            new_tab: Some(PLUS),
            bar: Some(BAR),
            slot: None,
            count: 3,
            active: 1,
            alone: false,
        }
    }

    fn landing(drops: &Drops<'_>, dragged: PaneId, x: i32, y: i32) -> Option<DropTarget> {
        target(drops, dragged, Point::new(x, y)).map(|d| d.target)
    }

    #[test]
    fn panes_take_it_by_their_edges_or_middle() {
        let w = world();
        let d = drops(&w);
        let right = |zone| Some(DropTarget::Pane(w.right, zone));
        assert_eq!(landing(&d, w.left, 310, 190), right(DropZone::Swap));
        assert_eq!(
            landing(&d, w.left, 400, 190),
            right(DropZone::Side(Direction::Right))
        );
        assert_eq!(
            landing(&d, w.left, 300, 45),
            right(DropZone::Side(Direction::Up))
        );
        assert_eq!(landing(&d, w.left, 100, 190), None, "itself");
        let drop = target(&d, w.left, Point::new(400, 190)).unwrap();
        let place = w.layout.pane(w.right).unwrap().rect;
        // The right half of the right pane, out over the padding.
        assert_eq!(
            drop.preview,
            Some(meltty_render::Rect::new(
                (place.x + place.width as i32 / 2) as f32,
                30.0,
                (420 - place.x - place.width as i32 / 2) as f32,
                320.0
            ))
        );
    }

    #[test]
    fn the_padding_is_the_edge_of_the_pane_next_to_it() {
        let w = world();
        let d = drops(&w);
        assert_eq!(
            landing(&d, w.left, 415, 190),
            Some(DropTarget::Pane(w.right, DropZone::Side(Direction::Right)))
        );
        assert_eq!(
            landing(&d, w.right, 2, 345),
            Some(DropTarget::Pane(w.left, DropZone::Side(Direction::Down)))
        );
    }

    #[test]
    fn tabs_take_it_and_its_own_tab_lets_it_out() {
        let w = world();
        let d = drops(&w);
        assert_eq!(landing(&d, w.left, 10, 10), Some(DropTarget::Tab(0)));
        assert_eq!(landing(&d, w.left, 350, 10), Some(DropTarget::Tab(2)));
        assert_eq!(landing(&d, w.left, 200, 10), Some(DropTarget::NewTab(2)));
        let drop = target(&d, w.left, Point::new(10, 10)).unwrap();
        assert_eq!(drop.preview, Some(layout::rect(w.bar.tab(0).unwrap())));
        // Alone in its tab, it is that tab already.
        let alone = Drops { alone: true, ..d };
        assert_eq!(landing(&alone, w.left, 200, 10), None);
        assert_eq!(landing(&alone, w.left, 10, 10), Some(DropTarget::Tab(0)));
    }

    #[test]
    fn plus_gives_it_a_tab_at_the_end() {
        let w = world();
        let d = drops(&w);
        assert_eq!(landing(&d, w.left, 400, 10), Some(DropTarget::NewTab(3)));
        let alone = Drops { alone: true, ..d };
        assert_eq!(
            landing(&alone, w.left, 400, 10),
            Some(DropTarget::NewTab(3))
        );
        let last = Drops { active: 2, ..alone };
        assert_eq!(landing(&last, w.left, 400, 10), None, "it is there");
    }

    #[test]
    fn outside_the_window_it_gets_a_window() {
        let w = world();
        let d = drops(&w);
        for (x, y) in [(-1, 100), (100, -5), (420, 100), (100, 350)] {
            let drop = target(&d, w.left, Point::new(x, y)).unwrap();
            assert_eq!(drop.target, DropTarget::NewWindow, "({x}, {y})");
            assert_eq!(drop.preview, None);
        }
    }

    #[test]
    fn a_drag_is_drawn_as_soon_as_it_starts() {
        let w = world();
        let d = drops(&w);
        let mut drag = PaneDrag::new(w.left, Point::new(100, 190));
        assert!(!drag.follow(Point::new(103, 192)), "not past the threshold");
        assert!(drag.follow(Point::new(110, 195)));
        // Every drag starts over its own pane, which takes nothing.
        let over_itself = target(&d, w.left, drag.at);
        assert_eq!(over_itself, None);
        assert!(drag.land(over_itself), "the pane dims at once");
        assert!(!drag.land(None), "nothing new");
        assert!(drag.follow(Point::new(101, 190)), "back at the press");
        let over_right = target(&d, w.left, Point::new(310, 190));
        assert!(drag.land(over_right));
        assert!(!drag.land(over_right));
        assert!(drag.land(None), "back over itself");
    }

    #[test]
    fn a_zoomed_tab_unzooms_so_its_other_panes_take_the_pane() {
        let w = world();
        let (left, right) = (PaneId::next(), PaneId::next());
        let mut tab = Tab::new(left);
        tab.split(left, Direction::Right, right).unwrap();
        tab.focus(left).unwrap();
        assert!(tab.toggle_zoom());
        let params = LayoutParams::new(AREA);
        let zoomed = tab.layout(&params);
        let over_right = |layout: &Layout<PaneId>| {
            let d = Drops {
                layout,
                ..drops(&w)
            };
            landing(&d, left, 310, 190)
        };
        assert_eq!(over_right(&zoomed), None, "only the zoomed pane shows");
        assert!(unzoom_for_drag(&mut tab));
        assert_eq!(tab.zoomed(), None);
        assert_eq!(
            over_right(&tab.layout(&params)),
            Some(DropTarget::Pane(right, DropZone::Swap))
        );
        // Cancelled: zoomed again.
        assert!(rezoom(&mut tab, left));
        assert_eq!(tab.zoomed(), Some(left));
        // An unzoomed tab stays so; a pane that lost the focus is not
        // zoomed, nor is one that left the tab.
        tab.unzoom();
        assert!(!unzoom_for_drag(&mut tab));
        tab.focus(right).unwrap();
        assert!(!rezoom(&mut tab, left));
        assert!(!rezoom(&mut tab, PaneId::next()));
        assert_eq!(tab.zoomed(), None);
    }

    #[test]
    fn the_empty_bar_gives_it_a_tab_at_the_end() {
        let w = world();
        // One tab: the title row shows the window title, no tabs.
        let slot = Rect::new(195, 0, 195, 30);
        let d = Drops {
            tabs: None,
            slot: Some(slot),
            count: 1,
            active: 0,
            ..drops(&w)
        };
        let drop = target(&d, w.left, Point::new(200, 10)).unwrap();
        assert_eq!(drop.target, DropTarget::NewTab(1));
        assert_eq!(drop.preview, Some(layout::rect(slot)), "the new tab");
        assert_eq!(landing(&d, w.left, 5, 5), Some(DropTarget::NewTab(1)));
        assert_eq!(landing(&d, w.left, 400, 10), Some(DropTarget::NewTab(1)));
        // Alone in the last tab, it is there already.
        let last = Drops {
            alone: true,
            count: 2,
            active: 1,
            ..d
        };
        assert_eq!(landing(&last, w.left, 200, 10), None);
        // Room the tabs leave (for the system's window buttons): without a
        // slot, "+" shows it.
        let bar = BarLayout::new(Rect::new(80, 0, 310, 30), 3, 1, 10);
        let d = Drops {
            tabs: Some(&bar),
            ..drops(&w)
        };
        let drop = target(&d, w.left, Point::new(40, 10)).unwrap();
        assert_eq!(drop.target, DropTarget::NewTab(3));
        assert_eq!(drop.preview, Some(layout::rect(PLUS)));
        assert_eq!(landing(&d, w.left, 100, 10), Some(DropTarget::Tab(0)));
    }

    #[test]
    fn chrome_without_a_bar_takes_nothing() {
        let w = world();
        let d = Drops {
            tabs: None,
            new_tab: None,
            bar: None,
            ..drops(&w)
        };
        assert_eq!(landing(&d, w.left, 200, 10), None);
    }
}
