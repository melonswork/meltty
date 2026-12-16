//! Rasterization: glyphs → bitmaps at any size, with stable cache keys for
//! the renderer's glyph atlas.

use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::{Angle, Format, Transform, Vector};

use crate::bitmap::{self, BitmapKind, GlyphBitmap};
use crate::builtin;
use crate::face::FaceId;
use crate::glyph::GlyphRef;
use crate::metrics::CellMetrics;
use crate::system::{FastMap, FontSystem};

/// Slant of synthetic italics.
const SYNTHETIC_ITALIC_DEGREES: f32 = 12.0;

/// Largest font size glyphs are rasterized at, in pixels per em. Real use
/// stays far below (72 pt text on a Retina display scaled 7× by the text
/// sizing protocol is 1008 px); the cap bounds the memory one bitmap takes.
pub(crate) const MAX_EM_PX: f32 = 2048.0;

/// Largest width or height, in pixels, of the cell box a glyph is drawn
/// or fitted into.
pub(crate) const MAX_BOX_PX: u32 = 4096;

/// Cache key kinds, in the top two bits.
const KIND_FONT: u64 = 0;
const KIND_BUILTIN: u64 = 1;
const KIND_TOFU: u64 = 2;

/// Low bits of a cache key holding the geometry id.
const GEOMETRY_BITS: u32 = 27;

/// Geometries remembered before the table is emptied (ids keep counting,
/// so forgotten geometries get new ids when they come back).
const MAX_GEOMETRIES: usize = 4096;

/// Rasterization state of a [`FontSystem`].
pub(crate) struct Raster {
    ctx: ScaleContext,
    geometries: Geometries,
}

impl Default for Raster {
    fn default() -> Self {
        Raster {
            ctx: ScaleContext::with_max_entries(32),
            geometries: Geometries::default(),
        }
    }
}

impl Raster {
    /// The font size or scale factor changed.
    pub fn size_changed(&mut self) {
        self.geometries.base = None;
    }

    /// The configuration changed: bitmaps at every size may differ now.
    pub fn config_changed(&mut self) {
        self.geometries.config = self.geometries.config.wrapping_add(1);
        self.geometries.base = None;
    }
}

/// Dense ids for the geometries glyphs are drawn at. A geometry is a
/// configuration, a pixel size and a text scale: everything besides the
/// glyph itself that a bitmap depends on (cell size, baseline, stroke
/// widths, thickening …), so keys made of a glyph and a geometry id are
/// exact.
#[derive(Default)]
struct Geometries {
    /// (configuration, pixel size bits, text scale bits) → id.
    ids: FastMap<(u32, u32, u32), u32>,
    next: u32,
    /// Counts reconfigurations.
    config: u32,
    /// The id of the current size at text scale 1, the common case.
    base: Option<u32>,
}

impl Geometries {
    fn id(&mut self, pixel_size: f32, scale: f32) -> u32 {
        if scale == 1.0
            && let Some(id) = self.base
        {
            return id;
        }
        if self.ids.len() >= MAX_GEOMETRIES {
            self.ids.clear();
        }
        let next = &mut self.next;
        let key = (self.config, pixel_size.to_bits(), scale.to_bits());
        let id = *self.ids.entry(key).or_insert_with(|| {
            let id = *next;
            // Wraps after 2^27 distinct geometries, which no session
            // comes near.
            *next = (*next + 1) & ((1 << GEOMETRY_BITS) - 1);
            id
        });
        if scale == 1.0 {
            self.base = Some(id);
        }
        id
    }
}

/// Clamps a text scale factor to something renderable and rounds it to
/// 1/1024, so that every scale with the same key draws the same bitmap.
/// (Text sizing fractions n/d with d ≤ 15 differ by far more.)
pub(crate) fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        (scale.clamp(1.0 / 16.0, 16.0) * 1024.0).round() / 1024.0
    } else {
        1.0
    }
}

fn sanitize_cells(cells: u8) -> u8 {
    cells.clamp(1, 8)
}

