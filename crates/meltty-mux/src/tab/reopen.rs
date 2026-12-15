//! Putting a closed pane back where it was (undo close).

use super::{Tab, sanitize_ratio};
use crate::error::MuxError;
use crate::geometry::{Axis, Direction};
use crate::tree::{Node, Split, SplitId};

/// Where a pane was in its tab, taken before it is closed
/// ([`Tab::place_of`]) to put it back there ([`Tab::reopen`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Place<P> {
    /// The panes that shared the pane's parent split with it (its
    /// sibling subtree), in tree order.
    sibling: Vec<P>,
    /// Which side of the sibling the pane was on.
    side: Direction,
    /// The pane's share of the parent split, 0 to 1.
    share: f64,
}

impl<P: Copy + Eq> Tab<P> {
    /// Where `pane` is: next to which panes, on which side, with what
    /// share of the space. `None` if it is not in the tab or is its only
    /// pane (nothing to be next to: a closed last pane comes back with
    /// its whole tab).
    pub fn place_of(&self, pane: P) -> Option<Place<P>> {
        let (parent, first) = self.root.parent_of(pane)?;
        let sibling_node = if first { &parent.second } else { &parent.first };
        let mut sibling = Vec::new();
        sibling_node.leaves(&mut sibling);
        let side = match (parent.axis, first) {
            (Axis::Horizontal, true) => Direction::Left,
            (Axis::Horizontal, false) => Direction::Right,
            (Axis::Vertical, true) => Direction::Up,
            (Axis::Vertical, false) => Direction::Down,
        };
        let share = if first {
            parent.ratio
        } else {
            1.0 - parent.ratio
        };
        Some(Place {
            sibling,
            side,
            share,
        })
    }

