//! Pixel tests of what the painter draws over the text: the selection,
//! search matches and hovered links (and the overlays drawn with them:
//! the search bar, the paste history list, copy mode's cursor).
//! Tests skip (pass with a note) on machines without a GPU.

mod common;

use std::sync::Arc;

use meltty_app::config;
use meltty_app::paint::PaneRender;
use meltty_app::paint::fonts::Fonts;
use meltty_app::paint::highlight::{LinkMarks, SearchMarks};
use meltty_app::paint::overlay::{CopyCursor, FindView, ListView, Overlay};
use meltty_app::snapshot_mode::{feed, render_terminal};
use meltty_config::{Config, LoadedConfig, Platform};
use meltty_render::RgbaImage;
use meltty_term::{Direction, Point, RegexSearch, Rgb, SelectionType, TermSize, Terminal};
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
    /// Render `input` in a `cols × rows` terminal after `prepare` changed
    /// the terminal and the pane's painting state, or `None` without GPU.
    fn new(
        input: &[u8],
        cols: u16,
        rows: u16,
        prepare: impl FnOnce(&mut Terminal, &mut PaneRender),
    ) -> Option<Shot> {
        let config = LoadedConfig::defaults(Platform::current()).config;
        Shot::with_config(config, input, cols, rows, prepare)
    }

    /// [`Shot::new`] in `config`.
    fn with_config(
        config: Config,
        input: &[u8],
        cols: u16,
        rows: u16,
        prepare: impl FnOnce(&mut Terminal, &mut PaneRender),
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
        let mut render = PaneRender::default();
        render.highlights.colors.set_search(&config.colors.search);
        prepare(&mut term, &mut render);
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

    /// A pixel near the top-left corner of cell `(col, row)`, away from
    /// any glyph.
    fn corner(&self, col: u32, row: u32) -> Rgb {
        let (cw, ch) = self.cell;
        self.px(self.origin.0 + col * cw + 1, self.origin.1 + row * ch + 1)
    }

    /// Pixels of cell `(col, row)`.
    fn cell_pixels(&self, col: u32, row: u32) -> Vec<(u32, u32, Rgb)> {
        let (cw, ch) = self.cell;
        let x0 = self.origin.0 + col * cw;
        let y0 = self.origin.1 + row * ch;
        let mut out = Vec::new();
        for y in y0..y0 + ch {
            for x in x0..x0 + cw {
                out.push((x, y, self.px(x, y)));
            }
        }
        out
    }

    fn rgb(&self, c: meltty_config::Rgb) -> Rgb {
        config::term_rgb(c)
    }
}

fn distance(a: Rgb, b: Rgb) -> u32 {
    a.r.abs_diff(b.r) as u32 + a.g.abs_diff(b.g) as u32 + a.b.abs_diff(b.b) as u32
}

#[test]
fn the_selection_is_painted_in_the_selection_colour() {
    let Some(shot) = Shot::new(b"hello world\x1b[?25l", 12, 2, |term, _| {
        term.select(SelectionType::Simple, Point::new(0, 6), Point::new(0, 10));
    }) else {
        return;
    };
    let selection = shot.rgb(shot.config.colors.selection_background);
    let background = shot.rgb(shot.config.colors.background);
    assert_eq!(shot.corner(5, 0), background);
    for col in 6..=10 {
        assert_eq!(shot.corner(col, 0), selection, "column {col}");
    }
    assert_eq!(shot.corner(11, 0), background);
    // The text stays visible on it.
    let fg = shot.rgb(shot.config.colors.foreground);
    let ink = shot
        .cell_pixels(6, 0)
        .iter()
        .filter(|p| distance(p.2, fg) < 60)
        .count();
    assert!(ink > 5, "text drawn over the selection: {ink}");
}

#[test]
fn search_matches_and_the_current_one_have_their_colours() {
    let Some(shot) = Shot::new(b"ab ab ab\x1b[?25l", 10, 2, |term, render| {
        let regex = Arc::new(RegexSearch::new("ab").unwrap());
        let current = term.search(&regex, Point::new(0, 4), Direction::Forward);
        render.highlights.search = Some(SearchMarks {
            regex,
            serial: 1,
            current,
        });
    }) else {
        return;
    };
    let search = shot.config.colors.search;
    let other = shot.rgb(search.match_background);
    let current = shot.rgb(search.current_background);
    assert_eq!(shot.corner(0, 0), other);
    assert_eq!(shot.corner(1, 0), other);
    assert_eq!(shot.corner(2, 0), shot.rgb(shot.config.colors.background));
    assert_eq!(shot.corner(3, 0), other);
    assert_eq!(shot.corner(6, 0), current, "the match after column 4");
    assert_eq!(shot.corner(7, 0), current);
}