impl FontSystem {
    /// A key identifying the bitmap [`rasterize`](Self::rasterize) returns
    /// for these arguments, for the renderer's glyph atlas.
    ///
    /// Keys are exact: equal keys mean equal bitmaps for the lifetime of
    /// this font system. They stay valid across size and scale factor
    /// changes (going back to a size finds the same keys again); after
    /// [`reconfigure`](Self::reconfigure) every glyph gets a new key, so
    /// stale atlas entries are never hit and can simply age out. Keys of
    /// different font systems are unrelated.
    ///
    /// Takes `&mut self` because the first key at a new size or text scale
    /// registers that geometry (one hash lookup per call at other scales;
    /// scale 1.0 at the current size needs none).
    pub fn glyph_key(&mut self, glyph: GlyphRef, cells: u8, scale: f32) -> u64 {
        let payload = match glyph {
            GlyphRef::Font { face, id } => {
                (KIND_FONT << 62) | (face.index() as u64 & 0xFFFF) << 46 | (id as u64) << 30
            }
            GlyphRef::Builtin(ch) => {
                let index = builtin::index(ch).unwrap_or(1023) as u64;
                (KIND_BUILTIN << 62) | (index & 0x3FF) << 30
            }
            GlyphRef::Tofu => KIND_TOFU << 62,
        };
        payload | self.geometry_key(cells, scale)
    }

    /// The low 30 bits of a cache key: cells and geometry id.
    pub(crate) fn geometry_key(&mut self, cells: u8, scale: f32) -> u64 {
        let cells = sanitize_cells(cells) as u64 - 1;
        let scale = sanitize_scale(scale);
        let id = self.raster.geometries.id(self.pixel_size(), scale);
        cells << GEOMETRY_BITS | id as u64
    }

    /// Rasterizes a glyph for text `cells` cells wide (1, or 2 for wide
    /// characters) at `scale` times the font size (1.0 normally; the kitty
    /// text sizing protocol uses 2–7 and fractions).
    ///
    /// Outlines become [`BitmapKind::Mask`] bitmaps; colour emoji become
    /// [`BitmapKind::Color`] bitmaps scaled to fit `cells` cells and centred
    /// in them. Fallback glyphs wider than `cells` cells are shrunk to fit
    /// and narrower ones centred. Returns `None` when there is nothing to
    /// draw (e.g. an empty glyph) or the glyph would be absurdly large
    /// (over 2048 px per em or a cell box over 4096 px).
    pub fn rasterize(&mut self, glyph: GlyphRef, cells: u8, scale: f32) -> Option<GlyphBitmap> {
        let scale = sanitize_scale(scale);
        let cells = sanitize_cells(cells);
        let m = self.metrics.scaled(scale);
        if !within_limits(&m, cells, self.pixel_size() * scale) {
            log::debug!("font: not rasterizing {glyph:?} at {scale}x: too large");
            return None;
        }
        match glyph {
            GlyphRef::Font { face, id } => self.rasterize_font(face, id, cells, scale, &m),
            GlyphRef::Builtin(ch) => builtin::draw(ch, &m, cells),
            GlyphRef::Tofu => Some(tofu(&m, cells)),
        }
    }

