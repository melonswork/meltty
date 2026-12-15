//! COLRv1 colour glyphs: paint graphs of gradients, transforms, clips and
//! blend modes. swash only draws COLRv0 (flat colour layers), but some
//! emoji fonts are COLRv1 only, Noto Color Emoji among them on Fedora 43
//! and later. skrifa walks a glyph's paint graph and tiny-skia draws it.
//!
//! Font files are local, not terminal input, but the drawing is still
//! bounded: the canvas is capped at [`MAX_PIXELS`] and paint graphs that
//! open more than [`MAX_LAYERS`] layers or [`MAX_CLIPS`] clips at once
//! (skrifa itself caps depth and node count) draw nothing past the limit.

use skrifa::color::{
    Brush, ColorGlyph, ColorGlyphFormat, ColorPainter, ColorStop, CompositeMode, Extend,
    Transform as ColrTransform,
};
use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use skrifa::outline::OutlinePen;
use skrifa::raw::TableProvider;
use skrifa::raw::types::BoundingBox;
use skrifa::{FontRef, GlyphId, MetadataProvider, OutlineGlyphCollection};
use tiny_skia as sk;

use crate::bitmap::{BitmapKind, GlyphBitmap};

/// Largest canvas, in pixels (a 2048 × 2048 square; one layer is 16 MiB).
const MAX_PIXELS: u64 = 2048 * 2048;
/// Layers (beyond the canvas) open at once.
const MAX_LAYERS: usize = 4;
/// Clips open at once.
const MAX_CLIPS: usize = 8;

/// Colour of CPAL index 0xFFFF ("the text colour") and of indices out of
/// range: swash's default for COLRv0, as the bitmap does not know the
/// text colour.
const FOREGROUND: [u8; 4] = [128, 128, 128, 255];

/// Whether a `COLR` table (its raw bytes) has a version with paint
/// graphs.
pub(crate) fn is_v1_table(colr: &[u8]) -> bool {
    colr.get(..2)
        .is_some_and(|v| u16::from_be_bytes([v[0], v[1]]) >= 1)
}

/// Draws the COLRv1 glyph `glyph` of face `index` of `data` at `px`
/// pixels per em, with normalized variation `coords`. `None` when the
/// glyph has no paint graph, the graph is broken, or nothing is visible.
pub(crate) fn render(
    data: &[u8],
    index: u32,
    coords: &[i16],
    glyph: u16,
    px: f32,
) -> Option<GlyphBitmap> {
    let font = FontRef::from_index(data, index).ok()?;
    let glyph = GlyphId::new(u32::from(glyph));
    let color_glyph = font
        .color_glyphs()
        .get_with_format(glyph, ColorGlyphFormat::ColrV1)?;
    let coords: Vec<NormalizedCoord> = coords
        .iter()
        .map(|&c| NormalizedCoord::from_bits(c))
        .collect();
    let location = LocationRef::new(&coords);
    let upem = font.head().ok()?.units_per_em();
    let scale = px / f32::from(upem.max(1));
    let outlines = font.outline_glyphs();
    let bounds = color_glyph
        .bounding_box(location, Size::unscaled())
        .or_else(|| painted_bounds(&color_glyph, &outlines, location))?;

    let x0 = (bounds.x_min * scale).floor();
    let x1 = (bounds.x_max * scale).ceil();
    let y0 = (bounds.y_min * scale).floor();
    let y1 = (bounds.y_max * scale).ceil();
    let (w, h) = (x1 - x0, y1 - y0);
    if !(w >= 1.0 && h >= 1.0 && w * h <= MAX_PIXELS as f32) {
        return None;
    }
    let (width, height) = (w as u32, h as u32);
    // Font units (y up) → canvas pixels (y down, origin at the top left).
    let base = sk::Transform::from_row(scale, 0.0, 0.0, -scale, -x0, y1);
    let mut painter = Painter {
        outlines: &outlines,
        location,
        palette: palette(&font),
        width,
        height,
        transforms: vec![base],
        clips: Vec::new(),
        layers: vec![sk::Pixmap::new(width, height)?],
        refused_clips: 0,
        refused_layers: 0,
    };
    if let Err(e) = color_glyph.paint(location, &mut painter) {
        log::debug!("font: cannot draw COLRv1 glyph {}: {e}", glyph.to_u32());
        return None;
    }
    let canvas = painter.layers.into_iter().next()?;
    let bitmap = GlyphBitmap {
        kind: BitmapKind::Color,
        width,
        height,
        left: x0 as i32,
        top: y1 as i32,
        data: canvas.take(),
    };
    (!bitmap.is_empty()).then_some(bitmap)
}

