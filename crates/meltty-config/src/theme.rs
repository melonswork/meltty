//! Built-in colour themes, selected with `theme = "…"`.
//!
//! Every theme has a display name (`"Catppuccin Mocha"`), the family and
//! variant it belongs to and whether it is light or dark
//! ([`builtin_themes`]). Names are matched without regard to case, with
//! `-` and `_` read as spaces and `é` as `e`, so the kebab-case names of
//! earlier versions (`"catppuccin-mocha"`, `"meltty-dark"`) keep working;
//! the few that changed more are aliases.
//!
//! `meltty Dark` (the default) and `meltty Light` are designed for this
//! terminal: every ANSI colour that is used for text has at least WCAG AA
//! contrast (4.5:1) on the background, and the UI colours (tab bar, search,
//! progress) are hand-picked. The others are faithful ports of the themes'
//! own terminal palettes (sources in `theme/data.rs` and `docs/THEMES.md`),
//! with UI colours derived from the palette.
//!
//! Only the selected theme's colours are ever built: the table holds
//! palettes, not [`Colors`].

mod data;
pub mod file;
mod setting;

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::color::Rgb;
use crate::schema::{
    AnsiColors, Colors, PaneTitleColors, ProgressColors, SearchColors, TabBarColors,
};

pub(crate) use setting::KEYS as SETTING_KEYS;
pub use setting::{ThemeColors, ThemeMode, ThemeSetting};

/// Name of the default dark theme.
pub const DEFAULT_DARK_THEME: &str = "meltty Dark";

/// Name of the default light theme.
pub const DEFAULT_LIGHT_THEME: &str = "meltty Light";

/// Whether a theme is light (dark text on a light background) or dark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    /// A light background.
    Light,
    /// A dark background.
    Dark,
}

impl Appearance {
    /// The appearance of a background colour: light when black text on it
    /// has more contrast than white text.
    pub fn of_background(background: Rgb) -> Appearance {
        let (white, black) = (Rgb::new(255, 255, 255), Rgb::new(0, 0, 0));
        if background.contrast_ratio(black) > background.contrast_ratio(white) {
            Appearance::Light
        } else {
            Appearance::Dark
        }
    }

    /// `"light"` or `"dark"`, as in the config.
    pub fn name(self) -> &'static str {
        match self {
            Appearance::Light => "light",
            Appearance::Dark => "dark",
        }
    }
}

/// What the theme list says about a built-in theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ThemeInfo {
    /// Full display name, e.g. `"Catppuccin Mocha"`, `"GitHub Dark
    /// Dimmed"`, `"Rosé Pine Moon"`, `"meltty Dark"`. This is what
    /// `theme = "…"` selects.
    pub name: &'static str,
    /// The family, e.g. `"Catppuccin"`.
    pub family: &'static str,
    /// The variant within the family, e.g. `"Mocha"`.
    pub variant: &'static str,
    /// Light or dark.
    pub appearance: Appearance,
}

/// Every built-in theme in display order: families alphabetically
/// (meltty's own first), within a family light variants then dark.
pub fn builtin_themes() -> &'static [ThemeInfo] {
    &INFOS
}

/// The colours of a built-in theme by name (case-insensitive; old names
/// such as `"catppuccin-mocha"` or `"meltty-dark"` keep working as
/// aliases).
pub fn builtin_theme(name: &str) -> Option<Colors> {
    find(name).map(|b| b.colors.build())
}

/// The built-in theme `name` selects (as [`builtin_theme`] matches
/// names), for its display name and appearance.
pub fn builtin_theme_info(name: &str) -> Option<&'static ThemeInfo> {
    find(name).map(|b| &b.info)
}

/// The colours of the theme `name` selects, as `theme = "…"` finds it
/// in the config file in `config_dir`, before `[colors]`: a built-in
/// theme, else a theme file (a path, a relative one from `config_dir`,
/// or a file in its `themes` directory). `None` if there is no such
/// theme or the file cannot be read.
pub fn theme_colors_by_name(name: &str, config_dir: Option<&Path>) -> Option<Colors> {
    if let Some(colors) = builtin_theme(name) {
        return Some(colors);
    }
    let path = file::resolve(name, config_dir)?;
    file::load_theme_file(&path).ok()
}

/// The built-in theme `name` selects and its colours.
pub(crate) fn lookup(name: &str) -> Option<(&'static ThemeInfo, Colors)> {
    find(name).map(|b| (&b.info, b.colors.build()))
}

