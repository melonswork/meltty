//! Turning a split tree into pixel rectangles.
//!
//! Every split divides its rectangle along its axis into the first child,
//! the divider and the second child, using integer pixels only, so the
//! panes and dividers of a layout tile the area exactly: no gaps, no
//! overlaps, whatever the area, ratios or nesting depth.
//!
//! With a cell size, splits are snapped to the cell grid: each split's
//! first child gets an extent that holds a whole number of cells (plus its
//! padding and inner dividers), so leftover pixels only collect in the
//! last panes along each axis, as padding right of and below their text.
//!
//! A layout of several panes can give each a title bar across its top
//! ([`LayoutParams::title_bar`]): it is part of the pane's tile, above
//! its content, and counts like padding for the cell grid.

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
    /// The terminal cell size. When set, splits snap to the cell grid and
    /// each pane's [`content`](PaneLayout::content) is a whole number of
    /// cells. A zero width or height disables snapping along that axis.
    pub cell: Option<Size>,
    /// Space between a pane's edges and its content, on every side.
    pub padding: u32,
    /// Height of a title bar across the top of every pane, above its
    /// padding, when the layout shows more than one pane (a lone or
    /// zoomed pane has none). 0 for none.
    pub title_bar: u32,
}

impl LayoutParams {
    /// Parameters for `area` with no dividers, no minimum size, no cell
    /// grid and no padding.
    pub fn new(area: Rect) -> Self {
        Self {
            area,
            divider: 0,
            min_pane: Size::default(),
            cell: None,
            padding: 0,
            title_bar: 0,
        }
    }

    /// The extent of a title bar along `axis`: its height vertically.
    fn title_bar_along(&self, axis: Axis) -> u32 {
        match axis {
            Axis::Horizontal => 0,
            Axis::Vertical => self.title_bar,
        }
    }

    /// The cell extent along `axis`, if snapping applies to it.
    fn cell_along(&self, axis: Axis) -> Option<u32> {
        self.cell.map(|cell| cell.along(axis)).filter(|&c| c > 0)
    }
}

/// Where a pane is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaneLayout<P> {
    /// The pane.
    pub pane: P,
    /// The pane's tile: the area it owns, padding and title bar included.
    /// Fill it with the pane's background.
    pub rect: Rect,
    /// The pane's title bar, across the top of its tile, if it has one
    /// (see [`LayoutParams::title_bar`]).
    pub title_bar: Option<Rect>,
    /// Where the text goes: the tile minus title bar and padding, cut to
    /// whole cells at its top-left when there is a cell size (the rest is
    /// padding too).
    pub content: Rect,
    /// Columns that fit in `content`, 0 without a cell size.
    pub cols: u16,
    /// Rows that fit in `content`, 0 without a cell size.
    pub rows: u16,
}

impl<P> PaneLayout<P> {
    /// `pane` in `rect`, with a title bar `bar` pixels high (0 for none).
    fn new(pane: P, rect: Rect, bar: u32, params: &LayoutParams) -> Self {
        let bar = bar.min(rect.height);
        let title_bar = (bar > 0).then_some(Rect {
            height: bar,
            ..rect
        });
        let below = Rect {
            y: offset(rect.y, bar),
            height: rect.height - bar,
            ..rect
        };
        let inner = below.deflate(params.padding);
        let Some(cell) = params.cell else {
            return Self {
                pane,
                rect,
                title_bar,
                content: inner,
                cols: 0,
                rows: 0,
            };
        };
        let fit = |len: u32, cell: u32| -> u32 { len.checked_div(cell).unwrap_or(0) };
        let cols = fit(inner.width, cell.width);
        let rows = fit(inner.height, cell.height);
        Self {
            pane,
            rect,
            title_bar,
            content: Rect {
                width: if cell.width == 0 {
                    inner.width
                } else {
                    cols * cell.width
                },
                height: if cell.height == 0 {
                    inner.height
                } else {
                    rows * cell.height
                },
                ..inner
            },
            cols: u16::try_from(cols).unwrap_or(u16::MAX),
            rows: u16::try_from(rows).unwrap_or(u16::MAX),
        }
    }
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
    // Title bars only when there are several panes, which is when
    // `grid_overhead` and `min_extent` (only used in splits) count them.
    let bar = match root {
        Node::Leaf(_) => 0,
        Node::Split(_) => params.title_bar,
    };
    place(root, params.area, bar, params, &mut layout);
    layout
}