/// Colours of the first palette.
fn palette(font: &FontRef<'_>) -> Vec<sk::Color> {
    let Ok(cpal) = font.cpal() else {
        return Vec::new();
    };
    let Some(Ok(records)) = cpal.color_records_array() else {
        return Vec::new();
    };
    let first = cpal
        .color_record_indices()
        .first()
        .map_or(0, |i| usize::from(i.get()));
    records
        .iter()
        .skip(first)
        .take(usize::from(cpal.num_palette_entries()))
        .map(|c| sk::Color::from_rgba8(c.red, c.green, c.blue, c.alpha))
        .collect()
}

/// The outline of a glyph in font units, `None` if it has no area.
fn glyph_path(
    outlines: &OutlineGlyphCollection<'_>,
    location: LocationRef<'_>,
    glyph: GlyphId,
) -> Option<sk::Path> {
    let outline = outlines.get(glyph)?;
    let mut pen = Pen(sk::PathBuilder::new());
    outline.draw((Size::unscaled(), location), &mut pen).ok()?;
    pen.0
        .finish()
        .filter(|p| p.bounds().width() > 0.0 && p.bounds().height() > 0.0)
}

struct Pen(sk::PathBuilder);

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.0.quad_to(cx0, cy0, x, y);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.cubic_to(cx0, cy0, cx1, cy1, x, y);
    }

    fn close(&mut self) {
        self.0.close();
    }
}

fn transform(t: ColrTransform) -> sk::Transform {
    sk::Transform::from_row(t.xx, t.yx, t.xy, t.yy, t.dx, t.dy)
}

fn point(p: skrifa::raw::types::Point<f32>) -> sk::Point {
    sk::Point::from_xy(p.x, p.y)
}

fn spread(extend: Extend) -> sk::SpreadMode {
    match extend {
        Extend::Repeat => sk::SpreadMode::Repeat,
        Extend::Reflect => sk::SpreadMode::Reflect,
        _ => sk::SpreadMode::Pad,
    }
}

fn blend(mode: CompositeMode) -> sk::BlendMode {
    use CompositeMode as C;
    use sk::BlendMode as B;
    match mode {
        C::Clear => B::Clear,
        C::Src => B::Source,
        C::Dest => B::Destination,
        C::DestOver => B::DestinationOver,
        C::SrcIn => B::SourceIn,
        C::DestIn => B::DestinationIn,
        C::SrcOut => B::SourceOut,
        C::DestOut => B::DestinationOut,
        C::SrcAtop => B::SourceAtop,
        C::DestAtop => B::DestinationAtop,
        C::Xor => B::Xor,
        C::Plus => B::Plus,
        C::Screen => B::Screen,
        C::Overlay => B::Overlay,
        C::Darken => B::Darken,
        C::Lighten => B::Lighten,
        C::ColorDodge => B::ColorDodge,
        C::ColorBurn => B::ColorBurn,
        C::HardLight => B::HardLight,
        C::SoftLight => B::SoftLight,
        C::Difference => B::Difference,
        C::Exclusion => B::Exclusion,
        C::Multiply => B::Multiply,
        C::HslHue => B::Hue,
        C::HslSaturation => B::Saturation,
        C::HslColor => B::Color,
        C::HslLuminosity => B::Luminosity,
        _ => B::SourceOver,
    }
}

/// Draws a paint graph onto a canvas.
struct Painter<'a> {
    outlines: &'a OutlineGlyphCollection<'a>,
    location: LocationRef<'a>,
    palette: Vec<sk::Color>,
    width: u32,
    height: u32,
    /// Font units → canvas; never empty, the first is the base transform.
    transforms: Vec<sk::Transform>,
    /// Coverage of the clips open, innermost last.
    clips: Vec<sk::Mask>,
    /// The canvas, then the layers open; never empty.
    layers: Vec<sk::Pixmap>,
    /// Clips and layers not opened because of the limits. Nothing is drawn
    /// while any is open; their pops only count these down.
    refused_clips: usize,
    refused_layers: usize,
}