/// The other names that select the built-in theme `name` selects (its
/// aliases, such as `"Night Owl Light"` for Light Owl), for searching.
pub fn builtin_theme_aliases(name: &str) -> &'static [&'static str] {
    find(name).map_or(&[], |b| b.aliases)
}

/// A theme name as names are matched (see the module documentation):
/// lowercase, `-` and `_` as spaces, runs of spaces as one, `é` as `e`,
/// trimmed. Theme lists search with it: a folded query found in folded
/// names.
pub fn fold_theme_name(name: &str) -> String {
    let mut folded: String = folded(name).collect();
    folded.truncate(folded.trim_end().len());
    folded
}

/// Whether `name` (a theme name, or a search typed in a theme list)
/// looks for Dracula PRO: a paid theme whose licence forbids sharing
/// it, so meltty cannot build it in; its owners put the kitty theme
/// files that come with it in the themes directory instead. Any
/// spelling: `Dracula PRO`, `dracula-pro`, `Dracula Pro Blade`.
pub fn is_dracula_pro(name: &str) -> bool {
    let squashed: String = folded(name).filter(|c| !c.is_whitespace()).collect();
    squashed.contains("draculapro")
}

/// Every alias with the display name of the theme it selects, in display
/// order: `("Gruvbox Dark", "Gruvbox Dark Medium")`.
#[cfg(test)]
pub(crate) fn builtin_aliases() -> impl Iterator<Item = (&'static str, &'static str)> {
    data::BUILTINS
        .iter()
        .flat_map(|b| b.aliases.iter().map(move |&alias| (alias, b.info.name)))
}

fn find(name: &str) -> Option<&'static Builtin> {
    data::BUILTINS.iter().find(|b| {
        same_name(b.info.name, name) || b.aliases.iter().any(|alias| same_name(alias, name))
    })
}

/// Whether two theme names are the same: case-insensitive, `-` and `_`
/// read as spaces, runs of spaces as one, `é` as `e`, ends trimmed.
fn same_name(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim_end(), b.trim_end());
    folded(a).eq(folded(b))
}

/// The characters of a theme name as [`same_name`] compares them, but
/// for spaces at the end.
fn folded(s: &str) -> impl Iterator<Item = char> + '_ {
    let mut space = true; // Drops leading spaces.
    s.chars()
        .map(|c| match c {
            '-' | '_' => ' ',
            'é' | 'É' => 'e',
            c => c,
        })
        .filter(move |&c| {
            let keep = !(c.is_whitespace() && space);
            space = c.is_whitespace();
            keep
        })
        .flat_map(char::to_lowercase)
}

/// [`ThemeInfo`] of every [`data::BUILTINS`] entry, built at compile time.
static INFOS: [ThemeInfo; data::BUILTINS.len()] = infos();

const fn infos() -> [ThemeInfo; data::BUILTINS.len()] {
    let mut out = [data::BUILTINS[0].info; data::BUILTINS.len()];
    let mut i = 0;
    while i < out.len() {
        out[i] = data::BUILTINS[i].info;
        i += 1;
    }
    out
}

/// One entry of the theme table.
struct Builtin {
    info: ThemeInfo,
    /// Other names that select it (matched like the name).
    aliases: &'static [&'static str],
    colors: Source,
}

/// Where a built-in theme's colours come from.
enum Source {
    /// A palette; the UI colours are derived from it.
    Derived(Palette),
    /// Hand-picked colours, UI included (meltty's own themes).
    Designed(fn() -> Colors),
}

impl Source {
    fn build(&self) -> Colors {
        match self {
            Source::Derived(palette) => palette.colors(),
            Source::Designed(colors) => colors(),
        }
    }
}

const fn info(
    name: &'static str,
    family: &'static str,
    variant: &'static str,
    appearance: Appearance,
) -> ThemeInfo {
    ThemeInfo {
        name,
        family,
        variant,
        appearance,
    }
}

const fn c(hex: u32) -> Rgb {
    Rgb::from_hex(hex)
}

fn ansi(hex: [u32; 8]) -> AnsiColors {
    AnsiColors::from_array(hex.map(c))
}

/// The colours a theme's own terminal palette defines; the rest is
/// derived ([`Palette::colors`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Palette {
    pub(crate) foreground: u32,
    pub(crate) background: u32,
    /// `None`: the foreground.
    pub(crate) cursor: Option<u32>,
    /// `None`: the background, or the foreground where that is more
    /// readable on the cursor (a cursor close to the background).
    pub(crate) cursor_text: Option<u32>,
    /// `None`: the background a quarter of the way to the foreground.
    pub(crate) selection_background: Option<u32>,
    /// `None`: selected text keeps its colour.
    pub(crate) selection_foreground: Option<u32>,
    /// ANSI colours 0–15.
    pub(crate) ansi: [u32; 16],
}

