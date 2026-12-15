//! Pixel tests of kitty text sizing (OSC 66): multicell characters drawn
//! by the real painter into an offscreen target. Block elements (U+2580
//! upper half, U+2584 lower half, U+258C left half, U+2588 full block)
//! are drawn procedurally to fill their (scaled) cell exactly, so they
//! show where the text of a block goes. Tests skip (pass with a note) on
//! machines without a GPU.

use meltty_app::config;
use meltty_app::paint::PaneRender;
use meltty_app::paint::fonts::Fonts;
use meltty_app::snapshot_mode::{feed, render_terminal};
use meltty_config::{Config, LoadedConfig, Platform};
use meltty_render::{RenderError, Renderer, RendererOptions, RgbaImage};
use meltty_term::{Rgb, TermSize, Terminal};
use parking_lot::FairMutex;

const SCALE: f32 = 2.0;
const GREEN: Rgb = Rgb::new(0, 255, 0);
/// Green full blocks, cursor hidden: prefix of most inputs.
const SETUP: &str = "\x1b[?25l\x1b[38;2;0;255;0m";

/// A rendered terminal and where its cells are.
struct Shot {
    image: RgbaImage,
    config: Config,
    origin: (u32, u32),
    cell: (u32, u32),
}

impl Shot {
    /// Render `input` in a `cols × rows` terminal, or `None` without GPU.
    fn new(input: &str, cols: u16, rows: u16) -> Option<Shot> {
        let mut renderer = match Renderer::new_headless(RendererOptions::default()) {
            Ok(r) => r,
            Err(RenderError::NoAdapter(e)) => {
                eprintln!("skipping: no GPU adapter ({e})");
                return None;
            }
            Err(e) => panic!("creating the renderer failed: {e}"),
        };
        let config = LoadedConfig::defaults(Platform::current()).config;
        let mut fonts = Fonts::new(None, &config::font_spec(&config), SCALE).expect("fonts");
        let m = *fonts.metrics();
        let size = TermSize {
            cols,
            rows,
            cell_width: m.cell_width as u16,
            cell_height: m.cell_height as u16,
        };
        let mut term = Terminal::new(size, config::term_config(&config));
        feed(&mut term, input.as_bytes());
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
            config,
            origin,
            cell: (m.cell_width, m.cell_height),
        })
    }

    /// The pixel at `(x, y)` cells from the text area's top-left corner
    /// (fractions of cells allowed).
    fn at(&self, x: f32, y: f32) -> Rgb {
        let px = self.origin.0 + (x * self.cell.0 as f32) as u32;
        let py = self.origin.1 + (y * self.cell.1 as f32) as u32;
        let [r, g, b, _] = self.image.pixel(px, py).expect("inside the image");
        Rgb::new(r, g, b)
    }

    fn background(&self) -> Rgb {
        config::term_rgb(self.config.colors.background)
    }

    /// Pixels in cell `(col, row)` that are not background.
    fn ink(&self, col: u32, row: u32) -> usize {
        let (cw, ch) = self.cell;
        let bg = self.background();
        let x0 = self.origin.0 + col * cw;
        let y0 = self.origin.1 + row * ch;
        (y0..y0 + ch)
            .flat_map(|y| (x0..x0 + cw).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let [r, g, b, _] = self.image.pixel(x, y).expect("inside the image");
                distance(Rgb::new(r, g, b), bg) > 60
            })
            .count()
    }
}

fn distance(a: Rgb, b: Rgb) -> u32 {
    a.r.abs_diff(b.r) as u32 + a.g.abs_diff(b.g) as u32 + a.b.abs_diff(b.b) as u32
}

#[test]
fn osc66_scale_2_fills_a_2x2_block() {
    let Some(shot) = Shot::new(&format!("{SETUP}\x1b]66;s=2;\u{2588}\x07"), 4, 3) else {
        return;
    };
    for (x, y) in [(0.1, 0.1), (1.9, 0.1), (0.1, 1.9), (1.9, 1.9), (1.0, 1.0)] {
        assert_eq!(shot.at(x, y), GREEN, "inside the block at ({x}, {y})");
    }
    assert_eq!(shot.at(2.1, 0.5), shot.background(), "right of the block");
    assert_eq!(shot.at(0.5, 2.1), shot.background(), "below the block");
}

