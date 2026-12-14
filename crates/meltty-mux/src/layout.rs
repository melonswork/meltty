//! Turning a split tree into pixel rectangles.
//!
//! Every split divides its rectangle along its axis into the first child,
//! the divider and the second child, using integer pixels only, so the
//! panes and dividers of a layout tile the area exactly: no gaps, no
//! overlaps, whatever the area, ratios or nesting depth.

use crate::geometry::{Axis, Point, Rect, offset};
use crate::tree::{Node, Split, SplitId};

/// A size in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Size {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl Size {
    /// A size of `width` × `height` pixels.
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    pub(crate) fn along(&self, axis: Axis) -> u32 {
        match axis {
            Axis::Horizontal => self.width,
            Axis::Vertical => self.height,
        }
    }
}

/// The geometry a tab is laid out in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayoutParams {
    /// The area the panes and dividers share (the window's content area
    /// below the tab bar).
    pub area: Rect,
    /// Thickness of the dividers between panes, in pixels.
    pub divider: u32,
    /// The smallest size a pane is given while there is room for it, and
    /// the limit for keyboard and mouse resizing.
    pub min_pane: Size,
}

impl LayoutParams {
    /// Parameters for `area` with no dividers and no minimum size.
    pub fn new(area: Rect) -> Self {
        Self {
            area,
            divider: 0,
            min_pane: Size::default(),
        }
    }
}

/// Where a pane is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaneLayout<P> {
    /// The pane.
    pub pane: P,
    /// The pane's tile.
    pub rect: Rect,
}

/// A divider between the two children of a split: drawn as a line and
/// dragged with the mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Divider {
    /// The split it belongs to.
    pub split: SplitId,
    /// The split's axis: [`Axis::Horizontal`] splits (side by side) have a
    /// vertical divider, which is dragged left and right.
    pub axis: Axis,
    /// The divider itself.
    pub rect: Rect,
    /// The whole area of the split: both children and the divider.
    pub region: Rect,
}

/// The computed geometry of a tab: every visible pane and every divider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout<P> {
    /// Visible panes, in tree order (left to right, top to bottom).
    pub panes: Vec<PaneLayout<P>>,
    /// Dividers, parents before children.
    pub dividers: Vec<Divider>,
}

impl<P: Copy + Eq> Layout<P> {
    /// The layout of `pane`, if it is visible.
    pub fn pane(&self, pane: P) -> Option<&PaneLayout<P>> {
        self.panes.iter().find(|p| p.pane == pane)
    }

    /// The pane under `point`. Points on dividers belong to no pane.
    pub fn pane_at(&self, point: Point) -> Option<P> {
        self.panes
            .iter()
            .find(|p| p.rect.contains(point))
            .map(|p| p.pane)
    }

    /// The divider under `point`, or within `tolerance` pixels of it (thin
    /// dividers are hard to hit). The nearest one wins where tolerance
    /// zones overlap.
    pub fn divider_at(&self, point: Point, tolerance: u32) -> Option<&Divider> {
        self.dividers
            .iter()
            .filter(|d| d.rect.inflate(tolerance).contains(point))
            // The newer split (usually the deeper one) wins ties.
            .min_by_key(|d| (distance(d.rect, point), std::cmp::Reverse(d.split)))
    }
}

/// Distance in pixels from `point` to the nearest pixel of `rect` (0
/// inside).
fn distance(rect: Rect, point: Point) -> u64 {
    let gap = |p: i32, start: i32, end: i32| -> u64 {
        if p < start {
            (i64::from(start) - i64::from(p)).unsigned_abs()
        } else if p >= end {
            (i64::from(p) - i64::from(end) + 1).unsigned_abs()
        } else {
            0
        }
    };
    let dx = gap(point.x, rect.x, rect.right());
    let dy = gap(point.y, rect.y, rect.bottom());
    dx.max(dy)
}

/// Lays out the tree rooted at `root` in `params.area`.
pub(crate) fn compute<P: Copy + Eq>(root: &Node<P>, params: &LayoutParams) -> Layout<P> {
    let mut layout = Layout {
        panes: Vec::new(),
        dividers: Vec::new(),
    };
    place(root, params.area, params, &mut layout);
    layout
}

fn place<P: Copy + Eq>(node: &Node<P>, rect: Rect, params: &LayoutParams, out: &mut Layout<P>) {
    match node {
        Node::Leaf(pane) => out.panes.push(PaneLayout { pane: *pane, rect }),
        Node::Split(split) => {
            let parts = divide(split, rect, params);
            out.dividers.push(Divider {
                split: split.id,
                axis: split.axis,
                rect: parts.divider,
                region: rect,
            });
            place(&split.first, parts.first, params, out);
            place(&split.second, parts.second, params, out);
        }
    }
}

