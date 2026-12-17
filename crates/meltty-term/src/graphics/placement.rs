//! Placements: where an image is shown on the grid.
//!
//! A placement is anchored to an absolute grid line (so it scrolls with
//! the text into the scrollback) and a column, with a pixel offset inside
//! that first cell. Its size in cells is derived from the source
//! rectangle and the requested columns and rows whenever the cell size is
//! known, so a font size change rescales it like kitty does.

/// Size of a cell in pixels, both at least 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CellSize {
    pub w: u32,
    pub h: u32,
}

impl CellSize {
    /// The cell size, with a fallback for unknown (zero) dimensions.
    pub fn new(w: u16, h: u16) -> CellSize {
        CellSize {
            w: if w == 0 { 8 } else { u32::from(w) },
            h: if h == 0 { 16 } else { u32::from(h) },
        }
    }
}

/// The part of the image a placement shows, in image pixels. Floating
/// point because scrolling inside margins clips images at fractional
/// source rows (when they are scaled).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SrcRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// A placement relative to another one (`P`, `Q`, `H`, `V`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Parent {
    /// Key of the parent's image.
    pub image: u64,
    /// Serial of the parent placement.
    pub placement: u64,
    /// Offset from the parent's top-left cell, in cells.
    pub dx: i32,
    pub dy: i32,
}

/// One placement of an image.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Placement {
    /// Client placement id (`p`); 0 if none.
    pub id: u32,
    /// Unique, increasing with creation.
    pub serial: u64,
    /// Absolute grid line of the top row.
    pub line: i64,
    /// Column of the left edge.
    pub col: i64,
    /// Pixel offset inside the first cell (`X`, `Y`).
    pub x_off: u32,
    pub y_off: u32,
    pub src: SrcRect,
    /// Requested size in cells (`c`, `r`); 0 = automatic.
    pub cols: u32,
    pub rows: u32,
    /// Stacking order (`z`).
    pub z: i32,
    /// A virtual placement for Unicode placeholders (`U=1`): not drawn
    /// itself, the placeholder cells show it.
    pub is_virtual: bool,
    pub parent: Option<Parent>,
    /// Drawn size in cells (fractions allowed) inside the `cols` × `rows`
    /// box, from its top-left corner, instead of filling the box. For
    /// images that do not fill their cells (iTerm2's), so they keep their
    /// proportions in the box when the cell size changes.
    pub extent: Option<(f32, f32)>,
    /// Cells of the box the image is no longer drawn in (inline images
    /// where text was erased or written).
    pub holes: Option<Box<Holes>>,
}

/// Most cells [`Holes`] keeps track of: a box with more is removed
/// whole when text cuts into it.
const MAX_HOLE_CELLS: u64 = 1 << 20;

/// Cells cut out of a placement's box, one bit each, by row and column
/// from its top-left cell. Cells past its size are not cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Holes {
    cols: u32,
    rows: u32,
    /// `rows` rows of `cols.div_ceil(64)` words.
    bits: Vec<u64>,
}

impl Holes {
    /// No holes in a `cols × rows` box, or `None` if it is too big to
    /// keep track of.
    pub fn new(cols: u32, rows: u32) -> Option<Holes> {
        if u64::from(cols) * u64::from(rows) > MAX_HOLE_CELLS {
            return None;
        }
        let words = cols.div_ceil(64) as usize;
        Some(Holes {
            cols,
            rows,
            bits: vec![0; words * rows as usize],
        })
    }

    fn words(&self) -> usize {
        self.cols.div_ceil(64) as usize
    }

    /// Size in cells.
    pub fn size(&self) -> (u32, u32) {
        (self.cols, self.rows)
    }

    /// The bits of row `y` (all clear past the last row).
    pub fn row(&self, y: u32) -> Option<&[u64]> {
        let words = self.words();
        let start = y as usize * words;
        self.bits.get(start..start + words)
    }