impl Painter<'_> {
    fn transform(&self) -> sk::Transform {
        self.transforms.last().copied().unwrap_or_default()
    }

    fn drawing(&self) -> bool {
        self.refused_clips == 0 && self.refused_layers == 0
    }

    fn color(&self, index: u16, alpha: f32) -> sk::Color {
        let [r, g, b, a] = FOREGROUND;
        let mut color = self
            .palette
            .get(usize::from(index))
            .copied()
            .unwrap_or_else(|| sk::Color::from_rgba8(r, g, b, a));
        color.apply_opacity(alpha);
        color
    }

    fn stops(&self, stops: &[ColorStop]) -> Vec<sk::GradientStop> {
        stops
            .iter()
            .map(|s| sk::GradientStop::new(s.offset, self.color(s.palette_index, s.alpha)))
            .collect()
    }

    /// The shader of a brush whose geometry `t` maps to where it is drawn.
    /// `None` for degenerate gradients, which draw nothing.
    fn shader(&self, brush: &Brush<'_>, t: sk::Transform) -> Option<sk::Shader<'static>> {
        match *brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => Some(sk::Shader::SolidColor(self.color(palette_index, alpha))),
            Brush::LinearGradient {
                p0,
                p1,
                color_stops,
                extend,
            } => sk::LinearGradient::new(
                point(p0),
                point(p1),
                self.stops(color_stops),
                spread(extend),
                t,
            ),
            // Negative radii (which skrifa's stop normalization can
            // produce) are clamped rather than the colour line cut at 0.
            Brush::RadialGradient {
                c0,
                r0,
                c1,
                r1,
                color_stops,
                extend,
            } => sk::RadialGradient::new(
                point(c0),
                r0.max(0.0),
                point(c1),
                r1.max(0.0),
                self.stops(color_stops),
                spread(extend),
                t,
            ),
            Brush::SweepGradient {
                c0,
                start_angle,
                end_angle,
                color_stops,
                extend,
            } => sk::SweepGradient::new(
                point(c0),
                start_angle,
                end_angle,
                self.stops(color_stops),
                spread(extend),
                t,
            ),
        }
    }

    fn push_clip_path(&mut self, path: Option<sk::Path>) {
        if self.clips.len() >= MAX_CLIPS {
            self.refused_clips += 1;
            return;
        }
        let Some(mut mask) = sk::Mask::new(self.width, self.height) else {
            self.refused_clips += 1;
            return;
        };
        // No path: an empty clip, nothing inside it shows.
        if let Some(path) = path {
            let t = self.transform();
            match self.clips.last() {
                Some(outer) => {
                    mask = outer.clone();
                    mask.intersect_path(&path, sk::FillRule::Winding, true, t);
                }
                None => mask.fill_path(&path, sk::FillRule::Winding, true, t),
            }
        }
        self.clips.push(mask);
    }
}

fn paint(shader: sk::Shader<'_>) -> sk::Paint<'_> {
    sk::Paint {
        shader,
        anti_alias: true,
        ..sk::Paint::default()
    }
}

impl ColorPainter for Painter<'_> {
    fn push_transform(&mut self, t: ColrTransform) {
        let t = self.transform().pre_concat(transform(t));
        self.transforms.push(t);
    }

    fn pop_transform(&mut self) {
        if self.transforms.len() > 1 {
            self.transforms.pop();
        }
    }

    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        let path = glyph_path(self.outlines, self.location, glyph);
        self.push_clip_path(path);
    }

    fn push_clip_box(&mut self, b: BoundingBox<f32>) {
        let rect = sk::Rect::from_ltrb(b.x_min, b.y_min, b.x_max, b.y_max);
        self.push_clip_path(rect.map(sk::PathBuilder::from_rect));
    }

    fn pop_clip(&mut self) {
        if self.refused_clips > 0 {
            self.refused_clips -= 1;
        } else {
            self.clips.pop();
        }
    }

    fn fill(&mut self, brush: Brush<'_>) {
        if !self.drawing() {
            return;
        }
        let Some(shader) = self.shader(&brush, self.transform()) else {
            return;
        };
        let Some(rect) = sk::Rect::from_xywh(0.0, 0.0, self.width as f32, self.height as f32)
        else {
            return;
        };
        if let Some(layer) = self.layers.last_mut() {
            layer.fill_rect(
                rect,
                &paint(shader),
                sk::Transform::identity(),
                self.clips.last(),
            );
        }
    }

    fn fill_glyph(
        &mut self,
        glyph: GlyphId,
        brush_transform: Option<ColrTransform>,
        brush: Brush<'_>,
    ) {
        if !self.drawing() {
            return;
        }
        let Some(path) = glyph_path(self.outlines, self.location, glyph) else {
            return;
        };
        // tiny-skia maps the shader by the path's transform too, so the
        // brush only gets its own.
        let brush_t = brush_transform.map_or(sk::Transform::identity(), transform);
        let Some(shader) = self.shader(&brush, brush_t) else {
            return;
        };
        let t = self.transform();
        if let Some(layer) = self.layers.last_mut() {
            let clip = self.clips.last();
            layer.fill_path(&path, &paint(shader), sk::FillRule::Winding, t, clip);
        }
    }

    fn push_layer(&mut self, _mode: CompositeMode) {
        if self.layers.len() > MAX_LAYERS {
            self.refused_layers += 1;
            return;
        }
        match sk::Pixmap::new(self.width, self.height) {
            Some(layer) => self.layers.push(layer),
            None => self.refused_layers += 1,
        }
    }

    fn pop_layer_with_mode(&mut self, mode: CompositeMode) {
        if self.refused_layers > 0 {
            self.refused_layers -= 1;
            return;
        }
        if self.layers.len() < 2 {
            return;
        }
        let Some(layer) = self.layers.pop() else {
            return;
        };
        let paint = sk::PixmapPaint {
            blend_mode: blend(mode),
            ..sk::PixmapPaint::default()
        };
        if let Some(below) = self.layers.last_mut() {
            below.draw_pixmap(
                0,
                0,
                layer.as_ref(),
                &paint,
                sk::Transform::identity(),
                self.clips.last(),
            );
        }
    }
}

