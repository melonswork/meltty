//! A drawn menu ([`DrawnMenu`]): a box per open level, over everything
//! else, in the theme's colours like the command palette: the
//! highlighted row in a band, check marks at the left, titles (dim when
//! they cannot be chosen, headers too), the keys as chips and an arrow
//! for submenus at the right, separators as lines.

use meltty_render::{AtlasReset, Color, Layer, Quad, Rect, Scene};
use meltty_term::Rgb;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::cells::{CellPainter, GlyphInst, rgb};
use super::command_palette::PaletteColors;
use super::overlay::{cells, head, mix};
use crate::menu::Item;
use crate::menu::drawn::{
    CHIP_GAP_PT, CHIP_PAD_PT, DrawnMenu, Geometry, Level, MARK_COLS, PAD_PT, RADIUS_PT, chips_width,
};

/// A menu as drawn.
#[derive(Debug, Clone)]
pub struct MenuPaint<'a> {
    /// The menu and where its levels are.
    pub menu: &'a DrawnMenu,
    /// In which colours (the palette's).
    pub colors: PaletteColors,
}

/// The colours of the parts.
#[derive(Debug, Clone, Copy)]
struct Shades {
    fill: Rgb,
    border: Rgb,
    text: Rgb,
    dim: Rgb,
    chip: Rgb,
    highlight: Rgb,
    highlight_text: Rgb,
    scrollbar: Rgb,
}

impl Shades {
    fn new(c: &PaletteColors) -> Shades {
        let (bg, fg) = (c.background, c.foreground);
        let fill = mix(bg, fg, 0.06);
        Shades {
            fill,
            border: mix(bg, fg, 0.22),
            text: fg,
            dim: mix(fill, fg, 0.5),
            chip: mix(fill, fg, 0.1),
            highlight: mix(fill, fg, 0.15),
            highlight_text: fg,
            scrollbar: mix(fill, fg, 0.28),
        }
    }
}

/// Layers of the shadow under a box, a point apart.
const SHADOW_STEPS: usize = 7;

/// Opacity each shadow layer adds, out of 255.
const SHADOW_ALPHA: u8 = 5;

/// Draw `paint`'s menu: the root first, each submenu over its parent,
/// each in a layer of its own over everything before (a submenu that
/// flips over its parent's parent hides its text too).
pub fn paint_menu(
    scene: &mut Scene,
    painter: &mut CellPainter<'_>,
    paint: &MenuPaint<'_>,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    let shades = Shades::new(&paint.colors);
    let menu = paint.menu;
    let g = menu.geometry();
    for level in menu.levels() {
        let mut layer = scene.layer(None);
        paint_level(&mut layer, painter, menu, level, g, &shades, glyphs)?;
    }
    Ok(())
}

/// One box with its rows.
fn paint_level(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    menu: &DrawnMenu,
    level: &Level,
    g: &Geometry,
    shades: &Shades,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    let rect = level.rect;
    let radius = g.px(RADIUS_PT);
    let thickness = g.px(1.0).max(1.0);
    paint_shadow(layer, rect, radius, g);
    layer.background_quad(
        Quad::new(rect, rgb(shades.fill))
            .with_border(thickness, rgb(shades.border))
            .with_corner_radius(radius),
    );
    let items = menu.items(level);
    let (cw, ch) = g.cell;
    let pad = g.px(PAD_PT);
    let mark_w = MARK_COLS as f32 * cw;
    let text_x = rect.x + pad + mark_w;
    let right = rect.right() - pad;
    for (i, row) in level.rows(g) {
        let Some(item) = items.get(i) else { continue };
        let top = (row.y + (row.height - ch) / 2.0).round();
        let highlighted = level.highlighted == Some(i);
        if highlighted {
            let inset = g.px(5.0);
            layer.background_quad(
                Quad::new(
                    Rect::new(row.x + inset, row.y, row.width - 2.0 * inset, row.height),
                    rgb(shades.highlight),
                )
                .with_corner_radius(g.px(5.0)),
            );
        }
        let text = if !item.is_enabled() {
            shades.dim
        } else if highlighted {
            shades.highlight_text
        } else {
            shades.text
        };
        match item {
            Item::Separator => {
                let inset = g.px(10.0);
                let y = (row.y + row.height / 2.0).floor();
                layer.background(
                    Rect::new(row.x + inset, y, row.width - 2.0 * inset, thickness),
                    rgb(shades.border),
                );
            }
            Item::Header(title) => {
                let cols = ((right - (rect.x + pad)) / cw).floor().max(0.0) as usize;
                paint_text(
                    layer,
                    painter,
                    glyphs,
                    (rect.x + pad, top),
                    &head(title, cols),
                    shades.dim,
                )?;
            }
            Item::Entry(entry) => {
                if entry.checked == Some(true) {
                    paint_text(layer, painter, glyphs, (rect.x + pad, top), "✓", text)?;
                }
                // The chips, if they leave the title room.
                let chips = chips_width(&entry.keys, g);
                let room = right - mark_w - text_x;
                let show_chips = chips > 0.0 && room - chips >= 10.0 * cw;
                let title_room = if show_chips { room - chips - cw } else { room };
                let cols = (title_room / cw).floor().max(0.0) as usize;
                paint_text(
                    layer,
                    painter,
                    glyphs,
                    (text_x, top),
                    &head(&entry.title, cols),
                    text,
                )?;
                if show_chips {
                    let chip_pad = g.px(CHIP_PAD_PT);
                    let gap = g.px(CHIP_GAP_PT);
                    let mut x = right - mark_w - chips + gap;
                    for key in &entry.keys {
                        let width = cells(key) as f32 * cw + 2.0 * chip_pad;
                        let chip = Rect::new(x, top - g.px(1.0), width, ch + g.px(2.0));
                        layer.background_quad(
                            Quad::new(chip, rgb(shades.chip)).with_corner_radius(g.px(4.0)),
                        );
                        paint_text(layer, painter, glyphs, (x + chip_pad, top), key, shades.dim)?;
                        x += width + gap;
                    }
                }
            }
            Item::Submenu(sub) => {
                let cols = ((right - mark_w - text_x) / cw).floor().max(0.0) as usize;
                paint_text(
                    layer,
                    painter,
                    glyphs,
                    (text_x, top),
                    &head(&sub.title, cols),
                    text,
                )?;
                let arrow_x = right - mark_w + ((mark_w - cw) / 2.0).round();
                paint_text(layer, painter, glyphs, (arrow_x, top), "›", text)?;
            }
        }
    }
    paint_scrollbar(layer, level, g, shades);
    Ok(())
}