#[test]
fn a_hovered_link_is_underlined() {
    let Some(shot) = Shot::new(b"ooo ooo\x1b[?25l", 8, 2, |_, render| {
        render.highlights.link = Some(LinkMarks::Range(Point::new(0, 0), Point::new(0, 2)));
    }) else {
        return;
    };
    let fg = shot.rgb(shot.config.colors.foreground);
    let (cw, ch) = shot.cell;
    // Ink in the bottom quarter of a cell: an underline adds a line.
    let low_ink = |col: u32| {
        shot.cell_pixels(col, 0)
            .iter()
            .filter(|p| p.1 >= shot.origin.1 + ch * 3 / 4 && distance(p.2, fg) < 80)
            .count()
    };
    let (linked, plain) = (low_ink(1), low_ink(5));
    assert!(linked >= plain + cw as usize / 2, "{linked} vs {plain}");
}

#[test]
fn the_search_bar_is_drawn_at_the_top_right() {
    let accent_pixels = |shot: &Shot| {
        let accent = shot.rgb(shot.config.colors.search.current_background);
        let (w, h) = (shot.image.width, shot.image.height);
        let mut left = 0;
        let mut right = 0;
        for y in 0..h / 2 {
            for x in 0..w {
                if distance(shot.px(x, y), accent) < 30 {
                    if x < w / 2 { left += 1 } else { right += 1 }
                }
            }
        }
        (left, right)
    };
    let view = FindView {
        query: "abc".into(),
        regex: true,
        counter: "1/3".into(),
        focused: true,
        ..FindView::default()
    };
    let Some(shot) = Shot::new(b"\r\n\r\n\r\nabc abc\x1b[?25l", 50, 4, |_, render| {
        render.overlay = Some(Overlay::Find(view));
    }) else {
        return;
    };
    // The regex toggle is on: an accent box on the right.
    let (left, right) = accent_pixels(&shot);
    assert_eq!(left, 0);
    assert!(right > 50, "{right}");
    // The query is drawn in the bar: text in the top row, where the
    // terminal has none.
    let (cw, ch) = shot.cell;
    let fg = shot.rgb(shot.config.colors.foreground);
    let w = shot.image.width;
    let text = (0..w)
        .flat_map(|x| (0..shot.origin.1 + ch).map(move |y| (x, y)))
        .filter(|&(x, y)| distance(shot.px(x, y), fg) < 60)
        .count();
    assert!(text > cw as usize, "{text}");
    let Some(plain) = Shot::new(b"\r\n\r\n\r\nabc abc\x1b[?25l", 50, 4, |_, _| {}) else {
        return;
    };
    assert_eq!(accent_pixels(&plain), (0, 0));
}

#[test]
fn copy_mode_outlines_its_cursor_and_shows_its_mode() {
    let Some(shot) = Shot::new(b"one two\r\nthree\x1b[?25l", 30, 6, |term, render| {
        let line = term.grid().screen_top_line();
        render.copy_cursor = Some(CopyCursor {
            point: Point::new(line + 1, 2),
            label: "VISUAL",
        });
    }) else {
        return;
    };
    let accent = shot.rgb(shot.config.colors.search.current_background);
    // The outline: the corner of the cursor's cell, not of its neighbour.
    assert!(
        distance(shot.corner(2, 1), accent) < 30,
        "{:?}",
        shot.corner(2, 1)
    );
    let bg = shot.rgb(shot.config.colors.background);
    assert!(distance(shot.corner(4, 1), bg) < 10);
    // The label: an accent box at the bottom right.
    let (w, h) = (shot.image.width, shot.image.height);
    let label = (w / 2..w)
        .flat_map(|x| (h / 2..h).map(move |y| (x, y)))
        .filter(|&(x, y)| distance(shot.px(x, y), accent) < 30)
        .count();
    assert!(label > 100, "{label}");
}

#[test]
fn a_list_footer_is_drawn_two_rows_under_the_items() {
    let shot = |footer: &str| {
        let view = ListView {
            title: "Passwords".into(),
            items: vec!["alpha".into(), "beta".into()],
            selected: 1,
            empty: String::new(),
            footer: footer.into(),
            command: None,
        };
        Shot::new(b"\x1b[?25l", 40, 12, |_, render| {
            render.overlay = Some(Overlay::List(view));
        })
    };
    let (Some(plain), Some(footed)) = (shot(""), shot("\u{2588}".repeat(8).as_str())) else {
        return;
    };
    let accent = footed.rgb(footed.config.colors.search.current_background);
    let (bg, fg) = (
        footed.rgb(footed.config.colors.background),
        footed.rgb(footed.config.colors.foreground),
    );
    // The footer is drawn in the dim text colour.
    let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * 0.55).round() as u8;
    let dim = Rgb::new(mix(bg.r, fg.r), mix(bg.g, fg.g), mix(bg.b, fg.b));
    let (w, h) = (footed.image.width, footed.image.height);
    // The last item is the chosen one: the bottom of its band.
    let band_bottom = (0..h)
        .filter(|&y| (0..w).any(|x| distance(footed.px(x, y), accent) < 30))
        .max()
        .expect("the chosen item is lit");
    // A gap row, then the footer row.
    let y = band_bottom + footed.cell.1 * 3 / 2;
    let dim_pixels = |s: &Shot| (0..w).filter(|&x| distance(s.px(x, y), dim) < 24).count() as u32;
    assert!(
        dim_pixels(&footed) >= 7 * footed.cell.0,
        "{} dim pixels",
        dim_pixels(&footed)
    );
    assert_eq!(dim_pixels(&plain), 0);
}