    /// Whether cell `x` of row `y` is cut out.
    pub fn has(&self, x: u32, y: u32) -> bool {
        x < self.cols
            && self
                .row(y)
                .is_some_and(|row| row[x as usize / 64] & (1 << (x % 64)) != 0)
    }

    /// Cut out the cells `cols` of rows `rows` (clipped to the box).
    pub fn cut(&mut self, cols: std::ops::Range<u32>, rows: std::ops::Range<u32>) {
        let words = self.words();
        let (x0, x1) = (cols.start.min(self.cols), cols.end.min(self.cols));
        for y in rows.start..rows.end.min(self.rows) {
            let row = &mut self.bits[y as usize * words..(y as usize + 1) * words];
            for x in x0..x1 {
                row[x as usize / 64] |= 1 << (x % 64);
            }
        }
    }

    /// Whether every cell of the first `cols` columns is cut out.
    pub fn covers(&self, cols: u32) -> bool {
        let cols = cols.min(self.cols);
        let words = self.words();
        let (full, rest) = ((cols / 64) as usize, cols % 64);
        self.rows > 0
            && self.bits.chunks_exact(words.max(1)).all(|row| {
                row[..full].iter().all(|&w| w == u64::MAX)
                    && (rest == 0 || row[full] & ((1 << rest) - 1) == (1 << rest) - 1)
            })
    }

    /// Drop the first `n` rows (the placement lost them at the top).
    pub fn drop_rows(&mut self, n: u32) {
        let n = n.min(self.rows);
        self.bits.drain(..n as usize * self.words());
        self.rows -= n;
    }
}

