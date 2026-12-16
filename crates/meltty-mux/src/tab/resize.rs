//! Resizing panes: dragging dividers, keyboard resizing and equalizing.

use super::Tab;
use crate::error::MuxError;
use crate::geometry::{Axis, Direction, Point};
use crate::layout::{self, Divider, LayoutParams, Rounding};
use crate::tree::{Node, Split, SplitId};

/// A divider being dragged with the mouse, from [`Tab::begin_drag`].
///
/// The drag keeps the divider at the same distance from the pointer as
/// when it was grabbed, so it does not jump when grabbed off-centre, and it
/// works from absolute pointer positions, so clamping at a minimum size or
/// snapping to the cell grid never makes it drift from the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DividerDrag {
    /// The split whose divider is dragged.
    pub split: SplitId,
    /// The split's axis: the divider follows the pointer's x for
    /// [`Axis::Horizontal`] splits and its y for [`Axis::Vertical`] ones
    /// (use it to pick the resize cursor).
    pub axis: Axis,
    /// Pointer coordinate along `axis` minus the divider's leading edge,
    /// when grabbed.
    grab_offset: i64,
}

impl<P: Copy + Eq> Tab<P> {
    /// Starts dragging the divider under `point` (within `tolerance`
    /// pixels, see [`Layout::divider_at`](crate::Layout::divider_at)), on
    /// mouse down. `None` if there is no divider there.
    pub fn begin_drag(
        &self,
        point: Point,
        tolerance: u32,
        params: &LayoutParams,
    ) -> Option<DividerDrag> {
        let divider = self.divider_at(point, tolerance, params)?;
        let (start, _) = divider.rect.span(divider.axis);
        Some(DividerDrag {
            split: divider.split,
            axis: divider.axis,
            grab_offset: i64::from(point.along(divider.axis)) - i64::from(start),
        })
    }

    /// Moves the dragged divider to follow the pointer at `point`, on mouse
    /// move: to the nearest position the minimum pane sizes and the cell
    /// grid allow. Returns whether the layout changed (`false` also when
    /// the split has disappeared since the drag began or the tab is
    /// zoomed).
    pub fn drag(&mut self, drag: &DividerDrag, point: Point, params: &LayoutParams) -> bool {
        if self.zoomed {
            return false;
        }
        let Some(divider) = self.divider_geometry(drag.split, params) else {
            return false;
        };
        let (region_start, _) = divider.region.span(drag.axis);
        let target = i64::from(point.along(drag.axis)) - drag.grab_offset - i64::from(region_start);
        self.place(&divider, target, Rounding::Nearest, params)
            .is_some_and(|(old, new)| old != new)
    }

    /// Moves the divider of `split` by `delta` pixels along its axis
    /// (positive: right or down), as far as the minimum pane sizes allow.
    /// With a cell grid the divider moves to a grid position at least
    /// `|delta|` pixels away when there is room, so small steps are not
    /// lost to rounding.
    ///
    /// Returns how far it actually moved, in pixels (negative: left or up).
    /// Works on hidden dividers of a zoomed tab too.
    pub fn move_divider(
        &mut self,
        split: SplitId,
        delta: i32,
        params: &LayoutParams,
    ) -> Result<i32, MuxError> {
        let divider = self
            .divider_geometry(split, params)
            .ok_or(MuxError::NoSuchSplit)?;
        let (start, _) = divider.rect.span(divider.axis);
        let (region_start, _) = divider.region.span(divider.axis);
        let current = i64::from(start) - i64::from(region_start);
        let rounding = match delta.signum() {
            1 => Rounding::Up,
            -1 => Rounding::Down,
            _ => Rounding::Nearest,
        };
        let Some((old, new)) = self.place(&divider, current + i64::from(delta), rounding, params)
        else {
            return Err(MuxError::NoSuchSplit);
        };
        let moved = i64::from(new) - i64::from(old);
        // Both are extents of the same region, which fits in an `i32`
        // coordinate range up to saturation.
        Ok(i32::try_from(moved).unwrap_or(if moved < 0 { i32::MIN } else { i32::MAX }))
    }

