//! Where a dragged pane lands on another one: next to it when dropped
//! near one of its edges, in its place (the two swap) when dropped in
//! the middle.

use crate::geometry::{Direction, Point, Rect};
use crate::layout::Layout;

/// The part of a pane's width (or height) at each of its edges where a
/// dragged pane goes next to it on that side.
pub const EDGE_SHARE: f64 = 0.25;

/// Where in a pane a dragged pane would go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DropZone {
    /// Next to the pane, on this side ([`Tab::move_pane`]): one of its
    /// edge quarters.
    ///
    /// [`Tab::move_pane`]: crate::Tab::move_pane
    Side(Direction),
    /// In its place: the two swap ([`Tab::swap`]). The middle of the pane.
    ///
    /// [`Tab::swap`]: crate::Tab::swap
    Swap,
}

impl DropZone {
    /// The zone of `rect` that `point` is in, `None` outside it. Within
    /// [`EDGE_SHARE`] of an edge (of the width for the left and right
    /// edges, of the height for the top and bottom ones) a pane goes on
    /// that side; where two such strips meet, the edge nearer in those
    /// terms wins.
    pub fn at(rect: Rect, point: Point) -> Option<DropZone> {
        if !rect.contains(point) {
            return None;
        }
        // Pixel centres, as a share of the width or height.
        let share = |from: i32, at: i32, len: u32| {
            (f64::from(at) - f64::from(from) + 0.5) / f64::from(len.max(1))
        };
        let across = share(rect.x, point.x, rect.width);
        let down = share(rect.y, point.y, rect.height);
        let edges = [
            (Direction::Left, across),
            (Direction::Right, 1.0 - across),
            (Direction::Up, down),
            (Direction::Down, 1.0 - down),
        ];
        let (side, distance) =
            edges.into_iter().fold(
                edges[0],
                |best, edge| if edge.1 < best.1 { edge } else { best },
            );
        Some(if distance < EDGE_SHARE {
            DropZone::Side(side)
        } else {
            DropZone::Swap
        })
    }

    /// Where a pane dropped in this zone of a pane at `rect` goes, about:
    /// the half of `rect` on that side, or all of it for a swap.
    pub fn preview(self, rect: Rect) -> Rect {
        let (half_w, half_h) = (rect.width / 2, rect.height / 2);
        match self {
            DropZone::Swap => rect,
            DropZone::Side(Direction::Left) => Rect {
                width: half_w,
                ..rect
            },
            DropZone::Side(Direction::Up) => Rect {
                height: half_h,
                ..rect
            },
            DropZone::Side(Direction::Right) => Rect {
                x: rect.right() - i32::try_from(half_w).unwrap_or(0),
                width: half_w,
                ..rect
            },
            DropZone::Side(Direction::Down) => Rect {
                y: rect.bottom() - i32::try_from(half_h).unwrap_or(0),
                height: half_h,
                ..rect
            },
        }
    }
}

