//! The scene: everything one frame draws, as plain data.
//!
//! A [`Scene`] is a clear colour followed by a list of layers. Each layer is
//! optionally clipped to a rectangle (one layer per pane, clipped to the
//! pane) and is drawn in this fixed order:
//!
//! 1. background quads (cell backgrounds, selection),
//! 2. glyphs (text),
//! 3. overlay quads (cursor, search highlights, dimming).
//!
//! Within each of those, items are drawn in the order they were added.
//! Window-level UI (tab bar, split dividers, progress bars, search box) is a
//! layer without a clip added last, see [`Scene::ui_layer`].
//!
//! Scenes are meant to be reused: [`Scene::clear`] keeps every allocation,
//! so building a frame of the same size again allocates nothing.

use std::ops::Range;

use bytemuck::{Pod, Zeroable};

use crate::atlas::{AtlasGlyph, GlyphFormat};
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

/// GPU layout of a glyph (vertex buffer, one instance per glyph).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub(crate) struct GlyphInstance {
    /// Top-left corner on the target.
    pub(crate) pos: [i16; 2],
    /// Size on the target.
    pub(crate) size: [u16; 2],
    /// Source rectangle in the atlas: x, y, width, height.
    pub(crate) uv: [u16; 4],
    pub(crate) color: Color,
    /// Bit 0: colour glyph.
    pub(crate) flags: u32,
}

/// `GlyphInstance::flags` bit of colour glyphs.
const GLYPH_FLAG_COLOR: u32 = 1;

/// Where a layer's items start in each of the scene's arrays.
#[derive(Clone, Copy, Debug)]
struct LayerStart {
    clip: Option<ClipRect>,
    backgrounds: u32,
    glyphs: u32,
    overlays: u32,
}

/// Index ranges of one layer's items in the scene's arrays.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LayerRanges {
    pub(crate) clip: Option<ClipRect>,
    pub(crate) backgrounds: Range<u32>,
    pub(crate) glyphs: Range<u32>,
    pub(crate) overlays: Range<u32>,
}

/// Which atlas generation the scene's glyphs come from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum GlyphGeneration {
    /// No glyphs yet.
    #[default]
    None,
    /// All glyphs come from this generation.
    One(u32),
    /// Glyphs from different generations: some are stale for sure.
    Mixed,
}

/// Everything one frame draws. See the [module docs](self) for the model.
#[derive(Clone, Debug, Default)]
pub struct Scene {
    clear_color: Color,
    layers: Vec<LayerStart>,
    backgrounds: Vec<RectInstance>,
    glyphs: Vec<GlyphInstance>,
    overlays: Vec<RectInstance>,
    glyph_generation: GlyphGeneration,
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
        self.glyphs.clear();
        self.overlays.clear();
        self.glyph_generation = GlyphGeneration::None;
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
            glyphs: len_u32(&self.glyphs),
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

    /// Number of glyphs in all layers.
    pub fn glyph_count(&self) -> usize {
        self.glyphs.len()
    }

    /// Whether the scene draws nothing but the clear colour.
    pub fn is_empty(&self) -> bool {
        self.quad_count() == 0 && self.glyphs.is_empty()
    }

    pub(crate) fn backgrounds(&self) -> &[RectInstance] {
        &self.backgrounds
    }

    pub(crate) fn glyphs(&self) -> &[GlyphInstance] {
        &self.glyphs
    }

    /// Whether every glyph comes from atlas generation `current` (trivially
    /// true without glyphs).
    pub(crate) fn glyphs_valid_for(&self, current: u32) -> bool {
        match self.glyph_generation {
            GlyphGeneration::None => true,
            GlyphGeneration::One(g) => g == current,
            GlyphGeneration::Mixed => false,
        }
    }

    pub(crate) fn overlays(&self) -> &[RectInstance] {
        &self.overlays
    }

