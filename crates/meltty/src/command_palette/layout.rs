//! Where the command palette goes in a window: a box centred near the top
//! of the panes, about [`WIDTH_PT`] wide (less in a narrow window), with
//! the query field on top and up to [`MAX_ROWS`] rows under it. Pure
//! geometry in physical pixels, shared by the painter and the mouse.
//! Other lists in such a box (find in all panes) pick their own width
//! and rows, and may have toggle chips at the right of the field.

use meltty_render::Rect;
use unicode_width::UnicodeWidthStr;

/// Width of the box in points, in windows wide enough.
pub const WIDTH_PT: f32 = 600.0;

/// Most rows shown at once; more scroll.
pub const MAX_ROWS: usize = 12;

/// Space kept free around the box at the sides and the bottom, points.
const MARGIN_PT: f32 = 12.0;
/// Space between the top of the panes and the box, points.
const GAP_PT: f32 = 10.0;
/// Space left and right of the text inside the box, points.
const PAD_PT: f32 = 12.0;
/// Space above and below the query, points.
const FIELD_PAD_PT: f32 = 10.0;
/// Space above and below a row's text, points.
const ROW_PAD_PT: f32 = 5.0;
/// Space above and below the rows, points.
const LIST_PAD_PT: f32 = 5.0;
/// Corner radius of the box, points.
const RADIUS_PT: f32 = 8.0;

/// Fewest text columns a box is drawn with.
const MIN_COLS: usize = 8;

/// Space left and right of a chip's label, points.
const CHIP_PAD_PT: f32 = 5.0;
/// Space between chips, points.
const CHIP_GAP_PT: f32 = 4.0;

/// The palette's geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaletteLayout {
    /// The box.
    pub panel: Rect,
    /// The query field, the top of the box.
    pub field: Rect,
    /// Where the rows are (without the padding above and below them).
    pub list: Rect,
    /// Height of a row.
    pub row_height: f32,
    /// Rows shown.
    pub rows: usize,
    /// Where text starts, from the left edge of the window.
    pub text_x: f32,
    /// Text columns that fit between the paddings.
    pub cols: usize,
    /// Cell size of the window's font.
    pub cell: (f32, f32),
    /// Corner radius of the box.
    pub radius: f32,
    /// Display scale (pixels per point).
    pub scale: f32,
}

impl PaletteLayout {
    /// The palette in a window `size` big whose panes start `top` pixels
    /// down, with cells `cell` big, at `scale`, for `wanted` rows (the
    /// matches, or one row saying there are none). `None` when the window
    /// is too small for the box with a row: a palette that shows no row
    /// cannot be used.
    pub fn new(
        size: (u32, u32),
        top: f32,
        cell: (u32, u32),
        scale: f32,
        wanted: usize,
    ) -> Option<PaletteLayout> {
        PaletteLayout::sized(size, top, cell, scale, wanted, (WIDTH_PT, MAX_ROWS))
    }

    /// As [`new`](Self::new), for a box `box_size.0` points wide in wide
    /// windows, showing up to `box_size.1` rows.
    pub fn sized(
        size: (u32, u32),
        top: f32,
        cell: (u32, u32),
        scale: f32,
        wanted: usize,
        (width_pt, max_rows): (f32, usize),
    ) -> Option<PaletteLayout> {
        let px = |pt: f32| (pt * scale).round();
        let (win_w, win_h) = (size.0 as f32, size.1 as f32);
        let (cw, ch) = (cell.0.max(1) as f32, cell.1.max(1) as f32);
        let margin = px(MARGIN_PT);
        let pad = px(PAD_PT);
        let width = px(width_pt).min(win_w - 2.0 * margin).floor();
        let cols = ((width - 2.0 * pad) / cw).floor().max(0.0) as usize;
        if cols < MIN_COLS {
            return None;
        }
        let field_height = ch + 2.0 * px(FIELD_PAD_PT);
        let row_height = ch + 2.0 * px(ROW_PAD_PT);
        let list_pad = px(LIST_PAD_PT);
        let y = (top + px(GAP_PT)).round();
        if y + field_height > win_h {
            return None;
        }
        let room = win_h - margin - y - field_height - 2.0 * list_pad;
        let fit = (room / row_height).floor().max(0.0) as usize;
        let rows = wanted.min(max_rows).min(fit);
        if rows == 0 {
            return None;
        }
        let list_height = rows as f32 * row_height + 2.0 * list_pad;
        let x = ((win_w - width) / 2.0).round();
        let panel = Rect::new(x, y, width, field_height + list_height);
        Some(PaletteLayout {
            panel,
            field: Rect::new(x, y, width, field_height),
            list: Rect::new(
                x,
                y + field_height + list_pad,
                width,
                rows as f32 * row_height,
            ),
            row_height,
            rows,
            text_x: x + pad,
            cols,
            cell: (cw, ch),
            radius: px(RADIUS_PT),
            scale,
        })
    }

