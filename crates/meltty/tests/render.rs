//! Pixel tests of the painter: escape sequences in, rendered pixels out.
//!
//! Each test feeds bytes to a terminal, paints it with the real painter
//! and the default configuration into an offscreen target and checks
//! pixels. Tests skip (pass with a note) on machines without a GPU.

use meltty_app::config;
use meltty_app::paint::PaneRender;
use meltty_app::paint::decor::RowSpan;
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
    config: Config,
    origin: (u32, u32),
    cell: (u32, u32),
}

impl Shot {
    /// Render `input` in a `cols × rows` terminal, or `None` without GPU.
    fn new(input: &[u8], cols: u16, rows: u16) -> Option<Shot> {
        Shot::with(input, cols, rows, PaneRender::default())
    }

    /// [`Shot::new`] with `render`'s decorations.
    fn with(input: &[u8], cols: u16, rows: u16, mut render: PaneRender) -> Option<Shot> {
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
        feed(&mut term, input);
        let term = FairMutex::new(term);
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

    fn px(&self, x: u32, y: u32) -> Rgb {
        let [r, g, b, _] = self.image.pixel(x, y).expect("inside the image");
        Rgb::new(r, g, b)
    }

    /// Pixels of cell `(col, row)`, `cells` wide.
    fn cell_pixels(&self, col: u32, row: u32, cells: u32) -> Vec<(u32, u32, Rgb)> {
        let (cw, ch) = self.cell;
        let x0 = self.origin.0 + col * cw;
        let y0 = self.origin.1 + row * ch;
        let mut out = Vec::new();
        for y in y0..y0 + ch {
            for x in x0..x0 + cw * cells {
                out.push((x, y, self.px(x, y)));
            }
        }
        out
    }

    /// The centre of cell `(col, row)`.
    fn centre(&self, col: u32, row: u32) -> Rgb {
        let (cw, ch) = self.cell;
        self.px(
            self.origin.0 + col * cw + cw / 2,
            self.origin.1 + row * ch + ch / 2,
        )
    }

    fn background(&self) -> Rgb {
        config::term_rgb(self.config.colors.background)
    }

    /// Whether cell `(col, row)` has any pixel that is not background.
    fn has_ink(&self, col: u32, row: u32) -> bool {
        let bg = self.background();
        self.cell_pixels(col, row, 1)
            .iter()
            .any(|&(_, _, p)| distance(p, bg) > 60)
    }
}

fn distance(a: Rgb, b: Rgb) -> u32 {
    a.r.abs_diff(b.r) as u32 + a.g.abs_diff(b.g) as u32 + a.b.abs_diff(b.b) as u32
}

#[test]
fn prompts_are_marked_in_the_left_padding() {
    let input = b"\x1b]133;A\x07$ \x1b]133;B\x07false\r\n\x1b]133;C\x07\x1b]133;D;1\x07\
        \x1b]133;A\x07$ \x1b]133;B\x07true\r\n\x1b]133;C\x07\x1b]133;D;0\x07\
        \x1b]133;A\x07$ ";
    let Some(shot) = Shot::new(input, 8, 4) else {
        return;
    };
    let (_, ch) = shot.cell;
    // The middle of the padding, halfway down a row.
    let mark = |row: u32| shot.px(shot.origin.0 / 2, shot.origin.1 + row * ch + ch / 2);
    let red = shot.config.colors.normal.red;
    assert_eq!(mark(0), Rgb::new(red.r, red.g, red.b), "failed command");
    let ok = mark(1);
    assert!(distance(ok, shot.background()) > 60, "{ok:?}");
    assert!(distance(ok, mark(0)) > 60, "not red");
    assert_eq!(mark(2), ok, "the current prompt");
    assert_eq!(mark(3), shot.background(), "no prompt");
}

#[test]
fn questions_cover_the_last_row() {
    let mut render = PaneRender::default();
    render.decor.banner = Some("Close this pane? vim is still running.".into());
    let Some(shot) = Shot::with(b"$ vim\r\nline 2\r\nline 3", 30, 3, render) else {
        return;
    };
    if let Some(dir) = std::env::var_os("MELTTY_TEST_PNG_DIR") {
        let path = std::path::Path::new(&dir).join("question.png");
        meltty_app::snapshot_mode::write_png(&path, &shot.image).unwrap();
    }
    let (cw, ch) = shot.cell;
    let bar = shot.px(shot.origin.0 + 29 * cw + cw / 2, shot.origin.1 + 2 * ch + 1);
    assert!(
        distance(bar, shot.background()) > 300,
        "a light bar: {bar:?}"
    );
    assert_eq!(shot.px(1, shot.image.height - 1), bar, "to the bottom edge");
    let text = shot.cell_pixels(1, 2, 1);
    assert!(
        text.iter().any(|&(_, _, p)| distance(p, bar) > 200),
        "the text is drawn on the bar"
    );
    assert!(shot.has_ink(0, 1), "line 2 is still there");
}

#[test]
fn trigger_highlights_tint_the_background_under_the_text() {
    let mut render = PaneRender::default();
    let red = Rgb::new(0xec, 0x40, 0x40);
    render.decor.highlights = vec![RowSpan {
        row: 0,
        start: 3,
        end: 8,
        color: red,
    }];
    let Some(shot) = Shot::with(b"an error here\r\nnext", 16, 2, render) else {
        return;
    };
    if let Some(dir) = std::env::var_os("MELTTY_TEST_PNG_DIR") {
        let path = std::path::Path::new(&dir).join("highlight.png");
        meltty_app::snapshot_mode::write_png(&path, &shot.image).unwrap();
    }
    let (cw, ch) = shot.cell;
    let corner =
        |col: u32, row: u32| shot.px(shot.origin.0 + col * cw + 1, shot.origin.1 + row * ch + 1);
    let bg = shot.background();
    assert_eq!(corner(2, 0), bg, "before the match");
    assert_eq!(corner(8, 0), bg, "after the match");
    assert_eq!(corner(3, 1), bg, "another row");
    let tint = corner(3, 0);
    assert_eq!(corner(7, 0), tint, "the whole match");
    assert!(
        tint.r > bg.r + 50 && tint.r > tint.g,
        "tinted red: {tint:?}"
    );
    assert!(shot.has_ink(4, 0), "the text stays on top");
}

#[test]
fn the_visual_bell_flashes_the_whole_pane() {
    let mut render = PaneRender::default();
    render.decor.flash = 1.0;
    let Some(shot) = Shot::with(b"ding", 10, 2, render) else {
        return;
    };
    let mut quiet = PaneRender::default();
    quiet.decor.flash = 0.0;
    let Some(plain) = Shot::with(b"ding", 10, 2, quiet) else {
        return;
    };
    let fg = shot.config.colors.foreground;
    let fg = Rgb::new(fg.r, fg.g, fg.b);
    let bg = shot.background();
    for (x, y) in [(0, 0), (shot.image.width / 2, shot.image.height - 1)] {
        let flashed = shot.px(x, y);
        assert_eq!(plain.px(x, y), bg);
        assert!(
            distance(flashed, fg) < distance(bg, fg),
            "{flashed:?} at {x},{y}"
        );
        assert!(distance(flashed, bg) > 30, "{flashed:?} visible");
    }
}

#[test]
fn padding_and_empty_cells_use_the_background() {
    let Some(shot) = Shot::new(b"", 4, 2) else {
        return;
    };
    let bg = shot.background();
    assert_eq!(shot.px(0, 0), bg);
    assert_eq!(shot.centre(1, 1), bg);
    let (w, h) = (shot.image.width, shot.image.height);
    assert_eq!(w, 4 * shot.cell.0 + 2 * shot.origin.0);
    assert_eq!(h, 2 * shot.cell.1 + 2 * shot.origin.1);
    assert_eq!(shot.px(w - 1, h - 1), bg);
}

#[test]
fn sgr_41_paints_the_cell_background() {
    let Some(shot) = Shot::new(b"\x1b[41m  \x1b[0m\x1b[?25l", 4, 2) else {
        return;
    };
    let red = config::term_rgb(shot.config.colors.normal.red);
    assert_eq!(shot.centre(0, 0), red);
    assert_eq!(shot.centre(1, 0), red);
    assert_eq!(shot.centre(2, 0), shot.background());
    // The run is one rectangle: no seam between the cells.
    let (cw, ch) = shot.cell;
    let seam_x = shot.origin.0 + cw;
    assert_eq!(shot.px(seam_x, shot.origin.1 + ch / 2), red);
    assert_eq!(shot.px(seam_x - 1, shot.origin.1 + ch / 2), red);
}

#[test]
fn truecolor_text_is_drawn_in_its_colour() {
    let Some(shot) = Shot::new(b"\x1b[38;2;0;255;0m\xe2\x96\x88", 4, 2) else {
        return;
    };
    // U+2588 FULL BLOCK fills the cell.
    assert_eq!(shot.centre(0, 0), Rgb::new(0, 255, 0));
}

#[test]
fn block_cursor_redraws_the_glyph_in_the_cursor_text_colour() {
    let Some(shot) = Shot::new(b"M\x1b[1;1H\x1b[2 q", 4, 2) else {
        return;
    };
    let cursor = config::term_rgb(shot.config.colors.cursor);
    let text = config::term_rgb(shot.config.colors.cursor_text);
    let pixels = shot.cell_pixels(0, 0, 1);
    let cursor_px = pixels.iter().filter(|p| p.2 == cursor).count();
    let text_px = pixels.iter().filter(|p| distance(p.2, text) < 30).count();
    assert!(cursor_px > pixels.len() / 3, "block: {cursor_px}");
    assert!(text_px > 10, "glyph under the cursor: {text_px}");
}

#[test]
fn bar_cursor_is_thin() {
    let Some(shot) = Shot::new(b"\x1b[6 q", 4, 2) else {
        return;
    };
    let cursor = config::term_rgb(shot.config.colors.cursor);
    let pixels = shot.cell_pixels(0, 0, 1);
    let cursor_px = pixels.iter().filter(|p| p.2 == cursor).count();
    let (cw, ch) = shot.cell;
    assert!(cursor_px >= ch as usize, "bar drawn: {cursor_px}");
    assert!(cursor_px <= (cw * ch / 3) as usize, "bar thin: {cursor_px}");
}

#[test]
fn hidden_cursor_draws_nothing() {
    let Some(shot) = Shot::new(b"\x1b[?25l", 4, 2) else {
        return;
    };
    assert!(!shot.has_ink(0, 0));
}

#[test]
fn underline_uses_the_sgr_58_colour() {
    let Some(shot) = Shot::new(b"\x1b[4;58;2;255;0;0mab\x1b[0m\x1b[?25l", 4, 2) else {
        return;
    };
    let red = Rgb::new(255, 0, 0);
    for col in 0..2 {
        let pixels = shot.cell_pixels(col, 0, 1);
        let lower = shot.origin.1 + shot.cell.1 / 2;
        let underline = pixels
            .iter()
            .filter(|p| p.1 > lower && distance(p.2, red) < 40)
            .count();
        assert!(underline >= shot.cell.0 as usize, "cell {col}: {underline}");
    }
}

#[test]
fn curly_underline_and_strikethrough_are_drawn() {
    let Some(shot) = Shot::new(b"\x1b[4:3m \x1b[0;9m \x1b[0m\x1b[?25l", 4, 2) else {
        return;
    };
    assert!(shot.has_ink(0, 0), "curly underline under a space");
    assert!(shot.has_ink(1, 0), "strikethrough through a space");
    assert!(!shot.has_ink(2, 0));
}

#[test]
fn wide_characters_cover_two_cells() {
    let Some(shot) = Shot::new("中\x1b[?25l".as_bytes(), 4, 2) else {
        return;
    };
    assert!(shot.has_ink(0, 0));
    assert!(shot.has_ink(1, 0), "right half of the wide glyph");
    assert!(!shot.has_ink(2, 0));
}

#[test]
fn box_drawing_lines_join_across_cells() {
    let Some(shot) = Shot::new("──\x1b[?25l".as_bytes(), 4, 2) else {
        return;
    };
    let (cw, ch) = shot.cell;
    let x_mid = shot.origin.0 + cw / 2;
    let bg = shot.background();
    let y = (shot.origin.1..shot.origin.1 + ch)
        .find(|&y| distance(shot.px(x_mid, y), bg) > 200)
        .expect("a horizontal line");
    for x in shot.origin.0..shot.origin.0 + 2 * cw {
        assert!(distance(shot.px(x, y), bg) > 200, "gap at x = {x}");
    }
}

#[test]
fn inverse_swaps_colours() {
    let Some(shot) = Shot::new(b"\x1b[7m \x1b[0m\x1b[?25l", 4, 2) else {
        return;
    };
    let fg = config::term_rgb(shot.config.colors.foreground);
    assert_eq!(shot.centre(0, 0), fg);
}

#[test]
fn hidden_text_is_not_drawn() {
    let Some(shot) = Shot::new(b"\x1b[8mXX\x1b[0m\x1b[?25l", 4, 2) else {
        return;
    };
    assert!(!shot.has_ink(0, 0));
    assert!(!shot.has_ink(1, 0));
}

#[test]
fn colour_emoji_keep_their_colours() {
    let Some(shot) = Shot::new("\u{1F7E5}\x1b[?25l".as_bytes(), 4, 2) else {
        return;
    };
    // U+1F7E5 LARGE RED SQUARE: some strongly red pixels, whatever the
    // text colour is.
    let reds = shot
        .cell_pixels(0, 0, 2)
        .iter()
        .filter(|p| p.2.r > 180 && p.2.g < 100 && p.2.b < 100)
        .count();
    if cfg!(target_os = "macos") {
        assert!(reds > 50, "Apple Color Emoji: {reds} red pixels");
    } else if reds == 0 {
        eprintln!("no colour emoji font; nothing to check");
    }
}

/// A renderer with a glyph atlas of at most `side × side` pixels.
fn renderer_with_atlas(side: u32) -> Option<Renderer> {
    let mut options = RendererOptions::default();
    options.atlas = meltty_render::AtlasOptions {
        initial_size: side,
        max_mask_size: side,
        max_color_size: side,
    };
    match Renderer::new_headless(options) {
        Ok(r) => Some(r),
        Err(RenderError::NoAdapter(e)) => {
            eprintln!("skipping: no GPU adapter ({e})");
            None
        }
        Err(e) => panic!("creating the renderer failed: {e}"),
    }
}

#[test]
fn atlas_reset_rebuilds_cached_rows() {
    let Some(mut small) = renderer_with_atlas(144) else {
        return;
    };
    let config = LoadedConfig::defaults(Platform::current()).config;
    let mut fonts = Fonts::new(None, &config::font_spec(&config), SCALE).expect("fonts");
    let m = *fonts.metrics();
    let size = TermSize {
        cols: 40,
        rows: 3,
        cell_width: m.cell_width as u16,
        cell_height: m.cell_height as u16,
    };
    let mut term = Terminal::new(size, config::term_config(&config));
    // Row 0 stays the same in both frames; row 1 changes completely.
    feed(
        &mut term,
        b"\x1b[?25lab\r\ncdefghijklmnopqrstuvwxyz0123456789\x1b[1m!?",
    );
    let term = FairMutex::new(term);
    let mut render = PaneRender::default();
    render_terminal(&mut small, &mut fonts, &term, &mut render, &config).expect("render");
    let generation = small.atlas_stats().generation;
    feed(
        &mut term.lock(),
        b"\x1b[2;1H\x1b[2K\x1b[3mABCDEFGHIJKLMNOPQRSTUVWXYZ@#$%&*+=",
    );
    let (image, stats) =
        render_terminal(&mut small, &mut fonts, &term, &mut render, &config).expect("render");
    if small.atlas_stats().generation == generation {
        // Other fonts (other platforms) may fit; the frame must still match.
        eprintln!("note: the atlas was not reset; make the test atlas smaller");
    } else {
        assert!(stats.attempts >= 2, "{stats:?}");
    }

    // The same terminal drawn from scratch with a roomy atlas.
    let mut big = Renderer::new_headless(RendererOptions::default()).expect("renderer");
    let mut fresh = PaneRender::default();
    let (expected, _) =
        render_terminal(&mut big, &mut fonts, &term, &mut fresh, &config).expect("render");
    assert!(
        image.pixels == expected.pixels,
        "frame after an atlas reset differs from a fresh frame"
    );
}

#[test]
fn ime_preedit_is_drawn_at_the_cursor() {
    use meltty_app::paint::cursor::Preedit;
    use meltty_app::paint::{FrameParams, Painter, PanePaint};
    use meltty_app::snapshot_mode::render_scene;

    let Some(mut renderer) = renderer_with_atlas(1024) else {
        return;
    };
    let config = LoadedConfig::defaults(Platform::current()).config;
    let mut fonts = Fonts::new(None, &config::font_spec(&config), SCALE).expect("fonts");
    let m = *fonts.metrics();
    let size = TermSize {
        cols: 6,
        rows: 1,
        cell_width: m.cell_width as u16,
        cell_height: m.cell_height as u16,
    };
    let mut term = Terminal::new(size, config::term_config(&config));
    feed(&mut term, b"ab");
    let term = FairMutex::new(term);
    let mut render = PaneRender::default();
    meltty_app::paint::update_snapshot(&term, &mut render);
    let (cw, ch) = (m.cell_width, m.cell_height);
    let (width, height) = (6 * cw, ch);
    let preedit = Preedit {
        text: "日".into(),
        cursor: Some("日".len()),
    };
    let mut panes = [PanePaint {
        render: &mut render,
        tile: meltty_render::Rect::new(0.0, 0.0, width as f32, height as f32),
        origin: (0.0, 0.0),
        focused: true,
        active: true,
        preedit: Some(&preedit),
    }];
    let background = config::term_rgb(config.colors.background);
    let params = FrameParams {
        background,
        opacity: 1.0,
        blink_on: true,
        unfocused_cursor: config.cursor.unfocused,
        dim_inactive: 0.0,
        dividers: &[],
        divider_color: background,
        ligatures: false,
        broadcast: None,
        decor: Default::default(),
    };
    let mut painter = Painter::new();
    painter.build(&mut renderer, &mut fonts, &mut panes, &params);
    let image = render_scene(&mut renderer, painter.scene(), width, height).expect("render");
    let ink = |col: u32| {
        (col * cw..(col + 1) * cw)
            .flat_map(|x| (0..ch).map(move |y| (x, y)))
            .filter(|&(x, y)| {
                let [r, g, b, _] = image.pixel(x, y).expect("pixel");
                distance(Rgb::new(r, g, b), background) > 60
            })
            .count()
    };
    // "ab", then the wide preedit character over cells 2 and 3 with the
    // input method's cursor bar after it in cell 4.
    assert!(ink(2) > 20 && ink(3) > 20, "{} {}", ink(2), ink(3));
    assert!(ink(4) >= ch as usize, "IME cursor bar: {}", ink(4));
    assert_eq!(ink(5), 0);
}

#[test]
fn broadcast_input_outlines_the_panes() {
    use meltty_app::paint::{FrameParams, Painter, PanePaint};
    use meltty_app::snapshot_mode::render_scene;

    let Some(mut renderer) = renderer_with_atlas(1024) else {
        return;
    };
    let config = LoadedConfig::defaults(Platform::current()).config;
    let mut fonts = Fonts::new(None, &config::font_spec(&config), SCALE).expect("fonts");
    let m = *fonts.metrics();
    let term = FairMutex::new(Terminal::new(
        TermSize::new(4, 2),
        config::term_config(&config),
    ));
    let mut render = PaneRender::default();
    meltty_app::paint::update_snapshot(&term, &mut render);
    let (width, height) = (4 * m.cell_width + 20, 2 * m.cell_height + 20);
    let mut panes = [PanePaint {
        render: &mut render,
        tile: meltty_render::Rect::new(0.0, 0.0, width as f32, height as f32),
        origin: (10.0, 10.0),
        focused: true,
        active: true,
        preedit: None,
    }];
    let background = config::term_rgb(config.colors.background);
    let outline = Rgb::new(255, 200, 0);
    let params = FrameParams {
        background,
        opacity: 1.0,
        blink_on: true,
        unfocused_cursor: config.cursor.unfocused,
        dim_inactive: 0.0,
        dividers: &[],
        divider_color: background,
        ligatures: false,
        broadcast: Some(outline),
        decor: Default::default(),
    };
    let mut painter = Painter::new();
    painter.build(&mut renderer, &mut fonts, &mut panes, &params);
    let image = render_scene(&mut renderer, painter.scene(), width, height).expect("render");
    let px = |x: u32, y: u32| {
        let [r, g, b, _] = image.pixel(x, y).expect("pixel");
        Rgb::new(r, g, b)
    };
    assert_eq!(px(0, height / 2), outline, "left edge");
    assert_eq!(px(width - 1, height / 2), outline, "right edge");
    assert_eq!(px(width / 2, 0), outline, "top edge");
    assert_eq!(px(width / 2, height - 1), outline, "bottom edge");
    assert_eq!(px(5, height - 5), background, "inside");
}
