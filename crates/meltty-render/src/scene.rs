//! The scene: everything one frame draws, as plain data.
//!
//! A [`Scene`] is a clear colour followed by a list of layers. Each layer is
//! optionally clipped to a rectangle (one layer per pane, clipped to the
//! pane) and is drawn in this fixed order:
//!
//! 1. background quads (cell backgrounds, selection),
//! 2. overlay quads (cursor, search highlights, dimming).
//!
//! Within each of those, items are drawn in the order they were added.
//! Window-level UI (tab bar, split dividers, progress bars, search box) is a
//! layer without a clip added last, see [`Scene::ui_layer`].
//!
//! Scenes are meant to be reused: [`Scene::clear`] keeps every allocation,
//! so building a frame of the same size again allocates nothing.

use std::ops::Range;

use bytemuck::{Pod, Zeroable};

use crate::{ClipRect, Color, Rect};

/// A rectangle with an optional corner radius and border.
///
/// The border is drawn inside the rectangle; with a transparent fill colour
/// only the border is visible (a hollow cursor, an outline). Rounded corners
/// and borders are anti-aliased; plain rectangles have hard edges, so for
/// crisp results their edges should lie on whole pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    /// Outer bounds in physical pixels.
    pub rect: Rect,
    /// Fill colour.
    pub color: Color,
    /// Corner radius in pixels; `0` for square corners.
    pub corner_radius: f32,
    /// Border width in pixels, drawn inside `rect`; `0` for no border.
    pub border_width: f32,
    /// Border colour.
    pub border_color: Color,
}

impl Quad {
    /// A filled rectangle with square corners and no border.
    pub const fn new(rect: Rect, color: Color) -> Quad {
        Quad {
            rect,
            color,
            corner_radius: 0.0,
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        }
    }

    /// The same quad with rounded corners.
    #[must_use]
    pub const fn with_corner_radius(self, radius: f32) -> Quad {
        Quad {
            corner_radius: radius,
            ..self
        }
    }

    /// The same quad with a border.
    #[must_use]
    pub const fn with_border(self, width: f32, color: Color) -> Quad {
        Quad {
            border_width: width,
            border_color: color,
            ..self
        }
    }

    /// Whether drawing the quad would change no pixel.
    fn is_invisible(&self) -> bool {
        let has_border = self.border_width > 0.0 && self.border_color.a > 0;
        self.rect.is_empty() || (self.color.a == 0 && !has_border)
    }

    fn instance(&self) -> RectInstance {
        // Negative or NaN radii and widths mean "none".
        let positive = |v: f32| if v > 0.0 { v } else { 0.0 };
        RectInstance {
            rect: self.rect.to_array(),
            color: self.color,
            border_color: self.border_color,
            corner_radius: positive(self.corner_radius),
            border_width: positive(self.border_width),
        }
    }
}

/// GPU layout of a quad (vertex buffer, one instance per quad).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct RectInstance {
    pub(crate) rect: [f32; 4],
    pub(crate) color: Color,
    pub(crate) border_color: Color,
    pub(crate) corner_radius: f32,
    pub(crate) border_width: f32,
}

/// Where a layer's items start in each of the scene's arrays.
#[derive(Clone, Copy, Debug)]
struct LayerStart {
    clip: Option<ClipRect>,
    backgrounds: u32,
    overlays: u32,
}

/// Index ranges of one layer's items in the scene's arrays.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LayerRanges {
    pub(crate) clip: Option<ClipRect>,
    pub(crate) backgrounds: Range<u32>,
    pub(crate) overlays: Range<u32>,
}

/// Everything one frame draws. See the [module docs](self) for the model.
#[derive(Clone, Debug, Default)]
pub struct Scene {
    clear_color: Color,
    layers: Vec<LayerStart>,
    backgrounds: Vec<RectInstance>,
    overlays: Vec<RectInstance>,
}

impl Scene {
    /// An empty scene that clears to transparent black.
    pub fn new() -> Scene {
        Scene::default()
    }

    /// Removes all layers and sets the clear colour, keeping allocations.
    pub fn clear(&mut self, clear_color: Color) {
        self.clear_color = clear_color;
        self.layers.clear();
        self.backgrounds.clear();
        self.overlays.clear();
    }

    /// The colour the target is cleared to before the first layer.
    ///
    /// Its alpha is the window's background opacity: on a surface that
    /// supports transparency, `a < 255` lets the desktop shine through.
    pub fn clear_color(&self) -> Color {
        self.clear_color
    }

    /// Sets the clear colour.
    pub fn set_clear_color(&mut self, color: Color) {
        self.clear_color = color;
    }