/// A rectangle in pixels: left, top, right, bottom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PxRect {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Placement {
    fn offsets(&self, cell: CellSize) -> (u32, u32) {
        (self.x_off.min(cell.w - 1), self.y_off.min(cell.h - 1))
    }

    /// The size in cells, like kitty's `update_dest_rect`: automatic
    /// dimensions follow the source size (both automatic) or its aspect
    /// ratio (one given).
    pub fn size_in_cells(&self, cell: CellSize) -> (u32, u32) {
        if self.extent.is_some() {
            return (self.cols, self.rows);
        }
        let (x_off, y_off) = self.offsets(cell);
        let (cw, ch) = (f64::from(cell.w), f64::from(cell.h));
        let (sw, sh) = (f64::from(self.src.w), f64::from(self.src.h));
        let ratio = |a: f64, b: f64| if b > 0.0 { a / b } else { 0.0 };
        let mut cols = self.cols;
        let mut rows = self.rows;
        if cols == 0 {
            cols = if rows == 0 {
                ((sw.trunc() + f64::from(x_off)) / cw).ceil() as u32
            } else {
                let height = ch * f64::from(rows) + f64::from(y_off);
                (height * ratio(sw, sh) / cw).ceil() as u32
            };
        }
        if rows == 0 {
            rows = if self.cols == 0 {
                ((sh.trunc() + f64::from(y_off)) / ch).ceil() as u32
            } else {
                let width = cw * f64::from(cols) + f64::from(x_off);
                (width * ratio(sh, sw) / ch).ceil() as u32
            };
        }
        (cols, rows)
    }

    /// Rows covered, at least 1 (for hit tests).
    pub fn height_in_rows(&self, cell: CellSize) -> i64 {
        i64::from(self.size_in_cells(cell).1)
    }

    /// Where the placement is drawn when its top-left cell is at `row`,
    /// `col` (pixel rect relative to the grid's origin), like kitty's
    /// `grman_update_layers`: given columns and rows stretch the image,
    /// one of them keeps the aspect ratio, none draws it at its size.
    pub fn dest(&self, row: f64, col: f64, cell: CellSize) -> PxRect {
        let (x_off, y_off) = self.offsets(cell);
        let (cw, ch) = (f64::from(cell.w), f64::from(cell.h));
        let (sw, sh) = (f64::from(self.src.w), f64::from(self.src.h));
        let ratio = |a: f64, b: f64| if b > 0.0 { a / b } else { 0.0 };
        let top = row * ch + f64::from(y_off);
        let left = col * cw + f64::from(x_off);
        let (right, bottom);
        if let Some((w, h)) = self.extent {
            right = left + f64::from(w) * cw;
            bottom = top + f64::from(h) * ch;
        } else if self.rows != 0 {
            bottom = (row + f64::from(self.rows)) * ch;
            right = if self.cols != 0 {
                (col + f64::from(self.cols)) * cw
            } else {
                left + (bottom - top) * ratio(sw, sh)
            };
        } else {
            right = if self.cols != 0 {
                (col + f64::from(self.cols)) * cw
            } else {
                left + sw
            };
            bottom = top + (right - left) * ratio(sh, sw);
        }
        PxRect {
            left,
            top,
            right,
            bottom,
        }
    }

    /// Vertical scale from screen pixels to source pixels (kitty's
    /// `src_pixels_per_screen_pixel`).
    fn src_per_screen_px(&self, cell: CellSize) -> f32 {
        let (x_off, y_off) = self.offsets(cell);
        let dest_h = if let Some((_, h)) = self.extent {
            h * cell.h as f32
        } else if self.rows != 0 {
            (self.rows as f32) * cell.h as f32 - y_off as f32
        } else if self.cols != 0 && self.src.w > 0.0 {
            let dest_w = (self.cols as f32) * cell.w as f32 - x_off as f32;
            dest_w * self.src.h / self.src.w
        } else {
            return 1.0;
        };
        if dest_h > 0.0 {
            self.src.h / dest_h
        } else {
            1.0
        }
    }

    /// Clip to screen rows `top..=bottom` given the placement's top row
    /// `start` (screen relative, updated). Returns `false` if nothing is
    /// left. kitty's `clip_ref_to_rows`.
    pub fn clip_to_rows(&mut self, start: &mut i64, top: i64, bottom: i64, cell: CellSize) -> bool {
        let rows = i64::from(self.size_in_cells(cell).1);
        if *start + rows <= top || *start > bottom {
            return false;
        }
        let scale = self.src_per_screen_px(cell);
        let mut eff_rows = rows;
        if *start < top {
            let clipped = top - *start;
            let (_, y_off) = self.offsets(cell);
            let amount = scale * (cell.h as f32 * clipped as f32 - y_off as f32);
            if self.src.h <= amount {
                return false;
            }
            self.src.y += amount;
            self.src.h -= amount;
            eff_rows -= clipped;
            if self.rows != 0 {
                self.rows = self.rows.saturating_sub(clipped as u32);
            }
            if let Some((_, h)) = &mut self.extent {
                *h = (*h - clipped as f32).max(0.0);
            }
            self.y_off = 0;
            *start += clipped;
            if let Some(holes) = &mut self.holes {
                holes.drop_rows(clipped as u32);
            }
        }
        if *start + eff_rows - 1 > bottom {
            let clipped = *start + eff_rows - 1 - bottom;
            let (_, y_off) = self.offsets(cell);
            let visible = cell.h as f32 * (eff_rows - clipped) as f32 - y_off as f32;
            let new_h = scale * visible;
            if new_h <= 0.0 {
                return false;
            }
            if self.src.h > new_h {
                self.src.h = new_h;
            }
            if self.rows != 0 {
                self.rows = self.rows.saturating_sub(clipped as u32);
            }
            if let Some((_, h)) = &mut self.extent {
                *h = h.min((eff_rows - clipped) as f32);
            }
        }
        true
    }
}

/// How the screen scrolled, for moving placements (kitty's `ScrollData`,
/// in absolute lines).
#[derive(Debug, Clone, Copy)]
pub(crate) struct ScrollEvent {
    /// Lines moved: negative up (index, SU), positive down (reverse
    /// index, SD).
    pub amount: i64,
    /// The scroll region, screen rows (inclusive).
    pub top: i64,
    pub bottom: i64,
    /// The region is not the whole screen.
    pub has_margins: bool,
    /// Lines went into (or came from) the scrollback.
    pub history: bool,
    /// Absolute line of screen row 0 before and after the scroll.
    pub screen_top_before: i64,
    pub screen_top_after: i64,
    /// The screen has no scrollback (alternate screen): placements that
    /// leave the top are gone.
    pub no_scrollback: bool,
}