    /// The index ranges of every layer, in draw order.
    pub(crate) fn layer_ranges(&self) -> impl Iterator<Item = LayerRanges> + '_ {
        let ends = LayerStart {
            clip: None,
            backgrounds: len_u32(&self.backgrounds),
            glyphs: len_u32(&self.glyphs),
            overlays: len_u32(&self.overlays),
        };
        self.layers.iter().enumerate().map(move |(i, start)| {
            let end = self.layers.get(i + 1).unwrap_or(&ends);
            LayerRanges {
                clip: start.clip,
                backgrounds: start.backgrounds..end.backgrounds,
                glyphs: start.glyphs..end.glyphs,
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

/// Rounds to the nearest whole pixel, saturating (NaN becomes 0).
fn round_px(v: f32) -> i32 {
    v.round() as i32
}

/// A pixel coordinate as the `i16` the glyph instances store. Anything
/// outside that range is off any target anyway.
fn clamp_i16(v: i32) -> i16 {
    v.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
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

    /// Adds a glyph at its bitmap size, with its origin (pen position on
    /// the baseline) at `(x, y)`. The origin is rounded to whole pixels, so
    /// glyphs are always pixel-aligned and crisp.
    ///
    /// Masks are tinted with `color`; colour glyphs ignore its RGB and use
    /// its alpha as opacity.
    pub fn glyph(&mut self, x: f32, y: f32, glyph: AtlasGlyph, color: Color) {
        let left = round_px(x).saturating_add(glyph.left());
        let top = round_px(y).saturating_sub(glyph.top());
        let size = [glyph.slot.width, glyph.slot.height];
        self.push_glyph(left, top, size, glyph, color);
    }

    /// Adds a glyph stretched to fill `rect` (rounded to whole pixels),
    /// ignoring its offsets: for colour emoji scaled to a cell, or text
    /// drawn larger than it was rasterized. Stretched glyphs are filtered
    /// linearly.
    pub fn glyph_in_rect(&mut self, rect: Rect, glyph: AtlasGlyph, color: Color) {
        let (x0, y0) = (round_px(rect.x), round_px(rect.y));
        let (x1, y1) = (round_px(rect.right()), round_px(rect.bottom()));
        let size = |from: i32, to: i32| u16::try_from(to.saturating_sub(from)).unwrap_or(0);
        let size = [size(x0, x1), size(y0, y1)];
        if size[0] == 0 || size[1] == 0 {
            return;
        }
        self.push_glyph(x0, y0, size, glyph, color);
    }

    fn push_glyph(&mut self, x: i32, y: i32, size: [u16; 2], glyph: AtlasGlyph, color: Color) {
        if color.a == 0 {
            return;
        }
        let scene = &mut *self.scene;
        scene.glyph_generation = match scene.glyph_generation {
            GlyphGeneration::None => GlyphGeneration::One(glyph.generation),
            GlyphGeneration::One(g) if g == glyph.generation => GlyphGeneration::One(g),
            _ => GlyphGeneration::Mixed,
        };
        let slot = glyph.slot;
        scene.glyphs.push(GlyphInstance {
            pos: [clamp_i16(x), clamp_i16(y)],
            size,
            uv: [slot.x, slot.y, slot.width, slot.height],
            color,
            flags: match slot.format {
                GlyphFormat::Mask => 0,
                GlyphFormat::Color => GLYPH_FLAG_COLOR,
            },
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atlas::Slot;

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
        assert_eq!(ranges[0].glyphs, 0..0);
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

    fn glyph(format: GlyphFormat, generation: u32) -> AtlasGlyph {
        AtlasGlyph {
            slot: Slot {
                format,
                x: 10,
                y: 20,
                width: 6,
                height: 8,
                left: 1,
                top: 7,
            },
            generation,
        }
    }

    #[test]
    fn glyphs_are_placed_by_rounded_origin_and_offsets() {
        let mut scene = Scene::new();
        let mut layer = scene.layer(None);
        layer.glyph(100.4, 50.6, glyph(GlyphFormat::Mask, 0), Color::WHITE);
        layer.glyph(0.0, 0.0, glyph(GlyphFormat::Color, 0), Color::WHITE);
        let g = scene.glyphs();
        assert_eq!(g[0].pos, [101, 44]);
        assert_eq!(g[0].size, [6, 8]);
        assert_eq!(g[0].uv, [10, 20, 6, 8]);
        assert_eq!(g[0].flags, 0);
        assert_eq!(g[1].pos, [1, -7]);
        assert_eq!(g[1].flags, GLYPH_FLAG_COLOR);
    }

    #[test]
    fn stretched_glyphs_use_the_rounded_rect() {
        let mut scene = Scene::new();
        let mut layer = scene.layer(None);
        let g = glyph(GlyphFormat::Color, 0);
        layer.glyph_in_rect(Rect::new(1.6, 2.2, 20.0, 9.6), g, Color::WHITE);
        layer.glyph_in_rect(Rect::new(0.0, 0.0, 0.2, 10.0), g, Color::WHITE);
        layer.glyph_in_rect(Rect::new(0.0, 0.0, -5.0, 10.0), g, Color::WHITE);
        assert_eq!(scene.glyph_count(), 1);
        assert_eq!(scene.glyphs()[0].pos, [2, 2]);
        assert_eq!(scene.glyphs()[0].size, [20, 10]);
    }

    #[test]
    fn far_away_glyph_positions_saturate() {
        let mut scene = Scene::new();
        let mut layer = scene.layer(None);
        layer.glyph(1e9, -1e9, glyph(GlyphFormat::Mask, 0), Color::WHITE);
        layer.glyph(f32::NAN, 0.0, glyph(GlyphFormat::Mask, 0), Color::WHITE);
        assert_eq!(scene.glyphs()[0].pos, [i16::MAX, i16::MIN]);
        assert_eq!(scene.glyphs()[1].pos, [1, -7]);
    }

    #[test]
    fn transparent_glyphs_are_dropped() {
        let mut scene = Scene::new();
        let mut layer = scene.layer(None);
        layer.glyph(0.0, 0.0, glyph(GlyphFormat::Mask, 0), Color::TRANSPARENT);
        assert!(scene.is_empty());
    }

    #[test]
    fn glyph_generations_are_tracked() {
        let mut scene = Scene::new();
        assert!(scene.glyphs_valid_for(3));
        scene
            .layer(None)
            .glyph(0.0, 0.0, glyph(GlyphFormat::Mask, 3), Color::WHITE);
        assert!(scene.glyphs_valid_for(3));
        assert!(!scene.glyphs_valid_for(4));
        scene
            .layer(None)
            .glyph(0.0, 0.0, glyph(GlyphFormat::Mask, 4), Color::WHITE);
        assert!(!scene.glyphs_valid_for(4));
        scene.clear(Color::BLACK);
        assert!(scene.glyphs_valid_for(4));
    }

    #[test]
    fn instance_layouts_match_shaders() {
        assert_eq!(size_of::<RectInstance>(), 32);
        assert_eq!(size_of::<GlyphInstance>(), 24);
    }
}