#[test]
fn the_paste_history_is_listed_in_the_middle_with_the_choice_lit() {
    let view = ListView {
        title: "Paste history".into(),
        items: vec![
            "echo one".into(),
            "ls -la↵cd /tmp".into(),
            "git status".into(),
        ],
        selected: 1,
        empty: String::new(),
        footer: String::new(),
        command: None,
    };
    let Some(shot) = Shot::new(b"\x1b[?25l", 40, 12, |_, render| {
        render.overlay = Some(Overlay::List(view));
    }) else {
        return;
    };
    let accent = shot.rgb(shot.config.colors.search.current_background);
    let (w, h) = (shot.image.width, shot.image.height);
    // The chosen row is a band in the accent colour across the middle.
    let lit: Vec<(u32, u32)> = (0..w)
        .flat_map(|x| (0..h).map(move |y| (x, y)))
        .filter(|&(x, y)| distance(shot.px(x, y), accent) < 30)
        .collect();
    assert!(lit.len() > 1000, "{}", lit.len());
    let (min_x, max_x) = lit
        .iter()
        .fold((w, 0), |(a, b), &(x, _)| (a.min(x), b.max(x)));
    let (min_y, max_y) = lit
        .iter()
        .fold((h, 0), |(a, b), &(_, y)| (a.min(y), b.max(y)));
    assert!(
        min_x > 0 && max_x < w - 1,
        "inside the box: {min_x}..{max_x}"
    );
    assert!((min_x + max_x) / 2 > w / 2 - 10 && (min_x + max_x) / 2 < w / 2 + 10);
    assert!(max_y - min_y <= shot.cell.1, "one row: {min_y}..{max_y}");
    assert!(
        min_y > h / 3 && max_y < 2 * h / 3,
        "{min_y}..{max_y} of {h}"
    );
}

#[test]
fn clear_history_sits_under_the_texts_and_lights_up_when_chosen() {
    use meltty_app::paint::overlay::list_box;
    use meltty_config::Appearance;
    use meltty_render::Rect;

    // Clear History chosen in the dark, a text in the light.
    for (appearance, selected) in [(Appearance::Dark, 3), (Appearance::Light, 1)] {
        let view = ListView {
            title: "Paste history".into(),
            items: vec![
                "echo one".into(),
                "ls -la↵cd /tmp".into(),
                "git status".into(),
            ],
            selected,
            empty: String::new(),
            footer: "enter pastes, cmd+backspace forgets it".into(),
            command: Some("Clear History".into()),
        };
        let mut config = LoadedConfig::defaults(Platform::current()).config;
        config.set_system_appearance(appearance);
        let input = b"\x1b[?25l$ make\r\ncc -o meltty main.o\r\n$ ";
        let shown = view.clone();
        let Some(shot) = Shot::with_config(config, input, 48, 16, |_, render| {
            render.overlay = Some(Overlay::List(shown));
        }) else {
            return;
        };
        if let Some(dir) = std::env::var_os("MELTTY_TEST_PNG_DIR") {
            let name = format!("paste-history-{appearance:?}.png").to_lowercase();
            let path = std::path::Path::new(&dir).join(name);
            meltty_app::snapshot_mode::write_png(&path, &shot.image).unwrap();
        }
        let (w, h) = (shot.image.width, shot.image.height);
        let cell = (shot.cell.0 as f32, shot.cell.1 as f32);
        let list = list_box(&view, Rect::new(0.0, 0.0, w as f32, h as f32), cell).unwrap();
        assert!(list.command && list.footer);
        let accent = shot.rgb(shot.config.colors.search.current_background);
        let x = (list.rect.x + list.pad) as u32 + 1;
        let middle = |row: usize| (list.row_top(row) + cell.1 / 2.0) as u32;
        // The title, a gap, the three texts, Clear History, a gap and the
        // footer: the chosen row is lit.
        for row in 2..=5 {
            let lit = distance(shot.px(x, middle(row)), accent) < 30;
            assert_eq!(lit, row == selected + 2, "row {row} {appearance:?}");
        }
        let fill = shot.px(x, middle(6));
        let ink = |row: usize| {
            let top = list.row_top(row) as u32;
            (top..top + shot.cell.1)
                .flat_map(|y| (x..x + 10 * shot.cell.0).map(move |x| (x, y)))
                .any(|(x, y)| distance(shot.px(x, y), fill) > 60)
        };
        assert!(ink(7), "the footer");
        assert!(!ink(6), "the gap");
        if selected != 3 {
            // A line between the texts and Clear History.
            let line = shot.px(x, list.row_top(5) as u32);
            assert!(distance(line, fill) > 20, "{line:?} on {fill:?}");
        }
    }
}
