//! Pixel tests of the painter: escape sequences in, rendered pixels out.
//!
//! Each test feeds bytes to a terminal, paints it with the real painter
//! and the default configuration into an offscreen target and checks
//! pixels. Tests skip (pass with a note) on machines without a GPU.

mod common;

use common::Gpu;
use meltty_app::config;
use meltty_app::paint::PaneRender;
use meltty_app::paint::decor::RowSpan;
use meltty_app::paint::fonts::Fonts;
use meltty_app::snapshot_mode::{feed, render_terminal};
use meltty_config::{Config, LoadedConfig, Platform};
use meltty_render::{RendererOptions, RgbaImage};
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
    fn with(input: &[u8], cols: u16, rows: u16, render: PaneRender) -> Option<Shot> {
        let config = LoadedConfig::defaults(Platform::current()).config;
        Shot::with_config(input, cols, rows, render, config)
    }

    /// [`Shot::with`] in `config`.
    fn with_config(
        input: &[u8],
        cols: u16,
        rows: u16,
        mut render: PaneRender,
        config: Config,
    ) -> Option<Shot> {
        let mut renderer = common::gpu()?;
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
fn paste_previews_rise_above_the_question() {
    use meltty_app::paste_preview::PastePreview;
    use meltty_config::Appearance;

    let mut text = String::from("cd ~/src/meltty\n\x1b[31mred\x1b[0m\tand a tab\n");
    text.push_str(&"a very long line that does not fit ".repeat(4));
    text.push('\n');
    for i in 0..37 {
        text.push_str(&format!("echo {i}\n"));
    }
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut render = PaneRender::default();
        render.decor.banner =
            Some("Paste 40 lines? They may run as commands.  Enter: yes  Esc: no".into());
        render.decor.paste_preview = Some(PastePreview::new(&text));
        let mut config = LoadedConfig::defaults(Platform::current()).config;
        config.set_system_appearance(appearance);
        let input = b"$ ls\r\nCargo.toml  crates  docs\r\n$ ";
        let Some(shot) = Shot::with_config(input, 40, 12, render, config) else {
            return;
        };
        if let Some(dir) = std::env::var_os("MELTTY_TEST_PNG_DIR") {
            let name = format!("paste-preview-{appearance:?}.png").to_lowercase();
            let path = std::path::Path::new(&dir).join(name);
            meltty_app::snapshot_mode::write_png(&path, &shot.image).unwrap();
        }
        // Half of 12 rows: the banner on row 11 and rows 6 to 10 above
        // it, four lines of the text and how many more there are.
        let bg = shot.background();
        let panel = shot.centre(39, 6);
        assert!(distance(panel, bg) > 10, "a panel: {panel:?} on {bg:?}");
        assert_eq!(shot.centre(39, 10), panel, "to the banner");
        assert_eq!(shot.centre(39, 5), bg, "half the pane at most");
        assert!(shot.has_ink(0, 0), "the pane above shows");
        // The Esc in red.
        let red = config::term_rgb(shot.config.colors.normal.red);
        let reddest = shot
            .cell_pixels(1, 7, 1)
            .iter()
            .map(|&(_, _, p)| distance(p, red))
            .min()
            .unwrap();
        assert!(reddest < 120, "the control character is red: {reddest}");
        // The long line ends in `…` in the column before the last.
        let ink = |col, row| {
            shot.cell_pixels(col, row, 1)
                .iter()
                .any(|&(_, _, p)| distance(p, panel) > 60)
        };
        assert!(ink(38, 8), "the ellipsis");
        assert!(!ink(39, 8), "the last column stays empty");
        assert!(ink(1, 10), "+37 more lines");
    }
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
fn renderer_with_atlas(side: u32) -> Option<Gpu> {
    let mut options = RendererOptions::default();
    options.atlas = meltty_render::AtlasOptions {
        initial_size: side,
        max_mask_size: side,
        max_color_size: side,
    };
    common::gpu_with(options)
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
    let mut big = common::gpu().expect("renderer");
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
        chrome: None,
        decor: Default::default(),
        timestamps: None,
        palette: None,
        title_bars: &[],
        corner_handle: None,
        pane_drag: None,
        menu: None,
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
        chrome: None,
        decor: Default::default(),
        timestamps: None,
        palette: None,
        title_bars: &[],
        corner_handle: None,
        pane_drag: None,
        menu: None,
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

#[test]
fn title_bars_keep_their_colours_over_dimmed_panes() {
    use meltty_app::paint::tab_bar::TitleBarPaint;
    use meltty_app::paint::{FrameParams, Painter, PanePaint};
    use meltty_app::pane_title::{TitleColors, TitleState};
    use meltty_app::snapshot_mode::render_scene;

    let Some(mut renderer) = renderer_with_atlas(1024) else {
        return;
    };
    let config = LoadedConfig::defaults(Platform::current()).config;
    let mut fonts = Fonts::new(None, &config::font_spec(&config), SCALE).expect("fonts");
    let m = *fonts.metrics();
    let term = || {
        FairMutex::new(Terminal::new(
            TermSize::new(20, 2),
            config::term_config(&config),
        ))
    };
    let (left, right) = (term(), term());
    let (mut left_render, mut right_render) = (PaneRender::default(), PaneRender::default());
    meltty_app::paint::update_snapshot(&left, &mut left_render);
    meltty_app::paint::update_snapshot(&right, &mut right_render);
    let bar_height = meltty_app::pane_title::bar_height(m.cell_height) as f32;
    let pane_width = (20 * m.cell_width) as f32;
    let height = bar_height + (2 * m.cell_height) as f32;
    let (width, height_px) = (2 * 20 * m.cell_width, height as u32);
    let tile = |x: f32| meltty_render::Rect::new(x, 0.0, pane_width, height);
    let mut panes = [
        PanePaint {
            render: &mut left_render,
            tile: tile(0.0),
            origin: (0.0, bar_height),
            focused: true,
            active: true,
            preedit: None,
        },
        PanePaint {
            render: &mut right_render,
            tile: tile(pane_width),
            origin: (pane_width, bar_height),
            focused: false,
            active: false,
            preedit: None,
        },
    ];
    let colors = TitleColors::new(&config);
    let red = Rgb::new(0xc8, 0, 3);
    let (active_bg, active_fg) = colors.tinted(TitleState::Active, Some(red));
    let (inactive_bg, inactive_fg) = colors.of(TitleState::Inactive);
    let bell = Rgb::new(0xe5, 0xc0, 0x7b);
    let bar = |x: f32| meltty_render::Rect::new(x, 0.0, pane_width, bar_height);
    let bars = [
        TitleBarPaint {
            rect: bar(0.0),
            bar: bar(0.0),
            title: "vim",
            background: active_bg,
            foreground: active_fg,
            bell: None,
            watched: false,
        },
        TitleBarPaint {
            rect: bar(pane_width),
            bar: bar(pane_width),
            title: "make",
            background: inactive_bg,
            foreground: inactive_fg,
            bell: Some(bell),
            watched: true,
        },
    ];
    let background = config::term_rgb(config.colors.background);
    let params = FrameParams {
        background,
        opacity: 1.0,
        blink_on: true,
        unfocused_cursor: config.cursor.unfocused,
        dim_inactive: 0.5,
        dividers: &[],
        divider_color: background,
        ligatures: false,
        broadcast: None,
        chrome: None,
        decor: Default::default(),
        timestamps: None,
        palette: None,
        title_bars: &bars,
        corner_handle: None,
        pane_drag: None,
        menu: None,
    };
    let mut painter = Painter::new();
    painter.build(&mut renderer, &mut fonts, &mut panes, &params);
    let image = render_scene(&mut renderer, painter.scene(), width, height_px).expect("render");
    let px = |x: u32, y: u32| {
        let [r, g, b, _] = image.pixel(x, y).expect("pixel");
        Rgb::new(r, g, b)
    };
    let right_x = 20 * m.cell_width;
    assert_eq!(px(2, 2), red, "the focused pane's own colour");
    assert_eq!(px(right_x + 2, 2), inactive_bg, "not dimmed with its pane");
    assert_ne!(
        px(right_x + 2, height_px - 2),
        background,
        "the pane under it is dimmed"
    );
    // The titles are centred in their bars, the bell dot before one.
    let ink = |x0: u32, x1: u32, color: Rgb| {
        (x0..x1).any(|x| (0..bar_height as u32).any(|y| distance(px(x, y), color) < 40))
    };
    let middle = 10 * m.cell_width;
    assert!(ink(
        middle - m.cell_width * 2,
        middle + m.cell_width * 2,
        active_fg
    ));
    assert!(!ink(0, 4 * m.cell_width, active_fg), "nothing at the left");
    assert!(ink(right_x + 4 * m.cell_width, right_x + middle, bell));
    // A watched pane's ring after its title, none after the other's.
    let after = |x: u32| (x + 12 * m.cell_width, x + 14 * m.cell_width);
    let (x0, x1) = after(right_x);
    assert!(ink(x0, x1, inactive_fg), "the ring after \"make\"");
    let (x0, x1) = after(0);
    assert!(!ink(x0, x1, active_fg), "no ring after \"vim\"");
}

#[test]
fn a_pane_without_a_tab_bar_shows_progress_along_its_top() {
    let Some(shot) = Shot::new(b"\x1b]9;4;1;50\x07", 10, 2) else {
        return;
    };
    let normal = config::term_rgb(shot.config.colors.progress.normal);
    let width = shot.image.width;
    assert_eq!(shot.px(width / 4, 1), normal, "the filled half");
    assert_ne!(shot.px(width * 3 / 4, 1), normal, "the rest");
    assert_eq!(shot.px(width / 4, shot.origin.1 + 2), shot.background());

    let Some(shot) = Shot::new(b"\x1b]9;4;2\x07", 10, 2) else {
        return;
    };
    let error = config::term_rgb(shot.config.colors.progress.error);
    assert_eq!(shot.px(width * 3 / 4, 1), error, "a whole bar");

    let Some(shot) = Shot::new(b"\x1b]9;4;1;50\x07\x1b]9;4;0\x07", 10, 2) else {
        return;
    };
    assert_eq!(shot.px(width / 4, 1), shot.background(), "removed");
}

/// Render a 3-tab bar `cols` cells wide with `tabs`, the middle tab
/// active; returns the image, the bar's layout and the cell metrics.
fn render_tab_bar(
    tabs: &[meltty_app::tabs::TabView<'_>],
    cols: u32,
) -> Option<(
    meltty_render::RgbaImage,
    meltty_app::tabs::bar::BarLayout,
    meltty_font::CellMetrics,
    Config,
)> {
    use meltty_app::paint::tab_bar::{ChromePaint, TabBarPaint};
    use meltty_app::paint::{FrameParams, Painter};
    use meltty_app::snapshot_mode::render_scene;
    use meltty_app::tabs::ChromeColors;
    use meltty_app::tabs::bar::{self, BarLayout};

    let mut renderer = renderer_with_atlas(1024)?;
    let config = LoadedConfig::defaults(Platform::current()).config;
    let mut fonts = Fonts::new(None, &config::font_spec(&config), SCALE).expect("fonts");
    let m = *fonts.metrics();
    let (width, height) = (cols * m.cell_width, bar::height(m.cell_height));
    let layout = BarLayout::new(
        meltty_mux::Rect::new(0, 0, width, height),
        tabs.len(),
        1,
        m.cell_width,
    );
    let chrome = ChromePaint {
        row: None,
        tab_bar: Some(TabBarPaint {
            layout: &layout,
            tabs,
            above: None,
        }),
        pane_bars: &[],
        badges: &[],
        colors: ChromeColors::new(&config),
        phase: 0.5,
    };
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
        chrome: Some(&chrome),
        decor: Default::default(),
        timestamps: None,
        palette: None,
        title_bars: &[],
        corner_handle: None,
        pane_drag: None,
        menu: None,
    };
    let mut painter = Painter::new();
    painter.build(&mut renderer, &mut fonts, &mut [], &params);
    let image = render_scene(&mut renderer, painter.scene(), width, height).expect("render");
    Some((image, layout, m, config))
}

#[test]
fn the_tab_bar_shows_titles_and_each_tabs_progress() {
    use meltty_app::tabs::TabView;
    use meltty_app::tabs::bar;
    use meltty_term::{Progress, ProgressState};

    let progress = |state, percent| Some(Progress { state, percent });
    let tabs = [
        TabView {
            title: "build",
            active: false,
            progress: progress(ProgressState::Normal, Some(40)),
            color: None,
            mark: None,
            shortcut: None,
            watched: false,
        },
        TabView {
            title: "test",
            active: true,
            progress: progress(ProgressState::Error, None),
            color: None,
            mark: None,
            shortcut: None,
            watched: false,
        },
        TabView {
            title: "fetch",
            active: false,
            progress: progress(ProgressState::Indeterminate, None),
            color: None,
            mark: None,
            shortcut: None,
            watched: false,
        },
    ];
    let Some((image, layout, m, config)) = render_tab_bar(&tabs, 60) else {
        return;
    };
    let px = |x: u32, y: u32| {
        let [r, g, b, _] = image.pixel(x, y).expect("pixel");
        Rgb::new(r, g, b)
    };
    let normal = config::term_rgb(config.colors.progress.normal);
    let error = config::term_rgb(config.colors.progress.error);
    let bar_bg = config::term_rgb(config.colors.tab_bar.background);
    let active_bg = config::term_rgb(config.colors.tab_bar.active_background);
    let t = bar::progress_thickness(m.cell_height);
    let y = layout.rect.height - 2 * t + t / 2;
    // Where the progress bar of tab `i` is `fraction` along.
    let at = |i: usize, fraction: f32| {
        let tab = layout.tab(i).expect("tab");
        let start = tab.x as f32 + m.cell_width as f32;
        let len = tab.width as f32 - 2.0 * m.cell_width as f32;
        px((start + fraction * len) as u32, y)
    };
    assert_eq!(at(0, 0.2), normal, "40%: filled at 20%");
    assert_ne!(at(0, 0.6), normal, "40%: not at 60%");
    assert_eq!(at(1, 0.1), error);
    assert_eq!(
        at(1, 0.9),
        error,
        "an error without a percentage fills the bar"
    );
    assert_eq!(
        at(2, 0.5),
        normal,
        "indeterminate: the segment in the middle"
    );
    assert_ne!(at(2, 0.1), normal);

    // The active tab stands out; titles have ink.
    let tab0 = layout.tab(0).expect("tab");
    let tab1 = layout.tab(1).expect("tab");
    assert_eq!(px(tab0.x as u32 + 2, 2), bar_bg);
    assert_eq!(px(tab1.x as u32 + 2, 2), active_bg);
    let ink = (0..layout.rect.height)
        .flat_map(|y| (tab0.x as u32..tab0.right() as u32).map(move |x| (x, y)))
        .filter(|&(x, y)| distance(px(x, y), bar_bg) > 100)
        .count();
    assert!(ink > 50, "title ink: {ink}");
}

#[test]
fn a_coloured_tab_is_filled_with_its_colour() {
    use meltty_app::tabs::{ChromeColors, TabView};

    let red = Rgb::new(200, 40, 40);
    let green = Rgb::new(40, 160, 60);
    let tab = |title, active, color| TabView {
        title,
        active,
        progress: None,
        color,
        mark: None,
        shortcut: None,
        watched: false,
    };
    let tabs = [
        tab("plain", false, None),
        tab("red", true, Some(red)),
        tab("green", false, Some(green)),
    ];
    let Some((image, layout, _, config)) = render_tab_bar(&tabs, 60) else {
        return;
    };
    let px = |x: u32, y: u32| {
        let [r, g, b, _] = image.pixel(x, y).expect("pixel");
        Rgb::new(r, g, b)
    };
    let colors = ChromeColors::new(&config);
    let corner = |i: usize| {
        let tab = layout.tab(i).expect("tab");
        px(tab.x as u32 + 3, 3)
    };
    assert_eq!(corner(0), colors.background);
    assert_eq!(corner(1), red, "the active tab in its colour");
    assert_eq!(corner(2), colors.tab(false, Some(green)).0, "faded");
    assert_ne!(corner(2), colors.background);
}

#[test]
fn background_tabs_show_activity_and_bell_marks() {
    use meltty_app::tabs::{ChromeColors, Mark, TabView};

    let tab = |title, active, mark| TabView {
        title,
        active,
        progress: None,
        color: None,
        mark,
        shortcut: None,
        watched: false,
    };
    let marked = [
        tab("output", false, Some(Mark::Activity)),
        tab("active", true, Some(Mark::Bell)),
        tab("bell", false, Some(Mark::Bell)),
    ];
    let plain = [
        tab("output", false, None),
        tab("active", true, None),
        tab("bell", false, None),
    ];
    let (Some((image, layout, m, config)), Some((before, _, _, _))) =
        (render_tab_bar(&marked, 60), render_tab_bar(&plain, 60))
    else {
        return;
    };
    let colors = ChromeColors::new(&config);
    // Pixels of tab `i` within reach of `color`.
    let count = |image: &meltty_render::RgbaImage, i: usize, color: Rgb| {
        let tab = layout.tab(i).expect("tab");
        (0..layout.rect.height)
            .flat_map(|y| (tab.x as u32..tab.right() as u32).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let [r, g, b, _] = image.pixel(x, y).expect("pixel");
                distance(Rgb::new(r, g, b), color) < 60
            })
            .count()
    };
    let dot = ((m.cell_height as f32 * 0.25).round().max(4.0) as usize).pow(2);
    assert!(count(&image, 2, colors.paused) >= dot / 2, "bell dot");
    assert_eq!(
        count(&image, 0, colors.paused),
        0,
        "activity is not the bell"
    );
    assert_eq!(
        count(&image, 1, colors.paused),
        0,
        "no marks on the active tab"
    );
    let activity =
        count(&image, 0, colors.foreground).saturating_sub(count(&before, 0, colors.foreground));
    assert!(activity >= dot / 2, "activity dot: {activity}");
}

#[test]
fn watched_tabs_have_a_ring_and_their_mark_on_the_active_tab_too() {
    use meltty_app::tabs::{ChromeColors, Mark, TabView};

    let tab = |title, active, mark, watched| TabView {
        title,
        active,
        progress: None,
        color: None,
        mark,
        shortcut: None,
        watched,
    };
    let marked = [
        tab("watched", true, Some(Mark::Watched), true),
        tab("ring", false, None, true),
        tab("plain", false, None, false),
    ];
    let plain = [
        tab("watched", true, None, false),
        tab("ring", false, None, false),
        tab("plain", false, None, false),
    ];
    let (Some((image, layout, m, config)), Some((before, _, _, _))) =
        (render_tab_bar(&marked, 60), render_tab_bar(&plain, 60))
    else {
        return;
    };
    let colors = ChromeColors::new(&config);
    let count = |image: &meltty_render::RgbaImage, i: usize, color: Rgb| {
        let tab = layout.tab(i).expect("tab");
        (0..layout.rect.height)
            .flat_map(|y| (tab.x as u32..tab.right() as u32).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let [r, g, b, _] = image.pixel(x, y).expect("pixel");
                distance(Rgb::new(r, g, b), color) < 60
            })
            .count()
    };
    let dot = ((m.cell_height as f32 * 0.25).round().max(4.0) as usize).pow(2);
    assert!(
        count(&image, 0, colors.normal) >= dot / 2,
        "the active tab shows a watched pane's activity"
    );
    let ring = count(&image, 1, colors.foreground) - count(&before, 1, colors.foreground);
    assert!(ring >= 4, "a ring after the title: {ring}");
    assert_eq!(
        count(&image, 2, colors.foreground),
        count(&before, 2, colors.foreground),
        "nothing on a tab not watched"
    );
}

