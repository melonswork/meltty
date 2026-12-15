//! Pixel tests of inline images (sixel, iTerm2 OSC 1337 files) drawn by
//! the real painter into an offscreen target. Tests skip (pass with a
//! note) on machines without a GPU.

use meltty_app::config;
use meltty_app::paint::PaneRender;
use meltty_app::paint::fonts::Fonts;
use meltty_app::snapshot_mode::{feed, render_terminal};
use meltty_config::{Config, LoadedConfig, Platform};
use meltty_render::{RenderError, Renderer, RendererOptions, RgbaImage};
use meltty_term::{Rgb, TermSize, Terminal};
use parking_lot::FairMutex;

const SCALE: f32 = 2.0;

/// A rendered terminal and where its cells are.
struct Shot {
    image: RgbaImage,
    origin: (u32, u32),
    cell: (u32, u32),
}

impl Shot {
    /// Render the bytes `input(cell width, cell height)` returns in a
    /// `cols × rows` terminal, or `None` without GPU.
    fn new(input: impl FnOnce(u32, u32) -> Vec<u8>, cols: u16, rows: u16) -> Option<Shot> {
        let mut renderer = match Renderer::new_headless(RendererOptions::default()) {
            Ok(r) => r,
            Err(RenderError::NoAdapter(e)) => {
                eprintln!("skipping: no GPU adapter ({e})");
                return None;
            }
            Err(e) => panic!("creating the renderer failed: {e}"),
        };
        let config: Config = LoadedConfig::defaults(Platform::current()).config;
        let mut fonts = Fonts::new(None, &config::font_spec(&config), SCALE).expect("fonts");
        let m = *fonts.metrics();
        let size = TermSize {
            cols,
            rows,
            cell_width: m.cell_width as u16,
            cell_height: m.cell_height as u16,
        };
        let mut term = Terminal::new(size, config::term_config(&config));
        feed(&mut term, &input(m.cell_width, m.cell_height));
        let term = FairMutex::new(term);
        let mut render = PaneRender::default();
        let (image, _) = render_terminal(&mut renderer, &mut fonts, &term, &mut render, &config)
            .expect("render");
        let origin = (
            (config.window.padding.x * SCALE).round() as u32,
            (config.window.padding.y * SCALE).round() as u32,
        );
        Some(Shot {
            image,
            origin,
            cell: (m.cell_width, m.cell_height),
        })
    }

    /// The pixel `(x, y)` from the top-left corner of the cells.
    fn px(&self, x: u32, y: u32) -> Rgb {
        let [r, g, b, _] = self
            .image
            .pixel(self.origin.0 + x, self.origin.1 + y)
            .expect("inside the image");
        Rgb::new(r, g, b)
    }

    /// The centre of cell `(col, row)`.
    fn centre(&self, col: u32, row: u32) -> Rgb {
        let (cw, ch) = self.cell;
        self.px(col * cw + cw / 2, row * ch + ch / 2)
    }
}

fn close(a: Rgb, b: Rgb) -> bool {
    let d = a.r.abs_diff(b.r) as u32 + a.g.abs_diff(b.g) as u32 + a.b.abs_diff(b.b) as u32;
    d < 24
}

const RED: Rgb = Rgb::new(255, 0, 0);
const GREEN: Rgb = Rgb::new(0, 255, 0);
const BLUE: Rgb = Rgb::new(0, 0, 255);

/// A sixel image `w` pixels wide with three 12 pixel high bands: red,
/// green, blue.
fn sixel_bands(w: u32) -> Vec<u8> {
    format!(
        "\x1bPq\"1;1;{w};36#1;2;100;0;0#2;2;0;100;0#3;2;0;0;100\
         #1!{w}~-#1!{w}~-#2!{w}~-#2!{w}~-#3!{w}~-#3!{w}~\x1b\\"
    )
    .into_bytes()
}

