//! Horizontal tab stops.

/// Default distance between tab stops.
const TAB_WIDTH: usize = 8;

/// Tab stop positions, one flag per column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TabStops {
    stops: Vec<bool>,
}

impl TabStops {
    /// Default stops every 8 columns.
    pub fn new(cols: usize) -> TabStops {
        TabStops {
            stops: (0..cols).map(|x| x % TAB_WIDTH == 0 && x > 0).collect(),
        }
    }

    /// Change the width, keeping the stops that still fit; new columns get
    /// the default stops.
    pub fn resize(&mut self, cols: usize) {
        let old = self.stops.len();
        self.stops.truncate(cols);
        self.stops
            .extend((old..cols).map(|x| x % TAB_WIDTH == 0 && x > 0));
    }

    /// Restore the default stops.
    pub fn reset(&mut self) {
        *self = TabStops::new(self.stops.len());
    }

    /// Set a stop at column `x` (HTS).
    pub fn set(&mut self, x: usize) {
        if let Some(s) = self.stops.get_mut(x) {
            *s = true;
        }
    }

    /// Clear the stop at column `x` (TBC 0).
    pub fn clear(&mut self, x: usize) {
        if let Some(s) = self.stops.get_mut(x) {
            *s = false;
        }
    }

    /// Clear all stops (TBC 3).
    pub fn clear_all(&mut self) {
        self.stops.fill(false);
    }

    /// The next stop after `x`, or `limit` if there is none before it.
    pub fn next(&self, x: usize, limit: usize) -> usize {
        (x + 1..limit)
            .find(|&i| self.stops.get(i).copied().unwrap_or(false))
            .unwrap_or(limit)
            .max(x.min(limit))
    }

    /// The previous stop before `x`, or `limit` if there is none after it.
    pub fn prev(&self, x: usize, limit: usize) -> usize {
        (limit..x)
            .rev()
            .find(|&i| self.stops.get(i).copied().unwrap_or(false))
            .unwrap_or(limit)
            .min(x)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_stops() {
        let t = TabStops::new(30);
        assert_eq!(t.next(0, 29), 8);
        assert_eq!(t.next(8, 29), 16);
        assert_eq!(t.next(25, 29), 29);
        assert_eq!(t.prev(17, 0), 16);
        assert_eq!(t.prev(16, 0), 8);
        assert_eq!(t.prev(3, 0), 0);
    }

    #[test]
    fn set_and_clear() {
        let mut t = TabStops::new(30);
        t.set(3);
        assert_eq!(t.next(0, 29), 3);
        t.clear(3);
        t.clear(8);
        assert_eq!(t.next(0, 29), 16);
        t.clear_all();
        assert_eq!(t.next(0, 29), 29);
        t.reset();
        assert_eq!(t.next(0, 29), 8);
    }

    #[test]
    fn resize_keeps_custom_stops() {
        let mut t = TabStops::new(10);
        t.clear_all();
        t.set(3);
        t.resize(30);
        assert_eq!(t.next(0, 29), 3);
        assert_eq!(t.next(3, 29), 16, "new columns get default stops");
        t.resize(2);
        assert_eq!(t.next(0, 1), 1);
    }

    #[test]
    fn limits() {
        let t = TabStops::new(30);
        assert_eq!(t.next(29, 29), 29);
        assert_eq!(t.next(10, 12), 12);
        assert_eq!(t.prev(5, 4), 4);
        assert_eq!(t.prev(4, 4), 4);
    }
}