#[test]
fn tabs_show_their_shortcut_dimmed_at_the_right() {
    use meltty_app::tabs::TabView;

    let tab = |title, active, shortcut| TabView {
        title,
        active,
        progress: None,
        color: None,
        mark: None,
        shortcut,
        watched: false,
    };
    let with = [
        tab("one", false, Some("⌘1")),
        tab("two", true, Some("⌘2")),
        tab("three", false, Some("⌘3")),
    ];
    let without = [
        tab("one", false, None),
        tab("two", true, None),
        tab("three", false, None),
    ];
    let (Some((image, layout, m, config)), Some((plain, _, _, _))) =
        (render_tab_bar(&with, 60), render_tab_bar(&without, 60))
    else {
        return;
    };
    let bar_bg = config::term_rgb(config.colors.tab_bar.background);
    let fg = config::term_rgb(config.colors.tab_bar.foreground);
    // The brightest pixel of tab 0 between `from` and `to` cells from its
    // left, as its distance from the bar's background.
    let brightest = |image: &meltty_render::RgbaImage, from: u32, to: u32| {
        let tab = layout.tab(0).expect("tab");
        (0..layout.rect.height)
            .flat_map(|y| {
                (tab.x as u32 + from * m.cell_width..tab.x as u32 + to * m.cell_width)
                    .map(move |x| (x, y))
            })
            .map(|(x, y)| {
                let [r, g, b, _] = image.pixel(x, y).expect("pixel");
                distance(Rgb::new(r, g, b), bar_bg)
            })
            .max()
            .unwrap_or(0)
    };
    let cells = layout.tab(0).expect("tab").width / m.cell_width;
    let shortcut = brightest(&image, cells - 3, cells - 1);
    assert!(shortcut > 30, "the shortcut has ink: {shortcut}");
    assert_eq!(brightest(&plain, cells - 3, cells - 1), 0, "none without");
    let title = brightest(&image, 0, cells - 4);
    assert!(
        shortcut < title && title <= distance(fg, bar_bg),
        "the shortcut ({shortcut}) is dimmer than the title ({title})"
    );

    // Tabs too narrow for the shortcut and a few cells of title.
    let long = [
        tab("one", false, Some("Alt+1")),
        tab("two", true, Some("Alt+2")),
        tab("three", false, Some("Alt+3")),
    ];
    let Some((narrow, layout, m, _)) = render_tab_bar(&long, 30) else {
        return;
    };
    let tab0 = layout.tab(0).expect("tab");
    let right = (0..layout.rect.height)
        .flat_map(|y| {
            (tab0.right() as u32 - 3 * m.cell_width..tab0.right() as u32).map(move |x| (x, y))
        })
        .filter(|&(x, y)| {
            let [r, g, b, _] = narrow.pixel(x, y).expect("pixel");
            distance(Rgb::new(r, g, b), bar_bg) > 30
        })
        .count();
    assert_eq!(right, 0, "no shortcut in a narrow tab");
}

