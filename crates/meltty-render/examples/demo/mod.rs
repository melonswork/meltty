//! The test scene shared by the `window` and `offscreen` examples: three
//! panes of coloured cells and text drawn with synthetic glyphs (a 5×7
//! pixel font, anti-aliased), a colour "emoji", a gradient image below and
//! above text, and minimal chrome: tabs with a progress bar, split
//! dividers and a search box with rounded corners and a border.

use meltty_render::{
    AtlasReset, ClipRect, Color, GlyphBitmap, GlyphFormat, ImageData, ImageQuad, Layer, Quad, Rect,
    Renderer, Scene,
};

/// The 5×7 font: one byte per row, bit 4 is the leftmost pixel.
fn font_rows(c: char) -> Option<[u8; 7]> {
    let rows = match c {
        'A' => [0x0e, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11],
        'B' => [0x1e, 0x11, 0x11, 0x1e, 0x11, 0x11, 0x1e],
        'C' => [0x0e, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0e],
        'D' => [0x1e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1e],
        'E' => [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x1f],
        'F' => [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x10],
        'G' => [0x0e, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0f],
        'H' => [0x11, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11],
        'I' => [0x0e, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0e],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0c],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1f],
        'M' => [0x11, 0x1b, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11],
        'O' => [0x0e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e],
        'P' => [0x1e, 0x11, 0x11, 0x1e, 0x10, 0x10, 0x10],
        'Q' => [0x0e, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0d],
        'R' => [0x1e, 0x11, 0x11, 0x1e, 0x14, 0x12, 0x11],
        'S' => [0x0f, 0x10, 0x10, 0x0e, 0x01, 0x01, 0x1e],
        'T' => [0x1f, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0a, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0a],
        'X' => [0x11, 0x11, 0x0a, 0x04, 0x0a, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x11, 0x0a, 0x04, 0x04, 0x04],
        'Z' => [0x1f, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1f],
        '0' => [0x0e, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0e],
        '1' => [0x04, 0x0c, 0x04, 0x04, 0x04, 0x04, 0x0e],
        '2' => [0x0e, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1f],
        '3' => [0x1f, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0e],
        '4' => [0x02, 0x06, 0x0a, 0x12, 0x1f, 0x02, 0x02],
        '5' => [0x1f, 0x10, 0x1e, 0x01, 0x01, 0x11, 0x0e],
        '6' => [0x06, 0x08, 0x10, 0x1e, 0x11, 0x11, 0x0e],
        '7' => [0x1f, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0e, 0x11, 0x11, 0x0e, 0x11, 0x11, 0x0e],
        '9' => [0x0e, 0x11, 0x11, 0x0f, 0x01, 0x02, 0x0c],
        '-' => [0x00, 0x00, 0x00, 0x1f, 0x00, 0x00, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0c, 0x0c],
        ':' => [0x00, 0x0c, 0x0c, 0x00, 0x0c, 0x0c, 0x00],
        '$' => [0x04, 0x0f, 0x14, 0x0e, 0x05, 0x1e, 0x04],
        '>' => [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08],
        '/' => [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10],
        '%' => [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1f],
        '=' => [0x00, 0x00, 0x1f, 0x00, 0x1f, 0x00, 0x00],
        '#' => [0x0a, 0x0a, 0x1f, 0x0a, 0x1f, 0x0a, 0x0a],
        '~' => [0x00, 0x00, 0x08, 0x15, 0x02, 0x00, 0x00],
        _ => return None,
    };
    Some(rows)
}

/// Rasterizes a 5×7 font character as a coverage mask: the pixel grid is
/// scaled by a non-integer factor and supersampled 4×4, so edges get
/// anti-aliased coverage like real glyphs.
fn rasterize(rows: [u8; 7], scale: f32, out: &mut Vec<u8>) -> (u32, u32) {
    let w = (5.0 * scale).ceil() as u32;
    let h = (7.0 * scale).ceil() as u32;
    out.clear();
    for py in 0..h {
        for px in 0..w {
            let mut hits = 0;
            for sy in 0..4 {
                for sx in 0..4 {
                    let fx = ((px as f32 + (sx as f32 + 0.5) / 4.0) / scale) as usize;
                    let fy = ((py as f32 + (sy as f32 + 0.5) / 4.0) / scale) as usize;
                    if fx < 5 && fy < 7 && rows[fy] & (0x10 >> fx) != 0 {
                        hits += 1;
                    }
                }
            }
            out.push((hits * 255 / 16) as u8);
        }
    }
    (w, h)
}