    /// The same box at the bottom of a window `height` pixels high, its
    /// margin from the bottom edge.
    pub fn at_bottom(mut self, height: f32) -> PaletteLayout {
        let margin = (MARGIN_PT * self.scale).round();
        let dy = (height - margin - self.panel.bottom()).max(0.0).round();
        self.panel.y += dy;
        self.field.y += dy;
        self.list.y += dy;
        self
    }

    /// Row `i` (counting the rows shown).
    pub fn row(&self, i: usize) -> Rect {
        Rect::new(
            self.list.x,
            self.list.y + i as f32 * self.row_height,
            self.list.width,
            self.row_height,
        )
    }

    /// The shown row at `(x, y)`, if any.
    pub fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        if !inside(&self.list, x, y) {
            return None;
        }
        let i = ((y - self.list.y) / self.row_height).floor() as usize;
        (i < self.rows).then_some(i)
    }

    /// Whether `(x, y)` is on the box.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        inside(&self.panel, x, y)
    }

    /// Points to pixels at the layout's scale, rounded.
    pub fn px(&self, pt: f32) -> f32 {
        (pt * self.scale).round()
    }

    /// Where chips labelled `labels` go, in order, at the right end of
    /// the query field. None fit in a field too narrow for them and a
    /// little query.
    pub fn chips(&self, labels: &[&str]) -> Vec<Rect> {
        let (cw, ch) = self.cell;
        let pad = self.px(CHIP_PAD_PT);
        let gap = self.px(CHIP_GAP_PT);
        let widths: Vec<f32> = labels
            .iter()
            .map(|label| label.width() as f32 * cw + 2.0 * pad)
            .collect();
        let total: f32 = widths.iter().map(|w| w + gap).sum();
        let right = self.text_x + self.cols as f32 * cw;
        if total + (MIN_COLS as f32) * cw > self.cols as f32 * cw {
            return Vec::new();
        }
        let height = ch + self.px(4.0);
        let y = (self.field.y + (self.field.height - height) / 2.0).round();
        let mut x = right - total + gap;
        widths
            .into_iter()
            .map(|width| {
                let chip = Rect::new(x, y, width, height);
                x += width + gap;
                chip
            })
            .collect()
    }

    /// The chip of [`chips`](Self::chips) at `(x, y)`, if any.
    pub fn chip_at(&self, labels: &[&str], x: f32, y: f32) -> Option<usize> {
        self.chips(labels).iter().position(|c| inside(c, x, y))
    }

    /// Columns of the field left for the query when chips labelled
    /// `labels` and `status` (text drawn left of them, or at the right
    /// end of the field without chips) are shown.
    pub fn query_cols(&self, labels: &[&str], status: &str) -> usize {
        let status = if status.is_empty() {
            0
        } else {
            status.width() + 1
        };
        if labels.is_empty() {
            return self
                .cols
                .saturating_sub(status)
                .max(MIN_COLS.min(self.cols));
        }
        let chips = self.chips(labels);
        let Some(first) = chips.first() else {
            return self.cols;
        };
        let (cw, _) = self.cell;
        let left = ((first.x - self.text_x) / cw).floor().max(0.0) as usize;
        left.saturating_sub(status + 1).max(MIN_COLS.min(left))
    }
}