    /// Puts the closed pane `pane` back at `place` (from
    /// [`Tab::place_of`] before it was closed), focused, and unzooms.
    ///
    /// The layout may have changed since: the pane goes next to the
    /// smallest part of the tab holding what is left of its sibling
    /// (where it was, if the sibling is untouched), or, if none of the
    /// sibling is left, next to the focused pane, on the same side and
    /// with the same share as before.
    pub fn reopen(&mut self, pane: P, place: &Place<P>) -> Result<(), MuxError> {
        if self.contains(pane) {
            return Err(MuxError::DuplicatePane);
        }
        let mut alive: Vec<P> = place
            .sibling
            .iter()
            .copied()
            .filter(|&p| self.contains(p))
            .collect();
        if alive.is_empty() {
            alive.push(self.focused());
        }
        let id = SplitId(self.next_split);
        let Some(target) = self.root.smallest_subtree_mut(&alive) else {
            return Err(MuxError::NoSuchPane); // Invariant: `alive` is in the tab.
        };
        self.next_split = self.next_split.wrapping_add(1);
        let share = sanitize_ratio(place.share);
        let old = std::mem::replace(target, Node::Leaf(pane));
        let (first, second, ratio) = if place.side.is_forward() {
            (old, Node::Leaf(pane), 1.0 - share)
        } else {
            (Node::Leaf(pane), old, share)
        };
        *target = Node::Split(Box::new(Split {
            id,
            axis: place.side.axis(),
            ratio,
            first,
            second,
        }));
        self.history.insert(0, pane);
        self.zoomed = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Rect;
    use crate::layout::LayoutParams;
    use crate::layout::tests::assert_tiles;

    fn params() -> LayoutParams {
        LayoutParams {
            divider: 1,
            ..LayoutParams::new(Rect::new(0, 0, 1001, 1001))
        }
    }

    fn rect(tab: &Tab<u32>, pane: u32) -> Rect {
        tab.layout(&params()).pane(pane).unwrap().rect
    }

    /// Close `pane` and put it back; the tab must look as before.
    fn close_and_reopen(tab: &mut Tab<u32>, pane: u32) {
        let rects: Vec<_> = tab.panes().iter().map(|&p| rect(tab, p)).collect();
        let panes = tab.panes();
        let place = tab.place_of(pane).unwrap();
        tab.close(pane).unwrap();
        tab.reopen(pane, &place).unwrap();
        assert_eq!(tab.panes(), panes, "closing and reopening {pane}");
        let after: Vec<_> = panes.iter().map(|&p| rect(tab, p)).collect();
        assert_eq!(after, rects, "closing and reopening {pane}");
        assert_eq!(tab.focused(), pane);
        assert_tiles(&tab.layout(&params()), params().area);
    }

    #[test]
    fn a_closed_pane_comes_back_where_it_was() {
        // 1 | ((2 / 3) | 4), with uneven shares.
        let mut tab = Tab::new(1);
        tab.split_with_ratio(1, Direction::Right, 2, 0.7).unwrap();
        tab.split_with_ratio(2, Direction::Down, 3, 0.3).unwrap();
        tab.split_with_ratio(2, Direction::Right, 4, 0.4).unwrap();
        for pane in [1, 2, 3, 4] {
            close_and_reopen(&mut tab, pane);
        }
        // Left and up of the sibling too.
        let mut tab = Tab::new(1);
        tab.split_with_ratio(1, Direction::Left, 2, 0.2).unwrap();
        tab.split_with_ratio(2, Direction::Up, 3, 0.6).unwrap();
        for pane in [1, 2, 3] {
            close_and_reopen(&mut tab, pane);
        }
    }

    #[test]
    fn a_lone_pane_has_no_place() {
        let tab = Tab::new(1);
        assert_eq!(tab.place_of(1), None);
        assert_eq!(tab.place_of(2), None);
    }

    #[test]
    fn a_changed_sibling_still_gets_the_pane_next_to_it() {
        // 1 | (2 / 3): close 1, then split 2 again.
        let mut tab = Tab::new(1);
        tab.split(1, Direction::Right, 2).unwrap();
        tab.split(2, Direction::Down, 3).unwrap();
        let place = tab.place_of(1).unwrap();
        tab.close(1).unwrap();
        tab.split(3, Direction::Right, 4).unwrap();
        tab.reopen(1, &place).unwrap();
        assert_eq!(tab.panes(), [1, 2, 3, 4]);
        assert_eq!(rect(&tab, 1), Rect::new(0, 0, 500, 1001));
        // Part of the sibling closed: next to what is left of it.
        let place = tab.place_of(1).unwrap();
        tab.close(1).unwrap();
        tab.close(2).unwrap();
        tab.reopen(1, &place).unwrap();
        assert_eq!(tab.panes(), [1, 3, 4]);
        assert_eq!(rect(&tab, 1), Rect::new(0, 0, 500, 1001));
        assert_tiles(&tab.layout(&params()), params().area);
    }

    #[test]
    fn without_its_sibling_the_pane_goes_next_to_the_focused_one() {
        // 1 | 2 / 3: close 3 (below 2), then 2.
        let mut tab = Tab::new(1);
        tab.split(1, Direction::Right, 2).unwrap();
        tab.split_with_ratio(2, Direction::Down, 3, 0.25).unwrap();
        let place = tab.place_of(3).unwrap();
        tab.close(3).unwrap();
        tab.close(2).unwrap();
        tab.reopen(3, &place).unwrap();
        // Below 1, with its quarter.
        assert_eq!(tab.panes(), [1, 3]);
        assert_eq!(rect(&tab, 3), Rect::new(0, 751, 1001, 250));
        assert_eq!(tab.focused(), 3);
    }

    #[test]
    fn reopening_unzooms_and_refuses_duplicates() {
        let mut tab = Tab::new(1);
        tab.split(1, Direction::Right, 2).unwrap();
        tab.split(2, Direction::Right, 3).unwrap();
        let place = tab.place_of(3).unwrap();
        tab.close(3).unwrap();
        tab.toggle_zoom();
        assert_eq!(tab.reopen(2, &place), Err(MuxError::DuplicatePane));
        assert!(tab.zoomed().is_some(), "a refused reopen changes nothing");
        tab.reopen(3, &place).unwrap();
        assert_eq!(tab.zoomed(), None);
        assert_eq!(tab.len(), 3);
        // New splits get fresh ids after a reopen.
        let ids: Vec<_> = tab
            .layout(&params())
            .dividers
            .iter()
            .map(|d| d.split)
            .collect();
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(ids.len(), unique.len());
    }

    #[test]
    fn odd_shares_are_clamped() {
        let mut tab = Tab::new(1);
        tab.split(1, Direction::Right, 2).unwrap();
        let mut place = tab.place_of(2).unwrap();
        tab.close(2).unwrap();
        place.share = f64::NAN;
        tab.reopen(2, &place).unwrap();
        assert_eq!(rect(&tab, 2).width, 500);
        let mut place = tab.place_of(2).unwrap();
        tab.close(2).unwrap();
        place.share = 7.0;
        tab.reopen(2, &place).unwrap();
        assert_tiles(&tab.layout(&params()), params().area);
    }
}
