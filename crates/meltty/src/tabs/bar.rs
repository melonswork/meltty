//! Tab bar geometry: how tall the bar is, where each tab goes, and which
//! tab is under the pointer. Physical pixels.
//!
//! Tabs share the bar's width equally. When they would get narrower than
//! [`MIN_TAB_CELLS`] cells, only as many as fit are shown, each still
//! filling its share, scrolled so the active tab is among them.

use meltty_mux::{Point, Rect};

/// Narrowest tab, in cells.
pub const MIN_TAB_CELLS: u32 = 10;

/// Pixels the pointer must move with the button held before a press on
/// a tab becomes a drag that reorders tabs.
pub const DRAG_THRESHOLD: i32 = 6;

/// Height of the tab bar for cells `cell_height` pixels high: one line
/// of text with half a line of space around it.
pub fn height(cell_height: u32) -> u32 {
    (cell_height * 3).div_ceil(2).max(cell_height + 4)
}

/// Thickness of progress bars (in tabs and along panes) for cells
/// `cell_height` pixels high.
pub fn progress_thickness(cell_height: u32) -> u32 {
    cell_height.div_ceil(10).max(2)
}

/// Where the tabs of a bar are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarLayout {
    /// The whole bar.
    pub rect: Rect,
    /// Index of the first tab shown.
    pub first: usize,
    /// Rectangles of the tabs shown, from tab `first` on.
    pub tabs: Vec<Rect>,
    /// How many tabs there are, shown or not.
    pub count: usize,
}

impl BarLayout {
    /// The layout of `count` tabs, `active` among them, in `rect` with
    /// cells `cell_width` pixels wide.
    pub fn new(rect: Rect, count: usize, active: usize, cell_width: u32) -> BarLayout {
        let min_width = (MIN_TAB_CELLS * cell_width.max(1)).max(1);
        let fit = usize::try_from(rect.width / min_width)
            .unwrap_or(usize::MAX)
            .max(1);
        let shown = count.min(fit);
        let first = if shown < count {
            // Keep the active tab in the middle of those shown.
            active.saturating_sub((shown - 1) / 2).min(count - shown)
        } else {
            0
        };
        let width = u64::from(rect.width);
        let tabs = (0..shown)
            .map(|i| {
                // Integer edges so the tabs exactly fill the bar.
                let edge = |i: usize| (width * i as u64 / shown as u64) as i32;
                let (left, right) = (edge(i), edge(i + 1));
                Rect::new(
                    rect.x + left,
                    rect.y,
                    (right - left).max(0) as u32,
                    rect.height,
                )
            })
            .collect();
        BarLayout {
            rect,
            first,
            tabs,
            count,
        }
    }

    /// How many tabs before the first shown one are left out.
    pub fn hidden_before(&self) -> usize {
        self.first
    }

    /// How many tabs after the last shown one are left out.
    pub fn hidden_after(&self) -> usize {
        self.count - self.first - self.tabs.len()
    }

    /// The rectangle of tab `index`, if it is shown.
    pub fn tab(&self, index: usize) -> Option<Rect> {
        index
            .checked_sub(self.first)
            .and_then(|i| self.tabs.get(i))
            .copied()
    }

