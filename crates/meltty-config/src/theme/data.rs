//! The built-in themes, in display order (see [`super::builtin_themes`]).
//!
//! Each family's comment names where its colours come from;
//! `docs/THEMES.md` has the same list with the licences.

use super::Appearance::{Dark, Light};
use super::Source::{Derived, Designed};
use super::{Builtin, Palette, info, meltty_dark, meltty_light};

pub(super) const BUILTINS: &[Builtin] = &[
    // meltty's own themes, designed for this terminal.
    Builtin {
        info: info("meltty Light", "meltty", "Light", Light),
        aliases: &[],
        colors: Designed(meltty_light),
    },
    Builtin {
        info: info("meltty Dark", "meltty", "Dark", Dark),
        aliases: &[],
        colors: Designed(meltty_dark),
    },
    // Catppuccin.
    Builtin {
        info: info("Catppuccin Mocha", "Catppuccin", "Mocha", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xcdd6f4,
            background: 0x1e1e2e,
            cursor: Some(0xf5e0dc),
            cursor_text: Some(0x1e1e2e),
            selection_background: Some(0x585b70),
            selection_foreground: Some(0xcdd6f4),
            ansi: [
                0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de,
                0x585b70, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8,
            ],
        }),
    },
    // Dracula.
    Builtin {
        info: info("Dracula", "Dracula", "Dracula", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xf8f8f2,
            background: 0x282a36,
            cursor: Some(0xf8f8f2),
            cursor_text: Some(0x282a36),
            selection_background: Some(0x44475a),
            selection_foreground: None,
            ansi: [
                0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2,
                0x6272a4, 0xff6e6e, 0x69ff94, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff, 0xffffff,
            ],
        }),
    },
    // Gruvbox (Pavel Pertsev).
    Builtin {
        info: info("Gruvbox Dark Medium", "Gruvbox", "Dark Medium", Dark),
        aliases: &["Gruvbox Dark"],
        colors: Derived(Palette {
            foreground: 0xebdbb2,
            background: 0x282828,
            cursor: Some(0xebdbb2),
            cursor_text: Some(0x282828),
            selection_background: Some(0x504945),
            selection_foreground: None,
            ansi: [
                0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984,
                0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2,
            ],
        }),
    },
    // Nord (Arctic Ice Studio).
    Builtin {
        info: info("Nord", "Nord", "Nord", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xd8dee9,
            background: 0x2e3440,
            cursor: Some(0xd8dee9),
            cursor_text: Some(0x2e3440),
            selection_background: Some(0x434c5e),
            selection_foreground: None,
            ansi: [
                0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0,
                0x4c566a, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4,
            ],
        }),
    },
    // Solarized (Ethan Schoonover), canonical 16-colour mapping.
    Builtin {
        info: info("Solarized Light", "Solarized", "Light", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x657b83,
            background: 0xfdf6e3,
            cursor: Some(0x657b83),
            cursor_text: Some(0xfdf6e3),
            selection_background: Some(0xeee8d5),
            selection_foreground: Some(0x586e75),
            ansi: [
                0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
                0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
            ],
        }),
    },
    Builtin {
        info: info("Solarized Dark", "Solarized", "Dark", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x839496,
            background: 0x002b36,
            cursor: Some(0x839496),
            cursor_text: Some(0x002b36),
            selection_background: Some(0x073642),
            selection_foreground: Some(0x93a1a1),
            ansi: [
                0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
                0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
            ],
        }),
    },
    // Tokyo Night (night variant).
    Builtin {
        info: info("Tokyo Night", "Tokyo Night", "Night", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xc0caf5,
            background: 0x1a1b26,
            cursor: Some(0xc0caf5),
            cursor_text: Some(0x1a1b26),
            selection_background: Some(0x283457),
            selection_foreground: None,
            ansi: [
                0x15161e, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6,
                0x414868, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xc0caf5,
            ],
        }),
    },
];
