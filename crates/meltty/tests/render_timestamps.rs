//! Pixel tests of the timestamps strip (`toggle_timestamps`): the time
//! each row was written, right-aligned over the right edge of the pane.
//! Tests skip (pass with a note) on machines without a GPU.

mod common;

use meltty_app::config;
use meltty_app::paint::PaneRender;
use meltty_app::paint::fonts::Fonts;
use meltty_app::paint::timestamps::Timestamps;
use meltty_app::snapshot_mode::{feed, render_terminal_with, unix_now};
use meltty_app::timestamps::TimeFormat;
use meltty_config::{Config, LoadedConfig, Platform};
use meltty_render::RgbaImage;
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
    /// Render `input`, written at the clock's time, in a `cols × rows`
    /// terminal with timestamps written in `format` (`None`: hidden), or
    /// `None` without GPU.
    fn new(input: &[u8], cols: u16, rows: u16, format: Option<TimeFormat>) -> Option<Shot> {
        let mut renderer = common::gpu()?;
        let config = LoadedConfig::defaults(Platform::current()).config;
        let mut fonts = Fonts::new(None, &config::font_spec(&config), SCALE).expect("fonts");
        let m = *fonts.metrics();
        let size = TermSize {
            cols,
            rows,
            cell_width: m.cell_width as u16,
            cell_height: m.cell_height as u16,
        };
        let now = unix_now();
        let mut term = Terminal::new(size, config::term_config(&config));
        term.set_fixed_time(Some(now));
        feed(&mut term, input);
        let term = FairMutex::new(term);
        let mut render = PaneRender::default();
        let stamps = format.as_ref().map(|format| Timestamps { format, now });
        let (image, _) = render_terminal_with(
            &mut renderer,
            &mut fonts,
            &term,
            &mut render,
            &config,
            stamps,
        )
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

    /// Pixels of cell `(col, row)`.
    fn cell_pixels(&self, col: u32, row: u32) -> Vec<Rgb> {
        let (cw, ch) = self.cell;
        let x0 = self.origin.0 + col * cw;
        let y0 = self.origin.1 + row * ch;
        let mut out = Vec::new();
        for y in y0..y0 + ch {
            for x in x0..x0 + cw {
                out.push(self.px(x, y));
            }
        }
        out
    }

    fn background(&self) -> Rgb {
        config::term_rgb(self.config.colors.background)
    }

    fn foreground(&self) -> Rgb {
        config::term_rgb(self.config.colors.foreground)
    }

    /// The colour most pixels of cell `(col, row)` have (its background).
    fn fill(&self, col: u32, row: u32) -> Rgb {
        let pixels = self.cell_pixels(col, row);
        *pixels
            .iter()
            .max_by_key(|p| pixels.iter().filter(|q| q == p).count())
            .expect("a cell has pixels")
    }

    /// Whether cell `(col, row)` has any pixel far from its fill.
    fn has_ink(&self, col: u32, row: u32) -> bool {
        let fill = self.fill(col, row);
        self.cell_pixels(col, row)
            .iter()
            .any(|&p| distance(p, fill) > 60)
    }

    /// The brightest pixel of cell `(col, row)`, by its distance from the
    /// background.
    fn brightest(&self, col: u32, row: u32) -> Rgb {
        let bg = self.background();
        self.cell_pixels(col, row)
            .into_iter()
            .max_by_key(|&p| distance(p, bg))
            .expect("a cell has pixels")
    }
}

fn distance(a: Rgb, b: Rgb) -> u32 {
    a.r.abs_diff(b.r) as u32 + a.g.abs_diff(b.g) as u32 + a.b.abs_diff(b.b) as u32
}

