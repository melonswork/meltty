//! Pixel tests of the menus meltty draws: a context menu with a submenu
//! open, the menus of the menu button (Linux) under the button with
//! View open, and a submenu of a submenu that flips over the root; the
//! context menu as built for a pane with Move Pane ▸ and Pane ▸ open, a
//! pane's title bar menu with Pane Colour ▸ open, the menu button's Pane
//! menu and a tab's menu; in a dark and a light theme, at 1× and 2×.
//!
//! With `MELTTY_TEST_PNG_DIR` set, each picture is written there as
//! `<scene>-<theme>-<scale>x.png` (`menu`, `bar-menu`, `deep-menu`,
//! `pane-menu-move`, `pane-menu-more`, `pane-menu-colour`,
//! `bar-menu-pane`, `tab-menu`) to look at.

mod common;

use meltty_app::command_palette::Situation;
use meltty_app::config;
use meltty_app::menu::bar::{BarState, linux_menu};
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
use meltty_render::{Rect, RgbaImage};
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

/// The menus of the menu button, for a window with two panes and two
/// tabs.
fn bar_sample() -> Menu {
    let table = Keybindings::defaults(Platform::Linux);
    let keys = Keys {
        keybindings: &table,
        platform: Platform::Linux,
    };
    let state = BarState {
        situation: Some(Situation {
            panes: 2,
            tabs: 2,
            windows: 1,
            active_tab: 0,
            can_undo_close: false,
            has_selection: false,
            font_size: 13.0,
            configured_font_size: 13.0,
            font_sizes: (4.0, 256.0),
            mac: false,
            ..Situation::default()
        }),
        timestamps: true,
        tabs: vec!["bash".into(), "htop".into()],
        ..BarState::default()
    };
    linux_menu(&keys, &state)
}

/// What to draw: the menu, where it opens (from the picture's size in
/// pixels and the scale) and the keys pressed in it.
struct Scene {
    name: &'static str,
    menu: Menu,
    anchor: fn((f32, f32), f32) -> Anchor,
    keys: Vec<MenuKey>,
}

/// The context menu at the top left, down to Terminal State, open, its
/// second row highlighted.
fn context_scene() -> Scene {
    Scene {
        name: "menu",
        menu: sample(Platform::Linux),
        anchor: |_, scale| Anchor::Point(20.0 * scale, 16.0 * scale),
        keys: vec![MenuKey::End, MenuKey::Right, MenuKey::Down],
    }
}

/// The menu button's menus under a button at the top right corner, View
/// open.
fn bar_scene() -> Scene {
    Scene {
        name: "bar-menu",
        menu: bar_sample(),
        anchor: |(width, _), scale| {
            let side = 32.0 * scale;
            Anchor::Below(Rect::new(width - side, 0.0, side, side))
        },
        keys: vec![MenuKey::Down, MenuKey::Down, MenuKey::Down, MenuKey::Right],
    }
}

struct Picture {
    image: RgbaImage,
    menu: DrawnMenu,
    colors: PaletteColors,
}

/// Wide enough for the menu and its submenu side by side with either
/// platform's default font: Linux's DejaVu Sans Mono is wider than
/// Menlo, and a submenu with no room left moves over its parent.
fn render(theme: &str, scale: f32) -> Option<Picture> {
    render_scene_of(context_scene(), theme, scale, (960.0, 340.0))
}