/// What a unified title row shows in [`render_row`].
#[derive(Default)]
struct RowCase<'a> {
    /// The tabs (the middle one active), or none for the title.
    tabs: Option<&'a [meltty_app::tabs::TabView<'a>]>,
    title: &'a str,
    color: Option<Rgb>,
    progress: Option<meltty_term::Progress>,
    hover: Option<meltty_app::tabs::row::RowButton>,
    pressed: Option<meltty_app::tabs::row::RowButton>,
    dim: bool,
    window_buttons: bool,
    menu_button: bool,
    watched: bool,
    alert: bool,
}

/// A rendered unified title row.
struct RowShot {
    image: RgbaImage,
    layout: meltty_app::tabs::row::RowLayout,
    metrics: meltty_font::CellMetrics,
    colors: meltty_app::tabs::ChromeColors,
}

impl RowShot {
    fn px(&self, x: i32, y: i32) -> Rgb {
        let [r, g, b, _] = self.image.pixel(x as u32, y as u32).expect("pixel");
        Rgb::new(r, g, b)
    }

    /// Pixels in `rect` further than 60 from `from`.
    fn ink(&self, rect: meltty_mux::Rect, from: Rgb) -> usize {
        self.pixels(rect)
            .filter(|&p| distance(p, from) > 60)
            .count()
    }