/// Lays out `node` in `rect`, each pane with a title bar `bar` pixels
/// high.
fn place<P: Copy + Eq>(
    node: &Node<P>,
    rect: Rect,
    bar: u32,
    params: &LayoutParams,
    out: &mut Layout<P>,
) {
    match node {
        Node::Leaf(pane) => out.panes.push(PaneLayout::new(*pane, rect, bar, params)),
        Node::Split(split) => {
            let parts = divide(split, rect, params);
            out.dividers.push(Divider {
                split: split.id,
                axis: split.axis,
                rect: parts.divider,
                region: rect,
            });
            place(&split.first, parts.first, bar, params, out);
            place(&split.second, parts.second, bar, params, out);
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
    let mut first_len = ideal.clamp(first_range.0, first_range.1);
    if let Some(cell) = params.cell_along(axis) {
        let overhead = grid_overhead(&split.first, axis, params);
        first_len =
            snap(first_len, cell, overhead, first_range, Rounding::Nearest).unwrap_or(first_len);
    }
    let second_len = available - first_len;
    Parts {
        first: rect.with_span(axis, start, first_len),
        divider: rect.with_span(axis, offset(start, first_len), divider),
        second: rect.with_span(axis, offset(start, first_len + divider), second_len),
    }
}

/// Which grid position [`snap`] picks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rounding {
    /// The nearest one.
    Nearest,
    /// The nearest one at or below the length.
    Down,
    /// The nearest one at or above the length.
    Up,
}

/// The extent nearest to `len` (in the sense of `rounding`) that is
/// `overhead` plus a whole number of cells and lies in `range`; `None` if
/// no such extent is in `range`.
fn snap(len: u32, cell: u32, overhead: u32, range: (u32, u32), rounding: Rounding) -> Option<u32> {
    let (lo, hi) = range;
    if hi < overhead {
        return None;
    }
    // Whole cells k with lo <= overhead + k·cell <= hi.
    let k_min = lo.saturating_sub(overhead).div_ceil(cell);
    let k_max = (hi - overhead) / cell;
    if k_min > k_max {
        return None;
    }
    let cells = u64::from(len.saturating_sub(overhead));
    let cell_64 = u64::from(cell);
    let k = match rounding {
        Rounding::Nearest => (cells * 2 + cell_64) / (2 * cell_64),
        Rounding::Down => cells / cell_64,
        Rounding::Up => cells.div_ceil(cell_64),
    };
    let k = u32::try_from(k).unwrap_or(u32::MAX).clamp(k_min, k_max);
    Some(overhead + k * cell)
}

/// Sets `split`'s ratio so that, laid out in `region`, its first child
/// gets an extent as close to `target` as the minimum sizes allow, on the
/// cell grid (picked by `rounding`) when there is one. Returns that
/// extent; the layout reproduces it exactly.
pub(crate) fn place_divider<P: Copy + Eq>(
    split: &mut Split<P>,
    region: Rect,
    target: i64,
    rounding: Rounding,
    params: &LayoutParams,
) -> u32 {
    let axis = split.axis;
    let (_, extent) = region.span(axis);
    let available = extent - params.divider.min(extent);
    let range = first_range(split, available, params);
    let clamped = target.clamp(i64::from(range.0), i64::from(range.1));
    // In range by the clamp above.
    let mut len = u32::try_from(clamped).unwrap_or(range.0);
    if let Some(cell) = params.cell_along(axis) {
        let overhead = grid_overhead(&split.first, axis, params);
        len = snap(len, cell, overhead, range, rounding).unwrap_or(len);
    }
    if available > 0 {
        // `ideal_extent` rounds `available × ratio` back to exactly `len`.
        split.ratio = f64::from(len) / f64::from(available);
    }
    len
}

/// The pixels along `axis` under `node` that are not cells, if every pane
/// on the way holds whole cells: padding on both sides of each pane (and
/// its title bar, vertically) plus the dividers between them. Across a
/// perpendicular split, the first child's overhead is used (both children
/// span the same extent, so only one of them can be exact). Only called
/// for the children of splits, whose panes all have title bars.
fn grid_overhead<P: Copy + Eq>(node: &Node<P>, axis: Axis, params: &LayoutParams) -> u32 {
    match node {
        Node::Leaf(_) => params
            .padding
            .saturating_mul(2)
            .saturating_add(params.title_bar_along(axis)),
        Node::Split(split) if split.axis == axis => grid_overhead(&split.first, axis, params)
            .saturating_add(params.divider)
            .saturating_add(grid_overhead(&split.second, axis, params)),
        Node::Split(split) => grid_overhead(&split.first, axis, params),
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
/// minimum size, as part of a split: with its title bar.
pub(crate) fn min_extent<P: Copy + Eq>(node: &Node<P>, axis: Axis, params: &LayoutParams) -> u32 {
    match node {
        Node::Leaf(_) => params
            .min_pane
            .along(axis)
            .saturating_add(params.title_bar_along(axis)),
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
                rect: area,
                title_bar: None,
                content: area,
                cols: 0,
                rows: 0,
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

    fn snapped(width: u32, height: u32, divider: u32, padding: u32) -> LayoutParams {
        LayoutParams {
            cell: Some(Size::new(9, 18)),
            padding,
            ..params(width, height, divider)
        }
    }

    #[test]
    fn content_without_cells_is_the_tile_minus_padding() {
        let p = LayoutParams {
            padding: 3,
            ..params(100, 50, 1)
        };
        let layout = compute(&leaf(1), &p);
        let pane = &layout.panes[0];
        assert_eq!(pane.content, Rect::new(3, 3, 94, 44));
        assert_eq!((pane.cols, pane.rows), (0, 0));
    }

    #[test]
    fn content_is_whole_cells_at_the_top_left() {
        let p = snapped(100, 50, 1, 2);
        let layout = compute(&leaf(1), &p);
        let pane = &layout.panes[0];
        // 96 x 46 inside the padding: 10 columns, 2 rows.
        assert_eq!((pane.cols, pane.rows), (10, 2));
        assert_eq!(pane.content, Rect::new(2, 2, 90, 36));
        assert_eq!(pane.rect, p.area);
    }

    #[test]
    fn first_child_snaps_to_whole_cells() {
        let tree = split(0, Axis::Horizontal, 0.5, leaf(1), leaf(2));
        let p = snapped(1000, 600, 1, 0);
        let layout = compute(&tree, &p);
        // Half of 999 is 500; the nearest whole number of 9 px cells is 56.
        assert_eq!(layout.panes[0].rect.width, 504);
        assert_eq!(layout.panes[0].cols, 56);
        assert_eq!(layout.panes[0].content.width, 504);
        assert_eq!(layout.panes[1].rect.width, 495);
        assert_tiles(&layout, p.area);
    }

    #[test]
    fn snapping_accounts_for_padding() {
        let tree = split(0, Axis::Vertical, 0.5, leaf(1), leaf(2));
        let p = snapped(200, 601, 1, 3);
        let layout = compute(&tree, &p);
        let top = &layout.panes[0];
        // 300 is the ideal; 6 + 16 rows of 18 = 294 is the nearest fit.
        assert_eq!(top.rect.height, 294);
        assert_eq!(top.rows, 16);
        assert_eq!(top.content.height + 6, top.rect.height);
        assert_tiles(&layout, p.area);
    }

    #[test]
    fn nested_first_children_have_no_remainder() {
        // (1 | 2) | 3: the left subtree is snapped as a whole, then split
        // again, so only pane 3 gets leftover pixels.
        let tree = split(
            0,
            Axis::Horizontal,
            0.66,
            split(1, Axis::Horizontal, 0.5, leaf(1), leaf(2)),
            leaf(3),
        );
        let p = snapped(1234, 100, 1, 2);
        let layout = compute(&tree, &p);
        for pane in &layout.panes[..2] {
            assert_eq!(pane.content.width + 4, pane.rect.width, "{pane:?}");
        }
        assert_ne!((layout.panes[2].rect.width - 4) % 9, 0);
        assert_tiles(&layout, p.area);
    }

    #[test]
    fn snapping_respects_minimum_sizes() {
        let tree = split(0, Axis::Horizontal, 0.0, leaf(1), leaf(2));
        let p = LayoutParams {
            min_pane: Size::new(40, 0),
            ..snapped(300, 100, 1, 0)
        };
        let layout = compute(&tree, &p);
        // The first multiple of 9 that is at least 40.
        assert_eq!(layout.panes[0].rect.width, 45);
        // No grid position between 40 and 44: snapping gives up.
        let p = LayoutParams {
            min_pane: Size::new(40, 0),
            ..snapped(85, 100, 1, 0)
        };
        let layout = compute(&tree, &p);
        assert_eq!(layout.panes[0].rect.width, 40);
        assert_tiles(&layout, p.area);
    }

    #[test]
    fn a_lone_pane_has_no_title_bar() {
        let p = LayoutParams {
            title_bar: 20,
            ..snapped(100, 50, 1, 0)
        };
        let layout = compute(&leaf(1), &p);
        assert_eq!(layout.panes[0].title_bar, None);
        assert_eq!(layout.panes[0].content, Rect::new(0, 0, 99, 36));
    }

    #[test]
    fn title_bars_go_across_the_top_above_the_padding() {
        let tree = split(0, Axis::Horizontal, 0.5, leaf(1), leaf(2));
        let p = LayoutParams {
            title_bar: 20,
            padding: 2,
            ..params(201, 100, 1)
        };
        let layout = compute(&tree, &p);
        let (left, right) = (&layout.panes[0], &layout.panes[1]);
        assert_eq!(left.title_bar, Some(Rect::new(0, 0, 100, 20)));
        assert_eq!(right.title_bar, Some(Rect::new(101, 0, 100, 20)));
        assert_eq!(left.content, Rect::new(2, 22, 96, 76));
        assert_eq!(left.rect, Rect::new(0, 0, 100, 100));
        assert_tiles(&layout, p.area);
    }

    #[test]
    fn snapping_accounts_for_title_bars() {
        let tree = split(0, Axis::Vertical, 0.5, leaf(1), leaf(2));
        let p = LayoutParams {
            title_bar: 14,
            ..snapped(200, 601, 1, 0)
        };
        let layout = compute(&tree, &p);
        let (top, bottom) = (&layout.panes[0], &layout.panes[1]);
        // 300 is the ideal; 14 + 16 rows of 18 = 302 is the nearest fit.
        assert_eq!(top.rect.height, 302);
        assert_eq!(top.rows, 16);
        assert_eq!(top.content, Rect::new(0, 14, 198, 288));
        assert_eq!(bottom.title_bar, Some(Rect::new(0, 303, 200, 14)));
        assert_eq!(bottom.content.y, 317);
        assert_eq!(bottom.rows, 15);
        assert_tiles(&layout, p.area);
    }

    #[test]
    fn minimum_sizes_leave_room_for_title_bars() {
        let tree = split(0, Axis::Vertical, 0.0, leaf(1), leaf(2));
        let p = LayoutParams {
            title_bar: 10,
            min_pane: Size::new(0, 30),
            ..params(100, 200, 1)
        };
        let layout = compute(&tree, &p);
        assert_eq!(layout.panes[0].rect.height, 40);
        assert_eq!(layout.panes[0].content.height, 30);
        // A bar taller than the pane takes all of it.
        let p = LayoutParams {
            title_bar: 500,
            ..params(100, 41, 1)
        };
        let layout = compute(&tree, &p);
        let pane = &layout.panes[1];
        assert_eq!(pane.title_bar, Some(pane.rect));
        assert_eq!(pane.content.height, 0);
    }

    #[test]
    fn zero_cell_extent_disables_snapping_on_that_axis() {
        let tree = split(0, Axis::Horizontal, 0.5, leaf(1), leaf(2));
        let p = LayoutParams {
            cell: Some(Size::new(0, 18)),
            ..params(1000, 100, 1)
        };
        let layout = compute(&tree, &p);
        assert_eq!(layout.panes[0].rect.width, 500);
        assert_eq!(layout.panes[0].cols, 0);
        assert_eq!(layout.panes[0].content.width, 500);
        assert_eq!(layout.panes[0].rows, 5);
    }

    #[test]
    fn snap_picks_the_nearest_grid_position() {
        let nearest = |len, overhead, range| snap(len, 9, overhead, range, Rounding::Nearest);
        assert_eq!(nearest(500, 0, (0, 999)), Some(504));
        assert_eq!(nearest(499, 0, (0, 999)), Some(495));
        assert_eq!(nearest(500, 4, (0, 999)), Some(499));
        assert_eq!(nearest(3, 4, (0, 999)), Some(4));
        assert_eq!(nearest(500, 0, (500, 502)), None);
        assert_eq!(nearest(500, 600, (0, 599)), None);
    }

    #[test]
    fn snap_rounds_down_and_up() {
        assert_eq!(snap(503, 9, 0, (0, 999), Rounding::Down), Some(495));
        assert_eq!(snap(496, 9, 0, (0, 999), Rounding::Up), Some(504));
        // Grid positions stay put.
        assert_eq!(snap(504, 9, 0, (0, 999), Rounding::Down), Some(504));
        assert_eq!(snap(504, 9, 0, (0, 999), Rounding::Up), Some(504));
        // The range still wins.
        assert_eq!(snap(990, 9, 0, (0, 995), Rounding::Up), Some(990));
        assert_eq!(snap(996, 9, 0, (0, 995), Rounding::Up), Some(990));
        assert_eq!(snap(10, 9, 0, (17, 995), Rounding::Down), Some(18));
    }

    #[test]
    fn placed_dividers_are_reproduced_by_the_layout() {
        let mut rng = Rng(0x5eed);
        for _ in 0..500 {
            let p = LayoutParams {
                cell: (rng.below(2) == 0)
                    .then(|| Size::new(1 + rng.below(20) as u32, 1 + rng.below(40) as u32)),
                padding: rng.below(4) as u32,
                min_pane: Size::new(rng.below(100) as u32, rng.below(100) as u32),
                title_bar: rng.below(2) as u32 * rng.below(30) as u32,
                ..params(
                    rng.below(4000) as u32,
                    rng.below(3000) as u32,
                    rng.below(4) as u32,
                )
            };
            let axis = if rng.below(2) == 0 {
                Axis::Horizontal
            } else {
                Axis::Vertical
            };
            let mut tree = split(
                0,
                axis,
                0.5,
                split(1, axis.perpendicular(), 0.3, leaf(1), leaf(2)),
                leaf(3),
            );
            let target = rng.below(5000) as i64 - 500;
            let rounding = [Rounding::Nearest, Rounding::Down, Rounding::Up][rng.below(3) as usize];
            let Node::Split(root) = &mut tree else {
                unreachable!()
            };
            let len = place_divider(root, p.area, target, rounding, &p);
            let layout = compute(&tree, &p);
            assert_eq!(layout.panes[0].rect.span(axis).1, len, "{p:?} {target}");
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
                cell: (rng.below(2) == 0)
                    .then(|| Size::new(rng.below(20) as u32, rng.below(40) as u32)),
                padding: rng.below(5) as u32,
                title_bar: rng.below(3) as u32 * rng.below(30) as u32,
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
            for pane in &layout.panes {
                let c = pane.content;
                let r = pane.rect;
                assert!(
                    c.x >= r.x && c.y >= r.y && c.right() <= r.right() && c.bottom() <= r.bottom()
                );
            }
        }
    }
}