impl Palette {
    /// The full colours: the palette, and tab bar, divider, search and
    /// progress colours derived from it.
    pub(crate) fn colors(&self) -> Colors {
        let foreground = c(self.foreground);
        let background = c(self.background);
        let [
            n0,
            n1,
            n2,
            n3,
            n4,
            n5,
            n6,
            n7,
            b0,
            b1,
            b2,
            b3,
            b4,
            b5,
            b6,
            b7,
        ] = self.ansi;
        let normal = ansi([n0, n1, n2, n3, n4, n5, n6, n7]);
        let bright = ansi([b0, b1, b2, b3, b4, b5, b6, b7]);
        let dark = Appearance::of_background(background) == Appearance::Dark;
        let tab_background = if dark {
            background.mix(c(0x000000), 0.3)
        } else {
            background.mix(foreground, 0.08)
        };
        let dimmed = foreground.mix(tab_background, 0.3);
        let tab_foreground = if dimmed.contrast_ratio(tab_background) >= 4.5 {
            dimmed
        } else {
            foreground
        };
        let match_background = normal.yellow;
        let current_background = normal.red.mix(normal.yellow, 0.5);
        let cursor = self.cursor.map_or(foreground, c);
        let cursor_text = self.cursor_text.map_or_else(
            || {
                if foreground.contrast_ratio(cursor) > background.contrast_ratio(cursor) {
                    foreground
                } else {
                    background
                }
            },
            c,
        );
        let tab_bar = TabBarColors {
            background: tab_background,
            foreground: tab_foreground,
            active_background: background,
            active_foreground: foreground,
        };
        Colors {
            foreground,
            background,
            cursor,
            cursor_text,
            selection_foreground: self.selection_foreground.map(c),
            selection_background: self
                .selection_background
                .map_or_else(|| background.mix(foreground, 0.25), c),
            normal,
            bright,
            indexed: BTreeMap::new(),
            divider: background.mix(foreground, 0.2),
            tab_bar,
            search: SearchColors {
                match_foreground: readable_on(match_background, &[background, foreground]),
                match_background,
                current_foreground: readable_on(current_background, &[background, foreground]),
                current_background,
            },
            progress: ProgressColors {
                normal: normal.blue,
                error: normal.red,
                paused: normal.yellow,
            },
            pane_title: pane_title(background, foreground, &normal, &tab_bar),
            minimum_contrast: 1.0,
        }
    }
}

/// How much of the theme's red (focused) or blue (receiving) tints the
/// pane title bars.
const TITLE_TINT: f32 = 0.3;

/// Pane title bar colours with Terminator's meaning, muted into the
/// theme: its red mixed into the background for the focused pane, its
/// blue for panes that get broadcast input, the tab bar's colours for
/// the rest.
fn pane_title(
    background: Rgb,
    foreground: Rgb,
    normal: &AnsiColors,
    tab_bar: &TabBarColors,
) -> PaneTitleColors {
    let active = background.mix(normal.red, TITLE_TINT);
    let receiving = background.mix(normal.blue, TITLE_TINT);
    PaneTitleColors {
        active_foreground: readable_on(active, &[foreground, background]),
        active_background: active,
        receiving_foreground: readable_on(receiving, &[foreground, background]),
        receiving_background: receiving,
        inactive_foreground: tab_bar.foreground,
        inactive_background: tab_bar.background,
    }
}

/// The first of `preferred` that is readable (4.5:1) on `bg`, else black or
/// white, whichever contrasts more.
fn readable_on(bg: Rgb, preferred: &[Rgb]) -> Rgb {
    if let Some(&fg) = preferred.iter().find(|fg| fg.contrast_ratio(bg) >= 4.5) {
        return fg;
    }
    let (black, white) = (c(0x000000), c(0xffffff));
    if black.contrast_ratio(bg) >= white.contrast_ratio(bg) {
        black
    } else {
        white
    }
}