    /// The largest distance from `from` of a pixel in `rect`.
    fn brightest(&self, rect: meltty_mux::Rect, from: Rgb) -> u32 {
        self.pixels(rect)
            .map(|p| distance(p, from))
            .max()
            .unwrap_or(0)
    }

    fn pixels(&self, rect: meltty_mux::Rect) -> impl Iterator<Item = Rgb> + '_ {
        (rect.y..rect.bottom())
            .flat_map(move |y| (rect.x..rect.right()).map(move |x| self.px(x, y)))
    }
}

/// Render a unified title row `cols` cells wide, as high as a 32 pt title
/// bar, the system's window buttons taking 78 pt at its left unless
/// meltty draws its own.
fn render_row(case: &RowCase<'_>, cols: u32) -> Option<RowShot> {
    use meltty_app::layout;
    use meltty_app::paint::tab_bar::{ChromePaint, RowPaint};
    use meltty_app::paint::{FrameParams, Painter};
    use meltty_app::snapshot_mode::render_scene;
    use meltty_app::tabs::ChromeColors;
    use meltty_app::tabs::row::{self, RowLayout, RowSpec};

    let mut renderer = renderer_with_atlas(1024)?;
    let config = LoadedConfig::defaults(Platform::current()).config;
    let mut fonts = Fonts::new(None, &config::font_spec(&config), SCALE).expect("fonts");
    let m = *fonts.metrics();
    let height = row::height(layout::px(32.0, SCALE), m.cell_height);
    let width = cols * m.cell_width;
    let layout = RowLayout::new(
        meltty_mux::Rect::new(0, 0, width, height),
        RowSpec {
            left: if case.window_buttons {
                0
            } else {
                layout::px(78.0, SCALE)
            },
            window_buttons: case.window_buttons,
            menu_button: case.menu_button,
            tabs: case.tabs.map(|tabs| (tabs.len(), 1)),
            cell_width: m.cell_width,
        },
    );
    let colors = ChromeColors::new(&config);
    let chrome = ChromePaint {
        row: Some(RowPaint {
            layout: &layout,
            tabs: case.tabs.unwrap_or(&[]),
            title: case.title,
            color: case.color,
            progress: case.progress,
            hover: case.hover,
            pressed: case.pressed,
            dim: case.dim,
            watched: case.watched,
            alert: case.alert,
        }),
        tab_bar: None,
        pane_bars: &[],
        badges: &[],
        colors,
        phase: 0.5,
    };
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
        chrome: Some(&chrome),
        decor: Default::default(),
        timestamps: None,
        palette: None,
        title_bars: &[],
        corner_handle: None,
        pane_drag: None,
        menu: None,
    };
    let mut painter = Painter::new();
    painter.build(&mut renderer, &mut fonts, &mut [], &params);
    let image = render_scene(&mut renderer, painter.scene(), width, height).expect("render");
    if let Some(dir) = std::env::var_os("MELTTY_TEST_PNG_DIR") {
        let name = format!(
            "row-{}{}{}.png",
            case.title,
            if case.window_buttons { "-buttons" } else { "" },
            if case.hover.is_some() { "-hover" } else { "" }
        );
        let path = std::path::Path::new(&dir).join(name);
        meltty_app::snapshot_mode::write_png(&path, &image).unwrap();
    }
    Some(RowShot {
        image,
        layout,
        metrics: m,
        colors,
    })
}

#[test]
fn the_unified_row_shows_tabs_between_the_window_buttons_and_plus() {
    use meltty_app::tabs::TabView;
    use meltty_term::{Progress, ProgressState};

    let red = Rgb::new(200, 40, 40);
    let tabs = [
        TabView {
            title: "red",
            active: false,
            progress: None,
            color: Some(red),
            mark: None,
            shortcut: Some("⌘1"),
            watched: false,
        },
        TabView {
            title: "active",
            active: true,
            progress: None,
            color: None,
            mark: None,
            shortcut: Some("⌘2"),
            watched: false,
        },
        TabView {
            title: "build",
            active: false,
            progress: Some(Progress {
                state: ProgressState::Normal,
                percent: Some(100),
            }),
            color: None,
            mark: None,
            shortcut: Some("⌘3"),
            watched: false,
        },
    ];
    let case = RowCase {
        tabs: Some(&tabs),
        ..RowCase::default()
    };
    let Some(shot) = render_row(&case, 100) else {
        return;
    };
    let colors = shot.colors;
    let rect = shot.layout.rect;
    let bar = shot.layout.tabs.as_ref().expect("tabs");
    // The system's buttons' place: the row's colour and nothing else.
    let gap = meltty_mux::Rect::new(0, 0, shot.layout.title.x as u32, rect.height);
    assert_eq!(shot.ink(gap, colors.background), 0, "room for the buttons");
    assert_eq!(bar.tab(0).map(|t| t.x), Some(shot.layout.title.x));
    let tab = |i: usize| bar.tab(i).expect("tab");
    assert_eq!(shot.px(tab(0).x + 3, 3), colors.tab(false, Some(red)).0);
    assert_eq!(shot.px(tab(1).x + 3, 3), colors.active_background);
    assert!(shot.ink(tab(1), colors.active_background) > 0, "a title");
    let t = meltty_app::tabs::bar::progress_thickness(shot.metrics.cell_height) as i32;
    let y = rect.height as i32 - 2 * t + t / 2;
    assert_eq!(
        shot.px(tab(2).x + tab(2).width as i32 / 2, y),
        colors.normal
    );
    // "+" at the right end, after the last tab.
    let plus = shot.layout.new_tab;
    assert_eq!(tab(2).right(), plus.x);
    assert_eq!(plus.right(), rect.right());
    let mid = (
        plus.x + plus.width as i32 / 2,
        plus.y + plus.height as i32 / 2,
    );
    assert!(distance(shot.px(mid.0, mid.1), colors.background) > 60, "+");
    assert_eq!(shot.px(plus.x + 1, plus.y + 1), colors.background);
}

#[test]
fn the_unified_row_shows_the_title_without_tabs() {
    use meltty_term::{Progress, ProgressState};

    let case = RowCase {
        title: "vim notes.md",
        progress: Some(Progress {
            state: ProgressState::Error,
            percent: None,
        }),
        ..RowCase::default()
    };
    let Some(shot) = render_row(&case, 100) else {
        return;
    };
    let colors = shot.colors;
    let rect = shot.layout.rect;
    let cw = shot.metrics.cell_width as i32;
    let centre = rect.width as i32 / 2;
    let around =
        |from: i32, to: i32| meltty_mux::Rect::new(from, 0, (to - from) as u32, rect.height);
    assert!(
        shot.ink(around(centre - 3 * cw, centre + 3 * cw), colors.background) > 0,
        "the title in the middle"
    );
    assert_eq!(
        shot.ink(around(0, centre - 10 * cw), colors.background),
        0,
        "nothing left of it"
    );
    let t = meltty_app::tabs::bar::progress_thickness(shot.metrics.cell_height) as i32;
    let y = rect.height as i32 - 2 * t + t / 2;
    assert_eq!(shot.px(centre, y), colors.error, "its progress under it");
    assert!(shot.layout.tabs.is_none());

    // A tab colour fills the row.
    let teal = Rgb::new(20, 120, 120);
    let case = RowCase {
        title: "vim notes.md",
        color: Some(teal),
        ..RowCase::default()
    };
    let Some(shot) = render_row(&case, 100) else {
        return;
    };
    assert_eq!(shot.px(3, 3), teal);
    assert_eq!(shot.px(rect.width as i32 - 3, 3), teal);
}