#[test]
fn osc66_scale_2_draws_one_glyph_over_the_block() {
    // The upper half of a double-size block is the whole first row.
    let Some(shot) = Shot::new(&format!("{SETUP}\x1b]66;s=2;\u{2580}\x07"), 4, 3) else {
        return;
    };
    for (x, y) in [(0.1, 0.1), (1.9, 0.1), (0.5, 0.9), (1.5, 0.9)] {
        assert_eq!(shot.at(x, y), GREEN, "first row at ({x}, {y})");
    }
    assert_eq!(shot.ink(0, 1) + shot.ink(1, 1), 0, "second row");
    // The left half is the first column.
    let Some(shot) = Shot::new(&format!("{SETUP}\x1b]66;s=2;\u{258C}\x07"), 4, 3) else {
        return;
    };
    assert_eq!(shot.at(0.9, 0.5), GREEN);
    assert_eq!(shot.at(0.9, 1.5), GREEN);
    assert_eq!(shot.ink(1, 0) + shot.ink(1, 1), 0, "second column");
}

#[test]
fn osc66_scale_3_heading() {
    let Some(shot) = Shot::new(&format!("{SETUP}\x1b]66;s=3;\u{2580}\x07"), 5, 4) else {
        return;
    };
    // The top half of a 3×3 block: one and a half rows.
    for col in 0..3 {
        let x = col as f32 + 0.5;
        assert_eq!(shot.at(x, 0.5), GREEN);
        assert_eq!(shot.at(x, 1.3), GREEN);
        assert_eq!(shot.at(x, 1.7), shot.background());
        assert_eq!(shot.ink(col, 2), 0);
    }
    assert_eq!(shot.ink(3, 0), 0);
}

#[test]
fn osc66_text_with_normal_text_on_both_sides() {
    let input = format!("{SETUP}a\x1b]66;s=2;\u{2580}\u{2580}\x07b");
    let Some(shot) = Shot::new(&input, 8, 3) else {
        return;
    };
    assert!(shot.ink(0, 0) > 0, "a");
    for col in 1..5 {
        assert_eq!(shot.at(col as f32 + 0.5, 0.9), GREEN, "column {col}");
        assert_eq!(shot.ink(col, 1), 0, "column {col}");
    }
    assert!(shot.ink(5, 0) > 0, "b right after the blocks");
    assert_eq!(shot.ink(5, 1), 0);
}

#[test]
fn osc66_half_scale_fills_the_top_left_quarter() {
    let Some(shot) = Shot::new(&format!("{SETUP}\x1b]66;n=1:d=2;\u{2588}\x07"), 4, 2) else {
        return;
    };
    assert_eq!(shot.at(0.2, 0.2), GREEN);
    assert_eq!(shot.at(0.75, 0.25), shot.background(), "right half");
    assert_eq!(shot.at(0.25, 0.75), shot.background(), "bottom half");
    assert_eq!(shot.ink(1, 0), 0, "one cell");
}

#[test]
fn osc66_subscript_is_aligned_bottom_right() {
    let input = format!("{SETUP}\x1b]66;n=1:d=2:v=1:h=1;\u{2588}\x07");
    let Some(shot) = Shot::new(&input, 4, 2) else {
        return;
    };
    assert_eq!(shot.at(0.8, 0.8), GREEN);
    assert_eq!(shot.at(0.2, 0.8), shot.background(), "left half");
    assert_eq!(shot.at(0.8, 0.2), shot.background(), "top half");
}

#[test]
fn osc66_centred_text_in_a_larger_block() {
    // Normal-size text centred in a 2×2 block: half a cell all around.
    let input = format!("{SETUP}\x1b]66;s=2:w=1:n=1:d=2:v=2:h=2;\u{2588}\x07");
    let Some(shot) = Shot::new(&input, 4, 3) else {
        return;
    };
    for (x, y) in [(0.6, 0.6), (1.4, 0.6), (0.6, 1.4), (1.4, 1.4)] {
        assert_eq!(shot.at(x, y), GREEN, "({x}, {y})");
    }
    for (x, y) in [(0.3, 0.3), (1.7, 0.3), (0.3, 1.7), (1.7, 1.7)] {
        assert_eq!(shot.at(x, y), shot.background(), "({x}, {y})");
    }
}

#[test]
fn osc66_half_size_pair_in_one_cell() {
    // Two half-size characters share one cell (w=1).
    let input = format!("{SETUP}\x1b]66;n=1:d=2:w=1;\u{2588}\u{2588}\x07x");
    let Some(shot) = Shot::new(&input, 4, 2) else {
        return;
    };
    assert_eq!(shot.at(0.2, 0.2), GREEN);
    assert_eq!(shot.at(0.8, 0.2), GREEN);
    assert_eq!(shot.at(0.5, 0.8), shot.background());
    assert!(shot.ink(1, 0) > 0, "x right after the cell");
}

