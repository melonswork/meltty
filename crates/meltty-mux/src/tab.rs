//! A tab: a split tree of panes with focus.

mod navigate;
mod rearrange;
mod reopen;
mod resize;
mod shape;

pub use reopen::Place;
pub use resize::DividerDrag;
pub use shape::SplitTree;

use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::MuxError;
use crate::geometry::{Direction, Point};
use crate::layout::{self, Divider, Layout, LayoutParams};
use crate::tree::{Node, Split, SplitId};

/// Identifies a tab, for the app's per-tab state (a custom title, say).
/// Unique among all tabs created in the process, and kept when the tab
/// moves between windows. A clone of a tab has the same id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TabId(u64);

impl TabId {
    fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// The result of [`Tab::close`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closed<P> {
    /// The pane was removed and its parent split collapsed into the
    /// sibling, which takes over the space. `focus` is the focused pane now.
    Pane {
        /// The tab's focused pane after the close.
        focus: P,
    },
    /// It is the tab's last pane. The tab is left unchanged; the caller
    /// discards the whole tab.
    LastPane,
}

/// A tab: panes arranged in a binary split tree, one of them focused.
///
/// Pane ids are chosen by the caller (any `Copy + Eq` type) and must be
/// unique within the tab; the app uses ids that are unique everywhere, so
/// that panes can be looked up and moved between tabs. The mux never
/// invents pane ids; it does allocate [`SplitId`]s for its splits.
///
/// A tab is never empty: it starts with one pane and refuses to close the
/// last one (see [`Closed::LastPane`]).
///
/// The focused pane can be zoomed (Terminator's "toggle zoom"): it then
/// fills the whole tab while the other panes are hidden but stay alive.
/// Splitting, closing the zoomed pane and moving the focus to another pane
/// end the zoom.
///
/// Keyboard input can be broadcast to every pane of the tab (iTerm2's
/// "broadcast input to all panes in current tab"), see
/// [`Tab::input_panes`].
#[derive(Clone, Debug)]
pub struct Tab<P> {
    id: TabId,
    root: Node<P>,
    /// Every pane, most recently focused first: `history[0]` is focused.
    history: Vec<P>,
    next_split: u32,
    /// The focused pane is zoomed. Never set while there is a single pane.
    zoomed: bool,
    /// Keyboard input goes to every pane.
    broadcast: bool,
}

impl<P: Copy + Eq> Tab<P> {
    /// A tab holding the single pane `pane`, focused.
    pub fn new(pane: P) -> Self {
        Self {
            id: TabId::next(),
            root: Node::Leaf(pane),
            history: vec![pane],
            next_split: 0,
            zoomed: false,
            broadcast: false,
        }
    }

    /// The tab's id.
    pub fn id(&self) -> TabId {
        self.id
    }

    /// The focused pane.
    pub fn focused(&self) -> P {
        self.history[0]
    }

    /// All panes in tree order (left to right, top to bottom).
    pub fn panes(&self) -> Vec<P> {
        let mut panes = Vec::with_capacity(self.history.len());
        self.root.leaves(&mut panes);
        panes
    }

    /// Number of panes.
    pub fn len(&self) -> usize {
        self.history.len()
    }

    /// Always `false`: a tab has at least one pane. Present for symmetry
    /// with [`Tab::len`].
    pub fn is_empty(&self) -> bool {
        false
    }

    /// Whether `pane` is in this tab.
    pub fn contains(&self, pane: P) -> bool {
        self.history.contains(&pane)
    }

    /// Splits `target` in `direction`: the new pane `new` appears on that
    /// side of it (`Right`: `target | new`, `Down`: `target` above `new`)
    /// and each gets half of `target`'s space. The new pane is focused and
    /// the tab unzoomed.
    pub fn split(&mut self, target: P, direction: Direction, new: P) -> Result<SplitId, MuxError> {
        self.split_with_ratio(target, direction, new, 0.5)
    }

    /// Like [`Tab::split`], giving the new pane `new_share` (0 to 1) of
    /// `target`'s space.
    pub fn split_with_ratio(
        &mut self,
        target: P,
        direction: Direction,
        new: P,
        new_share: f64,
    ) -> Result<SplitId, MuxError> {
        if !self.contains(target) {
            return Err(MuxError::NoSuchPane);
        }
        if self.contains(new) {
            return Err(MuxError::DuplicatePane);
        }
        let id = SplitId(self.next_split);
        self.next_split = self.next_split.wrapping_add(1);
        let new_share = sanitize_ratio(new_share);
        let new_first = !direction.is_forward();
        let found = self.root.split_leaf(target, &mut |target| {
            let (first, second) = if new_first {
                (new, target)
            } else {
                (target, new)
            };
            Split {
                id,
                axis: direction.axis(),
                ratio: if new_first {
                    new_share
                } else {
                    1.0 - new_share
                },
                first: Node::Leaf(first),
                second: Node::Leaf(second),
            }
        });
        debug_assert!(found, "target is in the history, so it is in the tree");
        self.history.insert(0, new);
        self.zoomed = false;
        Ok(id)
    }