    fn rasterize_font(
        &mut self,
        face_id: FaceId,
        id: u16,
        cells: u8,
        scale: f32,
        m: &CellMetrics,
    ) -> Option<GlyphBitmap> {
        let px = self.pixel_size() * scale;
        let span = (m.cell_width * cells as u32) as f32;
        let face = &self.faces[face_id.index()];
        let advance = face.advance(id) * px / face.metrics.units_per_em.max(1.0);
        if face.color
            && let Some(bitmap) = self.rasterize_color(face_id, id, cells, px, advance, m)
        {
            return Some(bitmap);
        }

        let face = &self.faces[face_id.index()];
        let is_primary = self.primary.contains(&face_id);
        // Primary glyphs keep their size and are centred by the cell width
        // adjustment only, so ligature parts stay connected. Fallback
        // glyphs are fitted into the cells they occupy.
        let (size, shift) = if self.proportional {
            // Laid out by advances: every glyph at its natural place.
            (px, 0.0)
        } else if is_primary {
            (px, (m.cell_width as f32 - m.advance) / 2.0)
        } else if advance > span * 1.05 {
            (px * span / advance, 0.0)
        } else if advance > 0.0 {
            (px, (span - advance) / 2.0)
        } else {
            (px, 0.0)
        };
        let embolden = if face.synthetic_bold {
            size / 24.0
        } else {
            0.0
        } + self.spec.thicken * size / 48.0;
        let skew = face
            .synthetic_italic
            .then(|| Transform::skew(Angle::from_degrees(SYNTHETIC_ITALIC_DEGREES), Angle::ZERO));
        let mut scaler = self
            .raster
            .ctx
            .builder(face.font())
            .size(size)
            .hint(self.spec.hinting)
            .normalized_coords(&face.coords)
            .build();
        // Whole pixels go into the placement, the rest (in 0..1, also for
        // negative shifts) into the outline.
        let whole = shift.floor();
        let image = Render::new(&[Source::Outline, Source::Bitmap(StrikeWith::BestFit)])
            .format(Format::Alpha)
            .offset(Vector::new(shift - whole, 0.0))
            .embolden(embolden)
            .transform(skew)
            .render(&mut scaler, id)?;
        let p = image.placement;
        if p.width == 0 || p.height == 0 {
            return None;
        }
        let (kind, data) = match image.content {
            swash::scale::image::Content::Color => {
                let mut data = image.data;
                bitmap::premultiply(&mut data);
                (BitmapKind::Color, data)
            }
            _ => (BitmapKind::Mask, image.data),
        };
        let bitmap = GlyphBitmap {
            kind,
            width: p.width,
            height: p.height,
            left: p.left + whole as i32,
            top: p.top,
            data,
        };
        (!bitmap.is_empty()).then_some(bitmap)
    }

    /// A colour glyph scaled to fit `cells` cells, centred in them.
    fn rasterize_color(
        &mut self,
        face_id: FaceId,
        id: u16,
        cells: u8,
        px: f32,
        advance: f32,
        m: &CellMetrics,
    ) -> Option<GlyphBitmap> {
        let box_w = m.cell_width * cells as u32;
        let box_h = m.cell_height;
        let face = &self.faces[face_id.index()];
        let font = face.font();

        // Bitmap emoji (sbix, CBDT): the smallest strike at least as tall
        // as the cell, scaled down here with a box filter in premultiplied
        // space (swash scales straight alpha, which fringes).
        let strike = font
            .color_strikes()
            .enumerate()
            .filter(|(_, s)| s.contains(id))
            .map(|(i, s)| (i, s.ppem()))
            .min_by_key(|&(_, ppem)| (ppem < box_h as u16, ppem.abs_diff(box_h as u16)));
        if let Some((index, _)) = strike {
            let mut scaler = self.raster.ctx.builder(font).build();
            if let Some(image) = scaler.scale_color_bitmap(id, StrikeWith::Index(index as u32)) {
                let (w, h) = (image.placement.width, image.placement.height);
                if w > 0 && h > 0 && image.data.len() >= (w * h * 4) as usize {
                    let mut data = image.data;
                    if image.content == swash::scale::image::Content::Mask {
                        data = data.iter().flat_map(|&a| [a, a, a, a]).collect();
                    } else {
                        bitmap::premultiply(&mut data);
                    }
                    return Some(fit_in_box(&data, w, h, box_w, box_h, m.baseline));
                }
            }
        }

        // Colour outlines: COLRv1 paint graphs (drawn here, swash cannot),
        // else COLRv0 layers. Rendered at the font size, shrunk if the
        // glyph does not fit.
        if face.colr_v1 {
            let (data, index, coords) = (face.data(), face.desc.index, &face.coords[..]);
            let render = |size: f32| crate::colr::render(data, index, coords, id, size);
            if let Some(bitmap) = fit_color_outline(px, advance, box_w, box_h, render) {
                return Some(bitmap);
            }
        }
        let ctx = &mut self.raster.ctx;
        fit_color_outline(px, advance, box_w, box_h, |size| {
            let mut scaler = ctx
                .builder(font)
                .size(size)
                .normalized_coords(&face.coords)
                .build();
            if !scaler.has_color_outlines() {
                return None;
            }
            let image = Render::new(&[Source::ColorOutline(0)]).render(&mut scaler, id)?;
            let p = image.placement;
            Some(GlyphBitmap {
                kind: BitmapKind::Color,
                width: p.width,
                height: p.height,
                left: p.left,
                top: p.top,
                data: image.data,
            })
        })
    }
}