#[test]
fn the_unified_row_marks_the_title_of_a_watched_tab() {
    // An empty title leaves only the marks in the middle of the row.
    let plain = RowCase::default();
    let watched = RowCase {
        watched: true,
        ..RowCase::default()
    };
    let alert = RowCase {
        watched: true,
        alert: true,
        ..RowCase::default()
    };
    let (Some(plain), Some(watched), Some(alert)) = (
        render_row(&plain, 100),
        render_row(&watched, 100),
        render_row(&alert, 100),
    ) else {
        return;
    };
    let colors = plain.colors;
    let title = plain.layout.title;
    assert_eq!(plain.ink(title, colors.background), 0, "no marks");
    let near = |shot: &RowShot, color| shot.pixels(title).any(|p| distance(p, color) < 40);
    assert!(near(&watched, colors.active_foreground), "a ring");
    assert!(
        !near(&watched, colors.normal),
        "no dot before anything happened"
    );
    assert!(near(&alert, colors.normal), "a dot once something did");

    // With a title, the dot is before it and the ring after it.
    let case = RowCase {
        title: "make",
        watched: true,
        alert: true,
        ..RowCase::default()
    };
    let Some(shot) = render_row(&case, 100) else {
        return;
    };
    let shot = &shot;
    let columns = |color| {
        let xs = (title.y..title.bottom()).flat_map(|y| {
            (title.x..title.right()).filter(move |&x| distance(shot.px(x, y), color) < 40)
        });
        let xs: Vec<i32> = xs.collect();
        (xs.iter().min().copied(), xs.iter().max().copied())
    };
    let (Some(dot), _) = columns(colors.normal) else {
        panic!("a dot");
    };
    let (Some(first), Some(last)) = columns(colors.active_foreground) else {
        panic!("a title");
    };
    let cw = shot.metrics.cell_width as i32;
    assert!(dot < first, "the dot before the title");
    // "make" and its ring: about six cells, centred together.
    let centre = (first + last) / 2;
    let row = shot.layout.rect;
    let middle = row.x + row.width as i32 / 2;
    assert!((centre - middle).abs() <= cw, "{centre} vs {middle}");
    assert!(last - first > 4 * cw, "the ring after \"make\"");
}

#[test]
fn a_watched_pane_has_a_ring_in_its_corner_filled_after_output() {
    use meltty_app::paint::tab_bar::ChromePaint;
    use meltty_app::paint::ui::WatchBadgePaint;
    use meltty_app::paint::{FrameParams, Painter};
    use meltty_app::snapshot_mode::render_scene;
    use meltty_app::tabs::ChromeColors;

    let Some(mut renderer) = renderer_with_atlas(1024) else {
        return;
    };
    let config = LoadedConfig::defaults(Platform::current()).config;
    let mut fonts = Fonts::new(None, &config::font_spec(&config), SCALE).expect("fonts");
    let m = *fonts.metrics();
    let (width, height) = (10 * m.cell_width, 2 * m.cell_height);
    let tile = meltty_mux::Rect::new(0, 0, width, height);
    let cell = meltty_mux::Size::new(m.cell_width, m.cell_height);
    let rect = meltty_app::pane_title::watch_badge(tile, cell, false);
    let background = config::term_rgb(config.colors.background);
    let (disc, ring) = (Rgb::new(90, 30, 40), Rgb::new(230, 230, 230));
    let alert = config::term_rgb(config.colors.progress.normal);
    let mut render = |alert: Option<Rgb>| {
        let badges = [WatchBadgePaint {
            rect: meltty_app::layout::rect(rect),
            background: disc,
            ring,
            alert,
        }];
        let chrome = ChromePaint {
            row: None,
            tab_bar: None,
            pane_bars: &[],
            badges: &badges,
            colors: ChromeColors::new(&config),
            phase: 0.5,
        };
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
            chrome: Some(&chrome),
            decor: Default::default(),
            timestamps: None,
            palette: None,
            title_bars: &[],
            corner_handle: None,
            pane_drag: None,
            menu: None,
        };
        let mut painter = Painter::new();
        painter.build(&mut renderer, &mut fonts, &mut [], &params);
        render_scene(&mut renderer, painter.scene(), width, height).expect("render")
    };
    let px = |image: &meltty_render::RgbaImage, x: i32, y: i32| {
        let [r, g, b, _] = image.pixel(x as u32, y as u32).expect("pixel");
        Rgb::new(r, g, b)
    };
    let (cx, cy) = (
        rect.x + rect.width as i32 / 2,
        rect.y + rect.height as i32 / 2,
    );
    let hollow = render(None);
    assert!(
        distance(px(&hollow, cx, cy), disc) < 30,
        "the disc shows through the ring"
    );
    let row: Vec<Rgb> = (rect.x..rect.right()).map(|x| px(&hollow, x, cy)).collect();
    assert!(row.iter().any(|&p| distance(p, ring) < 60), "the ring");
    assert_eq!(px(&hollow, 2, 2), background, "only the corner");
    assert_eq!(px(&hollow, rect.x - 2, cy), background);
    let filled = render(Some(alert));
    assert_eq!(px(&filled, cx, cy), alert, "filled once something happened");
    if let Some(dir) = std::env::var_os("MELTTY_TEST_PNG_DIR") {
        let dir = std::path::Path::new(&dir);
        meltty_app::snapshot_mode::write_png(&dir.join("badge-hollow.png"), &hollow).unwrap();
        meltty_app::snapshot_mode::write_png(&dir.join("badge-filled.png"), &filled).unwrap();
    }
}

#[test]
fn an_inactive_windows_row_fades() {
    use meltty_app::tabs::TabView;

    let tab = |title, active| TabView {
        title,
        active,
        progress: None,
        color: None,
        mark: None,
        shortcut: None,
        watched: false,
    };
    let tabs = [tab("one", false), tab("two", true), tab("three", false)];
    let active = RowCase {
        tabs: Some(&tabs),
        ..RowCase::default()
    };
    let inactive = RowCase {
        tabs: Some(&tabs),
        dim: true,
        ..RowCase::default()
    };
    let (Some(on), Some(off)) = (render_row(&active, 100), render_row(&inactive, 100)) else {
        return;
    };
    let colors = on.colors;
    let bar = on.layout.tabs.as_ref().expect("tabs");
    for (i, background) in [(0, colors.background), (1, colors.active_background)] {
        let rect = bar.tab(i).expect("tab");
        let (bright, dim) = (
            on.brightest(rect, background),
            off.brightest(rect, background),
        );
        assert!(
            dim < bright && dim > 0,
            "tab {i}: dimmed {dim}, focused {bright}"
        );
    }
    assert_eq!(off.px(3, 3), colors.background, "the fills stay");
}

#[test]
fn drawn_window_buttons_end_the_row_and_highlight_under_the_pointer() {
    use meltty_app::tabs::row::RowButton;

    let plain = RowCase {
        title: "shell",
        window_buttons: true,
        menu_button: true,
        ..RowCase::default()
    };
    let hovered = RowCase {
        hover: Some(RowButton::Close),
        pressed: Some(RowButton::NewTab),
        ..plain
    };
    let (Some(shot), Some(hover)) = (render_row(&plain, 100), render_row(&hovered, 100)) else {
        return;
    };
    let colors = shot.colors;
    let layout = &shot.layout;
    for button in [
        RowButton::NewTab,
        RowButton::Menu,
        RowButton::Minimize,
        RowButton::Maximize,
        RowButton::Close,
    ] {
        let area = layout.button(button).expect("drawn");
        assert!(
            shot.ink(area, colors.background) > 0,
            "{button:?} has an icon"
        );
    }
    let close = layout.button(RowButton::Close).expect("close");
    assert_eq!(close.right(), layout.rect.right(), "close ends the row");
    // The menu button between + and the window buttons: three lines.
    let menu = layout.button(RowButton::Menu).expect("menu");
    assert_eq!(menu.x, layout.new_tab.right());
    let lines = (menu.y..menu.bottom())
        .map(|y| (menu.x..menu.right()).any(|x| distance(shot.px(x, y), colors.background) > 60))
        .collect::<Vec<bool>>();
    let strokes = lines.windows(2).filter(|w| !w[0] && w[1]).count();
    assert_eq!(strokes, 3, "three lines");
    // The highlight: a round fill behind the icon, off the icon's strokes.
    let spot = |b: RowButton| {
        let r = layout.button(b).expect("button");
        let side = (shot.metrics.cell_height as f32 * 1.25).round() as i32;
        let side = side.min(r.width as i32).min(r.height as i32);
        (
            r.x + r.width as i32 / 2 - side / 4 - 1,
            r.y + r.height as i32 / 2 + side / 3,
        )
    };
    for button in [RowButton::Close, RowButton::NewTab] {
        let (x, y) = spot(button);
        assert_eq!(shot.px(x, y), colors.background, "{button:?} plain");
        assert_ne!(hover.px(x, y), colors.background, "{button:?} highlighted");
    }
    let (x, y) = spot(RowButton::Minimize);
    assert_eq!(hover.px(x, y), colors.background, "only those");
    let pressed = distance(
        hover.px(spot(RowButton::NewTab).0, spot(RowButton::NewTab).1),
        colors.background,
    );
    let over = distance(
        hover.px(spot(RowButton::Close).0, spot(RowButton::Close).1),
        colors.background,
    );
    assert!(
        pressed > over,
        "pressed ({pressed}) shows more than hovered ({over})"
    );
}

