//! Drawing for the settings window: its colours (from the theme), its
//! font (the platform's interface font, laid out by advances) and a
//! display list of quads and text in physical pixels, turned into a
//! render [`Scene`] at the end of a frame.
//!
//! The display list is made of planes, each optionally clipped and drawn
//! over the ones before (the page, the sidebar, a popup). Within a plane
//! quads are under text and overlays (focus rings) over it, as in every
//! render layer.

use std::sync::Arc;

use meltty_config::{Colors, Rgb};
use meltty_font::{FontError, FontIndex, FontSpec, ShapedRun, Style};
use meltty_render::{AtlasGlyph, AtlasReset, ClipRect, Color, Quad, Rect, Renderer, Scene};

use crate::paint::fonts::Fonts;

/// Interface text size in logical pixels (13 pt on macOS).
const UI_TEXT_PX: f32 = 13.0;

/// The ellipsis drawn where text is cut.
const ELLIPSIS: &str = "…";

/// The settings window's colours, derived from the terminal theme.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    /// The page.
    pub background: Color,
    /// The sidebar.
    pub sidebar: Color,
    /// Text.
    pub text: Color,
    /// Descriptions and secondary text.
    pub dim: Color,
    /// Placeholders and disabled things.
    pub faint: Color,
    /// Lines between rows, borders of controls.
    pub border: Color,
    /// The fill of fields and buttons.
    pub control: Color,
    /// Under the pointer.
    pub hover: Color,
    /// The selected sidebar entry or list item.
    pub selected: Color,
    /// Switches that are on, the focus ring, the modified mark.
    pub accent: Color,
    /// Text on the accent colour.
    pub on_accent: Color,
    /// Errors.
    pub error: Color,
    /// Behind an error banner.
    pub error_fill: Color,
    /// Popups.
    pub popup: Color,
    /// The background is light.
    pub light: bool,
}

impl Palette {
    /// Colours for a window showing `colors`.
    pub fn new(colors: &Colors) -> Palette {
        let bg = colors.background;
        let fg = colors.foreground;
        let light = bg.relative_luminance() > 0.4;
        // Pick the ANSI colour that stands out more on this background.
        let pick = |a: Rgb, b: Rgb| {
            if a.contrast_ratio(bg) >= b.contrast_ratio(bg) {
                a
            } else {
                b
            }
        };
        let accent = pick(colors.normal.blue, colors.bright.blue);
        let error = pick(colors.normal.red, colors.bright.red);
        let sidebar = if colors.tab_bar.background == bg {
            bg.mix(fg, 0.04)
        } else {
            colors.tab_bar.background
        };
        let on_accent = if accent.relative_luminance() > 0.45 {
            Rgb::new(0, 0, 0)
        } else {
            Rgb::new(0xff, 0xff, 0xff)
        };
        let popup = if light { bg } else { bg.mix(fg, 0.07) };
        Palette {
            background: color(bg),
            sidebar: color(sidebar),
            text: color(fg),
            dim: color(fg.mix(bg, 0.38)),
            faint: color(fg.mix(bg, 0.6)),
            border: color(fg.mix(bg, 0.84)),
            control: color(bg.mix(fg, if light { 0.035 } else { 0.07 })),
            hover: color(bg.mix(fg, if light { 0.05 } else { 0.08 })),
            selected: color(bg.mix(accent, 0.22)),
            accent: color(accent),
            on_accent: color(on_accent),
            error: color(error),
            error_fill: color(bg.mix(error, 0.16)),
            popup: color(popup),
            light,
        }
    }
}

/// A config colour as a render colour.
pub fn color(c: Rgb) -> Color {
    Color::rgb(c.r, c.g, c.b)
}

/// Mix two colours (`t = 0`: `a`), alpha included.
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color::rgba(
        lerp(a.r, b.r),
        lerp(a.g, b.g),
        lerp(a.b, b.b),
        lerp(a.a, b.a),
    )
}

/// The sizes and weights of interface text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextStyle {
    /// Row titles, controls, the sidebar.
    Body,
    /// Body text in bold.
    Strong,
    /// Descriptions under row titles.
    Small,
    /// Section headers.
    Heading,
    /// The page title.
    Title,
}