impl<P: Copy + Eq> Layout<P> {
    /// The pane under `point` that a dragged pane `dragged` would be
    /// dropped on, and where on it ([`DropZone::at`]). `None` over
    /// `dragged` itself (dropping it there leaves it where it is), over a
    /// divider and outside the layout.
    pub fn drop_target(&self, point: Point, dragged: P) -> Option<(P, DropZone)> {
        let pane = self.panes.iter().find(|p| p.rect.contains(point))?;
        if pane.pane == dragged {
            return None;
        }
        Some((pane.pane, DropZone::at(pane.rect, point)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Rect;
    use crate::layout::LayoutParams;
    use crate::tab::Tab;

    const RECT: Rect = Rect::new(100, 50, 400, 200);

    fn zone(x: i32, y: i32) -> Option<DropZone> {
        DropZone::at(RECT, Point::new(x, y))
    }

    #[test]
    fn edge_quarters_drop_beside_the_pane() {
        use Direction::*;
        // A quarter of 400 is 100 pixels, of 200 is 50.
        assert_eq!(zone(100, 150), Some(DropZone::Side(Left)));
        assert_eq!(zone(199, 150), Some(DropZone::Side(Left)));
        assert_eq!(zone(200, 150), Some(DropZone::Swap));
        assert_eq!(zone(399, 150), Some(DropZone::Swap));
        assert_eq!(zone(400, 150), Some(DropZone::Side(Right)));
        assert_eq!(zone(499, 150), Some(DropZone::Side(Right)));
        assert_eq!(zone(300, 50), Some(DropZone::Side(Up)));
        assert_eq!(zone(300, 99), Some(DropZone::Side(Up)));
        assert_eq!(zone(300, 100), Some(DropZone::Swap));
        assert_eq!(zone(300, 200), Some(DropZone::Side(Down)));
        assert_eq!(zone(300, 249), Some(DropZone::Side(Down)));
    }

    #[test]
    fn corners_go_to_the_nearer_edge() {
        use Direction::*;
        // 10 pixels from the left is 2.6% of the width; 20 from the top
        // 10.25% of the height.
        assert_eq!(zone(110, 70), Some(DropZone::Side(Left)));
        // 90 from the left (22.6%), 5 from the top (2.75%).
        assert_eq!(zone(190, 55), Some(DropZone::Side(Up)));
        assert_eq!(zone(495, 245), Some(DropZone::Side(Right)));
        assert_eq!(zone(420, 248), Some(DropZone::Side(Down)));
    }

    #[test]
    fn outside_is_no_zone() {
        assert_eq!(zone(99, 150), None);
        assert_eq!(zone(500, 150), None);
        assert_eq!(zone(300, 49), None);
        assert_eq!(zone(300, 250), None);
        assert_eq!(DropZone::at(Rect::default(), Point::new(0, 0)), None);
        let tiny = Rect::new(0, 0, 1, 1);
        assert_eq!(DropZone::at(tiny, Point::new(0, 0)), Some(DropZone::Swap));
    }

    #[test]
    fn previews_cover_the_half_on_the_side() {
        use Direction::*;
        let preview = |zone: DropZone| zone.preview(RECT);
        assert_eq!(preview(DropZone::Swap), RECT);
        assert_eq!(preview(DropZone::Side(Left)), Rect::new(100, 50, 200, 200));
        assert_eq!(preview(DropZone::Side(Right)), Rect::new(300, 50, 200, 200));
        assert_eq!(preview(DropZone::Side(Up)), Rect::new(100, 50, 400, 100));
        assert_eq!(preview(DropZone::Side(Down)), Rect::new(100, 150, 400, 100));
        let odd = Rect::new(0, 0, 5, 3);
        assert_eq!(DropZone::Side(Right).preview(odd), Rect::new(3, 0, 2, 3));
        assert_eq!(DropZone::Side(Down).preview(odd), Rect::new(0, 2, 5, 1));
    }

    #[test]
    fn drop_targets_skip_the_dragged_pane_and_dividers() {
        // 1 | 2 in 201 × 100: 1 is 0..100, the divider at 100, 2 101..201.
        let mut tab = Tab::new(1);
        tab.split(1, Direction::Right, 2).unwrap();
        let params = LayoutParams {
            divider: 1,
            ..LayoutParams::new(Rect::new(0, 0, 201, 100))
        };
        let layout = tab.layout(&params);
        let at = |x, y| layout.drop_target(Point::new(x, y), 1);
        assert_eq!(at(150, 50), Some((2, DropZone::Swap)));
        assert_eq!(at(105, 50), Some((2, DropZone::Side(Direction::Left))));
        assert_eq!(at(150, 95), Some((2, DropZone::Side(Direction::Down))));
        assert_eq!(at(50, 50), None);
        assert_eq!(at(100, 50), None);
        assert_eq!(at(300, 50), None);
        assert_eq!(
            layout.drop_target(Point::new(50, 50), 2),
            Some((1, DropZone::Swap))
        );
    }
}
