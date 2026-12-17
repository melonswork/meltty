//! Pixel tests of quick select's hints: the letters over the start of
//! each match in the current search match's colours, the text of the
//! matches as it is and the rest of the pane dimmed, in a dark and a
//! light theme, at 1× and 2×. Tests skip (pass with a note) on machines
//! without a GPU.
//!
//! With `MELTTY_TEST_PNG_DIR` set, each picture is written there as
//! `quick-select-<theme>-<scale>x.png` (and `-typed` after a letter of
//! a two-letter hint) to look at.

mod common;

use meltty_app::config;
use meltty_app::paint::PaneRender;
use meltty_app::paint::fonts::Fonts;
use meltty_app::quick_select::{QuickSelect, ScanEnv, Screen};
use meltty_app::snapshot_mode::{feed, render_terminal};
use meltty_config::{
    Config, DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME, LoadedConfig, Platform, builtin_theme,
};
use meltty_input::{Key, KeyEvent, Modifiers};
use meltty_render::RgbaImage;
use meltty_term::{Rgb, TermSize, Terminal};
use parking_lot::FairMutex;

/// A screen with one of each kind, a plain word first on row 0.
const SCREEN: &[u8] = concat!(
    "plain words https://example.com/docs/quick-select here\r\n",
    "commit 1f3e5a7 by 10.0.0.1 took 2048 ms\r\n",
    "id 123e4567-e89b-12d3-a456-426614174000 fe80::1\r\n",
    "\x1b]8;;https://meltty.example/\x1b\\a hyperlink\x1b]8;;\x1b\\ and 1f3e5a7 again\r\n",
    "$ \x1b[?25l",
)
.as_bytes();

struct Picture {
    image: RgbaImage,
    config: Config,
    origin: (u32, u32),
    cell: (u32, u32),
}

impl Picture {
    fn px(&self, x: u32, y: u32) -> Rgb {
        let [r, g, b, _] = self.image.pixel(x, y).expect("inside the image");
        Rgb::new(r, g, b)
    }

    /// The pixels of cell `(col, row)`.
    fn cell(&self, col: u32, row: u32) -> Vec<Rgb> {
        let (cw, ch) = self.cell;
        let (x0, y0) = (self.origin.0 + col * cw, self.origin.1 + row * ch);
        (y0..y0 + ch)
            .flat_map(|y| (x0..x0 + cw).map(move |x| (x, y)))
            .map(|(x, y)| self.px(x, y))
            .collect()
    }

    fn rgb(&self, c: meltty_config::Rgb) -> Rgb {
        config::term_rgb(c)
    }
}

fn distance(a: Rgb, b: Rgb) -> u32 {
    a.r.abs_diff(b.r) as u32 + a.g.abs_diff(b.g) as u32 + a.b.abs_diff(b.b) as u32
}

/// Render [`SCREEN`] with its hints in `theme` at `scale`, after typing
/// `typed`, or `None` without a GPU.
fn render(theme: &str, scale: f32, alphabet: &str, typed: &str) -> Option<Picture> {
    let mut renderer = common::gpu()?;
    let mut config = LoadedConfig::defaults(Platform::current()).config;
    config.colors = builtin_theme(theme).expect("theme");
    let mut fonts = Fonts::new(None, &config::font_spec(&config), scale).expect("fonts");
    let m = *fonts.metrics();
    let size = TermSize {
        cols: 64,
        rows: 6,
        cell_width: m.cell_width as u16,
        cell_height: m.cell_height as u16,
    };
    let mut term = Terminal::new(size, config::term_config(&config));
    feed(&mut term, SCREEN);
    let local = |_: &str| true;
    let env = ScanEnv {
        cwd: None,
        home: None,
        is_local: &local,
        patterns: &[],
        alphabet,
    };
    let mut select = QuickSelect::new(Screen::read(&term).hints(&env));
    for c in typed.chars() {
        let key = KeyEvent {
            key: Key::Char(c),
            text: Some(c.to_string()),
            ..KeyEvent::default()
        };
        select.key(&key, Modifiers::empty());
    }
    let mut render = PaneRender::default();
    render.highlights.colors.set_search(&config.colors.search);
    render.quick_select = Some(select.view());
    let term = FairMutex::new(term);
    let (image, _) =
        render_terminal(&mut renderer, &mut fonts, &term, &mut render, &config).expect("render");
    if let Some(dir) = std::env::var_os("MELTTY_TEST_PNG_DIR") {
        let name = if theme == DEFAULT_LIGHT_THEME {
            "light"
        } else {
            "dark"
        };
        let typed = if typed.is_empty() { "" } else { "-typed" };
        let path =
            std::path::Path::new(&dir).join(format!("quick-select-{name}-{scale}x{typed}.png"));
        meltty_app::snapshot_mode::write_png(&path, &image).unwrap();
    }
    Some(Picture {
        origin: (
            (config.window.padding.x * scale).round() as u32,
            (config.window.padding.y * scale).round() as u32,
        ),
        image,
        config,
        cell: (m.cell_width, m.cell_height),
    })
}

/// How far the darkest-or-lightest ink of a cell is from the background:
/// how visible its text is.
fn ink(picture: &Picture, col: u32, row: u32) -> u32 {
    let bg = picture.rgb(picture.config.colors.background);
    picture
        .cell(col, row)
        .into_iter()
        .map(|p| distance(p, bg))
        .max()
        .unwrap_or(0)
}

#[test]
fn hints_mark_the_matches_and_dim_the_rest() {
    for theme in [DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME] {
        for scale in [1.0, 2.0] {
            let Some(picture) = render(theme, scale, "asdfghjklqwertyuiopzxcvbnm", "") else {
                return;
            };
            let accent = picture.rgb(picture.config.colors.search.current_background);
            // A hint's letter box over the first cell of the URL (row 0,
            // column 12).
            let label = picture
                .cell(12, 0)
                .into_iter()
                .filter(|&p| distance(p, accent) < 30)
                .count();
            let (cw, ch) = picture.cell;
            assert!(
                label > (cw * ch / 3) as usize,
                "{theme} {scale}x: an accent box on the URL ({label})"
            );
            // "plain" is no match: dimmed, its ink nearer the background
            // than the URL's text after the hint.
            let plain = ink(&picture, 1, 0);
            let url = ink(&picture, 16, 0);
            assert!(
                plain * 3 < url * 2,
                "{theme} {scale}x: plain {plain} vs URL {url}"
            );
        }
    }
}

#[test]
fn typed_letters_hide_the_other_hints() {
    // Three letters: nine hints at most, the far ones on two letters.
    let Some(all) = render(DEFAULT_DARK_THEME, 1.0, "asd", "") else {
        return;
    };
    let Some(typed) = render(DEFAULT_DARK_THEME, 1.0, "asd", "d") else {
        return;
    };
    let accent = all.rgb(all.config.colors.search.current_background);
    let boxes = |p: &Picture| {
        let (w, h) = (p.image.width, p.image.height);
        (0..w)
            .flat_map(|x| (0..h).map(move |y| (x, y)))
            .filter(|&(x, y)| distance(p.px(x, y), accent) < 30)
            .count()
    };
    let (before, after) = (boxes(&all), boxes(&typed));
    assert!(after > 0 && after < before, "{before} → {after}");
}