impl TextStyle {
    /// Size relative to body text.
    fn factor(self) -> f32 {
        match self {
            TextStyle::Body | TextStyle::Strong => 1.0,
            TextStyle::Small => 0.88,
            TextStyle::Heading => 0.92,
            TextStyle::Title => 1.6,
        }
    }

    fn style(self) -> Style {
        match self {
            TextStyle::Body | TextStyle::Small => Style::Regular,
            TextStyle::Strong | TextStyle::Heading | TextStyle::Title => Style::Bold,
        }
    }
}

/// The settings window's font: the platform's interface font (else the
/// terminal font), in proportional layout.
#[derive(Debug)]
pub struct UiFont {
    fonts: Fonts,
    scale: f32,
    /// The family in use, for the log.
    pub family: String,
}

impl UiFont {
    /// The interface font at `scale` physical pixels per logical pixel,
    /// from `index`; `fallback` (the terminal font) when the platform's
    /// is not installed.
    pub fn new(
        index: Arc<FontIndex>,
        fallback: &FontSpec,
        scale: f32,
    ) -> Result<UiFont, FontError> {
        let family = index
            .ui_family()
            .map(str::to_owned)
            .or_else(|| fallback.family.clone());
        let spec = FontSpec {
            family: family.clone(),
            size: points(UI_TEXT_PX),
            fallback: fallback.fallback.clone(),
            font_dirs: fallback.font_dirs.clone(),
            ..FontSpec::default()
        };
        let mut fonts = Fonts::new(Some(index), &spec, scale)?;
        fonts.system_mut().set_proportional(true);
        Ok(UiFont {
            fonts,
            scale,
            family: family.unwrap_or_default(),
        })
    }

    /// Physical pixels per logical pixel.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The font index the font comes from.
    pub fn index(&self) -> &Arc<FontIndex> {
        self.fonts.index()
    }

    /// Change the display scale factor.
    pub fn set_scale_factor(&mut self, scale: f32) {
        self.fonts.set_scale_factor(scale);
        self.scale = scale;
    }

    /// The height of a line of `style` text, physical pixels.
    pub fn line_height(&self, style: TextStyle) -> f32 {
        (self.fonts.metrics().cell_height as f32 * style.factor()).round()
    }

    /// Where the baseline is below the top of a line of `style` text.
    fn baseline(&self, style: TextStyle) -> f32 {
        (self.fonts.metrics().baseline as f32 * style.factor()).round()
    }

    fn run(&mut self, text: &str, style: TextStyle) -> ShapedRun {
        self.fonts.system_mut().shape_run(text, style.style())
    }

    /// The width of `text` in `style`, physical pixels.
    pub fn width(&mut self, text: &str, style: TextStyle) -> f32 {
        let f = style.factor();
        self.run(text, style).iter().map(|g| g.advance * f).sum()
    }

    /// The x offset of every caret position in `text` (cluster starts and
    /// the end), as `(byte offset, x)` in order.
    pub fn carets(&mut self, text: &str, style: TextStyle) -> Vec<(usize, f32)> {
        let f = style.factor();
        let mut out: Vec<(usize, f32)> = Vec::new();
        let mut pen = 0.0;
        for g in self.run(text, style).iter() {
            let at = g.cluster as usize;
            if out.last().is_none_or(|&(b, _)| b < at) {
                out.push((at, pen));
            }
            pen += g.advance * f;
        }
        out.push((text.len(), pen));
        out
    }

    /// The atlas entry of a glyph of `style` text.
    fn glyph(
        &mut self,
        renderer: &mut Renderer,
        glyph: meltty_font::GlyphRef,
        style: TextStyle,
    ) -> Result<Option<AtlasGlyph>, AtlasReset> {
        let f = style.factor();
        if f == 1.0 {
            self.fonts.glyph(renderer, glyph, 1)
        } else {
            self.fonts.scaled_glyph(renderer, glyph, 1, f)
        }
    }
}

