//! Where the command palette goes in a window: a box centred near the top
//! of the panes, about [`WIDTH_PT`] wide (less in a narrow window), with
//! the query field on top and up to [`MAX_ROWS`] rows under it. Pure
//! geometry in physical pixels, shared by the painter and the mouse.

use meltty_render::Rect;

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
        let px = |pt: f32| (pt * scale).round();
        let (win_w, win_h) = (size.0 as f32, size.1 as f32);
        let (cw, ch) = (cell.0.max(1) as f32, cell.1.max(1) as f32);
        let margin = px(MARGIN_PT);
        let pad = px(PAD_PT);
        let width = px(WIDTH_PT).min(win_w - 2.0 * margin).floor();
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
        let rows = wanted.min(MAX_ROWS).min(fit);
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