/// Whether `(x, y)` is in `rect`.
fn inside(rect: &Rect, x: f32, y: f32) -> bool {
    (rect.x..rect.right()).contains(&x) && (rect.y..rect.bottom()).contains(&y)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: (u32, u32) = (16, 32);

    #[test]
    fn centred_near_the_top_and_600_points_wide() {
        let l = PaletteLayout::new((2400, 1600), 56.0, CELL, 2.0, 40).unwrap();
        assert_eq!(l.panel.width, 1200.0);
        assert_eq!(l.panel.x, 600.0);
        assert_eq!(l.panel.y, 56.0 + 20.0);
        assert_eq!(l.rows, MAX_ROWS);
        assert_eq!(l.cols, (1200 - 48) / 16);
        assert_eq!(l.list.height, MAX_ROWS as f32 * l.row_height);
        assert!(l.row_height > CELL.1 as f32);
        assert_eq!(l.row(1).y, l.list.y + l.row_height);
    }

    #[test]
    fn narrow_and_short_windows_get_a_smaller_box() {
        let l = PaletteLayout::new((600, 500), 0.0, CELL, 2.0, 40).unwrap();
        assert_eq!(l.panel.width, 600.0 - 48.0);
        assert!(l.rows < MAX_ROWS && l.rows > 0, "{}", l.rows);
        assert!(l.panel.bottom() <= 500.0 - 24.0);
        let l = PaletteLayout::new((600, 500), 0.0, CELL, 2.0, 3).unwrap();
        assert_eq!(l.rows, 3, "only the rows wanted");
        assert!(PaletteLayout::new((200, 500), 0.0, CELL, 2.0, 3).is_none());
        // The gap, the field, a row with the list's padding and the
        // margin, just: 20 + 72 + (10 + 52 + 10) + 24.
        let l = PaletteLayout::new((600, 188), 0.0, CELL, 2.0, 3).unwrap();
        assert_eq!(l.rows, 1);
        assert!(
            PaletteLayout::new((600, 187), 0.0, CELL, 2.0, 3).is_none(),
            "only the field fits"
        );
        assert!(PaletteLayout::new((600, 60), 0.0, CELL, 2.0, 3).is_none());
        assert!(PaletteLayout::new((600, 500), 0.0, CELL, 2.0, 0).is_none());
    }

    #[test]
    fn other_boxes_choose_their_width_and_rows() {
        let l = PaletteLayout::sized((2400, 1600), 0.0, CELL, 2.0, 40, (800.0, 16)).unwrap();
        assert_eq!(l.panel.width, 1600.0);
        assert_eq!(l.rows, 16);
        assert_eq!(l.panel.x, 400.0, "centred");
        let narrow = PaletteLayout::sized((1000, 1600), 0.0, CELL, 2.0, 40, (800.0, 16)).unwrap();
        assert_eq!(narrow.panel.width, 1000.0 - 48.0);
    }

    #[test]
    fn chips_sit_at_the_right_of_the_field() {
        let l = PaletteLayout::sized((2400, 1600), 0.0, CELL, 2.0, 5, (800.0, 16)).unwrap();
        let labels = ["This tab", "Aa", ".*"];
        let chips = l.chips(&labels);
        assert_eq!(chips.len(), 3);
        let right = l.text_x + l.cols as f32 * 16.0;
        assert_eq!(chips[2].right(), right);
        assert!(chips[0].right() < chips[1].x && chips[1].right() < chips[2].x);
        assert_eq!(
            chips[1].width,
            2.0 * 16.0 + 20.0,
            "two cells and the padding"
        );
        assert!(
            chips
                .iter()
                .all(|c| c.y >= l.field.y && c.bottom() <= l.field.bottom())
        );
        let middle = |r: &Rect| (r.x + r.width / 2.0, r.y + r.height / 2.0);
        let (x, y) = middle(&chips[1]);
        assert_eq!(l.chip_at(&labels, x, y), Some(1));
        assert_eq!(l.chip_at(&labels, x, l.list.y + 1.0), None);
        // The query keeps the rest, less the status.
        let all = l.query_cols(&labels, "");
        let less = l.query_cols(&labels, "12 matches");
        assert_eq!(all - less, 11);
        assert!(((chips[0].x - l.text_x) / 16.0) as usize > all);
        assert_eq!(l.query_cols(&[], ""), l.cols, "no chips: the whole field");
        assert_eq!(
            l.query_cols(&[], "status"),
            l.cols - 7,
            "less a status at its end"
        );
    }

    #[test]
    fn narrow_fields_have_no_chips() {
        let l = PaletteLayout::new((360, 500), 0.0, CELL, 2.0, 5).unwrap();
        assert!(l.chips(&["All tabs", "Aa", ".*"]).is_empty());
        assert_eq!(l.query_cols(&["All tabs", "Aa", ".*"], "1 match"), l.cols);
    }

    #[test]
    fn rows_under_the_pointer() {
        let l = PaletteLayout::new((2400, 1600), 0.0, CELL, 2.0, 5).unwrap();
        let x = l.panel.x + 10.0;
        assert_eq!(l.row_at(x, l.list.y + 1.0), Some(0));
        assert_eq!(l.row_at(x, l.list.y + 2.5 * l.row_height), Some(2));
        assert_eq!(l.row_at(x, l.field.y + 1.0), None, "the field");
        assert_eq!(l.row_at(x, l.list.bottom() + 1.0), None);
        assert_eq!(l.row_at(l.panel.x - 1.0, l.list.y + 1.0), None);
        assert!(l.contains(x, l.field.y + 1.0));
        assert!(!l.contains(x, l.panel.bottom() + 1.0));
    }
}