/// A split's rectangle cut into its parts.
pub(crate) struct Parts {
    pub first: Rect,
    pub divider: Rect,
    pub second: Rect,
}

/// Cuts `rect` into `split`'s first child, divider and second child.
pub(crate) fn divide<P: Copy + Eq>(split: &Split<P>, rect: Rect, params: &LayoutParams) -> Parts {
    let axis = split.axis;
    let (start, extent) = rect.span(axis);
    let divider = params.divider.min(extent);
    let available = extent - divider;
    let first_range = first_range(split, available, params);
    let ideal = ideal_extent(available, split.ratio);
    let first_len = ideal.clamp(first_range.0, first_range.1);
    let second_len = available - first_len;
    Parts {
        first: rect.with_span(axis, start, first_len),
        divider: rect.with_span(axis, offset(start, first_len), divider),
        second: rect.with_span(axis, offset(start, first_len + divider), second_len),
    }
}

/// `available × ratio`, rounded to whole pixels.
pub(crate) fn ideal_extent(available: u32, ratio: f64) -> u32 {
    let ideal = (f64::from(available) * ratio.clamp(0.0, 1.0)).round();
    // In range by the clamp above; `as` saturates anyway.
    (ideal as u32).min(available)
}

/// The range of extents for the first child that leaves both children at
/// least their minimum size. When `available` cannot hold both minimums,
/// the space is shared in proportion to them and the range is one value.
fn first_range<P: Copy + Eq>(
    split: &Split<P>,
    available: u32,
    params: &LayoutParams,
) -> (u32, u32) {
    let min_first = min_extent(&split.first, split.axis, params);
    let min_second = min_extent(&split.second, split.axis, params);
    match min_first.checked_add(min_second) {
        Some(total) if total <= available => (min_first, available - min_second),
        _ => {
            let total = u64::from(min_first) + u64::from(min_second);
            let share = u64::from(available) * u64::from(min_first) / total.max(1);
            let share = u32::try_from(share).unwrap_or(available);
            (share, share)
        }
    }
}

