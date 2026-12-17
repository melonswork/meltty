//! Rearranging a tab's panes: moving one next to another, and rotating
//! the whole layout a quarter turn (Terminator's "rotate").

use super::Tab;
use crate::error::MuxError;
use crate::geometry::Direction;

impl<P: Copy + Eq> Tab<P> {
    /// Moves `pane` from where it is to the `side` of `target`, where
    /// the two share `target`'s space evenly (like a split of `target`
    /// that `pane` is the new half of); the space `pane` leaves goes to
    /// its sibling, as when it closes. `pane` is focused and the tab
    /// unzoomed.
    pub fn move_pane(&mut self, pane: P, target: P, side: Direction) -> Result<(), MuxError> {
        if !self.contains(pane) || !self.contains(target) {
            return Err(MuxError::NoSuchPane);
        }
        if pane == target {
            return Err(MuxError::SamePane);
        }
        // Two panes, so closing one of them leaves the other.
        self.close(pane)?;
        self.split(target, side, pane)?;
        Ok(())
    }

    /// Puts the pane `new`, which is in no tab of the caller's, where
    /// `old` is: in its tile and its place in the focus order (focused
    /// if `old` was, with its zoom). `old` leaves the tab, for another one
    /// (two tabs exchange panes this way). Refuses a `new` already in the
    /// tab.
    pub fn replace(&mut self, old: P, new: P) -> Result<(), MuxError> {
        if !self.contains(old) {
            return Err(MuxError::NoSuchPane);
        }
        if self.contains(new) {
            return Err(MuxError::DuplicatePane);
        }
        // `new` is in no leaf, so this only renames `old`.
        self.root.swap_leaves(old, new);
        for pane in &mut self.history {
            if *pane == old {
                *pane = new;
            }
        }
        Ok(())
    }