/// meltty's default: a neutral blue-grey dark theme.
fn meltty_dark() -> Colors {
    let background = c(0x16181d);
    let foreground = c(0xd5d9e0);
    let normal = ansi([
        0x2c313a, 0xec6a72, 0x98c379, 0xe5c07b, 0x62a8f5, 0xc792ea, 0x56c2c9, 0xc4c9d2,
    ]);
    let bright = ansi([
        0x6b7385, 0xf58b92, 0xb4dc98, 0xf2d59a, 0x8ec2fa, 0xdcb1f5, 0x86dde2, 0xf3f5f8,
    ]);
    let tab_bar = TabBarColors {
        background: c(0x0f1014),
        foreground: c(0x8a92a3),
        active_background: background,
        active_foreground: foreground,
    };
    Colors {
        foreground,
        background,
        cursor: c(0xe8ebf0),
        cursor_text: background,
        selection_foreground: None,
        selection_background: c(0x334059),
        normal,
        bright,
        indexed: BTreeMap::new(),
        divider: c(0x353a45),
        tab_bar,
        search: SearchColors {
            match_foreground: background,
            match_background: normal.yellow,
            current_foreground: background,
            current_background: c(0xf0a35e),
        },
        progress: ProgressColors {
            normal: normal.blue,
            error: normal.red,
            paused: normal.yellow,
        },
        pane_title: pane_title(background, foreground, &normal, &tab_bar),
        minimum_contrast: 1.0,
    }
}

