//! Window-level drawing on the unclipped UI layer: split dividers,
//! dimming of inactive panes, and the hooks for the tab bar, progress
//! bars and the search overlay.

use meltty_render::{Color, Layer, Quad, Rect};
use meltty_term::Rgb;

use super::cells::rgb;

/// Draw the lines between split panes.
pub fn paint_dividers(layer: &mut Layer<'_>, dividers: &[Rect], color: Rgb) {
    for &rect in dividers {
        layer.background(rect, rgb(color));
    }
}

/// Darken a pane without focus: `amount` 0 leaves it alone, 1 makes it
/// black.
pub fn paint_dim(layer: &mut Layer<'_>, tile: Rect, amount: f32) {
    if amount > 0.0 {
        let alpha = (amount.clamp(0.0, 1.0) * 255.0).round() as u8;
        layer.overlay(tile, Color::rgba(0, 0, 0, alpha));
    }
}

/// A thin outline just inside a pane's tile (broadcast input).
pub fn paint_outline(layer: &mut Layer<'_>, tile: Rect, color: Rgb, width: f32) {
    layer.overlay_quad(Quad::new(tile, Color::TRANSPARENT).with_border(width, rgb(color)));
}

/// The tab bar (drawn when the window has a tab bar area).
// TODO(app): stage 2 draws the tabs and their progress bars here.
pub fn paint_tab_bar(_layer: &mut Layer<'_>, _area: Rect) {}

/// A progress bar (OSC 9;4) along the bottom of a pane when the tab bar
/// is hidden.
// TODO(app): stage 2, once the terminal reports progress.
pub fn paint_progress(_layer: &mut Layer<'_>, _tile: Rect) {}

/// The search bar and match highlights of a pane.
// TODO(app): stage 2, once the terminal has search.
pub fn paint_search(_layer: &mut Layer<'_>, _tile: Rect) {}