/// A colour outline glyph drawn by `render` at `px` pixels per em, or
/// smaller if it does not fit the `box_w × box_h` box, centred in the box
/// by its `advance` at `px`.
fn fit_color_outline(
    px: f32,
    advance: f32,
    box_w: u32,
    box_h: u32,
    mut render: impl FnMut(f32) -> Option<GlyphBitmap>,
) -> Option<GlyphBitmap> {
    let mut size = px;
    for _ in 0..2 {
        let mut image = render(size)?;
        if image.width == 0 || image.height == 0 {
            return None;
        }
        let fit = (box_w as f32 / image.width as f32).min(box_h as f32 / image.height as f32);
        if fit < 1.0 && size == px {
            size = px * fit;
            continue;
        }
        let advance = advance * size / px;
        image.left += ((box_w as f32 - advance) / 2.0).round() as i32;
        return Some(image);
    }
    None
}

/// Whether a glyph at `em_px` in a box of `cells` cells of `m` stays
/// within the bitmap size limits.
pub(crate) fn within_limits(m: &CellMetrics, cells: u8, em_px: f32) -> bool {
    em_px <= MAX_EM_PX
        && m.cell_height <= MAX_BOX_PX
        && m.cell_width.saturating_mul(cells as u32) <= MAX_BOX_PX
}

/// Scales a premultiplied RGBA image to fit a `box_w × box_h` box keeping
/// its aspect ratio, centred in the box (placement relative to the box's
/// left edge on the baseline).
fn fit_in_box(data: &[u8], w: u32, h: u32, box_w: u32, box_h: u32, baseline: u32) -> GlyphBitmap {
    let fit = (box_w as f32 / w as f32).min(box_h as f32 / h as f32);
    let dw = ((w as f32 * fit).round() as u32).clamp(1, box_w.max(1));
    let dh = ((h as f32 * fit).round() as u32).clamp(1, box_h.max(1));
    let pixels = bitmap::resize_rgba(data, w, h, dw, dh);
    let left = ((box_w - dw) / 2) as i32;
    let top_in_cell = (box_h - dh) / 2;
    GlyphBitmap {
        kind: BitmapKind::Color,
        width: dw,
        height: dh,
        left,
        top: baseline as i32 - top_in_cell as i32,
        data: pixels,
    }
}