fn render_scene_of(scene: Scene, theme: &str, scale: f32, (w, h): (f32, f32)) -> Option<Picture> {
    let mut renderer = common::gpu()?;
    let mut config = LoadedConfig::defaults(Platform::current()).config;
    config.colors = builtin_theme(theme).expect("theme");
    let mut fonts = Fonts::new(None, &config::font_spec(&config), scale).expect("fonts");
    let m = *fonts.metrics();
    let (width, height) = ((w * scale) as u32, (h * scale) as u32);
    let geometry = Geometry {
        size: (width as f32, height as f32),
        cell: (m.cell_width as f32, m.cell_height as f32),
        scale,
    };
    let anchor = (scene.anchor)((width as f32, height as f32), scale);
    let mut menu = DrawnMenu::open(scene.menu, anchor, geometry).expect("the menu fits");
    for &key in &scene.keys {
        menu.key(key);
    }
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
        title_bars: &[],
        corner_handle: None,
        pane_drag: None,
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
        let path = std::path::Path::new(&dir).join(format!("{}-{name}-{scale}x.png", scene.name));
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

#[test]
fn the_menu_buttons_menus_open_under_it_in_light_and_dark_themes() {
    for theme in [DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME] {
        for scale in [1.0, 2.0] {
            let Some(p) = render_scene_of(bar_scene(), theme, scale, (900.0, 560.0)) else {
                return;
            };
            let levels = p.menu.levels();
            assert_eq!(levels.len(), 2, "View is open");
            let (root, sub) = (&levels[0], &levels[1]);
            let g = p.menu.geometry();
            let width = g.size.0;
            // Under the button, its right edge lined up with the
            // button's (the window's, less the margin menus keep), and
            // View flipped to the left.
            assert!(root.rect.y >= 32.0 * scale, "{theme} {scale}: under it");
            assert!(root.rect.right() <= width, "{theme} {scale}: inside");
            assert!(root.rect.right() >= width - g.px(8.0), "{theme} {scale}");
            assert!(sub.rect.right() <= root.rect.x + 2.0 * scale, "flipped");
            assert_eq!(
                p.menu.menu().items[2].title(),
                Some("View"),
                "the menus first"
            );
            // The highlighted View row in the root is the highlight
            // (looked at right of its middle: the shadow of View's box
            // falls on its left end).
            let fill = p.colors.background.mix(p.colors.foreground, 0.06);
            let highlight = fill.mix(p.colors.foreground, 0.15);
            let i = root.highlighted.expect("View highlighted");
            let row = root.row(g, i).expect("shown");
            let band = px(&p.image, row.x + row.width * 0.6, row.y + g.px(2.0));
            assert!(
                distance(band, highlight) <= 4,
                "{theme} {scale}: band {band:?}, not {highlight:?}"
            );
        }
    }
}

/// A menu ending with a submenu that holds the menu button's menus,
/// three levels deep, its other entries titled `title`.
fn deep_sample(title: fn(usize) -> String) -> Menu {
    let mut menu = Menu::new();
    menu.section(
        (0..8).map(|i| Item::Entry(Entry::new(title(i), MenuCommand::Action(Action::Copy)))),
    );
    menu.section([Item::Submenu(Submenu {
        title: "Menus".into(),
        menu: bar_sample(),
        role: None,
    })]);
    menu
}

/// Menus ▸ View open: View flips left, over the root.
fn deep_scene(name: &'static str, title: fn(usize) -> String) -> Scene {
    Scene {
        name,
        menu: deep_sample(title),
        anchor: |_, scale| Anchor::Point(250.0 * scale, 200.0 * scale),
        keys: vec![
            MenuKey::End,
            MenuKey::Right,
            MenuKey::Down,
            MenuKey::Down,
            MenuKey::Right,
        ],
    }
}

#[test]
fn a_submenu_over_its_grandparent_hides_it() {
    for theme in [DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME] {
        for scale in [1.0, 2.0] {
            let size = (812.0, 490.0);
            let Some(p) = render_scene_of(
                deep_scene("deep-menu", |i| format!("Item number {i} written out")),
                theme,
                scale,
                size,
            ) else {
                return;
            };
            let other = render_scene_of(
                deep_scene("deep-menu-other", |_| "#".repeat(25)),
                theme,
                scale,
                size,
            )
            .expect("a GPU");
            let levels = p.menu.levels();
            assert_eq!(levels.len(), 3, "Menus ▸ View is open");
            let (root, top) = (&levels[0], &levels[2]);
            let rects = |m: &DrawnMenu| m.levels().iter().map(|l| l.rect).collect::<Vec<_>>();
            assert_eq!(rects(&p.menu), rects(&other.menu));
            // View lies over the root…
            assert!(
                top.rect.x < root.rect.right() && top.rect.right() > root.rect.x,
                "{theme} {scale}: {:?} over {:?}",
                top.rect,
                root.rect
            );
            // …and none of the root's titles shows through it: in View's
            // box the pictures with other titles there agree.
            let r = top.rect;
            let mut differ = 0;
            for y in r.y as u32..r.bottom() as u32 {
                for x in r.x as u32..r.right() as u32 {
                    if p.image.pixel(x, y) != other.image.pixel(x, y) {
                        differ += 1;
                    }
                }
            }
            assert_eq!(differ, 0, "{theme} {scale}: pixels showing through");
        }
    }
}

/// A menu `build` makes as a window would for a pane with a neighbour,
/// in a window with two tabs and another window: the pane's colour red,
/// watched for activity, with a paste history.
fn pane_menu_of(build: fn(&meltty_app::menu::context::Env<'_>) -> Menu) -> Menu {
    use meltty_app::menu::context::Env;
    use meltty_app::menu::modes::TermState;

    let table = Keybindings::defaults(Platform::Linux);
    let colors = builtin_theme(DEFAULT_DARK_THEME).expect("theme");
    let choices = meltty_app::pane_title::color_choices(&colors).to_vec();
    let env = Env {
        keys: Keys {
            keybindings: &table,
            platform: Platform::Linux,
        },
        panes: 2,
        tabs: 2,
        windows: 2,
        zoomed: false,
        broadcasting: false,
        watch_activity: true,
        watch_silence: false,
        color: choices[1].1,
        colors: choices,
        history: vec!["cargo test".into()],
        terminal: TermState::default(),
        search_url: "https://www.google.com/search?q={query}",
        editor: None,
        actions: &[],
        menus: None,
        copy_mode: None,
    };
    build(&env)
}

/// The context menu of an empty spot of that pane.
fn pane_context_menu(env: &meltty_app::menu::context::Env<'_>) -> Menu {
    use meltty_app::menu::context::{Target, context_menu};
    context_menu(&Target::default(), env)
}

/// That pane's title bar menu.
fn pane_title_bar_menu(env: &meltty_app::menu::context::Env<'_>) -> Menu {
    meltty_app::menu::context::pane_menu("vim notes.md", env)
}

/// The presses that highlight the item titled `title` (from none) and
/// open it.
fn open_item(menu: &Menu, title: &str) -> Vec<MenuKey> {
    let choosable: Vec<_> = menu
        .items
        .iter()
        .filter(|item| matches!(item, Item::Entry(_) | Item::Submenu(_)))
        .collect();
    let at = choosable
        .iter()
        .position(|item| item.title() == Some(title))
        .unwrap_or_else(|| panic!("no {title}"));
    let mut keys = vec![MenuKey::Down; at + 1];
    keys.push(MenuKey::Right);
    keys
}

fn pane_scene(
    name: &'static str,
    build: fn(&meltty_app::menu::context::Env<'_>) -> Menu,
    open: &str,
) -> Scene {
    let menu = pane_menu_of(build);
    let keys = open_item(&menu, open);
    Scene {
        name,
        menu,
        anchor: |_, scale| Anchor::Point(20.0 * scale, 16.0 * scale),
        keys,
    }
}

/// The submenu open in `p` lists `want`, beside the root, its first row
/// highlighted and the root's row that opened it too.
fn check_open_submenu(p: &Picture, theme: &str, scale: f32, want: &[&str]) {
    let levels = p.menu.levels();
    assert_eq!(levels.len(), 2, "{theme} {scale}: a submenu is open");
    let (root, sub) = (&levels[0], &levels[1]);
    assert!(sub.rect.x >= root.rect.right() - 2.0 * scale, "beside it");
    let open = p.menu.menu().submenu(&sub.path).expect("open");
    assert_eq!(open.outline(), want);
    let g = p.menu.geometry();
    let fill = p.colors.background.mix(p.colors.foreground, 0.06);
    let highlight = fill.mix(p.colors.foreground, 0.15);
    for level in [root, sub] {
        let i = level.highlighted.expect("highlighted");
        let row = level.row(g, i).expect("shown");
        // At its left end (inset 5 pt), before a check mark: titles and
        // key chips cover the middle.
        let band = px(&p.image, row.x + g.px(7.0), row.y + row.height / 2.0);
        assert!(
            distance(band, highlight) <= 4,
            "{theme} {scale}: band {band:?}, not {highlight:?}"
        );
    }
}

#[test]
fn a_pane_s_menus_open_move_pane_pane_and_pane_colour() {
    for theme in [DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME] {
        for scale in [1.0, 2.0] {
            let size = (960.0, 560.0);
            let Some(p) = render_scene_of(
                pane_scene("pane-menu-move", pane_context_menu, "Move Pane"),
                theme,
                scale,
                size,
            ) else {
                return;
            };
            check_open_submenu(
                &p,
                theme,
                scale,
                &[
                    "Move Pane to New Tab",
                    "Move Pane to New Window",
                    "Swap Pane With…",
                    "Move Pane To…",
                ],
            );
            let p = render_scene_of(
                pane_scene("pane-menu-more", pane_context_menu, "Pane"),
                theme,
                scale,
                size,
            )
            .expect("a GPU");
            check_open_submenu(
                &p,
                theme,
                scale,
                &[
                    "Rename Pane…",
                    "Pane Colour ▸",
                    "✓ Watch for Activity",
                    "Watch for Silence",
                    "---",
                    "Rotate Panes Clockwise",
                    "Open Scrollback in Pager",
                    "---",
                    "Open Layout…",
                    "Save Layout As…",
                ],
            );
            let p = render_scene_of(
                pane_scene("pane-menu-colour", pane_title_bar_menu, "Pane Colour"),
                theme,
                scale,
                size,
            )
            .expect("a GPU");
            check_open_submenu(
                &p,
                theme,
                scale,
                &[
                    "None", "✓ Red", "Orange", "Yellow", "Green", "Blue", "Purple", "Pink", "Grey",
                ],
            );
        }
    }
}

#[test]
fn the_menu_button_s_pane_menu_has_the_new_pane_actions() {
    for theme in [DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME] {
        for scale in [1.0, 2.0] {
            let menu = bar_sample();
            let keys = open_item(&menu, "Pane");
            let scene = Scene {
                name: "bar-menu-pane",
                menu,
                anchor: |(width, _), scale| {
                    let side = 32.0 * scale;
                    Anchor::Below(Rect::new(width - side, 0.0, side, side))
                },
                keys,
            };
            let Some(p) = render_scene_of(scene, theme, scale, (900.0, 700.0)) else {
                return;
            };
            let levels = p.menu.levels();
            assert_eq!(levels.len(), 2, "{theme} {scale}: Pane is open");
            let pane = p
                .menu
                .menu()
                .submenu(&levels[1].path)
                .expect("open")
                .outline();
            for title in [
                "Watch for Activity" as &str,
                "Watch for Silence",
                "Rename Pane…",
                "Set Pane Colour…",
                "Swap ▸",
                "Rotate Panes Clockwise",
                "Move Pane to New Tab",
                "Move Pane to New Window",
                "Move Pane To…",
                "Terminal State ▸",
            ] {
                assert!(
                    pane.iter().any(|t| t == title),
                    "{theme} {scale}: no {title} in {pane:?}"
                );
            }
        }
    }
}

#[test]
fn a_tab_s_menu_draws_in_light_and_dark_themes() {
    use meltty_app::menu::tab::{TabEnv, tab_menu};

    for theme in [DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME] {
        for scale in [1.0, 2.0] {
            let table = Keybindings::defaults(Platform::Linux);
            let menu = tab_menu(&TabEnv {
                keys: Keys {
                    keybindings: &table,
                    platform: Platform::Linux,
                },
                title: "htop",
                index: 1,
                tabs: 3,
                menus: None,
            });
            let scene = Scene {
                name: "tab-menu",
                menu,
                anchor: |_, scale| Anchor::Point(200.0 * scale, 20.0 * scale),
                keys: vec![MenuKey::End],
            };
            let Some(p) = render_scene_of(scene, theme, scale, (700.0, 420.0)) else {
                return;
            };
            let root = &p.menu.levels()[0];
            let g = p.menu.geometry();
            assert!(root.rect.bottom() <= g.size.1, "{theme} {scale}: it fits");
            // Close Other Tabs, last, highlighted.
            let i = root.highlighted.expect("highlighted");
            assert_eq!(
                p.menu.menu().items[i].title(),
                Some("Close Other Tabs"),
                "{theme} {scale}"
            );
        }
    }
}
