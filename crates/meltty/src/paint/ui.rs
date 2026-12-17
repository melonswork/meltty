//! Window-level drawing on the unclipped UI layer: split dividers,
//! dimming of inactive panes, outlines, the grab handle in a pane's
//! corner, the ring in the corner of a watched pane and a pane being
//! dragged. The tab bar and progress bars are in `tab_bar.rs`; the
//! search bar is drawn over its pane (see [`overlay`](super::overlay)).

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

/// A pane being dragged somewhere else (`window/pane_drag.rs`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneDragPaint {
    /// The dragged pane's tile: dimmed while it is away.
    pub source: Rect,
    /// Where it lands, when that is in this window: a pane's half or the
    /// whole of it, a tab, "+".
    pub preview: Option<Rect>,
    /// The colour of the preview.
    pub color: Rgb,
}

/// How much of the dragged pane shows through while it is dragged.
const DRAGGED_DIM: u8 = 120;

/// How opaque the inside of the preview is; its outline is opaque.
const PREVIEW_FILL: f32 = 0.3;

/// Draw a pane being dragged: the pane dimmed, and a translucent box
/// outlined `line` pixels thick where it lands.
pub fn paint_pane_drag(layer: &mut Layer<'_>, drag: &PaneDragPaint, line: f32) {
    layer.overlay(drag.source, Color::rgba(0, 0, 0, DRAGGED_DIM));
    if let Some(rect) = drag.preview {
        let color = rgb(drag.color);
        let quad = Quad::new(rect.inflate(-line), color.with_opacity(PREVIEW_FILL))
            .with_border(line, color)
            .with_corner_radius(line * 2.0);
        layer.overlay_quad(quad);
    }
}

/// The grab handle in a pane's corner (`panes.handles = "corner"`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CornerHandlePaint {
    /// Where it is.
    pub rect: Rect,
    /// Its fill.
    pub background: Rgb,
    /// Its grip and outline.
    pub foreground: Rgb,
    /// The pointer is on it: fully opaque.
    pub hot: bool,
}

/// How opaque a handle is while the pointer is near it but not on it.
const HANDLE_NEAR: f32 = 0.8;

/// Draw a corner handle: a rounded square with a grip of two columns of
/// three dots, outlined `line` pixels thick so it shows on any
/// background.
pub fn paint_corner_handle(layer: &mut Layer<'_>, handle: &CornerHandlePaint, line: f32) {
    let rect = handle.rect;
    let opacity = if handle.hot { 1.0 } else { HANDLE_NEAR };
    let outline = handle.foreground.mix(handle.background, 0.5);
    let quad = Quad::new(rect, rgb(handle.background).with_opacity(opacity))
        .with_border(line, rgb(outline).with_opacity(opacity))
        .with_corner_radius((rect.width * 0.25).round());
    layer.overlay_quad(quad);
    let dot = (rect.width / 8.0).round().max(2.0);
    let x0 = (rect.x + (rect.width - 3.0 * dot) / 2.0).round();
    let y0 = (rect.y + (rect.height - 5.0 * dot) / 2.0).round();
    let ink = rgb(handle.foreground).with_opacity(opacity);
    for col in 0..2 {
        for row in 0..3 {
            let at = Rect::new(
                x0 + 2.0 * dot * col as f32,
                y0 + 2.0 * dot * row as f32,
                dot,
                dot,
            );
            layer.overlay_quad(Quad::new(at, ink).with_corner_radius(dot / 2.0));
        }
    }
}

/// The mark of a watched pane that has no title bar to show it
/// (`watch_activity`, `watch_silence`): a ring on a disc in the pane's
/// top-right corner, filled in once the pane printed, or fell silent,
/// out of sight.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WatchBadgePaint {
    /// The square it is centred in, a line high.
    pub rect: Rect,
    /// The disc behind the ring, so it shows over any text.
    pub background: Rgb,
    /// The ring.
    pub ring: Rgb,
    /// What was seen there and not looked at yet: the ring in this
    /// colour, filled.
    pub alert: Option<Rgb>,
}

/// How opaque the disc behind a watched pane's ring is.
const BADGE_DISC: f32 = 0.85;

/// Draw the mark of a watched pane.
pub fn paint_watch_badge(layer: &mut Layer<'_>, badge: &WatchBadgePaint) {
    let rect = badge.rect;
    let side = (rect.width.min(rect.height) * 0.75).round().max(6.0);
    let centred = |size: f32| {
        Rect::new(
            (rect.x + (rect.width - size) / 2.0).round(),
            (rect.y + (rect.height - size) / 2.0).round(),
            size,
            size,
        )
    };
    let disc = Quad::new(
        centred(side),
        rgb(badge.background).with_opacity(BADGE_DISC),
    );
    layer.overlay_quad(disc.with_corner_radius(side / 2.0));
    let ring = (side * 0.6).round().max(4.0);
    let width = (ring / 5.0).round().max(1.0);
    let color = rgb(badge.alert.unwrap_or(badge.ring));
    let fill = if badge.alert.is_some() {
        color
    } else {
        Color::TRANSPARENT
    };
    let quad = Quad::new(centred(ring), fill)
        .with_corner_radius(ring / 2.0)
        .with_border(width, color);
    layer.overlay_quad(quad);
}