    /// The tabs shown, with their indices.
    pub fn shown(&self) -> impl Iterator<Item = (usize, Rect)> + '_ {
        self.tabs
            .iter()
            .enumerate()
            .map(|(i, &rect)| (self.first + i, rect))
    }

    /// The tab under `point`.
    pub fn tab_at(&self, point: Point) -> Option<usize> {
        if !self.rect.contains(point) {
            return None;
        }
        self.shown()
            .find(|(_, rect)| rect.contains(point))
            .map(|(index, _)| index)
    }

    /// The tab whose place a dragged tab takes at `x`: the one under it,
    /// or the first or last shown one beyond the ends of the bar.
    pub fn slot_at(&self, x: i32) -> Option<usize> {
        let last = self.tabs.len().checked_sub(1)?;
        let i = self
            .tabs
            .iter()
            .position(|rect| x < rect.right())
            .unwrap_or(last);
        Some(self.first + i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bar 1000 px wide at y = 50 with 10 px cells.
    fn bar(count: usize, active: usize) -> BarLayout {
        BarLayout::new(Rect::new(0, 50, 1000, 30), count, active, 10)
    }

    #[test]
    fn height_follows_the_font() {
        assert_eq!(height(20), 30);
        assert_eq!(height(33), 50);
        assert_eq!(height(4), 8, "at least two pixels around the text");
        assert_eq!(progress_thickness(32), 4);
        assert_eq!(progress_thickness(10), 2);
    }

    #[test]
    fn tabs_left_out_are_counted() {
        let layout = bar(3, 0);
        assert_eq!((layout.hidden_before(), layout.hidden_after()), (0, 0));
        // 1000 px / 100 px minimum: 10 fit.
        let layout = bar(25, 12);
        assert_eq!(
            layout.hidden_before() + layout.tabs.len() + layout.hidden_after(),
            25
        );
        assert!(layout.hidden_before() > 0 && layout.hidden_after() > 0);
        let layout = bar(25, 0);
        assert_eq!((layout.hidden_before(), layout.hidden_after()), (0, 15));
        let layout = bar(25, 24);
        assert_eq!((layout.hidden_before(), layout.hidden_after()), (15, 0));
    }

    #[test]
    fn tabs_share_the_width_exactly() {
        let layout = bar(3, 0);
        assert_eq!(layout.first, 0);
        let widths: Vec<u32> = layout.tabs.iter().map(|r| r.width).collect();
        assert_eq!(widths, [333, 333, 334]);
        assert_eq!(layout.tabs[0].x, 0);
        assert_eq!(layout.tabs[2].right(), 1000);
        for pair in layout.tabs.windows(2) {
            assert_eq!(pair[0].right(), pair[1].x, "no gaps");
        }
        assert!(layout.tabs.iter().all(|r| r.y == 50 && r.height == 30));
    }

    #[test]
    fn hit_testing() {
        let layout = bar(3, 1);
        assert_eq!(layout.tab_at(Point::new(10, 60)), Some(0));
        assert_eq!(layout.tab_at(Point::new(333, 60)), Some(1));
        assert_eq!(layout.tab_at(Point::new(999, 79)), Some(2));
        assert_eq!(layout.tab_at(Point::new(500, 49)), None, "above");
        assert_eq!(layout.tab_at(Point::new(500, 80)), None, "below");
        assert_eq!(layout.tab_at(Point::new(-1, 60)), None);
    }

    #[test]
    fn dragging_takes_the_slot_under_the_pointer() {
        let layout = bar(4, 0);
        assert_eq!(layout.slot_at(-50), Some(0));
        assert_eq!(layout.slot_at(260), Some(1));
        assert_eq!(layout.slot_at(749), Some(2));
        assert_eq!(layout.slot_at(5000), Some(3));
    }

    #[test]
    fn too_many_tabs_scroll_to_the_active_one() {
        // 100 px minimum: 10 fit.
        let layout = bar(25, 0);
        assert_eq!((layout.first, layout.tabs.len()), (0, 10));
        assert_eq!(layout.tabs[0].width, 100);
        let layout = bar(25, 12);
        assert_eq!(layout.first, 8);
        assert!(layout.tab(12).is_some());
        assert_eq!(layout.tab(7), None);
        assert_eq!(layout.tab_at(Point::new(5, 60)), Some(8));
        let layout = bar(25, 24);
        assert_eq!(layout.first, 15, "the last tabs");
        assert_eq!(layout.slot_at(5000), Some(24));
    }

    #[test]
    fn a_bar_narrower_than_one_tab_still_shows_the_active_one() {
        let layout = BarLayout::new(Rect::new(0, 0, 40, 20), 3, 2, 10);
        assert_eq!(layout.tabs.len(), 1);
        assert_eq!(layout.tab(2), Some(Rect::new(0, 0, 40, 20)));
        let empty = BarLayout::new(Rect::new(0, 0, 0, 20), 1, 0, 10);
        assert_eq!(empty.tab(0).map(|r| r.width), Some(0));
    }
}
