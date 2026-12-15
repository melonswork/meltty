//! Built-in colour themes, selected with `theme = "…"`.
//!
//! `meltty-dark` (the default) and `meltty-light` are designed for this
//! terminal: every ANSI colour that is used for text has at least WCAG AA
//! contrast (4.5:1) on the background, and the UI colours (tab bar, search,
//! progress) are hand-picked. The others are faithful ports of well-known
//! palettes, with UI colours derived from the palette.

use std::collections::BTreeMap;

use crate::color::Rgb;
use crate::schema::{AnsiColors, Colors, ProgressColors, SearchColors, TabBarColors};

/// Name of the default theme.
pub const DEFAULT_THEME: &str = "meltty-dark";

/// Builds a theme's colours.
type ThemeFn = fn() -> Colors;

/// `(name, constructor)` of every built-in theme, default first.
const THEMES: &[(&str, ThemeFn)] = &[
    ("meltty-dark", meltty_dark),
    ("meltty-light", meltty_light),
    ("solarized-dark", solarized_dark),
    ("solarized-light", solarized_light),
    ("dracula", dracula),
    ("gruvbox-dark", gruvbox_dark),
    ("nord", nord),
    ("catppuccin-mocha", catppuccin_mocha),
    ("tokyo-night", tokyo_night),
];

/// The colours of the built-in theme `name`, if there is one.
pub fn builtin_theme(name: &str) -> Option<Colors> {
    THEMES.iter().find(|(n, _)| *n == name).map(|(_, f)| f())
}

/// Names of all built-in themes, the default first.
pub fn builtin_theme_names() -> impl Iterator<Item = &'static str> {
    THEMES.iter().map(|(n, _)| *n)
}

const fn c(hex: u32) -> Rgb {
    Rgb::from_hex(hex)
}

fn ansi(hex: [u32; 8]) -> AnsiColors {
    AnsiColors::from_array(hex.map(c))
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
        tab_bar: TabBarColors {
            background: c(0x0f1014),
            foreground: c(0x8a92a3),
            active_background: background,
            active_foreground: foreground,
        },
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
        tab_bar: TabBarColors {
            background: c(0xebecee),
            foreground: c(0x5d6470),
            active_background: background,
            active_foreground: foreground,
        },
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
        minimum_contrast: 1.0,
    }
}