/// The missing-glyph box: an outlined rectangle over the ascent, inset
/// from the cell edges.
fn tofu(m: &CellMetrics, cells: u8) -> GlyphBitmap {
    let w = m.cell_width * cells as u32;
    let h = m.cell_height;
    let t = m.box_thickness.max(1);
    let mut b = GlyphBitmap::new(BitmapKind::Mask, w, h, 0, m.baseline as i32);
    let pad_x = (m.cell_width / 8).max(1);
    let x0 = pad_x.min(w / 2);
    let x1 = w.saturating_sub(pad_x).max(x0 + 1);
    let y1 = m.baseline.clamp(1, h);
    let y0 = (m.baseline as f32 - m.ascent * 0.8).round().max(0.0) as u32;
    let y0 = y0.min(y1.saturating_sub(1));
    for y in y0..y1 {
        for x in x0..x1 {
            let edge = x < x0 + t || x + t >= x1 || y < y0 + t || y + t >= y1;
            if edge {
                b.data[(y * w + x) as usize] = 255;
            }
        }
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::{FontSpec, Style};
    use crate::system::tests::system;

    fn ink_rows(b: &GlyphBitmap) -> std::ops::Range<i32> {
        let rows: Vec<u32> = (0..b.height)
            .filter(|&y| (0..b.width).any(|x| b.alpha(x, y) > 0))
            .collect();
        let top = b.top - *rows.first().unwrap() as i32;
        let bottom = b.top - *rows.last().unwrap() as i32;
        bottom..top
    }

    #[test]
    fn outlines_rasterize_at_any_scale() {
        let Some(mut fs) = system(&FontSpec::default(), 1.0) else {
            return;
        };
        let g = fs.glyph_for_char('H', Style::Regular).glyph;
        let mut heights = Vec::new();
        for scale in [1.0, 2.0, 3.5] {
            let b = fs.rasterize(g, 1, scale).expect("H has ink");
            assert_eq!(b.kind, BitmapKind::Mask);
            assert_eq!(b.data.len(), (b.width * b.height) as usize);
            // H sits on the baseline and fits in the (scaled) cell.
            let m = fs.metrics().scaled(scale);
            assert!(b.top > 0 && b.top as u32 <= m.baseline, "{b:?}");
            assert!(b.top as u32 - b.height <= 1, "{b:?}");
            assert!(
                b.left >= 0 && b.left as u32 + b.width <= m.cell_width,
                "{b:?}"
            );
            // Dark stems. Unhinted, a stem under two pixels wide may
            // straddle a pixel edge and stay short of full coverage
            // (DejaVu Sans Mono at Linux's default 14.7 px peaks at 244).
            let darkest = b.data.iter().copied().max().unwrap_or(0);
            assert!(darkest >= 224, "stems at scale {scale}: {darkest}, {b:?}");
            heights.push(b.height as f32);
        }
        assert!((heights[1] / heights[0] - 2.0).abs() < 0.3, "{heights:?}");
        assert!((heights[2] / heights[0] - 3.5).abs() < 0.4, "{heights:?}");
        // The descender of g goes below the baseline.
        let g = fs.glyph_for_char('g', Style::Regular).glyph;
        let b = fs.rasterize(g, 1, 1.0).unwrap();
        assert!(ink_rows(&b).start < 0);
    }

    #[test]
    fn spaces_have_no_bitmap() {
        let Some(mut fs) = system(&FontSpec::default(), 1.0) else {
            return;
        };
        let g = fs.glyph_for_char(' ', Style::Regular).glyph;
        assert!(fs.rasterize(g, 1, 1.0).is_none());
    }

    #[test]
    fn synthetic_and_thickened_glyphs_are_heavier() {
        let Some(mut fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        let ink = |b: &GlyphBitmap| b.data.iter().map(|&a| a as u64).sum::<u64>();
        let regular = fs.glyph_for_char('m', Style::Regular).glyph;
        let base = ink(&fs.rasterize(regular, 1, 1.0).unwrap());
        let bold = fs.glyph_for_char('m', Style::Bold).glyph;
        assert!(ink(&fs.rasterize(bold, 1, 1.0).unwrap()) > base * 11 / 10);
        let spec = FontSpec {
            thicken: 1.0,
            ..fs.spec().clone()
        };
        fs.reconfigure(&spec).unwrap();
        assert!(ink(&fs.rasterize(regular, 1, 1.0).unwrap()) > base);
    }

    #[test]
    fn emoji_are_colour_bitmaps_fitted_to_two_cells() {
        let Some(mut fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        let g = fs.resolve_char('😀', Style::Regular);
        if !g.face().is_some_and(|f| fs.is_color_face(f)) {
            eprintln!("skipping: no colour emoji font installed");
            return;
        }
        for scale in [1.0, 2.0, 3.5] {
            let m = fs.metrics().scaled(scale);
            let b = fs.rasterize(g, 2, scale).expect("emoji bitmap");
            assert_eq!(b.kind, BitmapKind::Color);
            assert_eq!(b.data.len(), (b.width * b.height * 4) as usize);
            assert!(
                b.width <= 2 * m.cell_width && b.height <= m.cell_height,
                "{b:?}"
            );
            assert!(b.left >= 0 && b.left as u32 + b.width <= 2 * m.cell_width);
            assert!(b.top as u32 <= m.baseline, "{b:?}");
            assert!(b.top - b.height as i32 >= m.baseline as i32 - m.cell_height as i32);
            // Fills most of the box in one direction.
            assert!(b.height * 10 >= m.cell_height * 8 || b.width * 10 >= 2 * m.cell_width * 8);
            // Premultiplied: no channel exceeds alpha.
            assert!(
                b.data
                    .chunks(4)
                    .all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3])
            );
        }
    }

    #[test]
    fn wide_fallback_glyphs_are_centred() {
        let Some(mut fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        let g = fs.resolve_char('中', Style::Regular);
        if g == GlyphRef::Tofu {
            return;
        }
        let m = *fs.metrics();
        let b = fs.rasterize(g, 2, 1.0).unwrap();
        let span = 2 * m.cell_width as i32;
        let right_gap = span - (b.left + b.width as i32);
        assert!(b.left >= 0 && right_gap >= 0, "{b:?}");
        assert!((b.left - right_gap).abs() <= 3, "{b:?}");
    }

    #[test]
    fn primary_glyphs_are_centred_in_the_cell() {
        let Some(mut fs) = system(&FontSpec::default(), 1.0) else {
            return;
        };
        // Sizes whose cell width rounds down as well as up, and a cell
        // narrower than the advance.
        for (size, cell_width) in [
            (11.0, 1.0),
            (12.0, 1.0),
            (13.0, 1.0),
            (15.0, 1.0),
            (13.0, 0.9),
        ] {
            let spec = FontSpec {
                size,
                cell_width,
                ..FontSpec::default()
            };
            fs.reconfigure(&spec).unwrap();
            let m = *fs.metrics();
            let g = fs.glyph_for_char('H', Style::Regular).glyph;
            let b = fs.rasterize(g, 1, 1.0).unwrap();
            let (mut sum, mut weight) = (0.0, 0.0);
            for y in 0..b.height {
                for x in 0..b.width {
                    let a = b.alpha(x, y) as f32;
                    sum += (b.left as f32 + x as f32 + 0.5) * a;
                    weight += a;
                }
            }
            let centre = sum / weight;
            let error = centre - m.cell_width as f32 / 2.0;
            assert!(
                error.abs() < 0.6,
                "{size} pt × {cell_width}: off by {error} px, {m:?}"
            );
        }
    }

    #[test]
    fn tofu_is_a_box_in_the_cells() {
        let Some(mut fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        let m = *fs.metrics();
        for cells in [1, 2] {
            let b = fs.rasterize(GlyphRef::Tofu, cells, 1.0).unwrap();
            assert_eq!(b.width, m.cell_width * cells as u32);
            assert_eq!(b.height, m.cell_height);
            assert_eq!(b.top, m.baseline as i32);
            // Hollow: the centre is empty, the edges are drawn.
            assert_eq!(b.alpha(b.width / 2, m.baseline * 2 / 3), 0);
            assert_eq!(b.alpha(b.width / 2, m.baseline - 1), 255);
        }
    }

    #[test]
    fn keys_distinguish_what_differs() {
        let Some(mut fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        let a = fs.glyph_for_char('a', Style::Regular).glyph;
        let b = fs.glyph_for_char('b', Style::Regular).glyph;
        let bold_a = fs.glyph_for_char('a', Style::Bold).glyph;
        let keys = [
            fs.glyph_key(a, 1, 1.0),
            fs.glyph_key(b, 1, 1.0),
            fs.glyph_key(bold_a, 1, 1.0),
            fs.glyph_key(a, 2, 1.0),
            fs.glyph_key(a, 1, 2.0),
            fs.glyph_key(a, 1, 3.5),
            fs.glyph_key(GlyphRef::Tofu, 1, 1.0),
            fs.glyph_key(GlyphRef::Tofu, 2, 1.0),
            fs.glyph_key(GlyphRef::Builtin('─'), 1, 1.0),
            fs.glyph_key(GlyphRef::Builtin('│'), 1, 1.0),
            fs.glyph_key(GlyphRef::Builtin('─'), 1, 2.0),
        ];
        let mut unique = keys.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), keys.len(), "{keys:x?}");
        // Stable, and part of the key changes with the font size.
        assert_eq!(fs.glyph_key(a, 1, 1.0), keys[0]);
        let size = fs.size();
        fs.set_size(size + 1.0);
        assert_ne!(fs.glyph_key(a, 1, 1.0), keys[0]);
        assert_ne!(fs.glyph_key(GlyphRef::Tofu, 1, 1.0), keys[6]);
        // Back at the old size, the old keys are valid again.
        fs.set_size(size);
        assert_eq!(fs.glyph_key(a, 1, 1.0), keys[0]);
        assert_eq!(fs.glyph_key(a, 1, 3.5), keys[5]);
        assert_eq!(fs.glyph_key(GlyphRef::Builtin('─'), 1, 2.0), keys[10]);
        // Absurd inputs are clamped, not panics.
        let _ = fs.glyph_key(a, 0, f32::NAN);
        let _ = fs.rasterize(a, 255, f32::INFINITY);
        let _ = fs.rasterize(a, 0, -1.0);
    }

    #[test]
    fn equal_keys_mean_equal_bitmaps() {
        let Some(mut fs) = system(&FontSpec::default(), 1.0) else {
            return;
        };
        let glyphs = [
            fs.glyph_for_char('a', Style::Regular).glyph,
            fs.resolve_char('中', Style::Regular),
            GlyphRef::Builtin('┼'),
            GlyphRef::Tofu,
        ];
        let mut seen: std::collections::HashMap<u64, GlyphBitmap> = Default::default();
        let mut check = |fs: &mut FontSystem, scale: f32| {
            for glyph in glyphs {
                let key = fs.glyph_key(glyph, 2, scale);
                let Some(bitmap) = fs.rasterize(glyph, 2, scale) else {
                    continue;
                };
                if let Some(old) = seen.insert(key, bitmap.clone()) {
                    assert_eq!(old, bitmap, "{glyph:?} at {} pt × {scale}", fs.size());
                }
            }
        };
        // The same pixel size reached through the font size and through
        // text scaling rounds cells differently: the keys must differ.
        for (size, scale) in [
            (11.0, 2.0),
            (22.0, 1.0),
            (11.0, 2.0),
            (13.0, 2.0),
            (26.0, 1.0),
        ] {
            fs.set_size(size);
            check(&mut fs, scale);
        }
        // Scales that round to the same 1/1024 share keys and bitmaps.
        check(&mut fs, 2.0 / 3.0);
        check(&mut fs, 0.666_667);
        // A reconfiguration renews every key.
        let before = fs.glyph_key(glyphs[0], 1, 1.0);
        let spec = FontSpec {
            thicken: 1.0,
            ..fs.spec().clone()
        };
        fs.reconfigure(&spec).unwrap();
        assert_ne!(fs.glyph_key(glyphs[0], 1, 1.0), before);
        check(&mut fs, 1.0);
    }

    #[test]
    fn colr_v1_glyphs_are_colour_bitmaps_fitted_to_two_cells() {
        use crate::discovery::{DiscoveryOptions, FontIndex};
        let path = crate::colr::tests::TEST_FONT_PATH.into();
        let index = FontIndex::load(&DiscoveryOptions::files_only([path]));
        let mut fs =
            FontSystem::with_index(std::sync::Arc::new(index), &FontSpec::default(), 2.0).unwrap();
        // A red to blue gradient (COLRv1 only: swash draws it as a plain
        // outline mask).
        let g = fs.resolve_char('\u{F0101}', Style::Regular);
        assert!(g.face().is_some_and(|f| fs.is_color_face(f)), "{g:?}");
        for scale in [1.0, 3.0] {
            let m = fs.metrics().scaled(scale);
            let b = fs.rasterize(g, 2, scale).expect("a bitmap");
            assert_eq!(b.kind, BitmapKind::Color, "{b:?}");
            assert!(
                b.width <= 2 * m.cell_width && b.height <= m.cell_height,
                "{b:?}"
            );
            assert!(b.left >= 0 && b.left as u32 + b.width <= 2 * m.cell_width);
            let red = b.data.chunks(4).any(|p| p[0] > 200 && p[2] < 60);
            let blue = b.data.chunks(4).any(|p| p[2] > 200 && p[0] < 60);
            assert!(red && blue, "{b:?}");
        }
    }

    #[test]
    fn huge_glyphs_are_refused_not_allocated() {
        let spec = FontSpec {
            size: 512.0,
            ..FontSpec::default()
        };
        let Some(mut fs) = system(&spec, 16.0) else {
            return;
        };
        let h = fs.glyph_for_char('H', Style::Regular).glyph;
        let emoji = fs.resolve_char('😀', Style::Regular);
        for glyph in [h, emoji, GlyphRef::Builtin('█'), GlyphRef::Tofu] {
            assert!(fs.rasterize(glyph, 8, 16.0).is_none(), "{glyph:?}");
        }
        // Large but sane text still renders: 72 pt, Retina, 7× text size.
        let spec = FontSpec {
            size: 72.0,
            ..FontSpec::default()
        };
        fs.reconfigure(&spec).unwrap();
        fs.set_scale_factor(2.0);
        let h = fs.glyph_for_char('H', Style::Regular).glyph;
        for glyph in [h, GlyphRef::Builtin('█'), GlyphRef::Tofu] {
            assert!(fs.rasterize(glyph, 2, 7.0).is_some(), "{glyph:?}");
        }
    }
}
