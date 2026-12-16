//! Where the jump-to-session picker goes in a window: the command
//! palette's box, a little wider, with rows of two lines (the program,
//! then the directory and the tab), and under it a box with the last
//! lines of the chosen pane's screen when there is room. Pure geometry in
//! physical pixels, shared by the painter and the mouse.

use meltty_render::Rect;

use super::PREVIEW_LINES;
use crate::command_palette::layout::PaletteLayout;

/// Width of the box in points, in windows wide enough.
pub const WIDTH_PT: f32 = 680.0;

/// Most rows shown at once; more scroll.
pub const MAX_ROWS: usize = 7;

/// As the command palette's: space around the box, between the top of
/// the panes and the box, left and right of the text, above and below
/// the query, above and below the rows; the corner radius.
const MARGIN_PT: f32 = 12.0;
const GAP_PT: f32 = 10.0;
const PAD_PT: f32 = 12.0;
const FIELD_PAD_PT: f32 = 10.0;
const LIST_PAD_PT: f32 = 5.0;
const RADIUS_PT: f32 = 8.0;
/// Space above and below a row's two lines, and between them, points.
const ROW_PAD_PT: f32 = 6.0;
const LINE_GAP_PT: f32 = 2.0;
/// Space between the box and the preview, and inside the preview.
const PREVIEW_GAP_PT: f32 = 8.0;
const PREVIEW_PAD_PT: f32 = 8.0;

/// Fewest text columns a box is drawn with.
const MIN_COLS: usize = 8;

/// The picker's geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SessionLayout {
    /// The box with the query and the rows: the command palette's
    /// geometry, with rows two lines high.
    pub palette: PaletteLayout,
    /// The top of a row's second line, from the top of the row.
    pub second_line: f32,
    /// The top of a row's first line, from the top of the row.
    pub first_line: f32,
    /// The preview's box, under the rows.
    pub preview: Option<Rect>,
}

impl SessionLayout {
    /// The picker in a window `size` big whose panes start `top` pixels
    /// down, with cells `cell` big, at `scale`, for `wanted` rows (the
    /// matches, or one row saying there are none). `None` when the window
    /// is too small for the box with a row. The preview comes only when
    /// a row fits with it.
    pub fn new(
        size: (u32, u32),
        top: f32,
        cell: (u32, u32),
        scale: f32,
        wanted: usize,
    ) -> Option<SessionLayout> {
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
        let first_line = px(ROW_PAD_PT);
        let second_line = first_line + ch + px(LINE_GAP_PT);
        let row_height = second_line + ch + px(ROW_PAD_PT);
        let list_pad = px(LIST_PAD_PT);
        let y = (top + px(GAP_PT)).round();
        if y + field_height > win_h {
            return None;
        }
        let room = win_h - margin - y - field_height - 2.0 * list_pad;
        let preview_height = PREVIEW_LINES as f32 * ch + 2.0 * px(PREVIEW_PAD_PT);
        let with_preview = room - preview_height - px(PREVIEW_GAP_PT);
        let wanted = wanted.min(MAX_ROWS);
        let (rows, preview) = if with_preview >= row_height {
            let fit = (with_preview / row_height).floor() as usize;
            (wanted.min(fit), true)
        } else {
            let fit = (room / row_height).floor().max(0.0) as usize;
            (wanted.min(fit), false)
        };
        if rows == 0 {
            return None;
        }
        let list_height = rows as f32 * row_height + 2.0 * list_pad;
        let x = ((win_w - width) / 2.0).round();
        let panel = Rect::new(x, y, width, field_height + list_height);
        let palette = PaletteLayout {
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
        };
        let preview = preview.then(|| {
            Rect::new(
                x,
                panel.bottom() + px(PREVIEW_GAP_PT),
                width,
                preview_height,
            )
        });
        Some(SessionLayout {
            palette,
            second_line,
            first_line,
            preview,
        })
    }

    /// Where the preview's text starts: its first line's top left.
    pub fn preview_text(&self) -> Option<(f32, f32)> {
        let preview = self.preview?;
        let pad = self.palette.px(PREVIEW_PAD_PT);
        Some((self.palette.text_x, preview.y + pad))
    }

    /// Whether `(x, y)` is on the box or the preview.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        let in_preview = self
            .preview
            .is_some_and(|r| x >= r.x && x < r.right() && y >= r.y && y < r.bottom());
        self.palette.contains(x, y) || in_preview
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: (u32, u32) = (16, 32);

    #[test]
    fn rows_are_two_lines_high_and_the_preview_goes_under_them() {
        let l = SessionLayout::new((2000, 1600), 0.0, CELL, 2.0, 4).unwrap();
        let p = l.palette;
        assert_eq!(p.panel.width, 1360.0);
        assert_eq!(p.rows, 4);
        // Two lines, a gap and the padding.
        assert_eq!(p.row_height, 2.0 * 32.0 + 4.0 + 24.0);
        assert_eq!(l.first_line, 12.0);
        assert_eq!(l.second_line, 12.0 + 32.0 + 4.0);
        let preview = l.preview.unwrap();
        assert_eq!(preview.y, p.panel.bottom() + 16.0);
        assert_eq!(preview.height, PREVIEW_LINES as f32 * 32.0 + 32.0);
        assert!(preview.bottom() <= 1600.0 - 24.0);
        assert_eq!(l.preview_text(), Some((p.text_x, preview.y + 16.0)));
        assert!(l.contains(p.text_x, preview.y + 1.0));
        assert!(!l.contains(p.text_x, preview.bottom() + 1.0));
        // Rows are capped.
        let l = SessionLayout::new((2000, 3000), 0.0, CELL, 2.0, 50).unwrap();
        assert_eq!(l.palette.rows, MAX_ROWS);
    }

    #[test]
    fn short_windows_drop_the_preview_then_rows() {
        // Room for the query and two rows, not for the preview.
        let l = SessionLayout::new((2000, 400), 0.0, CELL, 2.0, 4).unwrap();
        assert_eq!(l.preview, None);
        assert_eq!(l.palette.rows, 2);
        assert_eq!(SessionLayout::new((2000, 120), 0.0, CELL, 2.0, 4), None);
        // Too narrow.
        assert_eq!(SessionLayout::new((150, 1600), 0.0, CELL, 2.0, 4), None);
        // Narrow windows get a narrower box.
        let l = SessionLayout::new((800, 1600), 0.0, CELL, 2.0, 4).unwrap();
        assert_eq!(l.palette.panel.width, 800.0 - 48.0);
    }
}