/// A smiling disc: premultiplied RGBA with an anti-aliased edge.
fn emoji(size: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    let r = size as f32 / 2.0;
    for y in 0..size {
        for x in 0..size {
            let (dx, dy) = (x as f32 + 0.5 - r, y as f32 + 0.5 - r);
            let d = (dx * dx + dy * dy).sqrt();
            let alpha = (r - 0.5 - d + 0.5).clamp(0.0, 1.0);
            let t = (d / r).min(1.0);
            let mut rgb = [1.0, 0.85 - 0.25 * t, 0.2 - 0.15 * t];
            let eye = |ex: f32| ((dx - ex * r).powi(2) + (dy + 0.25 * r).powi(2)).sqrt() < 0.12 * r;
            let smile = dy > 0.1 * r && (d - 0.55 * r).abs() < 0.07 * r;
            if eye(-0.35) || eye(0.35) || smile {
                rgb = [0.35, 0.2, 0.05];
            }
            for c in rgb {
                out.push((c * alpha * 255.0).round() as u8);
            }
            out.push((alpha * 255.0).round() as u8);
        }
    }
    out
}

/// A hue × brightness gradient with a transparent rounded vignette,
/// straight alpha (like decoded PNGs).
fn gradient(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let hue = x as f32 / width as f32 * 6.0;
            let value = 1.0 - 0.6 * y as f32 / height as f32;
            let f = hue.fract();
            let rgb = match hue as u32 {
                0 => [1.0, f, 0.0],
                1 => [1.0 - f, 1.0, 0.0],
                2 => [0.0, 1.0, f],
                3 => [0.0, 1.0 - f, 1.0],
                4 => [f, 0.0, 1.0],
                _ => [1.0, 0.0, 1.0 - f],
            };
            // Fade out towards the corners.
            let (u, v) = (
                x as f32 / width as f32 * 2.0 - 1.0,
                y as f32 / height as f32 * 2.0 - 1.0,
            );
            let alpha = (1.6 - (u.powi(4) + v.powi(4)).sqrt() * 1.2).clamp(0.0, 1.0);
            for c in rgb {
                out.push((c * value * 255.0) as u8);
            }
            out.push((alpha * 255.0) as u8);
        }
    }
    out
}

const GRADIENT: u64 = 1;
const GRADIENT_SIZE: (u32, u32) = (256, 128);

/// Glyph keys: character, pixel size and kind.
fn glyph_key(c: char, cell_height: u32, color: bool) -> u64 {
    u64::from(c) | u64::from(cell_height) << 32 | u64::from(color) << 63
}

const BG: Color = Color::rgb(0x1e, 0x1e, 0x2e);
const FG: Color = Color::rgb(0xcd, 0xd6, 0xf4);
const DIM: Color = Color::rgb(0x6c, 0x70, 0x86);
const ANSI: [Color; 8] = [
    Color::rgb(0x45, 0x47, 0x5a),
    Color::rgb(0xf3, 0x8b, 0xa8),
    Color::rgb(0xa6, 0xe3, 0xa1),
    Color::rgb(0xf9, 0xe2, 0xaf),
    Color::rgb(0x89, 0xb4, 0xfa),
    Color::rgb(0xf5, 0xc2, 0xe7),
    Color::rgb(0x94, 0xe2, 0xd5),
    Color::rgb(0xba, 0xc2, 0xde),
];

/// Cell metrics in physical pixels.
#[derive(Clone, Copy)]
struct Cells {
    width: f32,
    height: f32,
    baseline: f32,
    height_px: u32,
}

/// The demo scene and the data it uploads.
pub struct Demo {
    gradient: Vec<u8>,
    scratch: Vec<u8>,
    /// Window background opacity.
    pub opacity: f32,
}