    /// Resizes `pane` towards `direction` by `amount` pixels: moves the
    /// divider of its nearest enclosing split on that axis in `direction`,
    /// like Terminator. That grows the pane when the divider is on that
    /// side of it and shrinks it otherwise; no pane gets smaller than
    /// [`LayoutParams::min_pane`].
    ///
    /// Returns how many pixels the divider moved: 0 if the pane has no
    /// split on that axis, the divider is already at its limit, or the tab
    /// is zoomed.
    pub fn resize_pane(
        &mut self,
        pane: P,
        direction: Direction,
        amount: u32,
        params: &LayoutParams,
    ) -> Result<u32, MuxError> {
        if !self.contains(pane) {
            return Err(MuxError::NoSuchPane);
        }
        if self.zoomed {
            return Ok(0);
        }
        let Some(split) = self.root.nearest_ancestor(pane, direction.axis()) else {
            return Ok(0);
        };
        let amount = i32::try_from(amount).unwrap_or(i32::MAX);
        let delta = if direction.is_forward() {
            amount
        } else {
            -amount
        };
        let moved = self.move_divider(split, delta, params)?;
        // Movement against `direction` cannot happen: the divider starts on
        // a valid position and the rounding goes away from it.
        Ok(if (moved > 0) == (delta > 0) {
            moved.unsigned_abs()
        } else {
            0
        })
    }

    /// Resizes the focused pane, see [`Tab::resize_pane`].
    pub fn resize_focused(
        &mut self,
        direction: Direction,
        amount: u32,
        params: &LayoutParams,
    ) -> u32 {
        self.resize_pane(self.focused(), direction, amount, params)
            .unwrap_or(0)
    }

    /// Whether splitting `target` in `direction` still leaves every pane
    /// at least [`LayoutParams::min_pane`] in `params.area`, taking room
    /// from other panes as the layout does. Check it to refuse splitting a
    /// pane that is too small; [`Tab::split`] itself always splits. `false`
    /// if `target` is not in the tab.
    pub fn can_split(&self, target: P, direction: Direction, params: &LayoutParams) -> bool {
        if !self.contains(target) {
            return false;
        }
        let mut root = self.root.clone();
        // Ids do not matter for minimum sizes: reuse the target's.
        root.split_leaf(target, &mut |target| Split {
            id: SplitId(u32::MAX),
            axis: direction.axis(),
            ratio: 0.5,
            first: Node::Leaf(target),
            second: Node::Leaf(target),
        });
        [Axis::Horizontal, Axis::Vertical]
            .into_iter()
            .all(|axis| layout::min_extent(&root, axis, params) <= params.area.span(axis).1)
    }

    /// Gives all panes side by side the same width and all stacked panes
    /// the same height (as far as the dividers and the cell grid allow).
    pub fn equalize(&mut self) {
        self.root.equalize();
    }

    /// The divider of `split` in the layout of the whole tree.
    fn divider_geometry(&self, split: SplitId, params: &LayoutParams) -> Option<Divider> {
        layout::compute(&self.root, params)
            .dividers
            .into_iter()
            .find(|d| d.split == split)
    }