    /// Closes `pane`. Its sibling takes over the space of their parent
    /// split. If `pane` was focused, focus returns to the most recently
    /// focused remaining pane and the tab is unzoomed; closing a hidden
    /// pane keeps the zoom.
    pub fn close(&mut self, pane: P) -> Result<Closed<P>, MuxError> {
        if !self.contains(pane) {
            return Err(MuxError::NoSuchPane);
        }
        if self.history.len() == 1 {
            return Ok(Closed::LastPane);
        }
        let removed = self.root.remove_leaf(pane);
        debug_assert!(removed, "pane is in the history, so it is in the tree");
        if pane == self.focused() || self.history.len() == 2 {
            self.zoomed = false;
        }
        self.history.retain(|&p| p != pane);
        Ok(Closed::Pane {
            focus: self.focused(),
        })
    }

    /// Focuses `pane`. Focusing another pane than the zoomed one unzooms
    /// the tab.
    pub fn focus(&mut self, pane: P) -> Result<(), MuxError> {
        let index = self
            .history
            .iter()
            .position(|&p| p == pane)
            .ok_or(MuxError::NoSuchPane)?;
        if index != 0 {
            self.zoomed = false;
            let pane = self.history.remove(index);
            self.history.insert(0, pane);
        }
        Ok(())
    }

    /// Exchanges the places of panes `a` and `b`; each takes over the
    /// other's tile. The focus stays on the same pane (so it moves with it)
    /// and the tab is unzoomed.
    pub fn swap(&mut self, a: P, b: P) -> Result<(), MuxError> {
        if !self.contains(a) || !self.contains(b) {
            return Err(MuxError::NoSuchPane);
        }
        if a != b {
            self.root.swap_leaves(a, b);
            self.zoomed = false;
        }
        Ok(())
    }

    /// Swaps the focused pane with its neighbour in `direction` (see
    /// [`Tab::neighbor`]), which keeps the focus. Returns the neighbour, or
    /// `None` (changing nothing) if there is none.
    pub fn swap_direction(&mut self, direction: Direction, params: &LayoutParams) -> Option<P> {
        let focused = self.focused();
        let other = self.neighbor(focused, direction, params)?;
        self.swap(focused, other).ok()?;
        Some(other)
    }

    /// The zoomed pane (always the focused one), if the tab is zoomed.
    pub fn zoomed(&self) -> Option<P> {
        self.zoomed.then(|| self.focused())
    }

    /// Zooms the focused pane, or ends the zoom. Returns whether the tab
    /// is zoomed now; a tab with a single pane never is.
    pub fn toggle_zoom(&mut self) -> bool {
        self.zoomed = !self.zoomed && self.len() > 1;
        self.zoomed
    }

    /// Ends the zoom, if any.
    pub fn unzoom(&mut self) {
        self.zoomed = false;
    }

    /// Whether keyboard input is broadcast to every pane.
    pub fn is_broadcasting(&self) -> bool {
        self.broadcast
    }

    /// Starts or stops broadcasting keyboard input to every pane. Returns
    /// whether it is broadcast now.
    pub fn toggle_broadcast(&mut self) -> bool {
        self.broadcast = !self.broadcast;
        self.broadcast
    }

    /// The panes keyboard input goes to: the focused pane, or while
    /// broadcasting every pane in tree order (hidden ones of a zoomed tab
    /// included, and panes split off later too). Mouse input and pastes
    /// meant for one pane should still go to the focused pane only.
    pub fn input_panes(&self) -> Vec<P> {
        if self.broadcast {
            self.panes()
        } else {
            vec![self.focused()]
        }
    }

    /// The geometry of every visible pane and divider in `params.area`.
    /// While zoomed that is only the zoomed pane, filling the area.
    pub fn layout(&self, params: &LayoutParams) -> Layout<P> {
        if self.zoomed {
            layout::compute(&Node::Leaf(self.focused()), params)
        } else {
            layout::compute(&self.root, params)
        }
    }

