//! A tab: a split tree of panes with focus.

mod resize;

pub use resize::DividerDrag;

use crate::error::MuxError;
use crate::geometry::{Direction, Point};
use crate::layout::{self, Divider, Layout, LayoutParams};
use crate::tree::{Node, Split, SplitId};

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
#[derive(Clone, Debug)]
pub struct Tab<P> {
    root: Node<P>,
    /// Every pane, most recently focused first: `history[0]` is focused.
    history: Vec<P>,
    next_split: u32,
}

impl<P: Copy + Eq> Tab<P> {
    /// A tab holding the single pane `pane`, focused.
    pub fn new(pane: P) -> Self {
        Self {
            root: Node::Leaf(pane),
            history: vec![pane],
            next_split: 0,
        }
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
    /// and each gets half of `target`'s space. The new pane is focused.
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
        Ok(id)
    }

    /// Closes `pane`. Its sibling takes over the space of their parent
    /// split. If `pane` was focused, focus returns to the most recently
    /// focused remaining pane.
    pub fn close(&mut self, pane: P) -> Result<Closed<P>, MuxError> {
        if !self.contains(pane) {
            return Err(MuxError::NoSuchPane);
        }
        if self.history.len() == 1 {
            return Ok(Closed::LastPane);
        }
        let removed = self.root.remove_leaf(pane);
        debug_assert!(removed, "pane is in the history, so it is in the tree");
        self.history.retain(|&p| p != pane);
        Ok(Closed::Pane {
            focus: self.focused(),
        })
    }

    /// Focuses `pane`.
    pub fn focus(&mut self, pane: P) -> Result<(), MuxError> {
        let index = self
            .history
            .iter()
            .position(|&p| p == pane)
            .ok_or(MuxError::NoSuchPane)?;
        let pane = self.history.remove(index);
        self.history.insert(0, pane);
        Ok(())
    }

    /// The geometry of every pane and divider in `params.area`.
    pub fn layout(&self, params: &LayoutParams) -> Layout<P> {
        layout::compute(&self.root, params)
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
}