/// A soft shadow: rounded boxes growing outwards, a bit lower.
fn paint_shadow(layer: &mut Layer<'_>, rect: Rect, radius: f32, g: &Geometry) {
    let step = g.px(1.0).max(1.0);
    let drop = g.px(2.0);
    for i in (1..=SHADOW_STEPS).rev() {
        let grow = i as f32 * step;
        let r = Rect::new(
            rect.x - grow,
            rect.y - grow + drop,
            rect.width + 2.0 * grow,
            rect.height + 2.0 * grow,
        );
        layer.background_quad(
            Quad::new(r, Color::rgba(0, 0, 0, SHADOW_ALPHA)).with_corner_radius(radius + grow),
        );
    }
}

/// A thin bar at the right of a level that scrolls: where its rows are.
fn paint_scrollbar(layer: &mut Layer<'_>, level: &Level, g: &Geometry, s: &Shades) {
    let total = level.len();
    if level.shown >= total || total == 0 {
        return;
    }
    let width = g.px(3.0).max(1.0);
    let track = Rect::new(
        level.rect.x,
        level.rect.y + g.px(6.0),
        level.rect.width,
        level.rect.height - 2.0 * g.px(6.0),
    );
    let height = (track.height * level.shown as f32 / total as f32).max(g.px(16.0));
    let span = track.height - height;
    let last_first = (total - level.shown) as f32;
    let y = track.y + span * (level.first as f32 / last_first).min(1.0);
    let x = level.rect.right() - g.px(3.5) - width / 2.0;
    layer.background_quad(
        Quad::new(Rect::new(x, y, width, height), rgb(s.scrollbar)).with_corner_radius(width / 2.0),
    );
}

/// Lay out `text` in `color` from `origin` (pixels).
fn paint_text(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    glyphs: &mut Vec<GlyphInst>,
    origin: (f32, f32),
    text: &str,
    color: Rgb,
) -> Result<(), AtlasReset> {
    glyphs.clear();
    let mut col = 0;
    for g in text.graphemes(true) {
        let width = g.width().clamp(1, 2);
        painter.cluster_glyphs(g, col, width as u8, color, glyphs)?;
        col += width;
    }
    for g in glyphs.iter() {
        layer.glyph(origin.0 + g.x, origin.1 + g.y, g.glyph, g.color);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::contrast;

    #[test]
    fn text_stays_readable_on_the_highlight_in_light_and_dark_themes() {
        let ratio = |a: Rgb, b: Rgb| {
            let (a, b) = (contrast::luminance(a), contrast::luminance(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        for (bg, fg) in [
            (Rgb::new(0x1e, 0x1e, 0x2e), Rgb::new(0xcd, 0xd6, 0xf4)),
            (Rgb::new(0xff, 0xff, 0xff), Rgb::new(0x20, 0x20, 0x20)),
        ] {
            let shades = Shades::new(&PaletteColors {
                background: bg,
                foreground: fg,
                accent: fg,
                selection: fg,
            });
            assert!(ratio(shades.highlight_text, shades.highlight) > 4.5);
            assert!(ratio(shades.text, shades.fill) > 4.5);
            assert!(ratio(shades.dim, shades.fill) > 2.0);
        }
    }
}
