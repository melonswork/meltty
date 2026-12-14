//! Moving the focus: by direction on screen and in tree order.

use std::cmp::Reverse;

use super::Tab;
use crate::geometry::{Direction, Rect};
use crate::layout::{self, Layout, LayoutParams, Size};

/// Side of the square used when the real layout is too small to tell where
/// panes are (see [`Tab::neighbor`]): large enough for any sane number of
/// one-pixel panes, small enough to stay far from `i32` overflow.
const NOMINAL_EXTENT: u32 = 1 << 24;

impl<P: Copy + Eq> Tab<P> {
    /// The pane next to `pane` in `direction`, by the geometry of the tab
    /// laid out with `params` (the hidden layout when zoomed):
    ///
    /// - candidates lie entirely beyond `pane`'s edge on that side and
    ///   overlap it on the perpendicular axis (a pane above-right is not
    ///   "right");
    /// - the nearest one wins, then the one with the most perpendicular
    ///   overlap, then the most recently focused one, so that going right
    ///   and back left returns to where it started when overlaps are equal.
    ///
    /// Panes with no pixels (squeezed to nothing) are skipped. If `pane`
    /// itself has no pixels (a window shrunk to nothing), a large nominal
    /// area is used instead, so navigation still follows the tree's shape.
    ///
    /// `None` if `pane` is not in the tab or has no neighbour that way.
    pub fn neighbor(&self, pane: P, direction: Direction, params: &LayoutParams) -> Option<P> {
        let real = layout::compute(&self.root, params);
        let from = real.pane(pane)?.rect;
        if !from.is_empty() {
            return self.nearest(&real, from, pane, direction);
        }
        let nominal = LayoutParams {
            divider: 1,
            min_pane: Size::new(1, 1),
            ..LayoutParams::new(Rect::new(0, 0, NOMINAL_EXTENT, NOMINAL_EXTENT))
        };
        let nominal = layout::compute(&self.root, &nominal);
        let from = nominal.pane(pane)?.rect;
        self.nearest(&nominal, from, pane, direction)
    }

    /// Moves the focus to the neighbour of the focused pane in `direction`
    /// (see [`Tab::neighbor`]) and unzooms. Returns the newly focused pane,
    /// or `None` (changing nothing, a zoom included) if there is none.
    pub fn focus_direction(&mut self, direction: Direction, params: &LayoutParams) -> Option<P> {
        let target = self.neighbor(self.focused(), direction, params)?;
        self.focus(target).ok()?;
        Some(target)
    }

    /// Focuses the pane after the focused one in tree order (left to
    /// right, top to bottom), wrapping around, and unzooms. Returns the
    /// newly focused pane.
    pub fn focus_next(&mut self) -> P {
        self.focus_step(true)
    }

    /// Focuses the pane before the focused one in tree order, wrapping
    /// around, and unzooms. Returns the newly focused pane.
    pub fn focus_previous(&mut self) -> P {
        self.focus_step(false)
    }

    fn focus_step(&mut self, forward: bool) -> P {
        let panes = self.panes();
        let len = panes.len();
        let focused = self.focused();
        let index = panes.iter().position(|&p| p == focused).unwrap_or(0);
        let target = if forward {
            panes[(index + 1) % len]
        } else {
            panes[(index + len - 1) % len]
        };
        // `target` comes from the tree, so focusing it cannot fail.
        let _ = self.focus(target);
        target
    }

    /// The best candidate in `layout` for [`Tab::neighbor`].
    fn nearest(&self, layout: &Layout<P>, from: Rect, pane: P, direction: Direction) -> Option<P> {
        layout
            .panes
            .iter()
            .filter(|candidate| candidate.pane != pane && !candidate.rect.is_empty())
            .filter_map(|candidate| {
                let gap = gap(from, candidate.rect, direction)?;
                let overlap = overlap(from, candidate.rect, direction);
                (overlap > 0).then_some((candidate.pane, gap, overlap))
            })
            .min_by_key(|&(candidate, gap, overlap)| {
                let recency = self.history.iter().position(|&p| p == candidate);
                (gap, Reverse(overlap), recency)
            })
            .map(|(candidate, _, _)| candidate)
    }
}

/// How far `to` lies beyond `from`'s edge in `direction`; `None` if it does
/// not lie entirely beyond it.
fn gap(from: Rect, to: Rect, direction: Direction) -> Option<u64> {
    let (near, far) = match direction {
        Direction::Left => (to.right(), from.x),
        Direction::Right => (from.right(), to.x),
        Direction::Up => (to.bottom(), from.y),
        Direction::Down => (from.bottom(), to.y),
    };
    let gap = i64::from(far) - i64::from(near);
    u64::try_from(gap).ok()
}