/// The bounds, in font units, of everything a glyph without a clip box
/// paints: the union of the glyph outlines it fills or clips to.
fn painted_bounds(
    glyph: &ColorGlyph<'_>,
    outlines: &OutlineGlyphCollection<'_>,
    location: LocationRef<'_>,
) -> Option<BoundingBox<f32>> {
    let mut bounds = Bounds {
        outlines,
        location,
        transforms: vec![sk::Transform::identity()],
        rect: None,
    };
    glyph.paint(location, &mut bounds).ok()?;
    let r = bounds.rect?;
    Some(BoundingBox {
        x_min: r.left(),
        y_min: r.top(),
        x_max: r.right(),
        y_max: r.bottom(),
    })
}

struct Bounds<'a> {
    outlines: &'a OutlineGlyphCollection<'a>,
    location: LocationRef<'a>,
    transforms: Vec<sk::Transform>,
    rect: Option<sk::Rect>,
}

impl Bounds<'_> {
    fn add(&mut self, path: Option<sk::Path>) {
        let t = self.transforms.last().copied().unwrap_or_default();
        let Some(r) = path.and_then(|p| p.transform(t)).map(|p| p.bounds()) else {
            return;
        };
        self.rect = match self.rect {
            None => Some(r),
            Some(u) => sk::Rect::from_ltrb(
                u.left().min(r.left()),
                u.top().min(r.top()),
                u.right().max(r.right()),
                u.bottom().max(r.bottom()),
            ),
        };
    }
}