    /// Starts a new layer drawn above all previous ones, clipped to `clip`
    /// (`None`: the whole target).
    pub fn layer(&mut self, clip: Option<ClipRect>) -> Layer<'_> {
        self.layers.push(LayerStart {
            clip,
            backgrounds: len_u32(&self.backgrounds),
            overlays: len_u32(&self.overlays),
        });
        Layer { scene: self }
    }

    /// Starts an unclipped layer for window-level UI. Call it after the pane
    /// layers so the UI is drawn on top.
    pub fn ui_layer(&mut self) -> Layer<'_> {
        self.layer(None)
    }

    /// Number of layers.
    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// Number of quads (backgrounds and overlays) in all layers.
    pub fn quad_count(&self) -> usize {
        self.backgrounds.len() + self.overlays.len()
    }

    /// Whether the scene draws nothing but the clear colour.
    pub fn is_empty(&self) -> bool {
        self.quad_count() == 0
    }

    pub(crate) fn backgrounds(&self) -> &[RectInstance] {
        &self.backgrounds
    }

    pub(crate) fn overlays(&self) -> &[RectInstance] {
        &self.overlays
    }

    /// The index ranges of every layer, in draw order.
    pub(crate) fn layer_ranges(&self) -> impl Iterator<Item = LayerRanges> + '_ {
        let ends = LayerStart {
            clip: None,
            backgrounds: len_u32(&self.backgrounds),
            overlays: len_u32(&self.overlays),
        };
        self.layers.iter().enumerate().map(move |(i, start)| {
            let end = self.layers.get(i + 1).unwrap_or(&ends);
            LayerRanges {
                clip: start.clip,
                backgrounds: start.backgrounds..end.backgrounds,
                overlays: start.overlays..end.overlays,
            }
        })
    }
}

/// Instance counts are drawn as `u32` ranges; a scene with more than
/// `u32::MAX` items is not drawable anyway, so saturate.
fn len_u32<T>(v: &[T]) -> u32 {
    u32::try_from(v.len()).unwrap_or(u32::MAX)
}

/// Adds items to the most recently started layer of a [`Scene`].
///
/// Obtained from [`Scene::layer`]. Items of different kinds can be added in
/// any order; they are drawn in the fixed per-layer order described in the
/// [scene module docs](crate::scene).
#[derive(Debug)]
pub struct Layer<'a> {
    scene: &'a mut Scene,
}

impl Layer<'_> {
    /// Adds a filled background rectangle.
    pub fn background(&mut self, rect: Rect, color: Color) {
        self.background_quad(Quad::new(rect, color));
    }

    /// Adds a background quad.
    pub fn background_quad(&mut self, quad: Quad) {
        if !quad.is_invisible() {
            self.scene.backgrounds.push(quad.instance());
        }
    }

    /// Adds a filled overlay rectangle (drawn above the backgrounds).
    pub fn overlay(&mut self, rect: Rect, color: Color) {
        self.overlay_quad(Quad::new(rect, color));
    }

    /// Adds an overlay quad.
    pub fn overlay_quad(&mut self, quad: Quad) {
        if !quad.is_invisible() {
            self.scene.overlays.push(quad.instance());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: Rect = Rect::new(0.0, 0.0, 10.0, 10.0);

    #[test]
    fn layers_get_contiguous_ranges() {
        let mut scene = Scene::new();
        {
            let mut a = scene.layer(Some(ClipRect::new(0, 0, 50, 50)));
            a.background(R, Color::WHITE);
            a.overlay(R, Color::BLACK);
            a.background(R, Color::WHITE);
        }
        scene.layer(None);
        {
            let mut c = scene.ui_layer();
            c.background(R, Color::WHITE);
        }
        let ranges: Vec<_> = scene.layer_ranges().collect();
        assert_eq!(ranges.len(), 3);
        assert_eq!(ranges[0].clip, Some(ClipRect::new(0, 0, 50, 50)));
        assert_eq!(ranges[0].backgrounds, 0..2);
        assert_eq!(ranges[0].overlays, 0..1);
        assert_eq!(ranges[1].backgrounds, 2..2);
        assert_eq!(ranges[1].clip, None);
        assert_eq!(ranges[2].backgrounds, 2..3);
        assert_eq!(ranges[2].overlays, 1..1);
        assert_eq!(scene.quad_count(), 4);
    }

    #[test]
    fn clear_keeps_capacity_and_resets_state() {
        let mut scene = Scene::new();
        let mut layer = scene.layer(None);
        for _ in 0..100 {
            layer.background(R, Color::WHITE);
        }
        let cap = scene.backgrounds.capacity();
        scene.clear(Color::rgb(1, 2, 3));
        assert!(scene.is_empty());
        assert_eq!(scene.layer_count(), 0);
        assert_eq!(scene.clear_color(), Color::rgb(1, 2, 3));
        assert_eq!(scene.backgrounds.capacity(), cap);
    }

    #[test]
    fn invisible_items_are_dropped() {
        let mut scene = Scene::new();
        let mut layer = scene.layer(None);
        layer.background(Rect::new(0.0, 0.0, 0.0, 5.0), Color::WHITE);
        layer.background(R, Color::TRANSPARENT);
        layer.overlay_quad(Quad::new(R, Color::TRANSPARENT).with_border(0.0, Color::WHITE));
        assert!(scene.is_empty());
        // A transparent fill with a visible border is a hollow rectangle.
        scene
            .layer(None)
            .overlay_quad(Quad::new(R, Color::TRANSPARENT).with_border(1.0, Color::WHITE));
        assert_eq!(scene.quad_count(), 1);
    }

    #[test]
    fn quad_sanitizes_radius_and_border() {
        let q = Quad::new(R, Color::WHITE)
            .with_corner_radius(f32::NAN)
            .with_border(-2.0, Color::BLACK);
        let i = q.instance();
        assert_eq!(i.corner_radius, 0.0);
        assert_eq!(i.border_width, 0.0);
    }

    #[test]
    fn instance_layouts_match_shaders() {
        assert_eq!(size_of::<RectInstance>(), 32);
    }
}