/// How many pixels `from` and `to` share on the axis perpendicular to
/// `direction`.
fn overlap(from: Rect, to: Rect, direction: Direction) -> u64 {
    let axis = direction.axis().perpendicular();
    let (from_start, from_len) = from.span(axis);
    let (to_start, to_len) = to.span(axis);
    let start = i64::from(from_start.max(to_start));
    let end =
        (i64::from(from_start) + i64::from(from_len)).min(i64::from(to_start) + i64::from(to_len));
    u64::try_from(end - start).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(width: u32, height: u32) -> LayoutParams {
        LayoutParams {
            divider: 1,
            ..LayoutParams::new(Rect::new(0, 0, width, height))
        }
    }

    const LEFT: Direction = Direction::Left;
    const RIGHT: Direction = Direction::Right;
    const UP: Direction = Direction::Up;
    const DOWN: Direction = Direction::Down;

    /// 1 | (2 / 3), focus on 3.
    fn three() -> Tab<u32> {
        let mut tab = Tab::new(1);
        tab.split(1, RIGHT, 2).unwrap();
        tab.split(2, DOWN, 3).unwrap();
        tab
    }

    #[test]
    fn moves_to_the_adjacent_pane() {
        let p = params(201, 101);
        let mut tab = three();
        assert_eq!(tab.focus_direction(UP, &p), Some(2));
        assert_eq!(tab.focused(), 2);
        assert_eq!(tab.focus_direction(LEFT, &p), Some(1));
        assert_eq!(tab.focused(), 1);
        // Nothing left of the leftmost pane: focus stays.
        assert_eq!(tab.focus_direction(LEFT, &p), None);
        assert_eq!(tab.focus_direction(UP, &p), None);
        assert_eq!(tab.focused(), 1);
    }

    #[test]
    fn equal_overlap_goes_back_where_it_came_from() {
        let p = params(201, 101);
        let mut tab = three();
        // From 3 to 1, and back to 3 rather than 2.
        assert_eq!(tab.focus_direction(LEFT, &p), Some(1));
        assert_eq!(tab.focus_direction(RIGHT, &p), Some(3));
        // From 2 to 1, and back to 2.
        tab.focus(2).unwrap();
        assert_eq!(tab.focus_direction(LEFT, &p), Some(1));
        assert_eq!(tab.focus_direction(RIGHT, &p), Some(2));
    }

    #[test]
    fn more_overlap_beats_recency() {
        let p = params(201, 101);
        let mut tab = three();
        // Pane 3 now covers 70 of the 101 rows.
        tab.resize_pane(3, UP, 20, &p).unwrap();
        tab.focus(2).unwrap();
        tab.focus(1).unwrap();
        assert_eq!(tab.focus_direction(RIGHT, &p), Some(3));
    }

    #[test]
    fn nearest_pane_wins() {
        let p = params(302, 100);
        let mut tab = Tab::new(1);
        tab.split(1, RIGHT, 2).unwrap();
        tab.split(2, RIGHT, 3).unwrap();
        tab.focus(1).unwrap();
        assert_eq!(tab.neighbor(1, RIGHT, &p), Some(2));
        assert_eq!(tab.neighbor(3, LEFT, &p), Some(2));
        assert_eq!(tab.neighbor(2, RIGHT, &p), Some(3));
        assert_eq!(tab.neighbor(3, RIGHT, &p), None);
        assert_eq!(tab.neighbor(9, RIGHT, &p), None);
    }

    #[test]
    fn diagonal_panes_are_not_neighbours() {
        // (1 | 2) / 3: from 2, down is 3, left is 1, and 3 has nothing to
        // its left or right.
        let p = params(201, 101);
        let mut tab = Tab::new(1);
        tab.split(1, DOWN, 3).unwrap();
        tab.split(1, RIGHT, 2).unwrap();
        assert_eq!(tab.neighbor(2, DOWN, &p), Some(3));
        assert_eq!(tab.neighbor(2, LEFT, &p), Some(1));
        assert_eq!(tab.neighbor(3, LEFT, &p), None);
        assert_eq!(tab.neighbor(3, RIGHT, &p), None);
        // Up from 3: both overlap it by the same amount; recency decides.
        tab.focus(1).unwrap();
        tab.focus(3).unwrap();
        assert_eq!(tab.neighbor(3, UP, &p), Some(1));
        tab.focus(2).unwrap();
        tab.focus(3).unwrap();
        assert_eq!(tab.neighbor(3, UP, &p), Some(2));
    }

    #[test]
    fn misaligned_rows_pick_the_larger_overlap() {
        // (1 / 2) | (3 / 4) with the left divider high and the right one
        // low: 2 shares more rows with 3 than with 4.
        let p = params(201, 101);
        let mut tab = Tab::new(1);
        tab.split(1, RIGHT, 3).unwrap();
        tab.split_with_ratio(1, DOWN, 2, 0.7).unwrap();
        tab.split_with_ratio(3, DOWN, 4, 0.3).unwrap();
        assert_eq!(tab.neighbor(2, RIGHT, &p), Some(3));
        assert_eq!(tab.neighbor(1, RIGHT, &p), Some(3));
        assert_eq!(tab.neighbor(4, LEFT, &p), Some(2));
        assert_eq!(tab.neighbor(3, LEFT, &p), Some(2));
    }

    #[test]
    fn squeezed_panes_are_skipped() {
        let p = params(302, 100);
        let mut tab = Tab::new(1);
        let outer = tab.split(1, RIGHT, 2).unwrap();
        let inner = tab.split(2, RIGHT, 3).unwrap();
        // Squeeze 2 to nothing.
        tab.move_divider(inner, -1000, &p).unwrap();
        assert!(tab.layout(&p).pane(2).unwrap().rect.is_empty());
        assert_eq!(tab.neighbor(1, RIGHT, &p), Some(3));
        assert_eq!(tab.neighbor(3, LEFT, &p), Some(1));
        tab.move_divider(outer, -1000, &p).unwrap();
        assert_eq!(tab.neighbor(3, LEFT, &p), None);
    }

    #[test]
    fn empty_area_navigates_by_the_tree() {
        let p = params(0, 0);
        let mut tab = three();
        assert_eq!(tab.focus_direction(UP, &p), Some(2));
        assert_eq!(tab.focus_direction(LEFT, &p), Some(1));
        assert_eq!(tab.focus_direction(RIGHT, &p), Some(2));
        assert_eq!(tab.focus_direction(DOWN, &p), Some(3));
        assert_eq!(tab.focus_direction(DOWN, &p), None);
    }

    #[test]
    fn deep_grid_navigation() {
        // A 3 × 3 grid built column by column: walk around its edge.
        let p = params(302, 302);
        let mut tab = Tab::new(0);
        tab.split(0, RIGHT, 3).unwrap();
        tab.split(3, RIGHT, 6).unwrap();
        for column in [0, 3, 6] {
            tab.split(column, DOWN, column + 1).unwrap();
            tab.split(column + 1, DOWN, column + 2).unwrap();
        }
        tab.equalize();
        tab.focus(0).unwrap();
        let walk = [
            (RIGHT, 3),
            (RIGHT, 6),
            (DOWN, 7),
            (DOWN, 8),
            (LEFT, 5),
            (LEFT, 2),
            (UP, 1),
            (RIGHT, 4),
            (UP, 3),
        ];
        for (direction, expected) in walk {
            assert_eq!(
                tab.focus_direction(direction, &p),
                Some(expected),
                "{direction:?}"
            );
        }
    }

    #[test]
    fn random_layouts_have_consistent_neighbours() {
        use crate::layout::tests::Rng;
        let mut rng = Rng(0xdead_cafe);
        for _ in 0..300 {
            let p = LayoutParams {
                divider: rng.below(3) as u32,
                ..LayoutParams::new(Rect::new(
                    0,
                    0,
                    rng.below(1500) as u32,
                    rng.below(1000) as u32,
                ))
            };
            let mut tab = Tab::new(0);
            for pane in 1..8 {
                let target = rng.below(u64::from(pane)) as u32;
                let direction = [LEFT, RIGHT, UP, DOWN][rng.below(4) as usize];
                tab.split_with_ratio(target, direction, pane, rng.below(101) as f64 / 100.0)
                    .unwrap();
            }
            let layout = tab.layout(&p);
            for from in tab.panes() {
                let rect = layout.pane(from).unwrap().rect;
                for direction in [LEFT, RIGHT, UP, DOWN] {
                    let Some(to) = tab.neighbor(from, direction, &p) else {
                        continue;
                    };
                    assert_ne!(from, to);
                    if !rect.is_empty() {
                        let target = layout.pane(to).unwrap().rect;
                        assert!(gap(rect, target, direction).is_some());
                        assert!(overlap(rect, target, direction) > 0);
                        // `from` is a candidate the other way round.
                        assert!(
                            tab.neighbor(to, direction.opposite(), &p).is_some(),
                            "{p:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn directional_focus_unzooms() {
        let p = params(201, 101);
        let mut tab = three();
        tab.toggle_zoom();
        // No pane below 3: still zoomed.
        assert_eq!(tab.focus_direction(DOWN, &p), None);
        assert_eq!(tab.zoomed(), Some(3));
        assert_eq!(tab.focus_direction(LEFT, &p), Some(1));
        assert_eq!(tab.zoomed(), None);
    }

    #[test]
    fn next_and_previous_follow_tree_order() {
        let mut tab = three();
        assert_eq!(tab.focus_next(), 1);
        assert_eq!(tab.focus_next(), 2);
        assert_eq!(tab.focus_next(), 3);
        assert_eq!(tab.focus_previous(), 2);
        assert_eq!(tab.focus_previous(), 1);
        assert_eq!(tab.focus_previous(), 3);
        assert_eq!(tab.focused(), 3);
        tab.toggle_zoom();
        assert_eq!(tab.focus_next(), 1);
        assert_eq!(tab.zoomed(), None);
        let mut single = Tab::new(5);
        assert_eq!(single.focus_next(), 5);
        assert_eq!(single.focus_previous(), 5);
    }
}