impl Demo {
    pub fn new() -> Demo {
        Demo {
            gradient: gradient(GRADIENT_SIZE.0, GRADIENT_SIZE.1),
            scratch: Vec::new(),
            opacity: 1.0,
        }
    }

    /// Builds the scene for a `width × height` target at `scale` physical
    /// pixels per logical pixel, rebuilding once if the glyph atlas resets.
    pub fn build(
        &mut self,
        renderer: &mut Renderer,
        scene: &mut Scene,
        width: u32,
        height: u32,
        scale: f32,
    ) {
        for _ in 0..2 {
            match self.try_build(renderer, scene, width, height, scale) {
                Ok(()) => return,
                Err(AtlasReset) => continue,
            }
        }
    }

    fn try_build(
        &mut self,
        renderer: &mut Renderer,
        scene: &mut Scene,
        width: u32,
        height: u32,
        scale: f32,
    ) -> Result<(), AtlasReset> {
        let (w, h) = (width as f32, height as f32);
        let px = |v: f32| (v * scale).round();
        let cells = Cells {
            width: px(9.0),
            height: px(18.0),
            baseline: px(14.0),
            height_px: px(18.0) as u32,
        };
        scene.clear(BG.with_opacity(self.opacity));
        let gradient = &self.gradient;
        renderer.image(GRADIENT, || {
            Some(ImageData {
                width: GRADIENT_SIZE.0,
                height: GRADIENT_SIZE.1,
                pixels: gradient,
                premultiplied: false,
            })
        });

        let tab_bar = px(30.0);
        let divider = px(1.0).max(1.0);
        let split_x = (w * 0.55).round();
        let split_y = (tab_bar + (h - tab_bar) * 0.5).round();
        let left = Rect::from_edges(0.0, tab_bar, split_x, h);
        let top_right = Rect::from_edges(split_x + divider, tab_bar, w, split_y);
        let bottom_right = Rect::from_edges(split_x + divider, split_y + divider, w, h);

        self.left_pane(renderer, scene, left, cells, scale)?;
        self.image_pane(renderer, scene, top_right, cells, scale)?;
        self.colour_pane(renderer, scene, bottom_right, cells, scale)?;

        // Window-level chrome.
        let mut ui = scene.ui_layer();
        ui.background(Rect::new(split_x, tab_bar, divider, h - tab_bar), DIM);
        ui.background(Rect::new(split_x, split_y, w - split_x, divider), DIM);
        ui.background(
            Rect::new(0.0, 0.0, w, tab_bar),
            Color::rgb(0x18, 0x18, 0x25),
        );
        let tab_w = px(150.0);
        let titles = ["ZSH", "CARGO BUILD", "VIM"];
        for (i, title) in titles.iter().enumerate() {
            let tab = Rect::new(
                px(6.0) + i as f32 * (tab_w + px(4.0)),
                px(4.0),
                tab_w,
                px(22.0),
            );
            let active = i == 1;
            let fill = if active {
                Color::rgb(0x31, 0x32, 0x44)
            } else {
                Color::rgb(0x24, 0x24, 0x36)
            };
            ui.background_quad(Quad::new(tab, fill).with_corner_radius(px(6.0)));
            let text_x = tab.x + px(10.0);
            let color = if active { FG } else { DIM };
            text(
                &mut self.scratch,
                renderer,
                &mut ui,
                text_x,
                tab.y + px(16.0),
                title,
                color,
                cells,
            )?;
            if active {
                // A progress bar along the bottom of the tab (OSC 9;4).
                let track = Rect::new(
                    tab.x + px(6.0),
                    tab.bottom() - px(4.0),
                    tab.width - px(12.0),
                    px(2.0),
                );
                ui.background_quad(Quad::new(track, DIM).with_corner_radius(px(1.0)));
                let done = Rect {
                    width: (track.width * 0.62).round(),
                    ..track
                };
                ui.background_quad(Quad::new(done, ANSI[2]).with_corner_radius(px(1.0)));
            }
        }
        // Search box: rounded, bordered, translucent.
        let search = Rect::new(w - px(230.0), tab_bar + px(8.0), px(220.0), px(28.0));
        ui.background_quad(
            Quad::new(search, Color::rgba(0x18, 0x18, 0x25, 0xe6))
                .with_corner_radius(px(8.0))
                .with_border(px(1.5), ANSI[4]),
        );
        text(
            &mut self.scratch,
            renderer,
            &mut ui,
            search.x + px(10.0),
            search.y + px(19.0),
            "FIND: GPU",
            FG,
            cells,
        )?;
        text(
            &mut self.scratch,
            renderer,
            &mut ui,
            search.right() - px(46.0),
            search.y + px(19.0),
            "2/7",
            DIM,
            cells,
        )?;
        Ok(())
    }