/// meltty's light theme: dark ink on warm white.
fn meltty_light() -> Colors {
    let background = c(0xfbfbfa);
    let foreground = c(0x2a2e35);
    let normal = ansi([
        0x2a2e35, 0xc4303c, 0x2f7d1f, 0x835e00, 0x2a62c8, 0x9235b0, 0x0f6f7a, 0xc9ccd2,
    ]);
    let bright = ansi([
        0x5f6673, 0xd03b47, 0x3b8a2a, 0x946b00, 0x2f6bd6, 0x9b3fba, 0x168390, 0xe7e9ec,
    ]);
    let tab_bar = TabBarColors {
        background: c(0xebecee),
        foreground: c(0x5d6470),
        active_background: background,
        active_foreground: foreground,
    };
    Colors {
        foreground,
        background,
        cursor: foreground,
        cursor_text: background,
        selection_foreground: None,
        selection_background: c(0xcfdcf5),
        normal,
        bright,
        indexed: BTreeMap::new(),
        divider: c(0xd5d8dd),
        tab_bar,
        search: SearchColors {
            match_foreground: foreground,
            match_background: c(0xf5d76e),
            current_foreground: foreground,
            current_background: c(0xf0a35e),
        },
        progress: ProgressColors {
            normal: normal.blue,
            error: normal.red,
            paused: normal.yellow,
        },
        pane_title: pane_title(background, foreground, &normal, &tab_bar),
        minimum_contrast: 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> impl Iterator<Item = (&'static ThemeInfo, Colors)> {
        builtin_themes()
            .iter()
            .map(|t| (t, builtin_theme(t.name).unwrap()))
    }

    #[test]
    fn dracula_pro_is_found_in_any_spelling() {
        for name in [
            "Dracula PRO",
            "dracula-pro",
            "Dracula Pro Blade",
            "DRACULAPRO",
        ] {
            assert!(is_dracula_pro(name), "{name}");
        }
        assert!(is_dracula_pro(" dracula  pro"));
        for name in ["Dracula", "Dracula Soft", "pro", "dracula p"] {
            assert!(!is_dracula_pro(name), "{name}");
        }
    }

    #[test]
    fn default_themes_exist() {
        assert_eq!(builtin_themes()[0].name, DEFAULT_LIGHT_THEME);
        assert_eq!(builtin_themes()[1].name, DEFAULT_DARK_THEME);
        let dark = builtin_theme_info(DEFAULT_DARK_THEME).unwrap();
        assert_eq!(dark.appearance, Appearance::Dark);
        let light = builtin_theme_info(DEFAULT_LIGHT_THEME).unwrap();
        assert_eq!(light.appearance, Appearance::Light);
        assert!(builtin_theme("no-such-theme").is_none());
    }

    #[test]
    fn names_are_unique_and_tidy() {
        let mut names: Vec<&str> = Vec::new();
        for t in builtin_themes() {
            names.push(t.name);
            names.extend(find(t.name).unwrap().aliases);
            assert_eq!(t.name.trim(), t.name);
            assert!(!t.name.contains("  "), "{}", t.name);
            assert!(
                t.name.contains(t.variant) || t.name.contains(t.family),
                "{t:?}"
            );
        }
        // No two names (or aliases) select the same theme by accident.
        for (i, a) in names.iter().enumerate() {
            for b in &names[i + 1..] {
                assert!(!same_name(a, b), "`{a}` and `{b}`");
            }
        }
    }

    #[test]
    fn themes_are_in_display_order() {
        let themes = builtin_themes();
        assert_eq!(themes[0].family, "meltty");
        let mut families: Vec<&str> = themes.iter().map(|t| t.family).collect();
        families.dedup();
        assert_eq!(families[0], "meltty", "meltty's own themes first");
        let mut sorted = families.clone();
        sorted[1..].sort_by_key(|f| f.to_lowercase());
        assert_eq!(families, sorted, "families in order, each in one run");
        for pair in themes.windows(2) {
            if pair[0].family == pair[1].family {
                assert!(
                    !(pair[0].appearance == Appearance::Dark
                        && pair[1].appearance == Appearance::Light),
                    "{}: light variants first",
                    pair[0].family
                );
            }
        }
    }

    #[test]
    fn appearance_matches_the_background() {
        for (t, colors) in all() {
            assert_eq!(
                Appearance::of_background(colors.background),
                t.appearance,
                "{}: background {}",
                t.name,
                colors.background
            );
        }
    }

    #[test]
    fn names_match_loosely() {
        let mocha = builtin_theme("Catppuccin Mocha").unwrap();
        for name in [
            "catppuccin mocha",
            "catppuccin-mocha",
            "CATPPUCCIN_MOCHA",
            "  Catppuccin   Mocha ",
        ] {
            assert_eq!(builtin_theme(name).as_ref(), Some(&mocha), "{name}");
        }
        assert_eq!(
            builtin_theme_info("meltty-dark").unwrap().name,
            "meltty Dark"
        );
        assert_eq!(
            builtin_theme_info("meltty-light").unwrap().name,
            "meltty Light"
        );
        assert!(builtin_theme("catppuccinmocha").is_none());
        assert!(builtin_theme("").is_none());
    }

    /// The kebab-case names of earlier versions select the same themes.
    #[test]
    fn old_names_keep_working() {
        for (old, new) in [
            ("meltty-dark", "meltty Dark"),
            ("meltty-light", "meltty Light"),
            ("solarized-dark", "Solarized Dark"),
            ("solarized-light", "Solarized Light"),
            ("dracula", "Dracula"),
            ("gruvbox-dark", "Gruvbox Dark Medium"),
            ("nord", "Nord"),
            ("catppuccin-mocha", "Catppuccin Mocha"),
            ("tokyo-night", "Tokyo Night"),
        ] {
            assert_eq!(builtin_theme_info(old).map(|t| t.name), Some(new), "{old}");
        }
    }

    /// Short names and the names other ports use select a variant.
    #[test]
    fn aliases_select_their_variant() {
        for (alias, name) in [
            ("Gruvbox Light", "Gruvbox Light Medium"),
            ("everforest-dark", "Everforest Dark Medium"),
            ("GitHub Dark", "GitHub Dark Default"),
            ("Kanagawa", "Kanagawa Wave"),
            ("Material", "Material Oceanic"),
            ("Monokai", "Monokai Classic"),
            ("Monokai Pro Octagon", "Monokai Octagon"),
            ("rose-pine-main", "Rosé Pine"),
            ("Rose Pine Moon", "Rosé Pine Moon"),
            ("catppuccin frappe", "Catppuccin Frappé"),
            ("Night Owl Light", "Light Owl"),
            ("Dracula Alucard", "Alucard"),
            ("One Darker", "One Dark Darker"),
        ] {
            assert_eq!(
                builtin_theme_info(alias).map(|t| t.name),
                Some(name),
                "{alias}"
            );
        }
    }

    #[test]
    fn names_fold_as_they_are_matched() {
        assert_eq!(
            fold_theme_name("  Catppuccin-Frappé_ "),
            "catppuccin frappe"
        );
        assert_eq!(fold_theme_name("ROSÉ  pine"), "rose pine");
        assert_eq!(fold_theme_name(""), "");
        for info in builtin_themes() {
            assert!(same_name(&fold_theme_name(info.name), info.name));
        }
        assert_eq!(builtin_theme_aliases("light-owl"), ["Night Owl Light"]);
        assert_eq!(builtin_theme_aliases("Nord"), [] as [&str; 0]);
        assert_eq!(builtin_theme_aliases("no such theme"), [] as [&str; 0]);
    }

    #[test]
    fn theme_files_are_found_by_name_or_path() {
        let dir = tempfile::tempdir().unwrap();
        let nord = builtin_theme("Nord").unwrap();
        assert_eq!(theme_colors_by_name("nord", None), Some(nord.clone()));
        assert_eq!(theme_colors_by_name("Ember", Some(dir.path())), None);
        let themes = dir.path().join(file::THEMES_DIR);
        std::fs::create_dir(&themes).unwrap();
        let mut text = format!(
            "background = {}\nforeground = {}\n",
            nord.background, nord.foreground
        );
        let palette = nord
            .normal
            .to_array()
            .into_iter()
            .chain(nord.bright.to_array());
        for (i, c) in palette.enumerate() {
            text.push_str(&format!("palette = {i}={c}\n"));
        }
        std::fs::write(themes.join("Ember"), text).unwrap();
        for name in ["Ember", "ember", "themes/Ember"] {
            let colors = theme_colors_by_name(name, Some(dir.path())).expect(name);
            assert_eq!(colors.background, nord.background, "{name}");
        }
        assert_eq!(theme_colors_by_name("Ember", None), None, "no directory");
        std::fs::write(themes.join("Broken"), "nothing = 1").unwrap();
        assert_eq!(theme_colors_by_name("Broken", Some(dir.path())), None);
    }

    /// meltty's own themes: AA contrast for text colours and UI text.
    #[test]
    fn meltty_themes_have_good_contrast() {
        for name in [DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME] {
            let t = builtin_theme(name).unwrap();
            let bg = t.background;
            let check = |what: &str, fg: Rgb, bg: Rgb, min: f64| {
                let ratio = fg.contrast_ratio(bg);
                assert!(
                    ratio >= min,
                    "{name}: {what} {fg} on {bg} is {ratio:.2}, want {min}"
                );
            };
            check("foreground", t.foreground, bg, 12.0);
            check("cursor", t.cursor, bg, 7.0);
            check("cursor text", t.cursor_text, t.cursor, 7.0);
            check("selected text", t.foreground, t.selection_background, 7.0);
            // Red, green, yellow, blue, magenta, cyan.
            for i in 1..=6 {
                check("normal colour", t.normal.to_array()[i], bg, 4.5);
                check("bright colour", t.bright.to_array()[i], bg, 4.0);
            }
            // Bright black is used for dimmed text such as autosuggestions.
            check("bright black", t.bright.black, bg, 3.0);
            check("tab text", t.tab_bar.foreground, t.tab_bar.background, 4.5);
            check(
                "active tab text",
                t.tab_bar.active_foreground,
                t.tab_bar.active_background,
                7.0,
            );
            check(
                "search match",
                t.search.match_foreground,
                t.search.match_background,
                4.5,
            );
            check(
                "current match",
                t.search.current_foreground,
                t.search.current_background,
                4.5,
            );
        }
        // The dark theme's text colours stay readable on its selection too.
        let t = builtin_theme(DEFAULT_DARK_THEME).unwrap();
        for i in 1..=7 {
            let fg = t.normal.to_array()[i];
            assert!(fg.contrast_ratio(t.selection_background) >= 3.0, "{fg}");
        }
        assert!(t.normal.white.contrast_ratio(t.background) >= 7.0);
        assert!(t.bright.white.contrast_ratio(t.background) >= 7.0);
    }

    #[test]
    fn every_theme_has_readable_ui_text() {
        for (t, colors) in all() {
            let name = t.name;
            assert!(
                colors.foreground.contrast_ratio(colors.background) >= 4.0,
                "{name}: foreground"
            );
            assert!(
                colors
                    .search
                    .match_foreground
                    .contrast_ratio(colors.search.match_background)
                    >= 4.5,
                "{name}: search match"
            );
            assert!(
                colors
                    .search
                    .current_foreground
                    .contrast_ratio(colors.search.current_background)
                    >= 4.5,
                "{name}: current match"
            );
            assert!(
                colors
                    .tab_bar
                    .foreground
                    .contrast_ratio(colors.tab_bar.background)
                    >= 3.0,
                "{name}: tab text"
            );
            // Lowest: Catppuccin Latte's own, 2.3.
            assert!(
                colors.cursor_text.contrast_ratio(colors.cursor) >= 2.0,
                "{name}: cursor text"
            );
            assert!(colors.indexed.is_empty());
        }
    }

    #[test]
    fn missing_palette_colours_are_derived() {
        let p = Palette {
            foreground: 0xffffff,
            background: 0x000000,
            cursor: None,
            cursor_text: None,
            selection_background: None,
            selection_foreground: None,
            ansi: [0x111111; 16],
        };
        let colors = p.colors();
        assert_eq!(colors.cursor, c(0xffffff));
        assert_eq!(colors.cursor_text, c(0x000000));
        assert_eq!(colors.selection_background, c(0x404040));
        assert_eq!(colors.selection_foreground, None);
    }

    /// The text under a cursor that is closer to the background than to
    /// the foreground is the foreground (Zenburn's brown cursor).
    #[test]
    fn cursor_text_is_readable_on_the_cursor() {
        let mut p = Palette {
            foreground: 0xdcdccc,
            background: 0x3f3f3f,
            cursor: Some(0x73635a),
            cursor_text: None,
            selection_background: None,
            selection_foreground: None,
            ansi: [0x111111; 16],
        };
        assert_eq!(p.colors().cursor_text, c(0xdcdccc));
        // A light cursor keeps the background as its text.
        p.cursor = Some(0xc0c0c0);
        assert_eq!(p.colors().cursor_text, c(0x3f3f3f));
        // A theme's own cursor text is kept.
        p.cursor = Some(0x73635a);
        p.cursor_text = Some(0x3f3f3f);
        assert_eq!(p.colors().cursor_text, c(0x3f3f3f));
        // Built-in themes with a mid-tone cursor and no cursor text.
        for (name, text) in [
            ("Zenburn", 0xdcdccc),
            ("Light Owl", 0x403f53),
            ("Ayu Light", 0x5b6066),
        ] {
            assert_eq!(builtin_theme(name).unwrap().cursor_text, c(text), "{name}");
        }
    }

    #[test]
    fn appearance_of_a_background() {
        assert_eq!(Appearance::of_background(c(0x16181d)), Appearance::Dark);
        assert_eq!(Appearance::of_background(c(0xfbfbfa)), Appearance::Light);
        assert_eq!(Appearance::of_background(c(0x404040)), Appearance::Dark);
        assert_eq!(Appearance::of_background(c(0x909090)), Appearance::Light);
        assert_eq!(Appearance::Dark.name(), "dark");
    }

    #[test]
    fn ports_keep_their_published_palettes() {
        // A few colours of every family, as its source (docs/THEMES.md)
        // publishes them.
        let pins: &[(&str, &str, u32)] = &[
            ("Ayu Light", "background", 0xf8f9fa),
            ("Ayu Light", "yellow", 0xe7a100),
            ("Ayu Dark", "red", 0xf06b73),
            ("Ayu Dark", "cursor", 0xe6b450),
            ("Ayu Mirage", "bright green", 0xd5ff80),
            ("Catppuccin Latte", "blue", 0x1e66f5),
            ("Catppuccin Frappé", "background", 0x303446),
            ("Catppuccin Macchiato", "foreground", 0xcad3f5),
            ("Catppuccin Mocha", "background", 0x1e1e2e),
            ("Catppuccin Mocha", "bright red", 0xf37799),
            ("Catppuccin Mocha", "selection", 0xf5e0dc),
            ("Catppuccin Mocha", "white", 0xa6adc8),
            ("Alucard", "background", 0xfffbeb),
            ("Alucard", "red", 0xcb3a2a),
            ("Dracula", "background", 0x282a36),
            ("Dracula", "magenta", 0xff79c6),
            ("Dracula", "selected text", 0xffffff),
            ("Dracula Soft", "red", 0xee6666),
            ("Dracula Soft", "foreground", 0xf6f6f4),
            ("Everforest Light Hard", "background", 0xfffbef),
            ("Everforest Dark Medium", "background", 0x2d353b),
            ("Everforest Dark Medium", "green", 0xa7c080),
            ("Everforest Dark Soft", "selection", 0x5c3f4f),
            ("Flexoki Light", "red", 0xd14d41),
            ("Flexoki Dark", "red", 0xaf3029),
            ("GitHub Light Default", "red", 0xcf222e),
            ("GitHub Light Colorblind", "red", 0xbc4c00),
            ("GitHub Light High Contrast", "foreground", 0x010409),
            ("GitHub Dark Default", "background", 0x0d1117),
            ("GitHub Dark Default", "blue", 0x58a6ff),
            ("GitHub Dark Dimmed", "background", 0x212830),
            ("GitHub Dark Tritanopia", "green", 0x58a6ff),
            ("Gruvbox Light Medium", "background", 0xfbf1c7),
            ("Gruvbox Light Medium", "bright red", 0x9d0006),
            ("Gruvbox Dark Hard", "background", 0x1d2021),
            ("Gruvbox Dark Medium", "bright yellow", 0xfabd2f),
            ("Iceberg Light", "background", 0xe8e9ec),
            ("Iceberg Dark", "red", 0xe27878),
            ("Kanagawa Lotus", "background", 0xf2ecbc),
            ("Kanagawa Wave", "red", 0xc34043),
            ("Kanagawa Dragon", "background", 0x181616),
            ("Material Lighter", "background", 0xfafafa),
            ("Material Oceanic", "background", 0x263238),
            ("Material Palenight", "blue", 0x82aaff),
            ("Material Deep Ocean", "red", 0xdc6068),
            ("Modus Operandi", "red", 0xa60000),
            ("Modus Operandi Tinted", "background", 0xfbf7f0),
            ("Modus Vivendi", "blue", 0x2fafff),
            ("Modus Vivendi Tinted", "background", 0x0d0e1c),
            ("Monokai Classic", "background", 0x272822),
            ("Monokai Classic", "red", 0xf92672),
            ("Monokai Octagon", "background", 0x282a3a),
            ("Monokai Ristretto", "background", 0x2c2525),
            ("Light Owl", "blue", 0x288ed7),
            ("Night Owl", "background", 0x011627),
            ("Night Owl", "red", 0xef5350),
            ("Dayfox", "background", 0xf6f2ee),
            ("Nightfox", "red", 0xc94f6d),
            ("Carbonfox", "background", 0x161616),
            ("Nord", "background", 0x2e3440),
            ("Nord", "bright cyan", 0x8fbcbb),
            ("Nord", "selection", 0x4c566a),
            ("One Light", "blue", 0x4078f2),
            ("One Dark", "background", 0x282c34),
            ("One Dark", "green", 0x98c379),
            ("One Dark Deep", "background", 0x1a212e),
            ("PaperColor Light", "red", 0xaf0000),
            ("PaperColor Dark", "background", 0x1c1c1c),
            ("Rosé Pine Dawn", "background", 0xfaf4ed),
            ("Rosé Pine", "red", 0xeb6f92),
            ("Rosé Pine Moon", "background", 0x232136),
            ("Selenized Light", "background", 0xfbf3db),
            ("Selenized Dark", "red", 0xfa5750),
            ("Selenized Black", "background", 0x181818),
            ("Solarized Light", "foreground", 0x657b83),
            ("Solarized Dark", "background", 0x002b36),
            ("Solarized Dark", "blue", 0x268bd2),
            ("Solarized Dark", "bright red", 0xcb4b16),
            ("Tokyo Night Day", "background", 0xe1e2e7),
            ("Tokyo Night Light", "background", 0xd6d8df),
            ("Tokyo Night", "blue", 0x7aa2f7),
            ("Tokyo Night", "bright green", 0x9fe044),
            ("Tokyo Night", "selected text", 0xc0caf5),
            ("Tokyo Night Storm", "background", 0x24283b),
            ("Tokyo Night Moon", "background", 0x222436),
            ("Tomorrow", "foreground", 0x4d4d4c),
            ("Tomorrow Night", "red", 0xcc6666),
            ("Tomorrow Night Eighties", "background", 0x2d2d2d),
            ("Tomorrow Night Blue", "background", 0x002451),
            ("Tomorrow Night Bright", "red", 0xd54e53),
            ("Tomorrow Night Bright", "bright black", 0x666666),
            ("Tomorrow Night", "bright black", 0x666666),
            ("Zenburn", "background", 0x3f3f3f),
            ("Zenburn", "foreground", 0xdcdccc),
            ("Zenburn", "red", 0x705050),
            ("Zenburn", "bright blue", 0x94bff3),
        ];
        fn pick(t: &Colors, what: &str) -> Rgb {
            let ansi = |name: &str, colors: &AnsiColors| {
                let i = [
                    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
                ]
                .iter()
                .position(|n| *n == name)
                .unwrap();
                colors.to_array()[i]
            };
            match what {
                "foreground" => t.foreground,
                "background" => t.background,
                "cursor" => t.cursor,
                "selection" => t.selection_background,
                "selected text" => t.selection_foreground.unwrap_or(t.foreground),
                _ => match what.strip_prefix("bright ") {
                    Some(name) => ansi(name, &t.bright),
                    None => ansi(what, &t.normal),
                },
            }
        }
        for &(name, what, want) in pins {
            let t = builtin_theme(name).unwrap_or_else(|| panic!("no theme {name}"));
            assert_eq!(pick(&t, what), c(want), "{name}: {what}");
        }
        // Every family is pinned.
        for t in builtin_themes().iter().filter(|t| t.family != "meltty") {
            assert!(
                pins.iter()
                    .any(|(name, ..)| builtin_theme_info(name).unwrap().family == t.family),
                "{} has no pinned colours",
                t.family
            );
        }
    }
}