fn b64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = |i: usize| u32::from(*chunk.get(i).unwrap_or(&0));
        let n = b(0) << 16 | b(1) << 8 | b(2);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(A[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A 2 × 2 PNG: red on top, blue at the bottom.
fn png_red_over_blue() -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, 2, 2);
    enc.set_color(png::ColorType::Rgba);
    let mut w = enc.write_header().expect("header");
    w.write_image_data(&[
        255, 0, 0, 255, 255, 0, 0, 255, //
        0, 0, 255, 255, 0, 0, 255, 255,
    ])
    .expect("data");
    w.finish().expect("finish");
    out
}

#[test]
fn sixel_colour_bands() {
    let Some(shot) = Shot::new(|_, _| sixel_bands(60), 10, 4) else {
        return;
    };
    assert!(close(shot.px(30, 6), RED), "{:?}", shot.px(30, 6));
    assert!(close(shot.px(30, 18), GREEN), "{:?}", shot.px(30, 18));
    assert!(close(shot.px(30, 30), BLUE), "{:?}", shot.px(30, 30));
    // Its own size: nothing right of or below it.
    assert!(!close(shot.px(70, 6), RED));
    assert!(!close(shot.px(30, 40), BLUE));
}

#[test]
fn text_is_drawn_over_a_sixel() {
    // A full block in green over the red band.
    let Some(shot) = Shot::new(
        |cw, _| {
            let mut input = sixel_bands(cw * 3);
            // Hide the cursor, which ends in the next cell.
            input.extend(b"\x1b[?25l\x1b[H\x1b[38;2;0;255;0m\xe2\x96\x88");
            input
        },
        10,
        4,
    ) else {
        return;
    };
    let (cw, _) = shot.cell;
    assert!(close(shot.px(cw / 2, 4), GREEN), "{:?}", shot.px(cw / 2, 4));
    assert!(close(shot.px(cw + cw / 2, 4), RED));
}

#[test]
fn transparent_sixel_pixels_show_the_cell_background() {
    // Blue in the top 6 pixels only, over cells with a red background.
    let Some(shot) = Shot::new(
        |cw, _| {
            let mut input = b"\x1b[?25l\x1b[41m    \x1b[m\r".to_vec();
            let w = cw * 2;
            input.extend(format!("\x1bP0;1q\"1;1;{w};6#3;2;0;0;100!{w}~\x1b\\").as_bytes());
            input
        },
        10,
        4,
    ) else {
        return;
    };
    let (cw, ch) = shot.cell;
    // The image covers columns 0 and 1; column 3 shows the background.
    let red_bg = shot.centre(3, 0);
    assert!(!close(red_bg, BLUE));
    assert!(close(shot.px(cw / 2, 2), BLUE), "{:?}", shot.px(cw / 2, 2));
    let below = shot.px(cw / 2, ch - 3);
    assert!(close(below, red_bg), "{below:?} is not {red_bg:?}");
}

#[test]
fn iterm_image_fills_its_cells() {
    let file = png_red_over_blue();
    let input = format!(
        "\x1b[2;3H\x1b]1337;File=inline=1;size={};width=4;height=2;preserveAspectRatio=0:{}\x07",
        file.len(),
        b64(&file)
    );
    let Some(shot) = Shot::new(|_, _| input.into_bytes(), 10, 4) else {
        return;
    };
    // Stretched over columns 2–5 of rows 1–2: red above, blue below.
    for col in 2..6 {
        assert!(
            close(shot.centre(col, 1), RED),
            "{col}: {:?}",
            shot.centre(col, 1)
        );
        assert!(
            close(shot.centre(col, 2), BLUE),
            "{col}: {:?}",
            shot.centre(col, 2)
        );
    }
    assert!(!close(shot.centre(1, 1), RED));
    assert!(!close(shot.centre(6, 1), RED));
    assert!(!close(shot.centre(2, 3), BLUE));
}