    /// A shell session with a selection, a block cursor and an emoji.
    fn left_pane(
        &mut self,
        renderer: &mut Renderer,
        scene: &mut Scene,
        area: Rect,
        cells: Cells,
        scale: f32,
    ) -> Result<(), AtlasReset> {
        let mut layer = scene.layer(Some(ClipRect::enclosing(area)));
        let pad = (6.0 * scale).round();
        let (x0, y0) = (area.x + pad, area.y + pad);
        let lines: [(&str, Color); 9] = [
            ("$ MELTTY --VERSION", FG),
            ("MELTTY 0.1.0 WGPU 31 METAL", ANSI[2]),
            ("$ LS", FG),
            ("CARGO.TOML  CRATES  DOCS  MISE.TOML", ANSI[4]),
            ("$ CAT TODO.TXT", FG),
            ("- GLYPH ATLAS     DONE", ANSI[3]),
            ("- IMAGES          DONE", ANSI[3]),
            ("- SURFACES        DONE", ANSI[3]),
            ("$ ", FG),
        ];
        for (row, (line, color)) in lines.iter().enumerate() {
            let y = y0 + row as f32 * cells.height;
            text(
                &mut self.scratch,
                renderer,
                &mut layer,
                x0,
                y + cells.baseline,
                line,
                *color,
                cells,
            )?;
        }
        // Reverse-video cells, like a status line.
        let row = lines.len() as f32 + 1.0;
        let status = Rect::new(
            x0,
            y0 + row * cells.height,
            30.0 * cells.width,
            cells.height,
        );
        layer.background(status, ANSI[4]);
        text(
            &mut self.scratch,
            renderer,
            &mut layer,
            x0,
            status.y + cells.baseline,
            " NORMAL  MAIN.RS  42%",
            BG,
            cells,
        )?;
        // Colour glyph: drawn at its size and stretched.
        let emoji_key = glyph_key('@', cells.height_px, true);
        let size = cells.height_px;
        let scratch = &mut self.scratch;
        let g = renderer.glyph(emoji_key, move || {
            *scratch = emoji(size);
            Some(GlyphBitmap {
                format: GlyphFormat::Color,
                width: size,
                height: size,
                left: 0,
                top: cells.baseline as i32,
                data: scratch,
            })
        })?;
        if let Some(g) = g {
            let y = y0 + 8.0 * cells.height + cells.baseline;
            layer.glyph(x0 + 3.0 * cells.width, y, g, Color::WHITE);
            let big = Rect::new(
                x0 + 6.0 * cells.width,
                y0 + 12.0 * cells.height,
                4.0 * cells.width,
                2.0 * cells.height,
            );
            layer.glyph_in_rect(big, g, Color::WHITE);
        }
        // Selection over rows 3..4 and the cursor after the prompt.
        let selection = Rect::new(
            x0,
            y0 + 3.0 * cells.height,
            20.0 * cells.width,
            cells.height,
        );
        layer.overlay(selection, Color::rgba(0x89, 0xb4, 0xfa, 0x50));
        let cursor = Rect::new(
            x0 + 2.0 * cells.width,
            y0 + 8.0 * cells.height,
            cells.width,
            cells.height,
        );
        layer.overlay(cursor, FG.with_alpha(0xd0));
        Ok(())
    }

