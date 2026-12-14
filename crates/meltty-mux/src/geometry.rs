//! Pixel geometry: points, rectangles, directions and axes.

/// A point in physical pixels, relative to the window's top-left corner.
/// Coordinates may be negative (a mouse dragged outside the window).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Point {
    /// Pixels from the left edge.
    pub x: i32,
    /// Pixels from the top edge.
    pub y: i32,
}

impl Point {
    /// A point at `(x, y)`.
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }

    /// The coordinate along `axis`.
    pub(crate) fn along(&self, axis: Axis) -> i32 {
        match axis {
            Axis::Horizontal => self.x,
            Axis::Vertical => self.y,
        }
    }
}

/// An axis-aligned rectangle in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl Rect {
    /// A rectangle with its top-left corner at `(x, y)`.
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// The first column right of the rectangle (`x + width`), saturating.
    pub fn right(&self) -> i32 {
        offset(self.x, self.width)
    }

    /// The first row below the rectangle (`y + height`), saturating.
    pub fn bottom(&self) -> i32 {
        offset(self.y, self.height)
    }

    /// Whether the rectangle covers no pixels.
    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Number of pixels covered.
    pub fn area(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    /// Whether `point` lies inside (left and top edges inclusive, right and
    /// bottom exclusive).
    pub fn contains(&self, point: Point) -> bool {
        point.x >= self.x && point.x < self.right() && point.y >= self.y && point.y < self.bottom()
    }

    /// The rectangle grown by `amount` pixels on every side (for generous
    /// hit testing of thin dividers), saturating.
    pub fn inflate(&self, amount: u32) -> Rect {
        let amount_i = i32::try_from(amount).unwrap_or(i32::MAX);
        Rect {
            x: self.x.saturating_sub(amount_i),
            y: self.y.saturating_sub(amount_i),
            width: self.width.saturating_add(amount.saturating_mul(2)),
            height: self.height.saturating_add(amount.saturating_mul(2)),
        }
    }

    /// The rectangle shrunk by `amount` pixels on every side; a dimension
    /// smaller than `2 × amount` collapses to 0 at its centre.
    pub fn deflate(&self, amount: u32) -> Rect {
        let shrink = |pos: i32, len: u32| -> (i32, u32) {
            let inset = amount.min(len / 2);
            (offset(pos, inset), len - 2 * inset)
        };
        let (x, width) = shrink(self.x, self.width);
        let (y, height) = shrink(self.y, self.height);
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    /// Start and length along `axis`.
    pub(crate) fn span(&self, axis: Axis) -> (i32, u32) {
        match axis {
            Axis::Horizontal => (self.x, self.width),
            Axis::Vertical => (self.y, self.height),
        }
    }

    /// The same rectangle with start and length along `axis` replaced.
    pub(crate) fn with_span(&self, axis: Axis, start: i32, len: u32) -> Rect {
        match axis {
            Axis::Horizontal => Rect {
                x: start,
                width: len,
                ..*self
            },
            Axis::Vertical => Rect {
                y: start,
                height: len,
                ..*self
            },
        }
    }
}

/// `pos + len`, saturating at `i32::MAX`.
pub(crate) fn offset(pos: i32, len: u32) -> i32 {
    i32::try_from(i64::from(pos) + i64::from(len)).unwrap_or(i32::MAX)
}

/// The axis along which a split lays out its two children.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
    /// Side by side: the first child on the left, the second on the right,
    /// a vertical divider between them.
    Horizontal,
    /// Stacked: the first child on top, the second below, a horizontal
    /// divider between them.
    Vertical,
}

impl Axis {
    /// The other axis.
    pub fn perpendicular(self) -> Axis {
        match self {
            Axis::Horizontal => Axis::Vertical,
            Axis::Vertical => Axis::Horizontal,
        }
    }
}

/// A direction on screen, for splitting, focusing, resizing and swapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Towards smaller x.
    Left,
    /// Towards larger x.
    Right,
    /// Towards smaller y.
    Up,
    /// Towards larger y.
    Down,
}

impl Direction {
    /// The axis the direction moves along.
    pub fn axis(self) -> Axis {
        match self {
            Direction::Left | Direction::Right => Axis::Horizontal,
            Direction::Up | Direction::Down => Axis::Vertical,
        }
    }

    /// Whether the direction points towards larger coordinates.
    pub fn is_forward(self) -> bool {
        matches!(self, Direction::Right | Direction::Down)
    }

    /// The opposite direction.
    pub fn opposite(self) -> Direction {
        match self {
            Direction::Left => Direction::Right,
            Direction::Right => Direction::Left,
            Direction::Up => Direction::Down,
            Direction::Down => Direction::Up,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_and_containment() {
        let r = Rect::new(10, 20, 30, 40);
        assert_eq!((r.right(), r.bottom()), (40, 60));
        assert!(r.contains(Point::new(10, 20)));
        assert!(r.contains(Point::new(39, 59)));
        assert!(!r.contains(Point::new(40, 59)));
        assert!(!r.contains(Point::new(39, 60)));
        assert!(!r.contains(Point::new(9, 20)));
        assert_eq!(r.area(), 1200);
    }

    #[test]
    fn empty_rect_contains_nothing() {
        let r = Rect::new(0, 0, 0, 10);
        assert!(r.is_empty());
        assert!(!r.contains(Point::new(0, 0)));
    }

    #[test]
    fn edges_saturate() {
        let r = Rect::new(i32::MAX - 1, 0, u32::MAX, 1);
        assert_eq!(r.right(), i32::MAX);
    }

    #[test]
    fn inflate_and_deflate() {
        let r = Rect::new(10, 10, 1, 20);
        assert_eq!(r.inflate(3), Rect::new(7, 7, 7, 26));
        assert_eq!(Rect::new(0, 0, 10, 20).deflate(2), Rect::new(2, 2, 6, 16));
        // Too thin to shrink: collapses at the centre.
        assert_eq!(Rect::new(0, 0, 3, 20).deflate(2), Rect::new(1, 2, 1, 16));
    }

    #[test]
    fn directions() {
        assert_eq!(Direction::Left.axis(), Axis::Horizontal);
        assert_eq!(Direction::Down.axis(), Axis::Vertical);
        assert!(Direction::Right.is_forward() && Direction::Down.is_forward());
        assert!(!Direction::Left.is_forward() && !Direction::Up.is_forward());
        assert_eq!(Direction::Up.opposite(), Direction::Down);
        assert_eq!(Axis::Horizontal.perpendicular(), Axis::Vertical);
    }
}