#[test]
fn the_command_palette_marks_matches_and_shows_keys() {
    use meltty_app::command_palette::layout::PaletteLayout;
    use meltty_app::command_palette::{CommandPalette, Entry, shortcut_chips};
    use meltty_app::paint::command_palette::{PaletteColors, PalettePaint};
    use meltty_app::paint::{FrameParams, Painter, Popup};
    use meltty_app::snapshot_mode::render_scene;
    use meltty_config::{Action, Keybindings};

    let Some(mut renderer) = renderer_with_atlas(1024) else {
        return;
    };
    let config = LoadedConfig::defaults(Platform::current()).config;
    let mut fonts = Fonts::new(None, &config::font_spec(&config), SCALE).expect("fonts");
    let m = *fonts.metrics();
    let (width, height) = (1400, 900);
    let keys = Keybindings::defaults(Platform::MacOs);
    let entries = Action::simple()
        .map(|a| Entry::action(a.clone(), shortcut_chips(&keys, a, Platform::MacOs)))
        .collect();
    let mut palette = CommandPalette::new(entries, &[], true);
    palette.insert("spr");
    let cell = (m.cell_width, m.cell_height);
    let layout = PaletteLayout::new((width, height), 0.0, cell, SCALE, palette.len())
        .expect("the palette fits");
    palette.set_shown(layout.rows);
    let paint = PalettePaint {
        layout,
        view: palette.view(),
        colors: PaletteColors::new(&config),
    };
    let background = config::term_rgb(config.colors.background);
    let foreground = config::term_rgb(config.colors.foreground);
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
        chrome: None,
        decor: Default::default(),
        timestamps: None,
        palette: Some(Popup::Palette(&paint)),
        title_bars: &[],
        corner_handle: None,
        pane_drag: None,
        menu: None,
    };
    let mut painter = Painter::new();
    painter.build(&mut renderer, &mut fonts, &mut [], &params);
    let image = render_scene(&mut renderer, painter.scene(), width, height).expect("render");
    if let Some(dir) = std::env::var_os("MELTTY_TEST_PNG_DIR") {
        let path = std::path::Path::new(&dir).join("command_palette.png");
        meltty_app::snapshot_mode::write_png(&path, &image).unwrap();
    }
    let px = |x: f32, y: f32| {
        let [r, g, b, _] = image.pixel(x as u32, y as u32).expect("pixel");
        Rgb::new(r, g, b)
    };
    let near = |a: Rgb, b: Rgb| distance(a, b) <= 3;
    let fill = background.mix(foreground, 0.06);
    let selected = fill.mix(foreground, 0.13);
    let l = &layout;
    assert_eq!(px(4.0, 4.0), background, "outside the box");
    let middle = l.panel.x + l.panel.width / 2.0;
    assert!(near(px(middle, l.field.y + 4.0), fill), "the box");
    // The best match is chosen: its row is highlighted, the next is not.
    let band_x = l.panel.x + l.px(8.0);
    assert!(near(px(band_x, l.row(0).y + 3.0), selected), "chosen row");
    assert!(near(px(band_x, l.row(1).y + 3.0), fill), "other rows");
    // "Split Pane Right": S, p and R in the accent colour.
    assert_eq!(
        palette.selected().map(|e| e.title.as_str()),
        Some("Split Pane Right")
    );
    let accent = config::term_rgb(config.colors.progress.normal);
    let row = l.row(0);
    let title_end = l.text_x + 16.0 * l.cell.0;
    let count = |x0: f32, x1: f32, f: &dyn Fn(Rgb) -> bool| {
        let mut n = 0;
        for y in row.y as u32..row.bottom() as u32 {
            for x in x0 as u32..x1 as u32 {
                if f(px(x as f32, y as f32)) {
                    n += 1;
                }
            }
        }
        n
    };
    let marked = count(l.text_x, title_end, &|p| distance(p, accent) < 90);
    assert!(marked > 40, "marked letters: {marked}");
    let unmarked_ink = count(l.text_x, title_end, &|p| distance(p, foreground) < 90);
    assert!(unmarked_ink > 40, "the other letters: {unmarked_ink}");
    // Its keys (⌘ D) as chips at the right.
    let right = l.text_x + l.cols as f32 * l.cell.0;
    let chips = count(right - 6.0 * l.cell.0, right, &|p| {
        distance(p, selected) > 20
    });
    assert!(chips > 100, "key chips: {chips}");
}

#[test]
fn the_theme_list_shows_headers_and_each_themes_colours() {
    use meltty_app::command_palette::layout::PaletteLayout;
    use meltty_app::command_palette::{Command, CommandPalette, Entry, Section};
    use meltty_app::paint::command_palette::{PaletteColors, PalettePaint};
    use meltty_app::paint::{FrameParams, Painter, Popup};
    use meltty_app::settings::themes;
    use meltty_app::snapshot_mode::render_scene;

    let Some(mut renderer) = renderer_with_atlas(1024) else {
        return;
    };
    let config = LoadedConfig::defaults(Platform::current()).config;
    let mut fonts = Fonts::new(None, &config::font_spec(&config), SCALE).expect("fonts");
    let m = *fonts.metrics();
    let (width, height) = (1400, 900);
    let entries = themes::choices()
        .iter()
        .map(|c| {
            let section = if c.dark {
                Section::Dark
            } else {
                Section::Light
            };
            Entry::theme(&c.name, c.keywords(), section, c.strip)
        })
        .collect();
    let mut palette = CommandPalette::themes(entries, Some("meltty Light"), true);
    let cell = (m.cell_width, m.cell_height);
    let layout = PaletteLayout::new((width, height), 0.0, cell, SCALE, palette.lines())
        .expect("the palette fits");
    palette.set_shown(layout.rows);
    let paint = PalettePaint {
        layout,
        view: palette.view(),
        colors: PaletteColors::new(&config),
    };
    let background = config::term_rgb(config.colors.background);
    let foreground = config::term_rgb(config.colors.foreground);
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
        chrome: None,
        decor: Default::default(),
        timestamps: None,
        palette: Some(Popup::Palette(&paint)),
        title_bars: &[],
        corner_handle: None,
        pane_drag: None,
        menu: None,
    };
    let mut painter = Painter::new();
    painter.build(&mut renderer, &mut fonts, &mut [], &params);
    let image = render_scene(&mut renderer, painter.scene(), width, height).expect("render");
    if let Some(dir) = std::env::var_os("MELTTY_TEST_PNG_DIR") {
        let path = std::path::Path::new(&dir).join("theme_list.png");
        meltty_app::snapshot_mode::write_png(&path, &image).unwrap();
    }
    let px = |x: f32, y: f32| {
        let [r, g, b, _] = image.pixel(x as u32, y as u32).expect("pixel");
        Rgb::new(r, g, b)
    };
    let near = |a: Rgb, b: Rgb| distance(a, b) <= 3;
    let fill = background.mix(foreground, 0.06);
    let selected = fill.mix(foreground, 0.13);
    let l = &layout;
    // The list opens at the top: the Light header, then meltty Light,
    // chosen.
    let view = palette.view();
    assert!(view.rows[0].header);
    assert_eq!(view.rows[0].title, "Light");
    assert_eq!(view.selected, Some(1));
    assert_eq!(
        palette.selected().map(|e| e.command.clone()),
        Some(Command::Theme("meltty Light".into()))
    );
    let band_x = l.panel.x + l.px(8.0);
    assert!(
        near(px(band_x, l.row(0).y + 3.0), fill),
        "no band on the header"
    );
    assert!(near(px(band_x, l.row(1).y + 3.0), selected), "chosen row");
    // Its colours at the right: a box in its background, a dot of its
    // text colour first.
    let light = meltty_config::builtin_theme("meltty Light").unwrap();
    let right = l.text_x + l.cols as f32 * l.cell.0;
    let (dot, gap, pad) = (l.px(9.0), l.px(3.0), l.px(5.0));
    let strip_width = 7.0 * dot + 6.0 * gap + 2.0 * pad;
    let row = l.row(1);
    let middle = row.y + row.height / 2.0;
    let strip_top = (middle - (dot + 2.0 * pad) / 2.0).round();
    let strip_x = right - strip_width;
    assert_eq!(
        px(strip_x + l.px(3.0), middle),
        config::term_rgb(light.background),
        "the theme's background"
    );
    assert_eq!(
        px(strip_x + pad + dot / 2.0, strip_top + pad + dot / 2.0),
        config::term_rgb(light.foreground),
        "its text colour"
    );
    assert_eq!(
        px(
            strip_x + pad + 3.0 * (dot + gap) + dot / 2.0,
            strip_top + pad + dot / 2.0
        ),
        config::term_rgb(light.normal.yellow),
        "its yellow"
    );
}

