//! Images placed by the kitty graphics protocol, iTerm2 inline images and
//! sixel. A hook for now: the terminal does not store images yet.

use meltty_render::{Layer, Renderer};

use super::snapshot::PaneSnapshot;

/// Draw a pane's image placements into its layer (images below the
/// background, below text and above text, by z-index).
// TODO(term): draw placements once the terminal stores them.
pub fn paint_images(
    _layer: &mut Layer<'_>,
    _renderer: &mut Renderer,
    _snapshot: &PaneSnapshot,
    _origin: (f32, f32),
) {
}