    /// The pane under `point`, see [`Layout::pane_at`].
    pub fn pane_at(&self, point: Point, params: &LayoutParams) -> Option<P> {
        self.layout(params).pane_at(point)
    }

    /// The divider under `point`, see [`Layout::divider_at`].
    pub fn divider_at(
        &self,
        point: Point,
        tolerance: u32,
        params: &LayoutParams,
    ) -> Option<Divider> {
        self.layout(params).divider_at(point, tolerance).copied()
    }
}

/// Clamps a ratio to `[0, 1]`; NaN becomes an even split.
fn sanitize_ratio(ratio: f64) -> f64 {
    if ratio.is_nan() {
        0.5
    } else {
        ratio.clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{Axis, Rect};
    use crate::layout::tests::assert_tiles;

    fn params(width: u32, height: u32) -> LayoutParams {
        LayoutParams {
            divider: 1,
            ..LayoutParams::new(Rect::new(0, 0, width, height))
        }
    }

    fn rect(tab: &Tab<u32>, pane: u32, p: &LayoutParams) -> Rect {
        tab.layout(p).pane(pane).unwrap().rect
    }

    #[test]
    fn new_tab_has_one_focused_pane() {
        let tab = Tab::new(7);
        assert_ne!(tab.id(), Tab::new(7).id());
        assert_eq!(tab.id(), tab.clone().id());
        assert_eq!(tab.focused(), 7);
        assert_eq!(tab.panes(), [7]);
        assert_eq!(tab.len(), 1);
        assert!(!tab.is_empty());
        assert!(tab.contains(7) && !tab.contains(8));
    }

    #[test]
    fn split_in_each_direction() {
        let p = params(201, 101);
        for (direction, first, axis) in [
            (Direction::Right, 1, Axis::Horizontal),
            (Direction::Left, 2, Axis::Horizontal),
            (Direction::Down, 1, Axis::Vertical),
            (Direction::Up, 2, Axis::Vertical),
        ] {
            let mut tab = Tab::new(1);
            tab.split(1, direction, 2).unwrap();
            assert_eq!(tab.focused(), 2, "{direction:?}");
            assert_eq!(tab.panes()[0], first, "{direction:?}");
            let layout = tab.layout(&p);
            assert_eq!(layout.dividers[0].axis, axis);
            assert_eq!(layout.panes[0].rect.x, 0);
            assert_tiles(&layout, p.area);
        }
    }

    #[test]
    fn split_ratio_is_the_new_panes_share() {
        let p = params(1001, 100);
        let mut tab = Tab::new(1);
        tab.split_with_ratio(1, Direction::Right, 2, 0.25).unwrap();
        assert_eq!(rect(&tab, 2, &p).width, 250);
        let mut tab = Tab::new(1);
        tab.split_with_ratio(1, Direction::Left, 2, 0.25).unwrap();
        assert_eq!(rect(&tab, 2, &p).width, 250);
        assert_eq!(rect(&tab, 2, &p).x, 0);
        let mut tab = Tab::new(1);
        tab.split_with_ratio(1, Direction::Right, 2, f64::NAN)
            .unwrap();
        assert_eq!(rect(&tab, 2, &p).width, 500);
    }

    #[test]
    fn split_errors_leave_the_tab_unchanged() {
        let mut tab = Tab::new(1);
        assert_eq!(tab.split(9, Direction::Right, 2), Err(MuxError::NoSuchPane));
        assert_eq!(
            tab.split(1, Direction::Right, 1),
            Err(MuxError::DuplicatePane)
        );
        assert_eq!(tab.panes(), [1]);
        assert_eq!(tab.focused(), 1);
    }

    #[test]
    fn nested_split_divides_only_the_target() {
        let p = params(201, 101);
        let mut tab = Tab::new(1);
        tab.split(1, Direction::Right, 2).unwrap();
        tab.split(2, Direction::Down, 3).unwrap();
        assert_eq!(tab.panes(), [1, 2, 3]);
        assert_eq!(rect(&tab, 1, &p), Rect::new(0, 0, 100, 101));
        assert_eq!(rect(&tab, 2, &p), Rect::new(101, 0, 100, 50));
        assert_eq!(rect(&tab, 3, &p), Rect::new(101, 51, 100, 50));
        assert_tiles(&tab.layout(&p), p.area);
    }

    #[test]
    fn close_collapses_the_parent_split() {
        let p = params(201, 101);
        let mut tab = Tab::new(1);
        tab.split(1, Direction::Right, 2).unwrap();
        tab.split(2, Direction::Down, 3).unwrap();
        // Closing 3 gives 2 the whole right column again.
        assert_eq!(tab.close(3), Ok(Closed::Pane { focus: 2 }));
        assert_eq!(tab.panes(), [1, 2]);
        assert_eq!(rect(&tab, 2, &p), Rect::new(101, 0, 100, 101));
        // Closing 1 gives 2 everything.
        assert_eq!(tab.close(1), Ok(Closed::Pane { focus: 2 }));
        assert_eq!(rect(&tab, 2, &p), p.area);
        assert!(tab.layout(&p).dividers.is_empty());
        assert_eq!(tab.close(2), Ok(Closed::LastPane));
        assert_eq!(tab.panes(), [2]);
        assert_eq!(tab.close(1), Err(MuxError::NoSuchPane));
    }

    #[test]
    fn close_keeps_the_sibling_subtree() {
        // (1 / 2) | (3 / 4): closing 1 leaves 2 alone on the left, and the
        // right column keeps its own split.
        let p = params(201, 101);
        let mut tab = Tab::new(1);
        tab.split(1, Direction::Right, 3).unwrap();
        tab.split(1, Direction::Down, 2).unwrap();
        tab.split(3, Direction::Down, 4).unwrap();
        assert_eq!(tab.panes(), [1, 2, 3, 4]);
        tab.close(1).unwrap();
        assert_eq!(tab.panes(), [2, 3, 4]);
        assert_eq!(rect(&tab, 2, &p), Rect::new(0, 0, 100, 101));
        assert_eq!(rect(&tab, 4, &p), Rect::new(101, 51, 100, 50));
    }

    #[test]
    fn focus_returns_to_the_most_recent_pane_on_close() {
        let mut tab = Tab::new(1);
        tab.split(1, Direction::Right, 2).unwrap();
        tab.split(2, Direction::Right, 3).unwrap();
        tab.focus(1).unwrap();
        tab.focus(3).unwrap();
        assert_eq!(tab.close(3), Ok(Closed::Pane { focus: 1 }));
        assert_eq!(tab.focused(), 1);
        // Closing an unfocused pane keeps the focus.
        assert_eq!(tab.close(2), Ok(Closed::Pane { focus: 1 }));
        assert_eq!(tab.focus(2), Err(MuxError::NoSuchPane));
    }

    #[test]
    fn hit_tests_through_the_tab() {
        let p = params(201, 101);
        let mut tab = Tab::new(1);
        let split = tab.split(1, Direction::Right, 2).unwrap();
        assert_eq!(tab.pane_at(Point::new(10, 10), &p), Some(1));
        assert_eq!(tab.pane_at(Point::new(150, 10), &p), Some(2));
        assert_eq!(tab.pane_at(Point::new(100, 10), &p), None);
        assert_eq!(
            tab.divider_at(Point::new(99, 10), 1, &p).unwrap().split,
            split
        );
    }

    /// 1 | (2 / 3), focus on 3.
    fn three() -> Tab<u32> {
        let mut tab = Tab::new(1);
        tab.split(1, Direction::Right, 2).unwrap();
        tab.split(2, Direction::Down, 3).unwrap();
        tab
    }

    #[test]
    fn zoom_fills_the_tab_with_the_focused_pane() {
        let p = params(201, 101);
        let mut tab = three();
        assert_eq!(tab.zoomed(), None);
        assert!(tab.toggle_zoom());
        assert_eq!(tab.zoomed(), Some(3));
        let layout = tab.layout(&p);
        assert_eq!(layout.panes.len(), 1);
        assert_eq!(layout.panes[0].pane, 3);
        assert_eq!(layout.panes[0].rect, p.area);
        assert!(layout.dividers.is_empty());
        assert_eq!(tab.pane_at(Point::new(5, 5), &p), Some(3));
        assert_eq!(tab.divider_at(Point::new(100, 5), 2, &p), None);
        // Hidden panes are still in the tab.
        assert_eq!(tab.panes(), [1, 2, 3]);
        assert!(!tab.toggle_zoom());
        assert_eq!(tab.zoomed(), None);
        assert_eq!(tab.layout(&p).panes.len(), 3);
    }

    #[test]
    fn a_zoomed_pane_has_no_title_bar() {
        let p = LayoutParams {
            title_bar: 10,
            ..params(201, 101)
        };
        let mut tab = three();
        assert!(tab.layout(&p).panes.iter().all(|l| l.title_bar.is_some()));
        tab.toggle_zoom();
        let layout = tab.layout(&p);
        assert_eq!(layout.panes[0].title_bar, None);
        assert_eq!(layout.panes[0].content, p.area);
    }

    #[test]
    fn single_pane_does_not_zoom() {
        let mut tab = Tab::new(1);
        assert!(!tab.toggle_zoom());
        assert_eq!(tab.zoomed(), None);
    }

    #[test]
    fn split_and_focus_elsewhere_unzoom() {
        let mut tab = three();
        tab.toggle_zoom();
        tab.split(3, Direction::Right, 4).unwrap();
        assert_eq!(tab.zoomed(), None);

        tab.toggle_zoom();
        // Focusing the zoomed pane itself keeps the zoom.
        tab.focus(4).unwrap();
        assert_eq!(tab.zoomed(), Some(4));
        tab.focus(1).unwrap();
        assert_eq!(tab.zoomed(), None);
        assert_eq!(tab.focused(), 1);
        tab.toggle_zoom();
        tab.unzoom();
        assert_eq!(tab.zoomed(), None);
    }

    #[test]
    fn closing_the_zoomed_pane_unzooms() {
        let mut tab = three();
        tab.focus(1).unwrap();
        tab.focus(3).unwrap();
        tab.toggle_zoom();
        assert_eq!(tab.close(3), Ok(Closed::Pane { focus: 1 }));
        assert_eq!(tab.zoomed(), None);
    }

    #[test]
    fn closing_a_hidden_pane_keeps_the_zoom() {
        let mut tab = three();
        tab.toggle_zoom();
        assert_eq!(tab.close(1), Ok(Closed::Pane { focus: 3 }));
        assert_eq!(tab.zoomed(), Some(3));
        // Down to a single pane, there is nothing left to zoom.
        assert_eq!(tab.close(2), Ok(Closed::Pane { focus: 3 }));
        assert_eq!(tab.zoomed(), None);
    }

    #[test]
    fn resizing_while_zoomed_does_nothing() {
        let p = params(201, 101);
        let mut tab = three();
        let drag = tab.begin_drag(Point::new(150, 50), 0, &p).unwrap();
        tab.toggle_zoom();
        assert!(!tab.drag(&drag, Point::new(150, 20), &p));
        assert_eq!(tab.resize_focused(Direction::Up, 10, &p), 0);
        assert_eq!(tab.begin_drag(Point::new(150, 50), 2, &p), None);
        tab.unzoom();
        assert_eq!(rect(&tab, 3, &p), Rect::new(101, 51, 100, 50));
    }

    #[test]
    fn swap_exchanges_tiles() {
        let p = params(201, 101);
        let mut tab = three();
        let before = tab.layout(&p);
        tab.swap(1, 3).unwrap();
        assert_eq!(tab.panes(), [3, 2, 1]);
        assert_eq!(rect(&tab, 3, &p), before.pane(1).unwrap().rect);
        assert_eq!(rect(&tab, 1, &p), before.pane(3).unwrap().rect);
        assert_eq!(tab.focused(), 3);
        tab.swap(2, 2).unwrap();
        assert_eq!(tab.panes(), [3, 2, 1]);
        assert_eq!(tab.swap(2, 9), Err(MuxError::NoSuchPane));
        assert_eq!(tab.swap(9, 2), Err(MuxError::NoSuchPane));
        assert_eq!(tab.panes(), [3, 2, 1]);
    }

    #[test]
    fn swap_direction_moves_the_focused_pane() {
        let p = params(201, 101);
        let mut tab = three();
        tab.toggle_zoom();
        assert_eq!(tab.swap_direction(Direction::Left, &p), Some(1));
        assert_eq!(tab.panes(), [3, 2, 1]);
        assert_eq!(tab.focused(), 3);
        assert_eq!(tab.zoomed(), None);
        assert_eq!(rect(&tab, 3, &p), Rect::new(0, 0, 100, 101));
        assert_eq!(tab.swap_direction(Direction::Left, &p), None);
        assert_eq!(tab.panes(), [3, 2, 1]);
    }

    #[test]
    fn broadcast_sends_input_to_every_pane() {
        let mut tab = three();
        assert!(!tab.is_broadcasting());
        assert_eq!(tab.input_panes(), [3]);
        assert!(tab.toggle_broadcast());
        assert_eq!(tab.input_panes(), [1, 2, 3]);
        tab.toggle_zoom();
        tab.split(1, Direction::Down, 4).unwrap();
        assert_eq!(tab.input_panes(), [1, 4, 2, 3]);
        tab.close(2).unwrap();
        assert_eq!(tab.input_panes(), [1, 4, 3]);
        assert!(!tab.toggle_broadcast());
        assert_eq!(tab.input_panes(), [4]);
    }
}
