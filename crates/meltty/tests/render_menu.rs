//! Pixel tests of the menus meltty draws: a context menu with a submenu
//! open, in a dark and a light theme, at 1× and 2×.
//!
//! With `MELTTY_TEST_PNG_DIR` set, each picture is written there as
//! `menu-<theme>-<scale>x.png` to look at.

mod common;

use meltty_app::config;
use meltty_app::menu::drawn::{Anchor, DrawnMenu, Geometry, MenuKey};
use meltty_app::menu::{Entry, Item, Keys, Menu, MenuCommand, Submenu};
use meltty_app::paint::command_palette::PaletteColors;
use meltty_app::paint::fonts::Fonts;
use meltty_app::paint::menu::MenuPaint;
use meltty_app::paint::{FrameParams, Painter};
use meltty_app::snapshot_mode::render_scene;
use meltty_config::{
    Action, DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME, Keybindings, LoadedConfig, Platform,
    builtin_theme,
};
use meltty_render::RgbaImage;
use meltty_term::Rgb;

/// A context menu like the one on a link, with Terminal State open.
fn sample(platform: Platform) -> Menu {
    let table = Keybindings::defaults(platform);
    let keys = Keys {
        keybindings: &table,
        platform,
    };
    let mut state = Menu::new();
    state.section([
        Item::Entry(
            Entry::new(
                "Mouse Reporting (1002, SGR)",
                MenuCommand::Action(Action::Copy),
            )
            .checked(true),
        ),
        Item::Entry(Entry::new("Bracketed Paste", MenuCommand::Action(Action::Copy)).checked(true)),
    ]);
    state.section([
        keys.item(Action::ResetTerminal),
        keys.item(Action::ResetAndClear),
    ]);
    let mut menu = Menu::new();
    menu.section([Item::Header("https://example.com/a/page".into())]);
    menu.section([
        Item::Entry(Entry::new("Open Link", MenuCommand::Action(Action::Copy))),
        Item::Entry(Entry::new("Copy Link", MenuCommand::Action(Action::Copy))),
    ]);
    menu.section([
        keys.item(Action::Copy),
        Item::Entry(keys.entry(Action::Paste).enabled(false)),
    ]);
    menu.section([
        keys.item(Action::SplitRight),
        keys.item(Action::SplitDown),
        Item::Entry(keys.entry(Action::ToggleZoom).checked(true)),
    ]);
    menu.section([Item::Submenu(Submenu {
        title: "Terminal State".into(),
        menu: state,
        role: None,
    })]);
    menu
}

struct Picture {
    image: RgbaImage,
    menu: DrawnMenu,
    colors: PaletteColors,
}

fn render(theme: &str, scale: f32) -> Option<Picture> {
    let mut renderer = common::gpu()?;
    let mut config = LoadedConfig::defaults(Platform::current()).config;
    config.colors = builtin_theme(theme).expect("theme");
    let mut fonts = Fonts::new(None, &config::font_spec(&config), scale).expect("fonts");
    let m = *fonts.metrics();
    let (width, height) = ((760.0 * scale) as u32, (340.0 * scale) as u32);
    let geometry = Geometry {
        size: (width as f32, height as f32),
        cell: (m.cell_width as f32, m.cell_height as f32),
        scale,
    };
    let mut menu = DrawnMenu::open(
        sample(Platform::Linux),
        Anchor::Point(20.0 * scale, 16.0 * scale),
        geometry,
    )
    .expect("the menu fits");
    // Down to Terminal State, open it, highlight its second row.
    menu.key(MenuKey::End);
    menu.key(MenuKey::Right);
    menu.key(MenuKey::Down);
    let colors = PaletteColors::new(&config);
    let paint = MenuPaint {
        menu: &menu,
        colors,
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
        palette: None,
        menu: Some(&paint),
    };
    let mut painter = Painter::new();
    painter.build(&mut renderer, &mut fonts, &mut [], &params);
    let image = render_scene(&mut renderer, painter.scene(), width, height).expect("render");
    if let Some(dir) = std::env::var_os("MELTTY_TEST_PNG_DIR") {
        let name = if theme == DEFAULT_LIGHT_THEME {
            "light"
        } else {
            "dark"
        };
        let path = std::path::Path::new(&dir).join(format!("menu-{name}-{scale}x.png"));
        meltty_app::snapshot_mode::write_png(&path, &image).unwrap();
    }
    Some(Picture {
        image,
        menu,
        colors,
    })
}

fn px(image: &RgbaImage, x: f32, y: f32) -> Rgb {
    let [r, g, b, _] = image.pixel(x as u32, y as u32).expect("pixel");
    Rgb::new(r, g, b)
}

fn distance(a: Rgb, b: Rgb) -> u32 {
    let d = |x: u8, y: u8| u32::from(x.abs_diff(y));
    d(a.r, b.r) + d(a.g, b.g) + d(a.b, b.b)
}

#[test]
fn the_drawn_menu_shows_its_levels_in_light_and_dark_themes() {
    for theme in [DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME] {
        for scale in [1.0, 2.0] {
            let Some(p) = render(theme, scale) else {
                return;
            };
            let levels = p.menu.levels();
            assert_eq!(levels.len(), 2, "Terminal State is open");
            let (root, sub) = (&levels[0], &levels[1]);
            assert!(sub.rect.x >= root.rect.right() - 2.0 * scale, "beside it");
            let g = p.menu.geometry();
            let bg = p.colors.background;
            let fg = p.colors.foreground;
            let fill = bg.mix(fg, 0.06);
            let highlight = fill.mix(fg, 0.15);
            let near = |a: Rgb, b: Rgb| distance(a, b) <= 4;
            assert!(near(px(&p.image, 2.0, 2.0), bg), "{theme}: outside");
            // The highlighted rows: Terminal State in the root, Bracketed
            // Paste in the submenu.
            let band = |level: &meltty_app::menu::drawn::Level| {
                let i = level.highlighted.expect("highlighted");
                let row = level.row(g, i).expect("shown");
                px(&p.image, row.x + g.px(8.0), row.y + g.px(2.0))
            };
            assert!(near(band(root), highlight), "{theme} {scale}: root band");
            assert!(near(band(sub), highlight), "{theme} {scale}: sub band");
            // A row that is not highlighted is the box's fill.
            let copy = root.row(g, 5).expect("Copy");
            assert!(near(px(&p.image, copy.x + g.px(8.0), copy.y + 2.0), fill));
            // Text is drawn in the rows: ink in Copy's title.
            let ink = (copy.y as u32..copy.bottom() as u32)
                .flat_map(|y| {
                    (copy.x as u32..(copy.x + copy.width / 2.0) as u32).map(move |x| (x, y))
                })
                .filter(|&(x, y)| distance(px(&p.image, x as f32, y as f32), fill) > 120)
                .count();
            assert!(
                ink > (20.0 * scale * scale) as usize,
                "{theme} {scale}: ink {ink}"
            );
        }
    }
}