impl Placement {
    /// Move with a scroll. Returns `false` if the placement is gone.
    pub fn scroll(&mut self, ev: &ScrollEvent, cell: CellSize) -> bool {
        if self.is_virtual {
            return true;
        }
        let rows = self.height_in_rows(cell);
        let mut start = self.line - ev.screen_top_before;
        if start + rows <= 0 && ev.history {
            // Entirely in the scrollback: stays on its text.
            return true;
        }
        if !ev.has_margins {
            if ev.amount > 0 && start + rows <= 0 {
                // A reverse scroll leaves the scrollback alone.
                return true;
            }
            start += ev.amount;
            self.line = start + ev.screen_top_after;
            return !(ev.no_scrollback && start + rows <= 0);
        }
        let within = start >= ev.top && start + rows - 1 <= ev.bottom;
        if !within {
            self.line = start + ev.screen_top_after;
            return true;
        }
        start += ev.amount;
        let outside = |start: i64, rows: i64| start + rows <= ev.top || start > ev.bottom;
        if outside(start, rows) {
            return false;
        }
        if !self.clip_to_rows(&mut start, ev.top, ev.bottom, cell) {
            return false;
        }
        self.line = start + ev.screen_top_after;
        !outside(start, self.height_in_rows(cell))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: CellSize = CellSize { w: 10, h: 20 };

    fn placement(w: f32, h: f32, cols: u32, rows: u32) -> Placement {
        Placement {
            id: 0,
            serial: 0,
            line: 0,
            col: 0,
            x_off: 0,
            y_off: 0,
            src: SrcRect {
                x: 0.0,
                y: 0.0,
                w,
                h,
            },
            cols,
            rows,
            z: 0,
            is_virtual: false,
            parent: None,
            extent: None,
            holes: None,
        }
    }

    #[test]
    fn holes_are_cut_by_cell() {
        let mut h = Holes::new(70, 2).unwrap();
        h.cut(0..65, 0..1);
        assert!(h.has(64, 0) && !h.has(65, 0) && !h.has(0, 1));
        assert!(!h.covers(70));
        h.cut(65..100, 0..5);
        h.cut(0..65, 1..2);
        assert!(h.covers(70) && h.covers(65));
        h.drop_rows(1);
        assert_eq!(h.size(), (70, 1));
        assert!(h.has(69, 0));
        assert!(Holes::new(1 << 11, 1 << 11).is_none(), "too big");
    }

    #[test]
    fn automatic_size_rounds_up() {
        assert_eq!(placement(10.0, 20.0, 0, 0).size_in_cells(CELL), (1, 1));
        assert_eq!(placement(11.0, 21.0, 0, 0).size_in_cells(CELL), (2, 2));
        let mut p = placement(10.0, 20.0, 0, 0);
        p.x_off = 5;
        p.y_off = 5;
        assert_eq!(p.size_in_cells(CELL), (2, 2));
        // Offsets are clamped to the cell.
        p.x_off = 500;
        assert_eq!(p.size_in_cells(CELL), (2, 2));
    }

    #[test]
    fn one_given_dimension_keeps_the_aspect_ratio() {
        // 2 rows = 40px high → 40px wide.
        assert_eq!(placement(100.0, 100.0, 0, 2).size_in_cells(CELL), (4, 2));
        // 3 columns = 30px wide → 30px high.
        assert_eq!(placement(100.0, 100.0, 3, 0).size_in_cells(CELL), (3, 2));
        assert_eq!(placement(100.0, 100.0, 3, 7).size_in_cells(CELL), (3, 7));
    }

    #[test]
    fn dest_rects() {
        let r = placement(15.0, 25.0, 0, 0).dest(1.0, 2.0, CELL);
        assert_eq!((r.left, r.top, r.right, r.bottom), (20.0, 20.0, 35.0, 45.0));
        // Both given: stretched.
        let r = placement(15.0, 25.0, 3, 2).dest(0.0, 0.0, CELL);
        assert_eq!((r.right, r.bottom), (30.0, 40.0));
        // Rows given: width from the aspect ratio.
        let r = placement(20.0, 10.0, 0, 1).dest(0.0, 0.0, CELL);
        assert_eq!((r.right, r.bottom), (40.0, 20.0));
    }

    #[test]
    fn zero_sized_source_does_not_divide_by_zero() {
        let p = placement(0.0, 0.0, 0, 3);
        assert_eq!(p.size_in_cells(CELL), (0, 3));
        let r = p.dest(0.0, 0.0, CELL);
        assert!(r.right.is_finite() && r.bottom.is_finite());
        assert_eq!(placement(0.0, 0.0, 2, 0).size_in_cells(CELL), (2, 0));
    }

    #[test]
    fn huge_row_counts_saturate() {
        assert_eq!(
            placement(10.0, 10.0, 1, u32::MAX).size_in_cells(CELL).1,
            u32::MAX
        );
    }

    #[test]
    fn extent_draws_part_of_the_box() {
        let mut p = placement(40.0, 20.0, 3, 2);
        p.extent = Some((2.0, 1.0));
        assert_eq!(p.size_in_cells(CELL), (3, 2));
        let r = p.dest(1.0, 1.0, CELL);
        assert_eq!((r.left, r.top, r.right, r.bottom), (10.0, 20.0, 30.0, 40.0));
        // It scales with the cell size.
        let big = CellSize { w: 20, h: 40 };
        let r = p.dest(0.0, 0.0, big);
        assert_eq!((r.right, r.bottom), (40.0, 40.0));
    }

    #[test]
    fn clipping_an_extent_keeps_its_scale() {
        // 3 rows of box, the image drawn 2.5 rows high (40 px of source).
        let mut p = placement(10.0, 40.0, 1, 3);
        p.extent = Some((1.0, 2.5));
        let mut start = 0;
        assert!(p.clip_to_rows(&mut start, 1, 10, CELL));
        assert_eq!((p.src.y, p.src.h), (16.0, 24.0));
        assert_eq!(p.extent, Some((1.0, 1.5)));
        assert_eq!(p.size_in_cells(CELL), (1, 2));
        let mut start = 4;
        assert!(p.clip_to_rows(&mut start, 0, 4, CELL));
        assert_eq!(p.extent, Some((1.0, 1.0)));
        assert_eq!(p.src.h, 16.0);
        // Clipping all of the drawn part removes it.
        let mut p = placement(10.0, 40.0, 1, 3);
        p.extent = Some((1.0, 0.5));
        let mut start = 0;
        assert!(!p.clip_to_rows(&mut start, 1, 10, CELL));
    }

    #[test]
    fn clipping_at_the_top_moves_the_source() {
        // A 1x2 cell image (10x40 px) at row 0, region starting at row 1.
        let mut p = placement(10.0, 40.0, 0, 0);
        let mut start = 0;
        assert!(p.clip_to_rows(&mut start, 1, 10, CELL));
        assert_eq!(start, 1);
        assert_eq!((p.src.y, p.src.h), (20.0, 20.0));
        assert_eq!(p.size_in_cells(CELL), (1, 1));
    }

    #[test]
    fn clipping_at_the_bottom_shrinks_the_source() {
        let mut p = placement(10.0, 40.0, 0, 0);
        let mut start = 5;
        assert!(p.clip_to_rows(&mut start, 0, 5, CELL));
        assert_eq!((p.src.y, p.src.h), (0.0, 20.0));
        let mut gone = placement(10.0, 40.0, 0, 0);
        let mut start = 7;
        assert!(!gone.clip_to_rows(&mut start, 0, 5, CELL));
    }
}