    /// Turns the layout a quarter turn, clockwise or not, as Terminator's
    /// `rotate_cw` and `rotate_ccw` do: panes side by side end up stacked
    /// (the left one on top, turning clockwise) and stacked panes side by
    /// side (the top one on the right), each keeping its share of the
    /// space. The focus stays on the same pane, and the tab is unzoomed.
    /// Returns whether anything moved (a single pane does not).
    pub fn rotate(&mut self, clockwise: bool) -> bool {
        if self.len() < 2 {
            return false;
        }
        self.root.rotate(clockwise);
        self.zoomed = false;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{Axis, Rect};
    use crate::layout::LayoutParams;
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

    /// 1 | 2 | 3, focus on 3.
    fn row() -> Tab<u32> {
        let mut tab = Tab::new(1);
        tab.split(1, Direction::Right, 2).unwrap();
        tab.split(2, Direction::Right, 3).unwrap();
        tab
    }

    /// 1 | (2 / 3), focus on 3.
    fn three() -> Tab<u32> {
        let mut tab = Tab::new(1);
        tab.split(1, Direction::Right, 2).unwrap();
        tab.split(2, Direction::Down, 3).unwrap();
        tab
    }

    #[test]
    fn move_pane_to_each_side_of_another() {
        let p = params(201, 101);
        for (side, order) in [
            (Direction::Left, [3, 1, 2]),
            (Direction::Right, [1, 3, 2]),
            (Direction::Up, [3, 1, 2]),
            (Direction::Down, [1, 3, 2]),
        ] {
            let mut tab = row();
            tab.focus(2).unwrap();
            tab.move_pane(3, 1, side).unwrap();
            assert_eq!(tab.panes(), order, "{side:?}");
            assert_eq!(tab.focused(), 3, "{side:?}");
            let layout = tab.layout(&p);
            assert_tiles(&layout, p.area);
            // 3 and 1 share the half 1 had; 2 got the space 3 left.
            let (one, three) = (rect(&tab, 1, &p), rect(&tab, 3, &p));
            match side.axis() {
                Axis::Horizontal => {
                    assert_eq!(one.height, 101, "{side:?}");
                    assert_eq!(one.width.abs_diff(three.width), 1, "{side:?}");
                    assert_eq!(one.y, three.y);
                }
                Axis::Vertical => {
                    assert_eq!(one.width, three.width, "{side:?}");
                    assert_eq!(one.x, three.x);
                    assert!(three.height.abs_diff(one.height) <= 1, "{side:?}");
                }
            }
            assert_eq!(rect(&tab, 2, &p).x, 101, "{side:?}");
            assert_eq!(rect(&tab, 2, &p).width, 100, "{side:?}");
        }
    }

    #[test]
    fn move_pane_into_a_stack() {
        // 1 | (2 / 3): 1 below 3 leaves 2 on top and 3 over 1 under it.
        let p = params(201, 101);
        let mut tab = three();
        tab.move_pane(1, 3, Direction::Down).unwrap();
        assert_eq!(tab.panes(), [2, 3, 1]);
        assert_eq!(rect(&tab, 2, &p), Rect::new(0, 0, 201, 50));
        assert_eq!(rect(&tab, 3, &p), Rect::new(0, 51, 201, 25));
        assert_eq!(rect(&tab, 1, &p), Rect::new(0, 77, 201, 24));
        assert_tiles(&tab.layout(&p), p.area);
    }

    #[test]
    fn move_pane_past_its_sibling() {
        let p = params(201, 101);
        let mut tab = Tab::new(1);
        tab.split(1, Direction::Right, 2).unwrap();
        tab.move_pane(1, 2, Direction::Right).unwrap();
        assert_eq!(tab.panes(), [2, 1]);
        assert_eq!(rect(&tab, 1, &p), Rect::new(101, 0, 100, 101));
        tab.move_pane(1, 2, Direction::Up).unwrap();
        assert_eq!(tab.panes(), [1, 2]);
        assert_eq!(rect(&tab, 1, &p), Rect::new(0, 0, 201, 50));
    }

    #[test]
    fn move_pane_ends_the_zoom() {
        let mut tab = three();
        tab.toggle_zoom();
        tab.move_pane(2, 1, Direction::Up).unwrap();
        assert_eq!(tab.zoomed(), None);
        assert_eq!(tab.focused(), 2);
        assert_eq!(tab.panes(), [2, 1, 3]);
    }

    #[test]
    fn move_pane_refuses_what_it_cannot_do() {
        let mut tab = three();
        assert_eq!(
            tab.move_pane(1, 1, Direction::Left),
            Err(MuxError::SamePane)
        );
        assert_eq!(
            tab.move_pane(9, 1, Direction::Left),
            Err(MuxError::NoSuchPane)
        );
        assert_eq!(
            tab.move_pane(1, 9, Direction::Left),
            Err(MuxError::NoSuchPane)
        );
        let mut single = Tab::new(1);
        assert_eq!(
            single.move_pane(1, 1, Direction::Left),
            Err(MuxError::SamePane)
        );
        assert_eq!(tab.panes(), [1, 2, 3]);
        assert_eq!(tab.focused(), 3);
    }

    #[test]
    fn replace_puts_a_new_pane_in_the_old_ones_place() {
        let p = params(90, 30);
        let mut tab = three();
        let before = rect(&tab, 2, &p);
        tab.replace(2, 9).unwrap();
        assert_eq!(rect(&tab, 9, &p), before, "its tile");
        assert!(!tab.contains(2));
        tab.focus(9).unwrap();
        tab.toggle_zoom();
        tab.replace(9, 8).unwrap();
        assert_eq!(tab.focused(), 8, "its focus");
        assert_eq!(tab.zoomed(), Some(8), "and its zoom");
        assert_eq!(tab.len(), 3);
        // Not there, or already there: nothing changes.
        assert_eq!(tab.replace(2, 7), Err(MuxError::NoSuchPane));
        assert_eq!(tab.replace(1, 8), Err(MuxError::DuplicatePane));
        assert_eq!(tab.panes().len(), 3);
    }

    #[test]
    fn rotate_clockwise_turns_the_picture_right() {
        // 1 | (2 / 3) turns into 1 over (3 | 2): the left column goes on
        // top, the top right pane to the bottom right.
        let p = params(201, 201);
        let mut tab = three();
        assert!(tab.rotate(true));
        assert_eq!(tab.panes(), [1, 3, 2]);
        assert_eq!(rect(&tab, 1, &p), Rect::new(0, 0, 201, 100));
        assert_eq!(rect(&tab, 3, &p), Rect::new(0, 101, 100, 100));
        assert_eq!(rect(&tab, 2, &p), Rect::new(101, 101, 100, 100));
        assert_eq!(tab.focused(), 3);
        assert_tiles(&tab.layout(&p), p.area);
    }

    #[test]
    fn rotate_counterclockwise_turns_the_picture_left() {
        // 1 | (2 / 3) turns into (2 | 3) over 1.
        let p = params(201, 201);
        let mut tab = three();
        assert!(tab.rotate(false));
        assert_eq!(tab.panes(), [2, 3, 1]);
        assert_eq!(rect(&tab, 2, &p), Rect::new(0, 0, 100, 100));
        assert_eq!(rect(&tab, 3, &p), Rect::new(101, 0, 100, 100));
        assert_eq!(rect(&tab, 1, &p), Rect::new(0, 101, 201, 100));
    }

    #[test]
    fn rotate_keeps_the_shares() {
        let p = params(401, 401);
        let mut tab = Tab::new(1);
        tab.split_with_ratio(1, Direction::Right, 2, 0.75).unwrap();
        assert_eq!(rect(&tab, 1, &p).width, 100);
        tab.rotate(true);
        // 1 on top, still a quarter.
        assert_eq!(rect(&tab, 1, &p), Rect::new(0, 0, 401, 100));
        tab.rotate(true);
        // 1 on the right, a quarter.
        assert_eq!(rect(&tab, 1, &p), Rect::new(301, 0, 100, 401));
        tab.rotate(false);
        assert_eq!(rect(&tab, 1, &p), Rect::new(0, 0, 401, 100));
    }

    #[test]
    fn four_turns_go_all_the_way_round() {
        let p = params(301, 201);
        let mut tab = three();
        tab.split(1, Direction::Down, 4).unwrap();
        tab.split(3, Direction::Left, 5).unwrap();
        let before = tab.layout(&p);
        for clockwise in [true, false] {
            for _ in 0..4 {
                tab.rotate(clockwise);
            }
            assert_eq!(tab.layout(&p), before, "clockwise: {clockwise}");
        }
        tab.rotate(true);
        assert_ne!(tab.layout(&p), before);
        tab.rotate(false);
        assert_eq!(tab.layout(&p), before);
    }

    #[test]
    fn rotate_ends_the_zoom_and_skips_a_lone_pane() {
        let mut tab = three();
        tab.toggle_zoom();
        assert!(tab.rotate(true));
        assert_eq!(tab.zoomed(), None);
        let mut single = Tab::new(1);
        assert!(!single.rotate(true));
        assert_eq!(single.panes(), [1]);
    }
}