impl ColorPainter for Bounds<'_> {
    fn push_transform(&mut self, t: ColrTransform) {
        let current = self.transforms.last().copied().unwrap_or_default();
        self.transforms.push(current.pre_concat(transform(t)));
    }

    fn pop_transform(&mut self) {
        if self.transforms.len() > 1 {
            self.transforms.pop();
        }
    }

    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        self.add(glyph_path(self.outlines, self.location, glyph));
    }

    fn push_clip_box(&mut self, _: BoundingBox<f32>) {}

    fn pop_clip(&mut self) {}

    fn fill(&mut self, _: Brush<'_>) {}

    fn fill_glyph(&mut self, glyph: GlyphId, _: Option<ColrTransform>, _: Brush<'_>) {
        self.add(glyph_path(self.outlines, self.location, glyph));
    }

    fn push_layer(&mut self, _: CompositeMode) {}
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// `test_glyphs-glyf_colr_1.ttf` from
    /// https://github.com/googlefonts/color-fonts (Apache License 2.0, see
    /// the LICENSE file next to it): COLRv1-only test glyphs.
    pub(crate) const TEST_FONT_PATH: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fonts/colrv1-test-glyphs.ttf"
    );
    const TEST_FONT: &[u8] = include_bytes!("../tests/fonts/colrv1-test-glyphs.ttf");
    /// Glyphs of the test font: a red to blue linear gradient repeated, a
    /// sweep gradient, a blue cross over an orange one (a `DestOver`
    /// composite) and a radial gradient.
    const LINEAR: u16 = 9;
    const SWEEP: u16 = 13;
    const COMPOSITE: u16 = 84;
    const RADIAL: u16 = 93;

    fn draw(glyph: u16, px: f32) -> GlyphBitmap {
        let b = render(TEST_FONT, 0, &[], glyph, px).expect("a COLRv1 glyph");
        assert_eq!(b.kind, BitmapKind::Color);
        assert_eq!(b.data.len(), (b.width * b.height * 4) as usize);
        assert!(
            b.data
                .chunks(4)
                .all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]),
            "premultiplied"
        );
        b
    }

    /// The opaque pixels of a row, as RGB.
    fn row(b: &GlyphBitmap, y: u32) -> Vec<[u8; 3]> {
        let w = b.width as usize;
        b.data[y as usize * w * 4..(y as usize + 1) * w * 4]
            .chunks(4)
            .filter(|p| p[3] == 255)
            .map(|p| [p[0], p[1], p[2]])
            .collect()
    }

    fn reddish(p: &[u8; 3]) -> bool {
        p[0] > 200 && p[2] < 60
    }

    fn bluish(p: &[u8; 3]) -> bool {
        p[2] > 200 && p[0] < 60
    }

    #[test]
    fn colr_versions() {
        assert!(is_v1_table(&[0, 1, 0, 0]));
        assert!(!is_v1_table(&[0, 0, 0, 3]));
        assert!(!is_v1_table(&[1]));
    }

    #[test]
    fn linear_gradients_repeat_their_colour_line() {
        let b = draw(LINEAR, 64.0);
        // 64 px per em: the glyph's 800 × 700 unit box.
        assert!(
            (50..=54).contains(&b.width) && (44..=46).contains(&b.height),
            "{b:?}"
        );
        assert!(b.left > 0 && b.top > 0, "{b:?}");
        // Across the middle, red goes to blue and starts again: the stops
        // span 60% of the 800 units, so the line repeats once.
        let pixels = row(&b, b.height / 2);
        let starts = pixels
            .windows(2)
            .filter(|w| bluish(&w[0]) && !bluish(&w[1]))
            .count();
        assert!(pixels.iter().any(reddish) && pixels.iter().any(bluish));
        assert!(starts >= 1, "{pixels:?}");
        assert!(
            pixels.iter().any(|p| p[0] > 80 && p[2] > 80),
            "blends in between"
        );
    }

    #[test]
    fn radial_and_sweep_gradients_have_many_colours() {
        for glyph in [RADIAL, SWEEP] {
            let b = draw(glyph, 64.0);
            let mut colours: Vec<[u8; 3]> = (0..b.height).flat_map(|y| row(&b, y)).collect();
            colours.sort_unstable();
            colours.dedup();
            assert!(
                colours.len() > 50,
                "glyph {glyph}: {} colours",
                colours.len()
            );
        }
    }

    #[test]
    fn composites_blend_layers() {
        let b = draw(COMPOSITE, 64.0);
        let pixels: Vec<[u8; 4]> = b.data.chunks(4).map(|p| [p[0], p[1], p[2], p[3]]).collect();
        // The half transparent blue cross, and the orange one behind it
        // where the blue one does not cover it.
        let blue = |p: &[u8; 4]| p[3] > 100 && p[2] > p[0] + 50;
        let orange = |p: &[u8; 4]| p[3] > 100 && p[0] > p[2] + 100 && p[1] > 60;
        assert!(pixels.iter().any(blue) && pixels.iter().any(orange));
    }

    #[test]
    fn glyphs_without_a_paint_graph_are_not_drawn() {
        assert!(render(TEST_FONT, 0, &[], 0, 64.0).is_none());
        assert!(render(TEST_FONT, 0, &[], u16::MAX, 64.0).is_none());
        assert!(render(b"not a font", 0, &[], LINEAR, 64.0).is_none());
        assert!(render(TEST_FONT, 7, &[], LINEAR, 64.0).is_none());
    }

    #[test]
    fn huge_or_broken_sizes_are_refused() {
        assert!(render(TEST_FONT, 0, &[], LINEAR, 100_000.0).is_none());
        assert!(render(TEST_FONT, 0, &[], LINEAR, f32::NAN).is_none());
        assert!(render(TEST_FONT, 0, &[], LINEAR, 0.0).is_none());
        assert!(render(TEST_FONT, 0, &[], LINEAR, 2000.0).is_some());
    }
}
