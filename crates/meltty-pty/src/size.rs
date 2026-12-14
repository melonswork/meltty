//! The size of a PTY in cells and pixels.

/// Size of a pseudo-terminal, as reported to the child with `TIOCSWINSZ`.
///
/// `pixel_width`/`pixel_height` end up in `ws_xpixel`/`ws_ypixel`. Image tools
/// (kitty `icat`, `chafa`, `timg`, presenterm, notcurses …) compute the cell
/// size as `pixel_width / cols`, so they should describe exactly the cell
/// grid, not the pane including padding: build the size with
/// [`PtySize::from_cells`] whenever the cell size is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PtySize {
    /// Number of columns (`ws_col`).
    pub cols: u16,
    /// Number of rows (`ws_row`).
    pub rows: u16,
    /// Width of the cell grid in pixels (`ws_xpixel`), 0 if unknown.
    pub pixel_width: u16,
    /// Height of the cell grid in pixels (`ws_ypixel`), 0 if unknown.
    pub pixel_height: u16,
}

impl PtySize {
    /// A size in cells with unknown pixel dimensions.
    pub const fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols,
            rows,
            pixel_width: 0,
            pixel_height: 0,
        }
    }

    /// A size in cells whose pixel dimensions are exactly `cols × cell_width`
    /// by `rows × cell_height` (saturating at `u16::MAX`).
    pub fn from_cells(cols: u16, rows: u16, cell_width: u32, cell_height: u32) -> Self {
        let px = |cells: u16, cell: u32| -> u16 {
            u16::try_from(u32::from(cells).saturating_mul(cell)).unwrap_or(u16::MAX)
        };
        Self {
            cols,
            rows,
            pixel_width: px(cols, cell_width),
            pixel_height: px(rows, cell_height),
        }
    }

    /// The cell size in pixels implied by this size, as image tools compute
    /// it (`pixel_width / cols`, `pixel_height / rows`). `None` if the pixel
    /// size is unknown or there are no cells.
    pub fn cell_size(&self) -> Option<(u16, u16)> {
        if self.cols == 0 || self.rows == 0 || self.pixel_width == 0 || self.pixel_height == 0 {
            return None;
        }
        Some((self.pixel_width / self.cols, self.pixel_height / self.rows))
    }
}

impl Default for PtySize {
    /// The classic 80×24 with unknown pixel size.
    fn default() -> Self {
        Self::new(80, 24)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_cells_multiplies_cell_size() {
        let size = PtySize::from_cells(80, 24, 9, 18);
        assert_eq!(size.pixel_width, 720);
        assert_eq!(size.pixel_height, 432);
        assert_eq!(size.cell_size(), Some((9, 18)));
    }

    #[test]
    fn from_cells_saturates() {
        let size = PtySize::from_cells(u16::MAX, 2, 100, u32::MAX);
        assert_eq!(size.pixel_width, u16::MAX);
        assert_eq!(size.pixel_height, u16::MAX);
    }

    #[test]
    fn cell_size_unknown_without_pixels() {
        assert_eq!(PtySize::new(80, 24).cell_size(), None);
        assert_eq!(PtySize::from_cells(0, 24, 9, 18).cell_size(), None);
    }

    #[test]
    fn default_is_80x24() {
        assert_eq!(PtySize::default(), PtySize::new(80, 24));
    }
}