#[test]
fn osc66_background_covers_the_block() {
    let input = "\x1b[?25l\x1b[41m\x1b]66;s=2;a\x07\x1b[0m";
    let Some(shot) = Shot::new(input, 4, 3) else {
        return;
    };
    let red = config::term_rgb(shot.config.colors.normal.red);
    for (x, y) in [(0.05, 0.05), (1.95, 0.05), (0.05, 1.95), (1.95, 1.95)] {
        assert_eq!(shot.at(x, y), red, "({x}, {y})");
    }
    assert_eq!(shot.at(2.5, 0.5), shot.background());
}

#[test]
fn osc66_underline_is_drawn_once_under_the_block() {
    let input = "\x1b[?25l\x1b[4;58;2;255;0;0m\x1b]66;s=2; \x07\x1b[0m";
    let Some(shot) = Shot::new(input, 4, 3) else {
        return;
    };
    assert_eq!(
        shot.ink(0, 0) + shot.ink(1, 0),
        0,
        "nothing in the first row"
    );
    let (cw, _) = shot.cell;
    // A scaled underline: thicker than one pixel, across both columns.
    assert!(shot.ink(0, 1) > cw as usize, "{}", shot.ink(0, 1));
    assert!(shot.ink(1, 1) > cw as usize, "{}", shot.ink(1, 1));
}

#[test]
fn osc66_rows_scrolled_off_the_top_leave_the_rest() {
    // The block's first row scrolls into the scrollback: its second row,
    // now the top screen row, still shows the lower half.
    let input = format!("{SETUP}\x1b]66;s=2;\u{2584}\x07\x1b[3;1H\n");
    let Some(shot) = Shot::new(&input, 4, 3) else {
        return;
    };
    assert_eq!(shot.at(0.5, 0.1), GREEN);
    assert_eq!(shot.at(1.5, 0.9), GREEN);
    assert_eq!(shot.ink(0, 1), 0);
}

#[test]
fn osc66_detection_space_draws_nothing() {
    let Some(shot) = Shot::new("\x1b[?25l\r\x1b]66;w=2; \x07\x1b]66;s=2; \x07", 6, 3) else {
        return;
    };
    for col in 0..6 {
        assert_eq!(shot.ink(col, 0) + shot.ink(col, 1), 0);
    }
}

#[test]
fn osc66_block_cursor_covers_the_whole_character() {
    // The cursor on the bottom-right cell of a 2×2 character.
    let input = "\x1b]66;s=2;\u{2580}\x07\x1b[2;2H\x1b[2 q";
    let Some(shot) = Shot::new(input, 4, 3) else {
        return;
    };
    let cursor = config::term_rgb(shot.config.colors.cursor);
    let text = config::term_rgb(shot.config.colors.cursor_text);
    // The upper half block, redrawn in the cursor text colour, is the
    // first row; the cursor colour shows in the second.
    for (x, y) in [(0.5, 0.5), (1.5, 0.5)] {
        assert_eq!(shot.at(x, y), text, "({x}, {y})");
    }
    for (x, y) in [(0.5, 1.5), (1.5, 1.5)] {
        assert_eq!(shot.at(x, y), cursor, "({x}, {y})");
    }
    assert_eq!(shot.ink(2, 0) + shot.ink(2, 1), 0);
}

#[test]
fn osc66_bar_cursor_spans_the_character_height() {
    let input = "\x1b]66;s=2;a\x07\x1b[2;2H\x1b[6 q";
    let Some(shot) = Shot::new(input, 4, 3) else {
        return;
    };
    let cursor = config::term_rgb(shot.config.colors.cursor);
    assert_eq!(shot.at(0.0, 0.1), cursor);
    assert_eq!(shot.at(0.0, 1.9), cursor);
    assert_ne!(shot.at(1.0, 1.9), cursor, "in the first column only");
}

#[test]
fn osc66_text_too_wide_for_its_block_is_cut_off() {
    // Three full blocks in a block one cell wide: only the first shows.
    let input = format!("{SETUP}\x1b]66;w=1;\u{2588}\u{2588}\u{2588}\x07");
    let Some(shot) = Shot::new(&input, 4, 2) else {
        return;
    };
    assert_eq!(shot.at(0.5, 0.5), GREEN);
    assert_eq!(shot.ink(1, 0) + shot.ink(2, 0), 0);
}