#[test]
fn the_session_picker_shows_two_lines_a_pane_badges_and_a_preview() {
    use meltty_app::paint::sessions::{SessionColors, SessionsPaint};
    use meltty_app::paint::{FrameParams, Painter, Popup};
    use meltty_app::pane::PaneId;
    use meltty_app::sessions::layout::SessionLayout;
    use meltty_app::sessions::{PickerMode, Session, SessionPicker};
    use meltty_app::snapshot_mode::render_scene;
    use meltty_app::tabs::Mark;
    use meltty_config::Appearance;

    let Some(mut renderer) = renderer_with_atlas(1024) else {
        return;
    };
    let session = |process: &str, cwd: &str, tab: &str, window: usize, at: u64| Session {
        process: process.into(),
        cwd: Some(cwd.into()),
        tab: tab.into(),
        window,
        focused_at: at,
        ..Session::new(PaneId::next())
    };
    let mut editor = session("nvim src/main.rs", "~/src/meltty", "meltty", 1, 50);
    editor.running = true;
    editor.branch = Some("main".into());
    let current = editor.pane;
    let mut ssh = session("ssh prod-db", "/var/log", "servers", 1, 40);
    ssh.running = true;
    ssh.host = Some("prod-db".into());
    ssh.title = Some("deploy@prod-db: /var/log".into());
    ssh.preview = vec![
        "deploy@prod-db:/var/log$ tail -f app.log".into(),
        "12:00:01 GET /health 200 1ms".into(),
        "12:00:02 POST /orders 201 12ms".into(),
        "12:00:03 GET /orders/42 200 3ms".into(),
        "12:00:04 GET /health 200 1ms".into(),
    ];
    let mut build = session("cargo build --release", "~/src/meltty", "meltty", 1, 30);
    build.running = true;
    build.progress = Some(42);
    build.branch = Some("feature/jump".into());
    let mut tests = session("zsh", "~/src/meltty", "tests", 2, 20);
    tests.color = Some(Rgb::new(204, 0, 0));
    tests.failed = Some(101);
    tests.mark = Some(Mark::Bell);
    tests.command = Some("cargo test --workspace".into());
    let notes = session("zsh", "~/notes", "notes", 2, 0);
    let all = vec![notes, tests, build, ssh, editor];
    let config = LoadedConfig::defaults(Platform::current()).config;
    let mut fonts = Fonts::new(None, &config::font_spec(&config), SCALE).expect("fonts");
    let m = *fonts.metrics();
    let (width, height) = (1600, 1300);
    let cell = (m.cell_width, m.cell_height);
    for (appearance, query) in [
        (Appearance::Dark, ""),
        (Appearance::Light, ""),
        (Appearance::Dark, "melt"),
        (Appearance::Light, "workspace"),
    ] {
        let mut config = config.clone();
        config.set_system_appearance(appearance);
        let mut picker = SessionPicker::new(all.clone(), Some(current), 2, PickerMode::Jump, true);
        picker.insert(query);
        let layout = SessionLayout::new((width, height), 0.0, cell, SCALE, picker.len())
            .expect("the picker fits");
        picker.set_shown(layout.palette.rows);
        let paint = SessionsPaint {
            layout,
            view: picker.view(),
            colors: SessionColors::new(&config),
        };
        let background = config::term_rgb(config.colors.background);
        let foreground = config::term_rgb(config.colors.foreground);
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
            chrome: None,
            decor: Default::default(),
            timestamps: None,
            palette: Some(Popup::Sessions(&paint)),
            title_bars: &[],
            corner_handle: None,
            pane_drag: None,
            menu: None,
        };
        let mut painter = Painter::new();
        painter.build(&mut renderer, &mut fonts, &mut [], &params);
        let image = render_scene(&mut renderer, painter.scene(), width, height).expect("render");
        if let Some(dir) = std::env::var_os("MELTTY_TEST_PNG_DIR") {
            let name = match query {
                "" => format!("jump-{appearance:?}.png").to_lowercase(),
                "melt" => "jump-query.png".to_owned(),
                _ => "jump-command.png".to_owned(),
            };
            let path = std::path::Path::new(&dir).join(name);
            meltty_app::snapshot_mode::write_png(&path, &image).unwrap();
        }
        let px = |x: f32, y: f32| {
            let [r, g, b, _] = image.pixel(x as u32, y as u32).expect("pixel");
            Rgb::new(r, g, b)
        };
        let near = |a: Rgb, b: Rgb| distance(a, b) <= 3;
        let fill = background.mix(foreground, 0.06);
        let selected = fill.mix(foreground, 0.13);
        let l = &layout.palette;
        assert_eq!(px(4.0, 4.0), background, "outside the box");
        let band_x = l.panel.x + l.px(8.0);
        let view = picker.view();
        if query.is_empty() {
            // Every pane, the one focused before first and chosen, the
            // focused one last.
            assert_eq!(view.rows.len(), 5);
            assert!(view.rows[4].current);
            assert_eq!(view.rows[0].line1, "ssh prod-db · deploy@prod-db: /var/log");
            assert_eq!(view.rows[0].line2, "/var/log · Window 1 › Tab 1: servers");
            assert!(near(px(band_x, l.row(0).y + 3.0), selected), "chosen row");
            assert!(near(px(band_x, l.row(1).y + 3.0), fill), "other rows");
            // Two lines of text in a row: ink in each.
            let ink = |top: f32| {
                let mut n = 0;
                for y in top as u32..(top + l.cell.1) as u32 {
                    for x in l.text_x as u32..(l.text_x + 10.0 * l.cell.0) as u32 {
                        if distance(px(x as f32, y as f32), selected) > 60 {
                            n += 1;
                        }
                    }
                }
                n
            };
            // The coloured pane's stripe at its row's left end.
            let coloured = view.rows.iter().position(|r| r.color.is_some());
            let row = l.row(coloured.expect("a coloured pane"));
            let stripe = px(row.x + l.px(6.5), row.y + row.height / 2.0);
            assert!(near(stripe, Rgb::new(204, 0, 0)), "stripe {stripe:?}");
            let row = l.row(0);
            assert!(ink(row.y + layout.first_line) > 100, "first line");
            assert!(ink(row.y + layout.second_line) > 100, "second line");
            // The preview of the chosen pane, in a box of its own.
            let preview = layout.preview.expect("room for the preview");
            assert!(preview.y > l.panel.bottom());
            let (x, y) = layout.preview_text().unwrap();
            let mut lit = 0;
            for yy in y as u32..(y + 5.0 * l.cell.1) as u32 {
                for xx in x as u32..(x + 20.0 * l.cell.0) as u32 {
                    if distance(px(xx as f32, yy as f32), fill) > 60 {
                        lit += 1;
                    }
                }
            }
            assert!(lit > 500, "preview text: {lit}");
            assert_eq!(px(4.0, preview.bottom() + 40.0), background, "below it");
        } else {
            // "melt" in the directory or the tab: the panes in
            // ~/src/meltty, letters lit in the accent colour. The command
            // (OSC 133) after the program in the first line.
            let line = if query == "melt" {
                assert!(view.rows.iter().all(|r| r.line2.contains("meltty")));
                layout.second_line
            } else {
                assert_eq!(view.rows.len(), 1);
                assert_eq!(view.rows[0].line1, "zsh · cargo test --workspace");
                layout.first_line
            };
            let accent = config::term_rgb(config.colors.progress.normal);
            let row = l.row(0);
            let top = row.y + line;
            let mut marked = 0;
            // Out to the tab's name after "Window 1 › Tab 1: ".
            for y in top as u32..(top + l.cell.1) as u32 {
                for x in l.text_x as u32..(l.text_x + 45.0 * l.cell.0) as u32 {
                    if distance(px(x as f32, y as f32), accent) < 90 {
                        marked += 1;
                    }
                }
            }
            assert!(marked > 40, "marked letters: {marked}");
        }
    }
}