/// The smallest extent along `axis` that gives every pane under `node` its
/// minimum size.
pub(crate) fn min_extent<P: Copy + Eq>(node: &Node<P>, axis: Axis, params: &LayoutParams) -> u32 {
    match node {
        Node::Leaf(_) => params.min_pane.along(axis),
        Node::Split(split) if split.axis == axis => min_extent(&split.first, axis, params)
            .saturating_add(params.divider)
            .saturating_add(min_extent(&split.second, axis, params)),
        Node::Split(split) => {
            min_extent(&split.first, axis, params).max(min_extent(&split.second, axis, params))
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Checks that panes and dividers tile `area` exactly: everything is
    /// inside, nothing overlaps, and the areas add up.
    pub(crate) fn assert_tiles<P: Copy + Eq + std::fmt::Debug>(layout: &Layout<P>, area: Rect) {
        let rects: Vec<Rect> = layout
            .panes
            .iter()
            .map(|p| p.rect)
            .chain(layout.dividers.iter().map(|d| d.rect))
            .collect();
        let total: u64 = rects.iter().map(Rect::area).sum();
        assert_eq!(total, area.area(), "areas do not add up: {layout:?}");
        for (i, a) in rects.iter().enumerate() {
            if a.is_empty() {
                continue;
            }
            assert!(
                a.x >= area.x
                    && a.y >= area.y
                    && a.right() <= area.right()
                    && a.bottom() <= area.bottom(),
                "{a:?} outside {area:?}"
            );
            for b in &rects[i + 1..] {
                let overlap =
                    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom();
                assert!(!overlap, "{a:?} overlaps {b:?}");
            }
        }
    }

    fn leaf(p: u32) -> Node<u32> {
        Node::Leaf(p)
    }

    fn split(id: u32, axis: Axis, ratio: f64, first: Node<u32>, second: Node<u32>) -> Node<u32> {
        Node::Split(Box::new(Split {
            id: SplitId(id),
            axis,
            ratio,
            first,
            second,
        }))
    }

    fn params(width: u32, height: u32, divider: u32) -> LayoutParams {
        LayoutParams {
            divider,
            ..LayoutParams::new(Rect::new(0, 0, width, height))
        }
    }

    #[test]
    fn single_pane_fills_the_area() {
        let area = Rect::new(5, 7, 640, 480);
        let layout = compute(&leaf(1), &LayoutParams::new(area));
        assert_eq!(
            layout.panes,
            [PaneLayout {
                pane: 1,
                rect: area
            }]
        );
        assert!(layout.dividers.is_empty());
    }

    #[test]
    fn side_by_side_odd_width() {
        let tree = split(0, Axis::Horizontal, 0.5, leaf(1), leaf(2));
        let layout = compute(&tree, &params(101, 50, 1));
        assert_eq!(layout.panes[0].rect, Rect::new(0, 0, 50, 50));
        assert_eq!(layout.dividers[0].rect, Rect::new(50, 0, 1, 50));
        assert_eq!(layout.panes[1].rect, Rect::new(51, 0, 50, 50));
        // 99 pixels to share: the first child gets the rounded-up half.
        let layout = compute(&tree, &params(100, 50, 1));
        assert_eq!(layout.panes[0].rect.width, 50);
        assert_eq!(layout.panes[1].rect, Rect::new(51, 0, 49, 50));
        assert_tiles(&layout, Rect::new(0, 0, 100, 50));
    }

    #[test]
    fn stacked_with_offset_area() {
        let tree = split(0, Axis::Vertical, 0.25, leaf(1), leaf(2));
        let area = Rect::new(10, 20, 80, 102);
        let layout = compute(
            &tree,
            &LayoutParams {
                divider: 2,
                ..LayoutParams::new(area)
            },
        );
        assert_eq!(layout.panes[0].rect, Rect::new(10, 20, 80, 25));
        assert_eq!(layout.dividers[0].rect, Rect::new(10, 45, 80, 2));
        assert_eq!(layout.panes[1].rect, Rect::new(10, 47, 80, 75));
        assert_eq!(layout.dividers[0].region, area);
        assert_tiles(&layout, area);
    }

    #[test]
    fn minimum_sizes_override_the_ratio() {
        let tree = split(0, Axis::Horizontal, 0.01, leaf(1), leaf(2));
        let p = LayoutParams {
            min_pane: Size::new(50, 10),
            ..params(400, 100, 1)
        };
        let layout = compute(&tree, &p);
        assert_eq!(layout.panes[0].rect.width, 50);
        let tree = split(0, Axis::Horizontal, 0.99, leaf(1), leaf(2));
        let layout = compute(&tree, &p);
        assert_eq!(layout.panes[1].rect.width, 50);
        assert_tiles(&layout, p.area);
    }

    #[test]
    fn minimums_of_nested_splits_add_up() {
        // 1 | (2 | 3): the right side needs two minimums plus a divider.
        let tree = split(
            0,
            Axis::Horizontal,
            0.9,
            leaf(1),
            split(1, Axis::Horizontal, 0.5, leaf(2), leaf(3)),
        );
        let p = LayoutParams {
            min_pane: Size::new(30, 0),
            ..params(300, 100, 2)
        };
        let layout = compute(&tree, &p);
        let right = layout.panes[1].rect.width + 2 + layout.panes[2].rect.width;
        assert_eq!(right, 62);
        assert_eq!(layout.panes[0].rect.width, 300 - 2 - 62);
        assert_tiles(&layout, p.area);
    }

    #[test]
    fn too_small_area_shares_in_proportion() {
        let tree = split(
            0,
            Axis::Horizontal,
            0.5,
            leaf(1),
            split(1, Axis::Horizontal, 0.5, leaf(2), leaf(3)),
        );
        let p = LayoutParams {
            min_pane: Size::new(100, 0),
            ..params(61, 10, 1)
        };
        let layout = compute(&tree, &p);
        assert_tiles(&layout, p.area);
        // Minimums 100 and 201: the first child gets a third of 60.
        assert_eq!(layout.panes[0].rect.width, 19);
    }

    #[test]
    fn divider_wider_than_the_area() {
        let tree = split(0, Axis::Horizontal, 0.5, leaf(1), leaf(2));
        let layout = compute(&tree, &params(3, 10, 8));
        assert_eq!(layout.dividers[0].rect.width, 3);
        assert_eq!(layout.panes[0].rect.width, 0);
        assert_eq!(layout.panes[1].rect.width, 0);
        assert_tiles(&layout, Rect::new(0, 0, 3, 10));
    }

    #[test]
    fn empty_area() {
        let tree = split(0, Axis::Vertical, 0.5, leaf(1), leaf(2));
        let layout = compute(&tree, &params(0, 0, 1));
        assert_tiles(&layout, Rect::default());
        assert!(layout.panes.iter().all(|p| p.rect.is_empty()));
    }

    #[test]
    fn deep_nesting_tiles_exactly() {
        let mut tree = leaf(0);
        for i in 1..40 {
            let axis = if i % 2 == 0 {
                Axis::Horizontal
            } else {
                Axis::Vertical
            };
            tree = split(i, axis, 0.37, tree, leaf(i));
        }
        for (w, h) in [(1920, 1080), (1001, 999), (7, 3), (1, 1)] {
            let p = params(w, h, 1);
            let layout = compute(&tree, &p);
            assert_eq!(layout.panes.len(), 40);
            assert_tiles(&layout, p.area);
        }
    }

    #[test]
    fn hit_testing() {
        // 1 | (2 / 3)
        let tree = split(
            0,
            Axis::Horizontal,
            0.5,
            leaf(1),
            split(1, Axis::Vertical, 0.5, leaf(2), leaf(3)),
        );
        let layout = compute(&tree, &params(201, 101, 1));
        assert_eq!(layout.pane_at(Point::new(0, 0)), Some(1));
        assert_eq!(layout.pane_at(Point::new(150, 10)), Some(2));
        assert_eq!(layout.pane_at(Point::new(150, 90)), Some(3));
        // On the vertical divider at x = 100.
        assert_eq!(layout.pane_at(Point::new(100, 10)), None);
        assert_eq!(layout.pane_at(Point::new(-1, 10)), None);
        assert_eq!(layout.pane_at(Point::new(201, 10)), None);
        let vertical = layout.divider_at(Point::new(100, 10), 0).unwrap();
        assert_eq!(
            (vertical.split, vertical.axis),
            (SplitId(0), Axis::Horizontal)
        );
        assert!(layout.divider_at(Point::new(98, 10), 0).is_none());
        assert_eq!(
            layout.divider_at(Point::new(98, 10), 2).unwrap().split,
            SplitId(0)
        );
        // The horizontal divider of the right column is at y = 50.
        let horizontal = layout.divider_at(Point::new(150, 52), 3).unwrap();
        assert_eq!(horizontal.split, SplitId(1));
        // Near the T junction the nearest divider wins.
        assert_eq!(
            layout.divider_at(Point::new(103, 50), 4).unwrap().split,
            SplitId(1)
        );
        assert_eq!(
            layout.divider_at(Point::new(101, 40), 4).unwrap().split,
            SplitId(0)
        );
        assert_eq!(layout.pane(3).unwrap().rect, Rect::new(101, 51, 100, 50));
        assert_eq!(layout.pane(7), None);
    }

    /// xorshift64*, deterministic.
    pub(crate) struct Rng(pub u64);

    impl Rng {
        pub fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
        }

        pub fn below(&mut self, n: u64) -> u64 {
            self.next() % n.max(1)
        }
    }

    fn random_tree(rng: &mut Rng, leaves: &mut u32, depth: u32) -> Node<u32> {
        if depth == 0 || rng.below(3) == 0 {
            *leaves += 1;
            return leaf(*leaves);
        }
        let axis = if rng.below(2) == 0 {
            Axis::Horizontal
        } else {
            Axis::Vertical
        };
        let ratio = rng.below(1001) as f64 / 1000.0;
        let id = *leaves * 1000 + depth;
        let first = random_tree(rng, leaves, depth - 1);
        let second = random_tree(rng, leaves, depth - 1);
        split(id, axis, ratio, first, second)
    }

    #[test]
    fn random_trees_tile_exactly() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        for _ in 0..500 {
            let mut leaves = 0;
            let tree = random_tree(&mut rng, &mut leaves, 6);
            let p = LayoutParams {
                area: Rect::new(
                    rng.below(100) as i32 - 50,
                    rng.below(100) as i32,
                    rng.below(3000) as u32,
                    rng.below(2000) as u32,
                ),
                divider: rng.below(6) as u32,
                min_pane: Size::new(rng.below(200) as u32, rng.below(120) as u32),
            };
            let layout = compute(&tree, &p);
            assert_eq!(layout.panes.len(), leaves as usize);
            assert_tiles(&layout, p.area);
            // Wherever there is room, minimum sizes hold.
            let (w, h) = (p.area.width, p.area.height);
            if min_extent(&tree, Axis::Horizontal, &p) <= w
                && min_extent(&tree, Axis::Vertical, &p) <= h
            {
                for pane in &layout.panes {
                    assert!(pane.rect.width >= p.min_pane.width, "{pane:?} {p:?}");
                    assert!(pane.rect.height >= p.min_pane.height, "{pane:?} {p:?}");
                }
            }
        }
    }
}