    /// The gradient image below the text (with text over it) and above it.
    fn image_pane(
        &mut self,
        renderer: &mut Renderer,
        scene: &mut Scene,
        area: Rect,
        cells: Cells,
        scale: f32,
    ) -> Result<(), AtlasReset> {
        let mut layer = scene.layer(Some(ClipRect::enclosing(area)));
        let pad = (6.0 * scale).round();
        let (x0, y0) = (area.x + pad, area.y + pad + (40.0 * scale).round());
        let under = Rect::new(x0, y0, 32.0 * cells.width, 5.0 * cells.height);
        layer.image(ImageQuad::new(GRADIENT, under).with_z(-1));
        for row in 0..5 {
            let y = y0 + row as f32 * cells.height + cells.baseline;
            text(
                &mut self.scratch,
                renderer,
                &mut layer,
                x0,
                y,
                "TEXT OVER AN IMAGE Z=-1",
                Color::WHITE,
                cells,
            )?;
        }
        let thumb = Rect::new(
            x0 + 20.0 * cells.width,
            y0 + 2.0 * cells.height,
            10.0 * cells.width,
            4.0 * cells.height,
        );
        layer.image(
            ImageQuad::new(GRADIENT, thumb)
                .with_src(Rect::new(128.0, 0.0, 128.0, 64.0))
                .with_opacity(0.9)
                .with_z(1),
        );
        // The pane is not focused: hollow cursor, slightly dimmed.
        let cursor = Rect::new(x0, y0 + 5.0 * cells.height, cells.width, cells.height);
        layer.overlay_quad(
            Quad::new(cursor, Color::TRANSPARENT).with_border(scale.round().max(1.0), FG),
        );
        layer.overlay(area, Color::BLACK.with_alpha(0x20));
        Ok(())
    }

    /// The 16 ANSI colours as backgrounds and foregrounds.
    fn colour_pane(
        &mut self,
        renderer: &mut Renderer,
        scene: &mut Scene,
        area: Rect,
        cells: Cells,
        scale: f32,
    ) -> Result<(), AtlasReset> {
        let mut layer = scene.layer(Some(ClipRect::enclosing(area)));
        let pad = (6.0 * scale).round();
        let (x0, y0) = (area.x + pad, area.y + pad);
        for (i, color) in ANSI.iter().enumerate() {
            let x = x0 + i as f32 * 4.0 * cells.width;
            layer.background(Rect::new(x, y0, 4.0 * cells.width, cells.height), *color);
            text(
                &mut self.scratch,
                renderer,
                &mut layer,
                x + cells.width,
                y0 + cells.baseline,
                &format!("{i}"),
                BG,
                cells,
            )?;
            let y = y0 + 2.0 * cells.height + cells.baseline;
            text(
                &mut self.scratch,
                renderer,
                &mut layer,
                x,
                y,
                "ABC",
                *color,
                cells,
            )?;
        }
        let y = y0 + 4.0 * cells.height + cells.baseline;
        text(
            &mut self.scratch,
            renderer,
            &mut layer,
            x0,
            y,
            "THE QUICK BROWN FOX 0123456789",
            FG,
            cells,
        )?;
        text(
            &mut self.scratch,
            renderer,
            &mut layer,
            x0,
            y + cells.height,
            "JUMPS OVER THE LAZY DOG #$%~=",
            DIM,
            cells,
        )?;
        layer.overlay(area, Color::BLACK.with_alpha(0x20));
        Ok(())
    }
}

/// Draws a line of text with the 5×7 font, one glyph per cell.
#[allow(clippy::too_many_arguments)]
fn text(
    scratch: &mut Vec<u8>,
    renderer: &mut Renderer,
    layer: &mut Layer<'_>,
    x: f32,
    baseline: f32,
    s: &str,
    color: Color,
    cells: Cells,
) -> Result<(), AtlasReset> {
    let glyph_scale = cells.height * 0.62 / 7.0;
    for (i, c) in s.chars().enumerate() {
        let Some(rows) = font_rows(c) else { continue };
        let scratch = &mut *scratch;
        let g = renderer.glyph(glyph_key(c, cells.height_px, false), move || {
            let (w, h) = rasterize(rows, glyph_scale, scratch);
            Some(GlyphBitmap {
                format: GlyphFormat::Mask,
                width: w,
                height: h,
                left: ((cells.width - w as f32) / 2.0).floor() as i32,
                top: h as i32,
                data: scratch,
            })
        })?;
        if let Some(g) = g {
            layer.glyph(x + i as f32 * cells.width, baseline, g, color);
        }
    }
    Ok(())
}