/// The text size in points that makes `px` logical pixels.
fn points(px: f32) -> f32 {
    // Fonts are sized in points; Linux has 96 pixels per inch, macOS 72.
    if cfg!(target_os = "linux") {
        px * 72.0 / 96.0
    } else {
        px
    }
}

#[derive(Debug, Clone, Copy)]
struct GlyphPrim {
    x: f32,
    y: f32,
    glyph: AtlasGlyph,
    color: Color,
    clip: Option<Rect>,
}

#[derive(Debug, Default)]
struct Plane {
    clip: Option<Rect>,
    quads: Vec<Quad>,
    glyphs: Vec<GlyphPrim>,
    overlays: Vec<Quad>,
}

/// A frame being drawn: planes of quads and text.
#[derive(Debug, Default)]
pub struct Canvas {
    planes: Vec<Plane>,
}

/// How to draw a piece of text.
#[derive(Debug, Clone, Copy)]
pub struct TextOpts {
    /// Size and weight.
    pub style: TextStyle,
    /// Colour.
    pub color: Color,
    /// Cut with an ellipsis beyond this width.
    pub max_width: Option<f32>,
    /// Draw only what is inside this rectangle.
    pub clip: Option<Rect>,
}

impl TextOpts {
    /// `style` text in `color`, uncut.
    pub fn new(style: TextStyle, color: Color) -> TextOpts {
        TextOpts {
            style,
            color,
            max_width: None,
            clip: None,
        }
    }

    /// The same, cut at `width`.
    #[must_use]
    pub fn max_width(self, width: f32) -> TextOpts {
        TextOpts {
            max_width: Some(width),
            ..self
        }
    }

    /// The same, clipped to `rect`.
    #[must_use]
    pub fn clip(self, rect: Rect) -> TextOpts {
        TextOpts {
            clip: Some(rect),
            ..self
        }
    }
}

impl Canvas {
    /// Start over, keeping allocations.
    pub fn clear(&mut self) {
        self.planes.clear();
    }

    /// Start a plane drawn over everything so far, clipped to `clip`.
    pub fn plane(&mut self, clip: Option<Rect>) {
        self.planes.push(Plane {
            clip,
            ..Plane::default()
        });
    }

    fn current(&mut self) -> &mut Plane {
        if self.planes.is_empty() {
            self.plane(None);
        }
        let last = self.planes.len() - 1;
        &mut self.planes[last]
    }

    /// A filled rectangle.
    pub fn rect(&mut self, rect: Rect, color: Color) {
        self.quad(Quad::new(rect, color));
    }

    /// A quad under the text of the plane.
    pub fn quad(&mut self, quad: Quad) {
        self.current().quads.push(quad);
    }

    /// A quad over the text of the plane.
    pub fn overlay(&mut self, quad: Quad) {
        self.current().overlays.push(quad);
    }

    /// Text with its line box's top-left corner at `(x, top)`. Returns
    /// the width drawn.
    pub fn text(
        &mut self,
        font: &mut UiFont,
        renderer: &mut Renderer,
        x: f32,
        top: f32,
        text: &str,
        opts: TextOpts,
    ) -> Result<f32, AtlasReset> {
        let style = opts.style;
        let f = style.factor();
        let baseline = top + font.baseline(style);
        let run = font.run(text, style);
        let total: f32 = run.iter().map(|g| g.advance * f).sum();
        let (end, cut) = match opts.max_width {
            Some(max) if total > max + 0.5 => {
                let room = max - font.width(ELLIPSIS, style);
                let mut pen = 0.0;
                let mut end = 0;
                for (i, g) in run.iter().enumerate() {
                    if pen + g.advance * f > room {
                        break;
                    }
                    pen += g.advance * f;
                    end = i + 1;
                }
                // Not in the middle of a cluster.
                while end > 0 && end < run.len() && run[end].cluster == run[end - 1].cluster {
                    end -= 1;
                }
                (end, true)
            }
            _ => (run.len(), false),
        };
        let mut pen = x;
        for g in &run[..end] {
            if let Some(glyph) = font.glyph(renderer, g.glyph, style)? {
                self.current().glyphs.push(GlyphPrim {
                    x: pen + g.x * f,
                    y: baseline - g.y * f,
                    glyph,
                    color: opts.color,
                    clip: opts.clip,
                });
            }
            pen += g.advance * f;
        }
        if cut {
            let opts = TextOpts {
                max_width: None,
                ..opts
            };
            pen += self.text(font, renderer, pen, top, ELLIPSIS, opts)?;
        }
        Ok(pen - x)
    }