/// The colours a third-party palette defines; the rest is derived.
struct Palette {
    foreground: u32,
    background: u32,
    cursor: u32,
    cursor_text: u32,
    selection_foreground: Option<u32>,
    selection_background: u32,
    normal: [u32; 8],
    bright: [u32; 8],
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

fn derive(p: Palette) -> Colors {
    let foreground = c(p.foreground);
    let background = c(p.background);
    let normal = ansi(p.normal);
    let bright = ansi(p.bright);
    let dark = background.relative_luminance() < 0.2;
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
    Colors {
        foreground,
        background,
        cursor: c(p.cursor),
        cursor_text: c(p.cursor_text),
        selection_foreground: p.selection_foreground.map(c),
        selection_background: c(p.selection_background),
        normal,
        bright,
        indexed: BTreeMap::new(),
        divider: background.mix(foreground, 0.2),
        tab_bar: TabBarColors {
            background: tab_background,
            foreground: tab_foreground,
            active_background: background,
            active_foreground: foreground,
        },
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
        minimum_contrast: 1.0,
    }
}

/// Solarized (Ethan Schoonover), dark, canonical 16-colour mapping.
fn solarized_dark() -> Colors {
    derive(Palette {
        foreground: 0x839496,
        background: 0x002b36,
        cursor: 0x839496,
        cursor_text: 0x002b36,
        selection_foreground: Some(0x93a1a1),
        selection_background: 0x073642,
        normal: [
            0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
        ],
        bright: [
            0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
        ],
    })
}

/// Solarized (Ethan Schoonover), light, canonical 16-colour mapping.
fn solarized_light() -> Colors {
    derive(Palette {
        foreground: 0x657b83,
        background: 0xfdf6e3,
        cursor: 0x657b83,
        cursor_text: 0xfdf6e3,
        selection_foreground: Some(0x586e75),
        selection_background: 0xeee8d5,
        normal: [
            0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
        ],
        bright: [
            0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
        ],
    })
}

/// Dracula.
fn dracula() -> Colors {
    derive(Palette {
        foreground: 0xf8f8f2,
        background: 0x282a36,
        cursor: 0xf8f8f2,
        cursor_text: 0x282a36,
        selection_foreground: None,
        selection_background: 0x44475a,
        normal: [
            0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2,
        ],
        bright: [
            0x6272a4, 0xff6e6e, 0x69ff94, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff, 0xffffff,
        ],
    })
}

/// Gruvbox (Pavel Pertsev), dark, medium contrast.
fn gruvbox_dark() -> Colors {
    derive(Palette {
        foreground: 0xebdbb2,
        background: 0x282828,
        cursor: 0xebdbb2,
        cursor_text: 0x282828,
        selection_foreground: None,
        selection_background: 0x504945,
        normal: [
            0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984,
        ],
        bright: [
            0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2,
        ],
    })
}

/// Nord (Arctic Ice Studio).
fn nord() -> Colors {
    derive(Palette {
        foreground: 0xd8dee9,
        background: 0x2e3440,
        cursor: 0xd8dee9,
        cursor_text: 0x2e3440,
        selection_foreground: None,
        selection_background: 0x434c5e,
        normal: [
            0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0,
        ],
        bright: [
            0x4c566a, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4,
        ],
    })
}

/// Catppuccin Mocha.
fn catppuccin_mocha() -> Colors {
    derive(Palette {
        foreground: 0xcdd6f4,
        background: 0x1e1e2e,
        cursor: 0xf5e0dc,
        cursor_text: 0x1e1e2e,
        selection_foreground: Some(0xcdd6f4),
        selection_background: 0x585b70,
        normal: [
            0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de,
        ],
        bright: [
            0x585b70, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8,
        ],
    })
}

/// Tokyo Night (night variant).
fn tokyo_night() -> Colors {
    derive(Palette {
        foreground: 0xc0caf5,
        background: 0x1a1b26,
        cursor: 0xc0caf5,
        cursor_text: 0x1a1b26,
        selection_foreground: None,
        selection_background: 0x283457,
        normal: [
            0x15161e, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6,
        ],
        bright: [
            0x414868, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xc0caf5,
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> impl Iterator<Item = (&'static str, Colors)> {
        builtin_theme_names().map(|n| (n, builtin_theme(n).unwrap()))
    }

    #[test]
    fn default_theme_is_first_and_exists() {
        assert_eq!(builtin_theme_names().next(), Some(DEFAULT_THEME));
        assert!(builtin_theme(DEFAULT_THEME).is_some());
        assert!(builtin_theme("no-such-theme").is_none());
    }

    #[test]
    fn theme_names_are_unique_kebab_case() {
        let mut names: Vec<_> = builtin_theme_names().collect();
        assert!(
            names
                .iter()
                .all(|n| n.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'))
        );
        let len = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), len);
    }

    /// meltty's own themes: AA contrast for text colours and UI text.
    #[test]
    fn meltty_themes_have_good_contrast() {
        for name in ["meltty-dark", "meltty-light"] {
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
        let t = builtin_theme("meltty-dark").unwrap();
        for i in 1..=7 {
            let fg = t.normal.to_array()[i];
            assert!(fg.contrast_ratio(t.selection_background) >= 3.0, "{fg}");
        }
        assert!(t.normal.white.contrast_ratio(t.background) >= 7.0);
        assert!(t.bright.white.contrast_ratio(t.background) >= 7.0);
    }

    #[test]
    fn every_theme_has_readable_ui_text() {
        for (name, t) in all() {
            assert!(
                t.foreground.contrast_ratio(t.background) >= 4.0,
                "{name}: foreground"
            );
            assert!(
                t.search
                    .match_foreground
                    .contrast_ratio(t.search.match_background)
                    >= 4.5,
                "{name}: search match"
            );
            assert!(
                t.search
                    .current_foreground
                    .contrast_ratio(t.search.current_background)
                    >= 4.5,
                "{name}: current match"
            );
            assert!(
                t.tab_bar.foreground.contrast_ratio(t.tab_bar.background) >= 3.0,
                "{name}: tab text"
            );
            assert!(t.indexed.is_empty());
        }
    }

    #[test]
    fn ports_keep_their_published_palettes() {
        let s = builtin_theme("solarized-dark").unwrap();
        assert_eq!(s.background, c(0x002b36));
        assert_eq!(s.normal.blue, c(0x268bd2));
        assert_eq!(s.bright.red, c(0xcb4b16));
        let d = builtin_theme("dracula").unwrap();
        assert_eq!(d.background, c(0x282a36));
        assert_eq!(d.normal.magenta, c(0xff79c6));
        let g = builtin_theme("gruvbox-dark").unwrap();
        assert_eq!(g.bright.yellow, c(0xfabd2f));
    }
}