    /// Moves `divider` so that the first child gets `target` pixels, see
    /// [`layout::place_divider`]. Returns the first child's old and new
    /// extents, `None` if the split is gone.
    fn place(
        &mut self,
        divider: &Divider,
        target: i64,
        rounding: Rounding,
        params: &LayoutParams,
    ) -> Option<(u32, u32)> {
        let (start, _) = divider.rect.span(divider.axis);
        let (region_start, _) = divider.region.span(divider.axis);
        let old = u32::try_from(i64::from(start) - i64::from(region_start)).unwrap_or(0);
        let split = self.root.split_mut(divider.split)?;
        let new = layout::place_divider(split, divider.region, target, rounding, params);
        Some((old, new))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Rect;
    use crate::layout::Size;
    use crate::layout::tests::{Rng, assert_tiles};

    fn params(width: u32, height: u32) -> LayoutParams {
        LayoutParams {
            divider: 1,
            ..LayoutParams::new(Rect::new(0, 0, width, height))
        }
    }

    fn rect(tab: &Tab<u32>, pane: u32, p: &LayoutParams) -> Rect {
        tab.layout(p).pane(pane).unwrap().rect
    }

    /// 1 | (2 / 3)
    fn sample() -> (Tab<u32>, SplitId, SplitId) {
        let mut tab = Tab::new(1);
        let outer = tab.split(1, Direction::Right, 2).unwrap();
        let inner = tab.split(2, Direction::Down, 3).unwrap();
        (tab, outer, inner)
    }

    #[test]
    fn move_divider_by_delta() {
        let p = params(201, 101);
        let (mut tab, outer, inner) = sample();
        assert_eq!(tab.move_divider(outer, 30, &p), Ok(30));
        assert_eq!(rect(&tab, 1, &p).width, 130);
        assert_eq!(rect(&tab, 2, &p), Rect::new(131, 0, 70, 50));
        assert_eq!(tab.move_divider(inner, -20, &p), Ok(-20));
        assert_eq!(rect(&tab, 2, &p).height, 30);
        assert_eq!(rect(&tab, 3, &p), Rect::new(131, 31, 70, 70));
        assert_eq!(tab.move_divider(outer, 0, &p), Ok(0));
        assert_tiles(&tab.layout(&p), p.area);
    }

    #[test]
    fn move_divider_stops_at_the_edges_and_minimums() {
        let (mut tab, outer, _) = sample();
        let p = params(201, 101);
        assert_eq!(tab.move_divider(outer, 1000, &p), Ok(100));
        assert_eq!(rect(&tab, 1, &p).width, 200);
        assert_eq!(rect(&tab, 2, &p).width, 0);
        let p = LayoutParams {
            min_pane: Size::new(40, 10),
            ..p
        };
        // The minimum now holds the divider back from the edge.
        assert_eq!(rect(&tab, 1, &p).width, 160);
        assert_eq!(tab.move_divider(outer, -1000, &p), Ok(-120));
        assert_eq!(rect(&tab, 1, &p).width, 40);
        assert_eq!(tab.move_divider(outer, -1, &p), Ok(0));
    }

    #[test]
    fn move_unknown_divider() {
        let (mut tab, _, _) = sample();
        assert_eq!(
            tab.move_divider(SplitId(99), 5, &params(100, 100)),
            Err(MuxError::NoSuchSplit)
        );
    }

    #[test]
    fn moved_divider_keeps_its_share_when_the_area_grows() {
        let (mut tab, outer, _) = sample();
        tab.move_divider(outer, -50, &params(201, 101)).unwrap();
        assert_eq!(rect(&tab, 1, &params(201, 101)).width, 50);
        assert_eq!(rect(&tab, 1, &params(401, 101)).width, 100);
    }

    #[test]
    fn small_steps_move_whole_cells_on_a_grid() {
        let p = LayoutParams {
            cell: Some(Size::new(9, 18)),
            ..params(1000, 600)
        };
        let (mut tab, outer, inner) = sample();
        assert_eq!(rect(&tab, 1, &p).width, 504);
        assert_eq!(tab.move_divider(outer, 1, &p), Ok(9));
        assert_eq!(tab.move_divider(outer, -1, &p), Ok(-9));
        assert_eq!(tab.move_divider(outer, 10, &p), Ok(18));
        assert_eq!(rect(&tab, 1, &p).width, 522);
        assert_eq!(rect(&tab, 2, &p).height, 306);
        assert_eq!(tab.move_divider(inner, -18, &p), Ok(-18));
        assert_eq!(rect(&tab, 2, &p).height, 288);
        assert_tiles(&tab.layout(&p), p.area);
    }

    #[test]
    fn drag_follows_the_pointer() {
        let p = params(201, 101);
        let (mut tab, outer, _) = sample();
        // Grab the divider at x = 100 two pixels to its right.
        let drag = tab.begin_drag(Point::new(102, 80), 3, &p).unwrap();
        assert_eq!((drag.split, drag.axis), (outer, Axis::Horizontal));
        assert!(tab.drag(&drag, Point::new(152, 80), &p));
        assert_eq!(rect(&tab, 1, &p).width, 150);
        // Past the edge it stops there, and comes back with the pointer.
        assert!(tab.drag(&drag, Point::new(900, 80), &p));
        assert_eq!(rect(&tab, 1, &p).width, 200);
        assert!(tab.drag(&drag, Point::new(52, 80), &p));
        assert_eq!(rect(&tab, 1, &p).width, 50);
        assert!(!tab.drag(&drag, Point::new(52, 0), &p));
        assert!(tab.begin_drag(Point::new(10, 10), 3, &p).is_none());
    }

    #[test]
    fn drag_snaps_to_the_nearest_cell() {
        let p = LayoutParams {
            cell: Some(Size::new(10, 20)),
            ..params(1001, 600)
        };
        let (mut tab, _, _) = sample();
        assert_eq!(rect(&tab, 1, &p).width, 500);
        let drag = tab.begin_drag(Point::new(500, 10), 0, &p).unwrap();
        // Less than half a cell: stays.
        assert!(!tab.drag(&drag, Point::new(504, 10), &p));
        assert!(tab.drag(&drag, Point::new(506, 10), &p));
        assert_eq!(rect(&tab, 1, &p).width, 510);
        assert!(tab.drag(&drag, Point::new(396, 10), &p));
        assert_eq!(rect(&tab, 1, &p).width, 400);
    }

    #[test]
    fn drag_of_a_closed_split_does_nothing() {
        let p = params(201, 101);
        let (mut tab, _, _) = sample();
        let drag = tab.begin_drag(Point::new(150, 50), 0, &p).unwrap();
        tab.close(3).unwrap();
        assert!(!tab.drag(&drag, Point::new(150, 80), &p));
    }

    #[test]
    fn resize_moves_the_nearest_divider_on_the_axis() {
        let p = params(201, 101);
        let (mut tab, _, _) = sample();
        // Pane 3 is below pane 2 and right of pane 1.
        assert_eq!(tab.resize_pane(3, Direction::Up, 10, &p), Ok(10));
        assert_eq!(rect(&tab, 3, &p), Rect::new(101, 41, 100, 60));
        assert_eq!(tab.resize_pane(3, Direction::Left, 10, &p), Ok(10));
        assert_eq!(rect(&tab, 3, &p), Rect::new(91, 41, 110, 60));
        // Moving the divider right shrinks the pane right of it.
        assert_eq!(tab.resize_pane(3, Direction::Right, 30, &p), Ok(30));
        assert_eq!(rect(&tab, 3, &p).width, 80);
        // Pane 1 has no stacked split.
        assert_eq!(tab.resize_pane(1, Direction::Down, 10, &p), Ok(0));
        assert_eq!(
            tab.resize_pane(9, Direction::Down, 10, &p),
            Err(MuxError::NoSuchPane)
        );
        assert_tiles(&tab.layout(&p), p.area);
    }

    #[test]
    fn resize_respects_the_minimum_pane_size() {
        let p = LayoutParams {
            min_pane: Size::new(20, 20),
            ..params(201, 101)
        };
        let (mut tab, _, _) = sample();
        assert_eq!(tab.resize_focused(Direction::Down, 100, &p), 30);
        assert_eq!(rect(&tab, 3, &p).height, 20);
        assert_eq!(tab.resize_focused(Direction::Down, 100, &p), 0);
        // The left column is limited by the right column's minimum.
        assert_eq!(tab.resize_pane(1, Direction::Right, 500, &p), Ok(80));
        assert_eq!(rect(&tab, 2, &p).width, 20);
    }

    #[test]
    fn resize_never_moves_against_the_direction() {
        let mut rng = Rng(0xfeed_beef);
        for _ in 0..300 {
            let p = LayoutParams {
                cell: (rng.below(2) == 0)
                    .then(|| Size::new(1 + rng.below(20) as u32, 1 + rng.below(40) as u32)),
                padding: rng.below(4) as u32,
                min_pane: Size::new(rng.below(60) as u32, rng.below(60) as u32),
                divider: rng.below(3) as u32,
                area: Rect::new(0, 0, rng.below(2000) as u32, rng.below(1500) as u32),
                title_bar: rng.below(2) as u32 * rng.below(25) as u32,
            };
            let mut tab = Tab::new(0);
            for pane in 1..6 {
                let target = rng.below(u64::from(pane)) as u32;
                let direction = [Direction::Right, Direction::Down][rng.below(2) as usize];
                tab.split(target, direction, pane).unwrap();
            }
            for _ in 0..10 {
                let pane = rng.below(6) as u32;
                let direction = [
                    Direction::Left,
                    Direction::Right,
                    Direction::Up,
                    Direction::Down,
                ][rng.below(4) as usize];
                let before = tab.layout(&p);
                let amount = rng.below(300) as u32;
                let moved = tab.resize_pane(pane, direction, amount, &p).unwrap();
                let after = tab.layout(&p);
                assert_tiles(&after, p.area);
                let Some(split) = tab.root.nearest_ancestor(pane, direction.axis()) else {
                    assert_eq!(moved, 0);
                    continue;
                };
                let position = |layout: &crate::Layout<u32>| {
                    let d = layout.dividers.iter().find(|d| d.split == split).unwrap();
                    i64::from(d.rect.span(d.axis).0)
                };
                let shift = position(&after) - position(&before);
                let expected = if direction.is_forward() {
                    i64::from(moved)
                } else {
                    -i64::from(moved)
                };
                assert_eq!(shift, expected, "{p:?}");
            }
        }
    }

    #[test]
    fn can_split_while_minimums_fit() {
        let p = LayoutParams {
            min_pane: Size::new(50, 20),
            ..params(201, 101)
        };
        let mut tab = Tab::new(1);
        assert!(tab.can_split(1, Direction::Right, &p));
        tab.split(1, Direction::Right, 2).unwrap();
        tab.split(2, Direction::Right, 3).unwrap();
        // Three columns need 152 pixels, four would need 203.
        assert!(!tab.can_split(1, Direction::Left, &p));
        assert!(!tab.can_split(3, Direction::Right, &p));
        // Rows are independent: four stacked panes need 83 of 101.
        for pane in 4..7 {
            assert!(tab.can_split(pane - 1, Direction::Down, &p), "{pane}");
            tab.split(pane - 1, Direction::Down, pane).unwrap();
        }
        assert!(!tab.can_split(6, Direction::Up, &p));
        assert!(tab.can_split(1, Direction::Down, &p));
        assert!(!tab.can_split(9, Direction::Down, &p));
    }

    #[test]
    fn equalize_gives_equal_shares() {
        let p = params(302, 100);
        let mut tab = Tab::new(1);
        tab.split(1, Direction::Right, 2).unwrap();
        tab.split(2, Direction::Right, 3).unwrap();
        tab.split(3, Direction::Down, 4).unwrap();
        // 1 | 2 | (3 / 4), halving each time: 151, 75, 74.
        assert_eq!(rect(&tab, 1, &p).width, 151);
        tab.equalize();
        for pane in [1, 2, 3] {
            assert_eq!(rect(&tab, pane, &p).width, 100, "{pane}");
        }
        assert_eq!(rect(&tab, 3, &p).height, rect(&tab, 4, &p).height + 1);
        assert_tiles(&tab.layout(&p), p.area);
    }
}