    /// Put the display list into `scene`, cleared to `clear`, for a
    /// target of `width` × `height` pixels.
    pub fn to_scene(&self, scene: &mut Scene, clear: Color, width: u32, height: u32) {
        scene.clear(clear);
        for plane in &self.planes {
            let clip = match plane.clip {
                Some(rect) => match ClipRect::enclosing(rect).clamp_to(width, height) {
                    Some(clip) => Some(clip),
                    None => continue,
                },
                None => None,
            };
            let mut layer = scene.layer(clip);
            for &q in &plane.quads {
                layer.background_quad(q);
            }
            for g in &plane.glyphs {
                match g.clip {
                    Some(clip) => layer.glyph_clipped(g.x, g.y, g.glyph, g.color, clip),
                    None => layer.glyph(g.x, g.y, g.glyph, g.color),
                }
            }
            for &q in &plane.overlays {
                layer.overlay_quad(q);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meltty_config::{Config, Platform};

    #[test]
    fn palettes_follow_the_theme() {
        let dark = Palette::new(&Config::default_for(Platform::Linux).colors);
        assert!(!dark.light);
        let mut colors = Config::default_for(Platform::Linux).colors;
        colors.background = Rgb::new(0xfa, 0xfa, 0xfa);
        colors.foreground = Rgb::new(0x20, 0x20, 0x20);
        let light = Palette::new(&colors);
        assert!(light.light);
        assert_eq!(light.background, Color::rgb(0xfa, 0xfa, 0xfa));
        // Descriptions are between text and background.
        let lum = |c: Color| u32::from(c.r) + u32::from(c.g) + u32::from(c.b);
        assert!(lum(light.dim) > lum(light.text) && lum(light.dim) < lum(light.background));
    }

    #[test]
    fn mixing_colours() {
        let a = Color::rgba(0, 0, 0, 0);
        let b = Color::rgba(200, 100, 50, 255);
        assert_eq!(mix(a, b, 0.0), a);
        assert_eq!(mix(a, b, 1.0), b);
        assert_eq!(mix(a, b, 0.5), Color::rgba(100, 50, 25, 128));
        assert_eq!(mix(a, b, 7.0), b, "clamped");
    }

    #[test]
    fn linux_points_are_smaller() {
        let p = points(13.0);
        if cfg!(target_os = "linux") {
            assert_eq!(p, 9.75);
        } else {
            assert_eq!(p, 13.0);
        }
    }

    #[test]
    fn planes_become_clipped_layers() {
        let mut canvas = Canvas::default();
        canvas.rect(Rect::new(0.0, 0.0, 10.0, 10.0), Color::WHITE);
        canvas.plane(Some(Rect::new(5.0, 5.0, 10.0, 10.0)));
        canvas.rect(Rect::new(0.0, 0.0, 4.0, 4.0), Color::BLACK);
        canvas.overlay(Quad::new(Rect::new(0.0, 0.0, 4.0, 4.0), Color::BLACK));
        // Entirely outside the target: dropped.
        canvas.plane(Some(Rect::new(500.0, 500.0, 10.0, 10.0)));
        canvas.rect(Rect::new(500.0, 500.0, 4.0, 4.0), Color::BLACK);
        let mut scene = Scene::new();
        canvas.to_scene(&mut scene, Color::BLACK, 100, 100);
        assert_eq!(scene.layer_count(), 2);
        assert_eq!(scene.quad_count(), 3);
        canvas.clear();
        canvas.to_scene(&mut scene, Color::BLACK, 100, 100);
        assert_eq!(scene.layer_count(), 0);
    }
}