#[test]
fn written_rows_show_their_time_at_the_right() {
    // Rows 0 and 2 are written, row 1 is left blank.
    let input = b"one\r\n\r\nthree";
    let Some(shot) = Shot::new(input, 30, 4, Some(TimeFormat::default())) else {
        return;
    };
    // `HH:MM:SS` in the last 8 columns of the written rows.
    for row in [0, 2] {
        for col in 22..30 {
            let has_digit = !matches!(col, 24 | 27);
            if has_digit {
                assert!(shot.has_ink(col, row), "time digit at ({col}, {row})");
            }
        }
        assert!(
            !shot.has_ink(20, row),
            "nothing left of the time on row {row}"
        );
    }
    // Neither the blank row nor the rows below the text have a time.
    for row in [1, 3] {
        for col in 22..30 {
            assert!(!shot.has_ink(col, row), "no time at ({col}, {row})");
        }
    }
    // The text is untouched.
    assert!(shot.has_ink(0, 0) && shot.has_ink(1, 2));
}

#[test]
fn the_strip_is_dimmed_and_the_times_are_dim() {
    let Some(shot) = Shot::new(b"hello", 30, 3, Some(TimeFormat::default())) else {
        return;
    };
    let (bg, fg) = (shot.background(), shot.foreground());
    // The strip is a little lighter (towards the text colour) than the
    // background, on every row.
    for row in 0..3 {
        let strip = shot.fill(29, row);
        assert_ne!(strip, bg, "strip on row {row}");
        assert!(
            distance(strip, bg) < distance(strip, fg),
            "the strip is close to the background on row {row}: {strip:?}"
        );
        assert_eq!(shot.fill(10, row), bg, "no strip left of it on row {row}");
    }
    // The time is dimmer than the text.
    let text = shot.brightest(0, 0);
    let time = shot.brightest(29, 0);
    assert!(
        distance(time, bg) < distance(text, bg),
        "time {time:?} is dimmer than text {text:?}"
    );
}

#[test]
fn the_strip_hides_the_text_under_it() {
    // A line as long as the pane: its end is under the strip, whose
    // padding (left of the time, over the last column of text) must be
    // a plain fill, not the text showing through.
    let Some(shot) = Shot::new(&b"W".repeat(30), 30, 1, Some(TimeFormat::default())) else {
        return;
    };
    let (cw, ch) = shot.cell;
    let x0 = shot.origin.0 + 21 * cw;
    let fill = shot.px(x0 + cw - 1, shot.origin.1);
    for y in shot.origin.1..shot.origin.1 + ch {
        for x in x0 + cw / 2 + 1..x0 + cw {
            assert_eq!(
                shot.px(x, y),
                fill,
                "pixel ({x}, {y}) of the strip's padding"
            );
        }
    }
}

#[test]
fn hidden_timestamps_draw_nothing() {
    let Some(shot) = Shot::new(b"hello", 30, 3, None) else {
        return;
    };
    for col in 20..30 {
        assert!(!shot.has_ink(col, 0), "nothing at ({col}, 0)");
        assert_eq!(shot.fill(col, 0), shot.background());
    }
}

#[test]
fn a_custom_format_sets_the_width_of_the_strip() {
    let format = TimeFormat::new(Some("%H:%M"));
    let Some(shot) = Shot::new(b"hello", 30, 2, Some(format)) else {
        return;
    };
    // `HH:MM`: five columns, the strip half a cell wider on the left.
    for col in [25, 26, 28, 29] {
        assert!(shot.has_ink(col, 0), "time digit at ({col}, 0)");
    }
    assert_eq!(shot.fill(23, 0), shot.background(), "no strip at column 23");
    assert!(!shot.has_ink(22, 0));
}

#[test]
fn a_pane_too_narrow_for_the_time_and_some_text_has_no_strip() {
    let Some(shot) = Shot::new(b"hi", 10, 2, Some(TimeFormat::default())) else {
        return;
    };
    // (The cursor is at column 2.)
    for col in 3..10 {
        assert!(!shot.has_ink(col, 0), "nothing at ({col}, 0)");
        assert_eq!(shot.fill(col, 0), shot.background());
    }
}
