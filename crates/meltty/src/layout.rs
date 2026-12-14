//! Window geometry: where a tab's panes go in a window, in physical
//! pixels, and how mux rectangles become render rectangles and terminal
//! sizes.
//!
//! Everything here is pure, so the window and the headless snapshot mode
//! lay panes out the same way.

use meltty_config::Config;
use meltty_font::CellMetrics;
use meltty_mux::{LayoutParams, PaneLayout, Size};
use meltty_render::Rect;
use meltty_term::TermSize;

/// The mux layout parameters of a window `size` physical pixels big at
/// display `scale`: the window minus its padding, dividers of the
/// configured width, panes at least 2×1 cells, splits snapped to the cell
/// grid.
pub fn layout_params(
    config: &Config,
    metrics: &CellMetrics,
    size: (u32, u32),
    scale: f32,
) -> LayoutParams {
    let (width, height) = size;
    let pad_x = px(config.window.padding.x, scale);
    let pad_y = px(config.window.padding.y, scale);
    LayoutParams {
        area: meltty_mux::Rect::new(
            pad_x as i32,
            pad_y as i32,
            width.saturating_sub(2 * pad_x),
            height.saturating_sub(2 * pad_y),
        ),
        divider: px(config.panes.divider_width, scale),
        min_pane: Size::new(metrics.cell_width * 2, metrics.cell_height),
        cell: Some(Size::new(metrics.cell_width, metrics.cell_height)),
        padding: 0,
    }
}

/// The terminal size of a laid out pane (at least 2×1 cells).
pub fn term_size<P>(pane: &PaneLayout<P>, metrics: &CellMetrics) -> TermSize {
    TermSize {
        cols: pane.cols.max(2),
        rows: pane.rows.max(1),
        cell_width: u16::try_from(metrics.cell_width).unwrap_or(u16::MAX),
        cell_height: u16::try_from(metrics.cell_height).unwrap_or(u16::MAX),
    }
}

/// Logical pixels → physical pixels.
pub fn px(logical: f32, scale: f32) -> u32 {
    (logical.max(0.0) * scale).round() as u32
}

/// A mux rectangle for the renderer.
pub fn rect(r: meltty_mux::Rect) -> Rect {
    Rect::new(r.x as f32, r.y as f32, r.width as f32, r.height as f32)
}

/// A pane's tile, extended over the window padding where it touches the
/// edge of the pane area, so a pane background reaches the window edge.
pub fn tile(r: meltty_mux::Rect, area: meltty_mux::Rect, width: u32, height: u32) -> Rect {
    let left = if r.x <= area.x { 0 } else { r.x };
    let top = if r.y <= area.y { 0 } else { r.y };
    let right = if r.right() >= area.right() {
        width as i32
    } else {
        r.right()
    };
    let bottom = if r.bottom() >= area.bottom() {
        height as i32
    } else {
        r.bottom()
    };
    Rect::new(
        left as f32,
        top as f32,
        (right - left).max(0) as f32,
        (bottom - top).max(0) as f32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_reach_the_window_edges() {
        let area = meltty_mux::Rect::new(10, 8, 100, 50);
        let t = tile(area, area, 120, 66);
        assert_eq!((t.x, t.y, t.width, t.height), (0.0, 0.0, 120.0, 66.0));
        let left = meltty_mux::Rect::new(10, 8, 40, 50);
        let t = tile(left, area, 120, 66);
        assert_eq!((t.x, t.width), (0.0, 50.0));
    }

    #[test]
    fn logical_to_physical() {
        assert_eq!(px(6.0, 2.0), 12);
        assert_eq!(px(-1.0, 2.0), 0);
        assert_eq!(px(1.3, 1.5), 2);
    }
}
