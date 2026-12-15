//! Positions in the grid.

/// A cell position: an absolute line index (see [`Grid`](crate::Grid))
/// and a column. Points stay on the same text while output scrolls; they
/// order top to bottom, then left to right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Point {
    /// Absolute line index.
    pub line: u64,
    /// Column, 0-based.
    pub col: usize,
}

impl Point {
    /// The point at `line`, `col`.
    pub const fn new(line: u64, col: usize) -> Point {
        Point { line, col }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_is_line_then_column() {
        assert!(Point::new(1, 0) > Point::new(0, 99));
        assert!(Point::new(1, 2) < Point::new(1, 3));
    }
}