/// Find in all panes over three panes of two tabs, all tabs searched for
/// "error", drawn in `config`'s colours at `scale`: the image, its layout
/// and the state drawn.
fn paint_find_all(
    config: &Config,
    name: &str,
    scale: f32,
) -> Option<(
    RgbaImage,
    meltty_app::command_palette::layout::PaletteLayout,
    meltty_app::find_all::FindAll,
)> {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use meltty_app::command_palette::layout::PaletteLayout;
    use meltty_app::find_all::{self, Candidate, Choices, FindAll, Scope, Target};
    use meltty_app::paint::command_palette::{PaletteColors, PalettePaint};
    use meltty_app::paint::{FrameParams, Painter, Popup};
    use meltty_app::pane::PaneId;
    use meltty_app::snapshot_mode::render_scene;

    let mut renderer = renderer_with_atlas(1024)?;
    let mut fonts = Fonts::new(None, &config::font_spec(config), scale).expect("fonts");
    let m = *fonts.metrics();
    let (width, height) = ((900.0 * scale) as u32, (500.0 * scale) as u32);
    let pane = |label: &str, text: &str, in_tab: bool| {
        let size = TermSize {
            cols: 80,
            rows: 6,
            cell_width: 10,
            cell_height: 20,
        };
        let mut t = Terminal::new(size, meltty_term::TermConfig::default());
        t.advance(text.as_bytes());
        Candidate {
            target: Target {
                pane: PaneId::next(),
                term: Arc::new(FairMutex::new(t)),
                label: label.to_owned(),
            },
            in_tab,
            focused_at: 0,
        }
    };
    let candidates = vec![
        pane(
            "Tab 1: cargo › ~/dev/meltty",
            "$ cargo build\r\nerror[E0308]: mismatched types\r\nerror: could not compile `meltty`\r\n",
            true,
        ),
        pane(
            "Tab 1: cargo › tail",
            "INFO started\r\nERROR disk full on /dev/sda1\r\n",
            true,
        ),
        pane(
            "Tab 2: logs",
            "12:00:01 error: timed out\r\n12:00:02 warn: retrying\r\n12:00:03 error: connection refused\r\n",
            false,
        ),
    ];
    let choices = Choices {
        query: "error".into(),
        scope: Scope::All,
        ..Choices::default()
    };
    let mut find = FindAll::new(candidates, choices, true);
    let later = Instant::now() + find_all::DEBOUNCE * 2;
    while find.step(later, Duration::from_millis(50)) {}
    let layout = PaletteLayout::sized(
        (width, height),
        0.0,
        (m.cell_width, m.cell_height),
        scale,
        find.lines(),
        (find_all::WIDTH_PT, find_all::MAX_ROWS),
    )
    .expect("the box fits");
    find.set_shown(layout.rows);
    let paint = PalettePaint {
        layout,
        view: find.view(),
        colors: PaletteColors::new(config),
    };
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
        chrome: None,
        decor: Default::default(),
        timestamps: None,
        palette: Some(Popup::Palette(&paint)),
        title_bars: &[],
        corner_handle: None,
        pane_drag: None,
        menu: None,
    };
    let mut painter = Painter::new();
    painter.build(&mut renderer, &mut fonts, &mut [], &params);
    let image = render_scene(&mut renderer, painter.scene(), width, height).expect("render");
    if let Some(dir) = std::env::var_os("MELTTY_TEST_PNG_DIR") {
        let path = std::path::Path::new(&dir).join(name);
        meltty_app::snapshot_mode::write_png(&path, &image).unwrap();
    }
    Some((image, layout, find))
}

#[test]
fn find_in_all_panes_lists_matches_under_their_panes() {
    use meltty_config::Appearance;

    let dark = LoadedConfig::defaults(Platform::current()).config;
    let mut light = dark.clone();
    light.set_system_appearance(Appearance::Light);
    let shots = [
        (&dark, "find_all_dark.png", SCALE),
        (&light, "find_all_light.png", SCALE),
        (&light, "find_all_light_1x.png", 1.0),
    ];
    for (config, name, scale) in shots {
        let Some((image, l, find)) = paint_find_all(config, name, scale) else {
            return;
        };
        let view = find.view();
        let titles: Vec<&str> = view.rows.iter().map(|r| r.title).collect();
        assert_eq!(
            titles,
            [
                "Tab 1: cargo › ~/dev/meltty  ·  2 matches",
                "error: could not compile `meltty`",
                "error[E0308]: mismatched types",
                "Tab 1: cargo › tail  ·  1 match",
                "ERROR disk full on /dev/sda1",
                "Tab 2: logs  ·  2 matches",
                "12:00:03 error: connection refused",
                "12:00:01 error: timed out",
            ]
        );
        assert_eq!(view.status, "5 matches");
        let px = |x: f32, y: f32| {
            let [r, g, b, _] = image.pixel(x as u32, y as u32).expect("pixel");
            Rgb::new(r, g, b)
        };
        let background = config::term_rgb(config.colors.background);
        let foreground = config::term_rgb(config.colors.foreground);
        let accent = config::term_rgb(config.colors.progress.normal);
        let fill = background.mix(foreground, 0.06);
        let selected = fill.mix(foreground, 0.13);
        let near = |a: Rgb, b: Rgb| distance(a, b) <= 3;
        let band_x = l.panel.x + l.px(8.0);
        assert!(
            near(px(band_x, l.row(0).y + 3.0), fill),
            "{name}: no band on a header"
        );
        assert!(
            near(px(band_x, l.row(1).y + 3.0), selected),
            "{name}: the first match"
        );
        // "error" in the accent colour at the start of the first match.
        let count = |rect: meltty_render::Rect, f: &dyn Fn(Rgb) -> bool| {
            let mut n = 0;
            for y in rect.y as u32..rect.bottom() as u32 {
                for x in rect.x as u32..rect.right() as u32 {
                    if f(px(x as f32, y as f32)) {
                        n += 1;
                    }
                }
            }
            n
        };
        let row = l.row(1);
        let word = meltty_render::Rect::new(l.text_x, row.y, 5.0 * l.cell.0, row.height);
        let marked = count(word, &|p| distance(p, accent) < 90);
        assert!(
            marked as f32 > 10.0 * scale * scale,
            "{name}: marked letters {marked}"
        );
        // The chips: All tabs lit, Aa and .* not.
        let chips = l.chips(&find.labels());
        assert_eq!(chips.len(), 3);
        let lit =
            |rect: meltty_render::Rect| near(px(rect.x + 2.0, rect.y + rect.height / 2.0), accent);
        assert!(lit(chips[0]), "{name}: All tabs lit");
        assert!(!lit(chips[1]) && !lit(chips[2]), "{name}: the others not");
    }
}
