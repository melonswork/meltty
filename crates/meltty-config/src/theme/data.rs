//! The built-in themes, in display order (see [`super::builtin_themes`]).
//!
//! Each family's comment names its licence and where its colours come
//! from: the theme's own terminal port, or its palette and terminal
//! mapping in the main repository. Colours given with alpha there are
//! composited over the background. `docs/THEMES.md` has the same list.
//! What a palette leaves out (`None`) is derived, see [`super::Palette`].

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
    // Ayu (MIT): https://github.com/ayu-theme/vscode-ayu (ayu-light.json, ayu-dark.json,
    // ayu-mirage.json: the terminal.* colours; foreground and selection with alpha composited over
    // the background).
    Builtin {
        info: info("Ayu Light", "Ayu", "Light", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x5b6066,
            background: 0xf8f9fa,
            cursor: Some(0xf29718),
            cursor_text: None,
            selection_background: Some(0xd3e1f5),
            selection_foreground: None,
            ansi: [
                0x000000, 0xf06b6c, 0x6cbf43, 0xe7a100, 0x21a1e2, 0xa176cb, 0x4abc96, 0xc7c7c7,
                0x686868, 0xf07171, 0x86b300, 0xeba400, 0x22a4e6, 0xa37acc, 0x4cbf99, 0xd1d1d1,
            ],
        }),
    },
    Builtin {
        info: info("Ayu Dark", "Ayu", "Dark", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xbebcb5,
            background: 0x0d1017,
            cursor: Some(0xe6b450),
            cursor_text: None,
            selection_background: Some(0x172e51),
            selection_foreground: None,
            ansi: [
                0x1b1f29, 0xf06b73, 0x70bf56, 0xfdb04c, 0x4fbfff, 0xd0a1ff, 0x93e2c8, 0xc7c7c7,
                0x686868, 0xf07178, 0xaad94c, 0xffb454, 0x59c2ff, 0xd2a6ff, 0x95e6cb, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info("Ayu Mirage", "Ayu", "Mirage", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xcac8c1,
            background: 0x1f2430,
            cursor: Some(0xffcc66),
            cursor_text: None,
            selection_background: Some(0x274364),
            selection_foreground: None,
            ansi: [
                0x171b24, 0xf28273, 0x87d96c, 0xfcca60, 0x6acdff, 0xddbbff, 0x93e2c8, 0xc7c7c7,
                0x686868, 0xf28779, 0xd5ff80, 0xffcd66, 0x73d0ff, 0xdfbfff, 0x95e6cb, 0xffffff,
            ],
        }),
    },
    // Catppuccin (MIT): https://github.com/catppuccin/kitty (themes/*.conf).
    Builtin {
        info: info("Catppuccin Latte", "Catppuccin", "Latte", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x4c4f69,
            background: 0xeff1f5,
            cursor: Some(0xdc8a78),
            cursor_text: Some(0xeff1f5),
            selection_background: Some(0xdc8a78),
            selection_foreground: Some(0xeff1f5),
            ansi: [
                0x5c5f77, 0xd20f39, 0x40a02b, 0xdf8e1d, 0x1e66f5, 0xea76cb, 0x179299, 0xacb0be,
                0x6c6f85, 0xde293e, 0x49af3d, 0xeea02d, 0x456eff, 0xfe85d8, 0x2d9fa8, 0xbcc0cc,
            ],
        }),
    },
    Builtin {
        info: info("Catppuccin Frappé", "Catppuccin", "Frappé", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xc6d0f5,
            background: 0x303446,
            cursor: Some(0xf2d5cf),
            cursor_text: Some(0x303446),
            selection_background: Some(0xf2d5cf),
            selection_foreground: Some(0x303446),
            ansi: [
                0x51576d, 0xe78284, 0xa6d189, 0xe5c890, 0x8caaee, 0xf4b8e4, 0x81c8be, 0xa5adce,
                0x626880, 0xe67172, 0x8ec772, 0xd9ba73, 0x7b9ef0, 0xf2a4db, 0x5abfb5, 0xb5bfe2,
            ],
        }),
    },
    Builtin {
        info: info("Catppuccin Macchiato", "Catppuccin", "Macchiato", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xcad3f5,
            background: 0x24273a,
            cursor: Some(0xf4dbd6),
            cursor_text: Some(0x24273a),
            selection_background: Some(0xf4dbd6),
            selection_foreground: Some(0x24273a),
            ansi: [
                0x494d64, 0xed8796, 0xa6da95, 0xeed49f, 0x8aadf4, 0xf5bde6, 0x8bd5ca, 0xa5adcb,
                0x5b6078, 0xec7486, 0x8ccf7f, 0xe1c682, 0x78a1f6, 0xf2a9dd, 0x63cbc0, 0xb8c0e0,
            ],
        }),
    },
    // Mocha keeps the colours meltty had for it before this table: its own selection, and the
    // bright colours repeating the normal ones.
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
    // Dracula (MIT): https://github.com/dracula/kitty (Dracula); https://spec.draculatheme.com
    // (Alucard); https://github.com/dracula/visual-studio-code (Dracula Soft: the ANSI colours
    // desaturated by 20%).
    Builtin {
        info: info("Alucard", "Dracula", "Alucard", Light),
        aliases: &["Dracula Alucard"],
        colors: Derived(Palette {
            foreground: 0x1f1f1f,
            background: 0xfffbeb,
            cursor: Some(0x1f1f1f),
            cursor_text: Some(0xfffbeb),
            selection_background: Some(0xcfcfde),
            selection_foreground: None,
            ansi: [
                0xfffbeb, 0xcb3a2a, 0x14710a, 0x846e15, 0x644ac9, 0xa3144d, 0x036a96, 0x1f1f1f,
                0x6c664b, 0xd74c3d, 0x198d0c, 0x9e841a, 0x7862d0, 0xbf185a, 0x047fb4, 0x2c2b31,
            ],
        }),
    },
    // Dracula keeps the colours meltty had for it before this table: selected text keeps its
    // colour.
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
    Builtin {
        info: info("Dracula Soft", "Dracula", "Dracula Soft", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xf6f6f4,
            background: 0x282a36,
            cursor: Some(0xf6f6f4),
            cursor_text: Some(0x282a36),
            selection_background: Some(0x44475a),
            selection_foreground: None,
            ansi: [
                0x262626, 0xee6666, 0x62e884, 0xe7ee98, 0xbf9eee, 0xf286c4, 0x97e1f1, 0xf6f6f4,
                0x7b7f8b, 0xf07c7c, 0x78f09a, 0xf6f6ae, 0xd6b4f7, 0xf49dda, 0xadf6f6, 0xffffff,
            ],
        }),
    },
    // Everforest (MIT): https://github.com/sainnhe/everforest (autoload/everforest.vim: the
    // palettes; colors/everforest.vim: the terminal colours, bright the same as normal).
    Builtin {
        info: info("Everforest Light Hard", "Everforest", "Light Hard", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x5c6a72,
            background: 0xfffbef,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0xf0f2d4),
            selection_foreground: None,
            ansi: [
                0x5c6a72, 0xf85552, 0x8da101, 0xdfa000, 0x3a94c5, 0xdf69ba, 0x35a77c, 0xedeada,
                0x5c6a72, 0xf85552, 0x8da101, 0xdfa000, 0x3a94c5, 0xdf69ba, 0x35a77c, 0xedeada,
            ],
        }),
    },
    Builtin {
        info: info(
            "Everforest Light Medium",
            "Everforest",
            "Light Medium",
            Light,
        ),
        aliases: &["Everforest Light"],
        colors: Derived(Palette {
            foreground: 0x5c6a72,
            background: 0xfdf6e3,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0xeaedc8),
            selection_foreground: None,
            ansi: [
                0x5c6a72, 0xf85552, 0x8da101, 0xdfa000, 0x3a94c5, 0xdf69ba, 0x35a77c, 0xe6e2cc,
                0x5c6a72, 0xf85552, 0x8da101, 0xdfa000, 0x3a94c5, 0xdf69ba, 0x35a77c, 0xe6e2cc,
            ],
        }),
    },
    Builtin {
        info: info("Everforest Light Soft", "Everforest", "Light Soft", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x5c6a72,
            background: 0xf3ead3,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0xe1e4bd),
            selection_foreground: None,
            ansi: [
                0x5c6a72, 0xf85552, 0x8da101, 0xdfa000, 0x3a94c5, 0xdf69ba, 0x35a77c, 0xddd8be,
                0x5c6a72, 0xf85552, 0x8da101, 0xdfa000, 0x3a94c5, 0xdf69ba, 0x35a77c, 0xddd8be,
            ],
        }),
    },
    Builtin {
        info: info("Everforest Dark Hard", "Everforest", "Dark Hard", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xd3c6aa,
            background: 0x272e33,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0x4c3743),
            selection_foreground: None,
            ansi: [
                0x414b50, 0xe67e80, 0xa7c080, 0xdbbc7f, 0x7fbbb3, 0xd699b6, 0x83c092, 0xd3c6aa,
                0x414b50, 0xe67e80, 0xa7c080, 0xdbbc7f, 0x7fbbb3, 0xd699b6, 0x83c092, 0xd3c6aa,
            ],
        }),
    },
    Builtin {
        info: info("Everforest Dark Medium", "Everforest", "Dark Medium", Dark),
        aliases: &["Everforest Dark"],
        colors: Derived(Palette {
            foreground: 0xd3c6aa,
            background: 0x2d353b,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0x543a48),
            selection_foreground: None,
            ansi: [
                0x475258, 0xe67e80, 0xa7c080, 0xdbbc7f, 0x7fbbb3, 0xd699b6, 0x83c092, 0xd3c6aa,
                0x475258, 0xe67e80, 0xa7c080, 0xdbbc7f, 0x7fbbb3, 0xd699b6, 0x83c092, 0xd3c6aa,
            ],
        }),
    },
    Builtin {
        info: info("Everforest Dark Soft", "Everforest", "Dark Soft", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xd3c6aa,
            background: 0x333c43,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0x5c3f4f),
            selection_foreground: None,
            ansi: [
                0x4d5960, 0xe67e80, 0xa7c080, 0xdbbc7f, 0x7fbbb3, 0xd699b6, 0x83c092, 0xd3c6aa,
                0x4d5960, 0xe67e80, 0xa7c080, 0xdbbc7f, 0x7fbbb3, 0xd699b6, 0x83c092, 0xd3c6aa,
            ],
        }),
    },
    // Flexoki (MIT): https://github.com/kepano/flexoki (kitty/flexoki_light.conf,
    // kitty/flexoki_dark.conf).
    Builtin {
        info: info("Flexoki Light", "Flexoki", "Light", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x100f0f,
            background: 0xfffcf0,
            cursor: Some(0x100f0f),
            cursor_text: Some(0xfffcf0),
            selection_background: Some(0xcecdc3),
            selection_foreground: Some(0x100f0f),
            ansi: [
                0x100f0f, 0xd14d41, 0x879a39, 0xd0a215, 0x4385be, 0xce5d97, 0x3aa99f, 0xfffcf0,
                0x6f6e69, 0xaf3029, 0x66800b, 0xad8301, 0x205ea6, 0xa02f6f, 0x24837b, 0xf2f0e5,
            ],
        }),
    },
    Builtin {
        info: info("Flexoki Dark", "Flexoki", "Dark", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xcecdc3,
            background: 0x100f0f,
            cursor: Some(0xcecdc3),
            cursor_text: Some(0x100f0f),
            selection_background: Some(0x403e3c),
            selection_foreground: Some(0xcecdc3),
            ansi: [
                0x100f0f, 0xaf3029, 0x66800b, 0xad8301, 0x205ea6, 0xa02f6f, 0x24837b, 0x878580,
                0x6f6e69, 0xd14d41, 0x879a39, 0xd0a215, 0x4385be, 0xce5d97, 0x3aa99f, 0xcecdc3,
            ],
        }),
    },
    // GitHub (MIT): https://github.com/primer/primitives (@primer/primitives 11.10.1,
    // dist/css/functional/themes/*.css: the ansi-*, fgColor-default, bgColor-default and
    // fgColor-accent tokens, as GitHub's VS Code theme uses them).
    Builtin {
        info: info("GitHub Light Default", "GitHub", "Light Default", Light),
        aliases: &["GitHub Light"],
        colors: Derived(Palette {
            foreground: 0x1f2328,
            background: 0xffffff,
            cursor: Some(0x0969da),
            cursor_text: None,
            selection_background: Some(0xcee1f8),
            selection_foreground: None,
            ansi: [
                0x1f2328, 0xcf222e, 0x116329, 0x4d2d00, 0x0969da, 0x8250df, 0x1b7c83, 0x59636e,
                0x393f46, 0xa40e26, 0x1a7f37, 0x633c01, 0x218bff, 0xa475f9, 0x3192aa, 0x818b98,
            ],
        }),
    },
    Builtin {
        info: info(
            "GitHub Light High Contrast",
            "GitHub",
            "Light High Contrast",
            Light,
        ),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x010409,
            background: 0xffffff,
            cursor: Some(0x023b95),
            cursor_text: None,
            selection_background: Some(0x25292e),
            selection_foreground: Some(0xffffff),
            ansi: [
                0x010409, 0xa0111f, 0x024c1a, 0x3f2200, 0x0349b4, 0x622cbc, 0x1b7c83, 0x59636e,
                0x393f46, 0x86061d, 0x055d20, 0x4e2c00, 0x1168e3, 0x844ae7, 0x3192aa, 0x818b98,
            ],
        }),
    },
    Builtin {
        info: info(
            "GitHub Light Colorblind",
            "GitHub",
            "Light Colorblind",
            Light,
        ),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x1f2328,
            background: 0xffffff,
            cursor: Some(0x0969da),
            cursor_text: None,
            selection_background: Some(0xcee1f8),
            selection_foreground: None,
            ansi: [
                0x1f2328, 0xbc4c00, 0x0550ae, 0x4d2d00, 0x0969da, 0x8250df, 0x1b7c83, 0x59636e,
                0x393f46, 0x953800, 0x0969da, 0x633c01, 0x218bff, 0xa475f9, 0x3192aa, 0x818b98,
            ],
        }),
    },
    Builtin {
        info: info(
            "GitHub Light Tritanopia",
            "GitHub",
            "Light Tritanopia",
            Light,
        ),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x1f2328,
            background: 0xffffff,
            cursor: Some(0x0969da),
            cursor_text: None,
            selection_background: Some(0xcee1f8),
            selection_foreground: None,
            ansi: [
                0x1f2328, 0xcf222e, 0x0550ae, 0x4d2d00, 0x0969da, 0x8250df, 0x1b7c83, 0x59636e,
                0x393f46, 0xa40e26, 0x0969da, 0x633c01, 0x218bff, 0xa475f9, 0x3192aa, 0x818b98,
            ],
        }),
    },
    Builtin {
        info: info("GitHub Dark Default", "GitHub", "Dark Default", Dark),
        aliases: &["GitHub Dark"],
        colors: Derived(Palette {
            foreground: 0xf0f6fc,
            background: 0x0d1117,
            cursor: Some(0x4493f8),
            cursor_text: None,
            selection_background: Some(0x182b44),
            selection_foreground: None,
            ansi: [
                0x2f3742, 0xff7b72, 0x3fb950, 0xd29922, 0x58a6ff, 0xbe8fff, 0x39c5cf, 0xf0f6fc,
                0x656c76, 0xffa198, 0x56d364, 0xe3b341, 0x79c0ff, 0xd2a8ff, 0x56d4dd, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info("GitHub Dark Dimmed", "GitHub", "Dark Dimmed", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xd1d7e0,
            background: 0x212830,
            cursor: Some(0x478be6),
            cursor_text: None,
            selection_background: Some(0x293c54),
            selection_foreground: None,
            ansi: [
                0x2f3742, 0xf47067, 0x57ab5a, 0xc69026, 0x539bf5, 0xb083f0, 0x39c5cf, 0xf0f6fc,
                0x656c76, 0xff938a, 0x6bc46d, 0xdaaa3f, 0x6cb6ff, 0xdcbdfb, 0x56d4dd, 0xcdd9e5,
            ],
        }),
    },
    Builtin {
        info: info(
            "GitHub Dark High Contrast",
            "GitHub",
            "Dark High Contrast",
            Dark,
        ),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xffffff,
            background: 0x010409,
            cursor: Some(0x74b9ff),
            cursor_text: None,
            selection_background: Some(0x3d444d),
            selection_foreground: Some(0xffffff),
            ansi: [
                0x2f3742, 0xff9492, 0x28d751, 0xf0b72f, 0x71b7ff, 0xcb9eff, 0x39c5cf, 0xf0f6fc,
                0x656c76, 0xffb1af, 0x4ae168, 0xf7c843, 0x91cbff, 0xdbb7ff, 0x56d4dd, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info("GitHub Dark Colorblind", "GitHub", "Dark Colorblind", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xf0f6fc,
            background: 0x0d1117,
            cursor: Some(0x4493f8),
            cursor_text: None,
            selection_background: Some(0x182b44),
            selection_foreground: None,
            ansi: [
                0x2f3742, 0xf0883e, 0x58a6ff, 0xd29922, 0x58a6ff, 0xbe8fff, 0x39c5cf, 0xf0f6fc,
                0x656c76, 0xffa657, 0x79c0ff, 0xe3b341, 0x79c0ff, 0xd2a8ff, 0x56d4dd, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info("GitHub Dark Tritanopia", "GitHub", "Dark Tritanopia", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xf0f6fc,
            background: 0x0d1117,
            cursor: Some(0x4493f8),
            cursor_text: None,
            selection_background: Some(0x182b44),
            selection_foreground: None,
            ansi: [
                0x2f3742, 0xff7b72, 0x58a6ff, 0xd29922, 0x58a6ff, 0xbe8fff, 0x39c5cf, 0xf0f6fc,
                0x656c76, 0xffa198, 0x79c0ff, 0xe3b341, 0x79c0ff, 0xd2a8ff, 0x56d4dd, 0xffffff,
            ],
        }),
    },
    // Gruvbox (MIT): https://github.com/morhetz/gruvbox (colors/gruvbox.vim: the palette and its
    // terminal colours; selection bg2).
    Builtin {
        info: info("Gruvbox Light Hard", "Gruvbox", "Light Hard", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x3c3836,
            background: 0xf9f5d7,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0xd5c4a1),
            selection_foreground: None,
            ansi: [
                0xf9f5d7, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0x7c6f64,
                0x928374, 0x9d0006, 0x79740e, 0xb57614, 0x076678, 0x8f3f71, 0x427b58, 0x3c3836,
            ],
        }),
    },
    Builtin {
        info: info("Gruvbox Light Medium", "Gruvbox", "Light Medium", Light),
        aliases: &["Gruvbox Light"],
        colors: Derived(Palette {
            foreground: 0x3c3836,
            background: 0xfbf1c7,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0xd5c4a1),
            selection_foreground: None,
            ansi: [
                0xfbf1c7, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0x7c6f64,
                0x928374, 0x9d0006, 0x79740e, 0xb57614, 0x076678, 0x8f3f71, 0x427b58, 0x3c3836,
            ],
        }),
    },
    Builtin {
        info: info("Gruvbox Light Soft", "Gruvbox", "Light Soft", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x3c3836,
            background: 0xf2e5bc,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0xd5c4a1),
            selection_foreground: None,
            ansi: [
                0xf2e5bc, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0x7c6f64,
                0x928374, 0x9d0006, 0x79740e, 0xb57614, 0x076678, 0x8f3f71, 0x427b58, 0x3c3836,
            ],
        }),
    },
    Builtin {
        info: info("Gruvbox Dark Hard", "Gruvbox", "Dark Hard", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xebdbb2,
            background: 0x1d2021,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0x504945),
            selection_foreground: None,
            ansi: [
                0x1d2021, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984,
                0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2,
            ],
        }),
    },
    Builtin {
        info: info("Gruvbox Dark Medium", "Gruvbox", "Dark Medium", Dark),
        aliases: &["Gruvbox Dark"],
        colors: Derived(Palette {
            foreground: 0xebdbb2,
            background: 0x282828,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0x504945),
            selection_foreground: None,
            ansi: [
                0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984,
                0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2,
            ],
        }),
    },
    Builtin {
        info: info("Gruvbox Dark Soft", "Gruvbox", "Dark Soft", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xebdbb2,
            background: 0x32302f,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0x504945),
            selection_foreground: None,
            ansi: [
                0x32302f, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984,
                0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2,
            ],
        }),
    },
    // Iceberg (MIT): https://github.com/cocopon/iceberg.vim (colors/iceberg.vim: Normal, Visual,
    // Cursor and the terminal colours).
    Builtin {
        info: info("Iceberg Light", "Iceberg", "Light", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x33374c,
            background: 0xe8e9ec,
            cursor: Some(0x33374c),
            cursor_text: Some(0xe8e9ec),
            selection_background: Some(0xc9cdd7),
            selection_foreground: None,
            ansi: [
                0xdcdfe7, 0xcc517a, 0x668e3d, 0xc57339, 0x2d539e, 0x7759b4, 0x3f83a6, 0x33374c,
                0x8389a3, 0xcc3768, 0x598030, 0xb6662d, 0x22478e, 0x6845ad, 0x327698, 0x262a3f,
            ],
        }),
    },
    Builtin {
        info: info("Iceberg Dark", "Iceberg", "Dark", Dark),
        aliases: &["Iceberg"],
        colors: Derived(Palette {
            foreground: 0xc6c8d1,
            background: 0x161821,
            cursor: Some(0xc6c8d1),
            cursor_text: Some(0x161821),
            selection_background: Some(0x272c42),
            selection_foreground: None,
            ansi: [
                0x1e2132, 0xe27878, 0xb4be82, 0xe2a478, 0x84a0c6, 0xa093c7, 0x89b8c2, 0xc6c8d1,
                0x6b7089, 0xe98989, 0xc0ca8e, 0xe9b189, 0x91acd1, 0xada0d3, 0x95c4ce, 0xd2d4de,
            ],
        }),
    },
    // Kanagawa (MIT): https://github.com/rebelot/kanagawa.nvim (extras/kitty/kanagawa_light.conf,
    // kanagawa.conf, kanagawa_dragon.conf).
    Builtin {
        info: info("Kanagawa Lotus", "Kanagawa", "Lotus", Light),
        aliases: &["Kanagawa Light"],
        colors: Derived(Palette {
            foreground: 0x545464,
            background: 0xf2ecbc,
            cursor: Some(0x43436c),
            cursor_text: Some(0xf2ecbc),
            selection_background: Some(0xc9cbd1),
            selection_foreground: Some(0x43436c),
            ansi: [
                0x1f1f28, 0xc84053, 0x6f894e, 0x77713f, 0x4d699b, 0xb35b79, 0x597b75, 0x545464,
                0x8a8980, 0xd7474b, 0x6e915f, 0x836f4a, 0x6693bf, 0x624c83, 0x5e857a, 0x43436c,
            ],
        }),
    },
    Builtin {
        info: info("Kanagawa Wave", "Kanagawa", "Wave", Dark),
        aliases: &["Kanagawa"],
        colors: Derived(Palette {
            foreground: 0xdcd7ba,
            background: 0x1f1f28,
            cursor: Some(0xc8c093),
            cursor_text: None,
            selection_background: Some(0x2d4f67),
            selection_foreground: Some(0xc8c093),
            ansi: [
                0x16161d, 0xc34043, 0x76946a, 0xc0a36e, 0x7e9cd8, 0x957fb8, 0x6a9589, 0xc8c093,
                0x727169, 0xe82424, 0x98bb6c, 0xe6c384, 0x7fb4ca, 0x938aa9, 0x7aa89f, 0xdcd7ba,
            ],
        }),
    },
    Builtin {
        info: info("Kanagawa Dragon", "Kanagawa", "Dragon", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xc5c9c5,
            background: 0x181616,
            cursor: Some(0xc8c093),
            cursor_text: None,
            selection_background: Some(0x2d4f67),
            selection_foreground: Some(0xc8c093),
            ansi: [
                0x0d0c0c, 0xc4746e, 0x8a9a7b, 0xc4b28a, 0x8ba4b0, 0xa292a3, 0x8ea4a2, 0xc8c093,
                0xa6a69c, 0xe46876, 0x87a987, 0xe6c384, 0x7fb4ca, 0x938aa9, 0x7aa89f, 0xc5c9c5,
            ],
        }),
    },
    // Material (Apache-2.0 (vsc-material-theme), GPL-2.0 (material.nvim)):
    // https://github.com/antfu/vsc-material-theme (Mattia Astorino's vsc-material-theme 33, as
    // preserved by antfu and shiki: the terminal.* and terminalCursor.* colours; Lighter's text
    // #546e7a, as the theme's own #90a4ae editor default is too faint for a terminal);
    // https://github.com/marko-cerovac/material.nvim (Deep Ocean: the deep ocean style's terminal
    // colours).
    Builtin {
        info: info("Material Lighter", "Material", "Lighter", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x546e7a,
            background: 0xfafafa,
            cursor: Some(0xe2931d),
            cursor_text: Some(0x000000),
            selection_background: Some(0xdbeeec),
            selection_foreground: None,
            ansi: [
                0x000000, 0xe53935, 0x91b859, 0xe2931d, 0x6182b8, 0x9c3eda, 0x39adb5, 0xffffff,
                0x90a4ae, 0xe53935, 0x91b859, 0xe2931d, 0x6182b8, 0x9c3eda, 0x39adb5, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info("Material Oceanic", "Material", "Oceanic", Dark),
        aliases: &["Material", "Material Default"],
        colors: Derived(Palette {
            foreground: 0xeeffff,
            background: 0x263238,
            cursor: Some(0xffcb6b),
            cursor_text: Some(0x000000),
            selection_background: Some(0x31454a),
            selection_foreground: None,
            ansi: [
                0x000000, 0xf07178, 0xc3e88d, 0xffcb6b, 0x82aaff, 0xc792ea, 0x89ddff, 0xffffff,
                0x546e7a, 0xf07178, 0xc3e88d, 0xffcb6b, 0x82aaff, 0xc792ea, 0x89ddff, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info("Material Darker", "Material", "Darker", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xeeffff,
            background: 0x212121,
            cursor: Some(0xffcb6b),
            cursor_text: Some(0x000000),
            selection_background: Some(0x353535),
            selection_foreground: None,
            ansi: [
                0x000000, 0xf07178, 0xc3e88d, 0xffcb6b, 0x82aaff, 0xc792ea, 0x89ddff, 0xffffff,
                0x545454, 0xf07178, 0xc3e88d, 0xffcb6b, 0x82aaff, 0xc792ea, 0x89ddff, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info("Material Palenight", "Material", "Palenight", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xbabed8,
            background: 0x292d3e,
            cursor: Some(0xffcb6b),
            cursor_text: Some(0x000000),
            selection_background: Some(0x404663),
            selection_foreground: None,
            ansi: [
                0x000000, 0xf07178, 0xc3e88d, 0xffcb6b, 0x82aaff, 0xc792ea, 0x89ddff, 0xffffff,
                0x676e95, 0xf07178, 0xc3e88d, 0xffcb6b, 0x82aaff, 0xc792ea, 0x89ddff, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info("Material Ocean", "Material", "Ocean", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xbabed8,
            background: 0x0f111a,
            cursor: Some(0xffcb6b),
            cursor_text: Some(0x000000),
            selection_background: Some(0x2e334a),
            selection_foreground: None,
            ansi: [
                0x000000, 0xf07178, 0xc3e88d, 0xffcb6b, 0x82aaff, 0xc792ea, 0x89ddff, 0xffffff,
                0x464b5d, 0xf07178, 0xc3e88d, 0xffcb6b, 0x82aaff, 0xc792ea, 0x89ddff, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info("Material Deep Ocean", "Material", "Deep Ocean", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xa6accd,
            background: 0x0f111a,
            cursor: Some(0xffcc00),
            cursor_text: None,
            selection_background: Some(0x1f2233),
            selection_foreground: None,
            ansi: [
                0x000000, 0xdc6068, 0xabcf76, 0xe6b455, 0x6e98eb, 0xb480d6, 0x71c6e7, 0xeeffff,
                0x464b5d, 0xf07178, 0xc3e88d, 0xffcb6b, 0x82aaff, 0xc792ea, 0x89ddff, 0xeeffff,
            ],
        }),
    },
    // Modus (GPL-3.0-or-later): https://github.com/protesilaos/modus-themes (modus-themes.el: each
    // palette's bg-main, fg-main, cursor, bg-region, and the terminal mappings of
    // modus-themes-common-palette-mappings).
    Builtin {
        info: info("Modus Operandi", "Modus", "Operandi", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x000000,
            background: 0xffffff,
            cursor: Some(0x000000),
            cursor_text: None,
            selection_background: Some(0xbdbdbd),
            selection_foreground: Some(0x000000),
            ansi: [
                0x000000, 0xa60000, 0x006800, 0x6f5500, 0x0031a9, 0x721045, 0x005e8b, 0xa6a6a6,
                0x595959, 0x972500, 0x00663f, 0x884900, 0x3548cf, 0x531ab6, 0x005f5f, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info("Modus Operandi Tinted", "Modus", "Operandi Tinted", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x000000,
            background: 0xfbf7f0,
            cursor: Some(0xd00000),
            cursor_text: None,
            selection_background: Some(0xc2bcb5),
            selection_foreground: Some(0x000000),
            ansi: [
                0x000000, 0xa60000, 0x006300, 0x6d5000, 0x0031a9, 0x721045, 0x00598b, 0xa6a6a6,
                0x595959, 0x972500, 0x00603f, 0x894000, 0x3546c2, 0x531ab6, 0x005f5f, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info(
            "Modus Operandi Deuteranopia",
            "Modus",
            "Operandi Deuteranopia",
            Light,
        ),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x000000,
            background: 0xffffff,
            cursor: Some(0x0000ff),
            cursor_text: None,
            selection_background: Some(0xbdbdbd),
            selection_foreground: Some(0x000000),
            ansi: [
                0x000000, 0xa60000, 0x006800, 0x695500, 0x0031a9, 0x721045, 0x005e8b, 0xa6a6a6,
                0x595959, 0x972500, 0x00663f, 0x973300, 0x3548cf, 0x531ab6, 0x005f5f, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info(
            "Modus Operandi Tritanopia",
            "Modus",
            "Operandi Tritanopia",
            Light,
        ),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x000000,
            background: 0xffffff,
            cursor: Some(0xd00000),
            cursor_text: None,
            selection_background: Some(0xbdbdbd),
            selection_foreground: Some(0x000000),
            ansi: [
                0x000000, 0xa60000, 0x006800, 0x695500, 0x0031a9, 0x721045, 0x005e8b, 0xa6a6a6,
                0x595959, 0xb21100, 0x00663f, 0x973300, 0x3548cf, 0x531ab6, 0x005f5f, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info("Modus Vivendi", "Modus", "Vivendi", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xffffff,
            background: 0x000000,
            cursor: Some(0xffffff),
            cursor_text: None,
            selection_background: Some(0x5a5a5a),
            selection_foreground: Some(0xffffff),
            ansi: [
                0x000000, 0xff5f59, 0x44bc44, 0xd0bc00, 0x2fafff, 0xfeacd0, 0x00d3d0, 0xa6a6a6,
                0x595959, 0xff6b55, 0x00c06f, 0xfec43f, 0x79a8ff, 0xb6a0ff, 0x6ae4b9, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info("Modus Vivendi Tinted", "Modus", "Vivendi Tinted", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xffffff,
            background: 0x0d0e1c,
            cursor: Some(0xff66ff),
            cursor_text: None,
            selection_background: Some(0x555a66),
            selection_foreground: Some(0xffffff),
            ansi: [
                0x000000, 0xff5f59, 0x44bc44, 0xd0bc00, 0x2fafff, 0xfeacd0, 0x00d3d0, 0xa6a6a6,
                0x595959, 0xff6b55, 0x11c777, 0xfec43f, 0x79a8ff, 0xb6a0ff, 0x6ae4b9, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info(
            "Modus Vivendi Deuteranopia",
            "Modus",
            "Vivendi Deuteranopia",
            Dark,
        ),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xffffff,
            background: 0x000000,
            cursor: Some(0xefef00),
            cursor_text: None,
            selection_background: Some(0x5a5a5a),
            selection_foreground: Some(0xffffff),
            ansi: [
                0x000000, 0xff5f59, 0x44bc44, 0xcabf00, 0x2fafff, 0xfeacd0, 0x00d3d0, 0xa6a6a6,
                0x595959, 0xff6b55, 0x00c06f, 0xffa00f, 0x79a8ff, 0xb6a0ff, 0x6ae4b9, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info(
            "Modus Vivendi Tritanopia",
            "Modus",
            "Vivendi Tritanopia",
            Dark,
        ),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xffffff,
            background: 0x000000,
            cursor: Some(0xff5f5f),
            cursor_text: None,
            selection_background: Some(0x5a5a5a),
            selection_foreground: Some(0xffffff),
            ansi: [
                0x000000, 0xff5f59, 0x44bc44, 0xcabf00, 0x2fafff, 0xfeacd0, 0x00d3d0, 0xa6a6a6,
                0x595959, 0xff6740, 0x00c06f, 0xffa00f, 0x79a8ff, 0xb6a0ff, 0x6ae4b9, 0xffffff,
            ],
        }),
    },
    // Monokai (MIT (the port); the palettes are Monokai Pro's, © Monokai):
    // https://github.com/kirlovon/monokai-ghostty (generated from the official Monokai Pro iTerm2
    // colour schemes, https://monokai.pro).
    Builtin {
        info: info("Monokai Classic", "Monokai", "Classic", Dark),
        aliases: &["Monokai"],
        colors: Derived(Palette {
            foreground: 0xfdfff1,
            background: 0x272822,
            cursor: Some(0xc0c1b5),
            cursor_text: None,
            selection_background: Some(0x57584f),
            selection_foreground: Some(0xfdfff1),
            ansi: [
                0x272822, 0xf92672, 0xa6e22e, 0xe6db74, 0xfd971f, 0xae81ff, 0x66d9ef, 0xfdfff1,
                0x6e7066, 0xf92672, 0xa6e22e, 0xe6db74, 0xfd971f, 0xae81ff, 0x66d9ef, 0xfdfff1,
            ],
        }),
    },
    Builtin {
        info: info("Monokai Octagon", "Monokai", "Octagon", Dark),
        aliases: &["Monokai Pro Octagon"],
        colors: Derived(Palette {
            foreground: 0xeaf2f1,
            background: 0x282a3a,
            cursor: Some(0xb2b9bd),
            cursor_text: None,
            selection_background: Some(0x535763),
            selection_foreground: Some(0xeaf2f1),
            ansi: [
                0x282a3a, 0xff657a, 0xbad761, 0xffd76d, 0xff9b5e, 0xc39ac9, 0x9cd1bb, 0xeaf2f1,
                0x696d77, 0xff657a, 0xbad761, 0xffd76d, 0xff9b5e, 0xc39ac9, 0x9cd1bb, 0xeaf2f1,
            ],
        }),
    },
    Builtin {
        info: info("Monokai Ristretto", "Monokai", "Ristretto", Dark),
        aliases: &["Monokai Pro Ristretto"],
        colors: Derived(Palette {
            foreground: 0xfff1f3,
            background: 0x2c2525,
            cursor: Some(0xc3b7b8),
            cursor_text: None,
            selection_background: Some(0x5b5353),
            selection_foreground: Some(0xfff1f3),
            ansi: [
                0x2c2525, 0xfd6883, 0xadda78, 0xf9cc6c, 0xf38d70, 0xa8a9eb, 0x85dacc, 0xfff1f3,
                0x72696a, 0xfd6883, 0xadda78, 0xf9cc6c, 0xf38d70, 0xa8a9eb, 0x85dacc, 0xfff1f3,
            ],
        }),
    },
    // Night Owl (MIT): https://github.com/sdras/night-owl-vscode-theme (themes/Night
    // Owl-Light-color-theme.json, themes/Night Owl-color-theme.json: the terminal.* colours,
    // editor cursor and selection).
    Builtin {
        info: info("Light Owl", "Night Owl", "Light Owl", Light),
        aliases: &["Night Owl Light"],
        colors: Derived(Palette {
            foreground: 0x403f53,
            background: 0xf6f6f6,
            cursor: Some(0x90a7b2),
            cursor_text: None,
            selection_background: Some(0xe0e0e0),
            selection_foreground: None,
            ansi: [
                0x403f53, 0xde3d3b, 0x08916a, 0xe0af02, 0x288ed7, 0xd6438a, 0x2aa298, 0x93a1a1,
                0x403f53, 0xde3d3b, 0x08916a, 0xdaaa01, 0x288ed7, 0xd6438a, 0x2aa298, 0x93a1a1,
            ],
        }),
    },
    Builtin {
        info: info("Night Owl", "Night Owl", "Night Owl", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xd6deeb,
            background: 0x011627,
            cursor: Some(0x80a4c2),
            cursor_text: Some(0x234d70),
            selection_background: Some(0x093b5e),
            selection_foreground: None,
            ansi: [
                0x011627, 0xef5350, 0x22da6e, 0xc5e478, 0x82aaff, 0xc792ea, 0x21c7a8, 0xffffff,
                0x575656, 0xef5350, 0x22da6e, 0xffeb95, 0x82aaff, 0xc792ea, 0x7fdbca, 0xffffff,
            ],
        }),
    },
    // Nightfox (MIT): https://github.com/EdenEast/nightfox.nvim (extra/*/kitty.conf).
    Builtin {
        info: info("Dayfox", "Nightfox", "Dayfox", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x3d2b5a,
            background: 0xf6f2ee,
            cursor: Some(0x3d2b5a),
            cursor_text: Some(0xf6f2ee),
            selection_background: Some(0xe7d2be),
            selection_foreground: Some(0x3d2b5a),
            ansi: [
                0x352c24, 0xa5222f, 0x396847, 0xac5402, 0x2848a9, 0x6e33ce, 0x287980, 0xf2e9e1,
                0x534c45, 0xb3434e, 0x577f63, 0xb86e28, 0x4863b6, 0x8452d5, 0x488d93, 0xf4ece6,
            ],
        }),
    },
    Builtin {
        info: info("Dawnfox", "Nightfox", "Dawnfox", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x575279,
            background: 0xfaf4ed,
            cursor: Some(0x575279),
            cursor_text: Some(0xfaf4ed),
            selection_background: Some(0xd0d8d8),
            selection_foreground: Some(0x575279),
            ansi: [
                0x575279, 0xb4637a, 0x618774, 0xea9d34, 0x286983, 0x907aa9, 0x56949f, 0xe5e9f0,
                0x5f5695, 0xc26d85, 0x629f81, 0xeea846, 0x2d81a3, 0x9a80b9, 0x5ca7b4, 0xe6ebf3,
            ],
        }),
    },
    Builtin {
        info: info("Nightfox", "Nightfox", "Nightfox", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xcdcecf,
            background: 0x192330,
            cursor: Some(0xcdcecf),
            cursor_text: Some(0x192330),
            selection_background: Some(0x2b3b51),
            selection_foreground: Some(0xcdcecf),
            ansi: [
                0x393b44, 0xc94f6d, 0x81b29a, 0xdbc074, 0x719cd6, 0x9d79d6, 0x63cdcf, 0xdfdfe0,
                0x575860, 0xd16983, 0x8ebaa4, 0xe0c989, 0x86abdc, 0xbaa1e2, 0x7ad5d6, 0xe4e4e5,
            ],
        }),
    },
    Builtin {
        info: info("Duskfox", "Nightfox", "Duskfox", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xe0def4,
            background: 0x232136,
            cursor: Some(0xe0def4),
            cursor_text: Some(0x232136),
            selection_background: Some(0x433c59),
            selection_foreground: Some(0xe0def4),
            ansi: [
                0x393552, 0xeb6f92, 0xa3be8c, 0xf6c177, 0x569fba, 0xc4a7e7, 0x9ccfd8, 0xe0def4,
                0x47407d, 0xf083a2, 0xb1d196, 0xf9cb8c, 0x65b1cd, 0xccb1ed, 0xa6dae3, 0xe2e0f7,
            ],
        }),
    },
    Builtin {
        info: info("Nordfox", "Nightfox", "Nordfox", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xcdcecf,
            background: 0x2e3440,
            cursor: Some(0xcdcecf),
            cursor_text: Some(0x2e3440),
            selection_background: Some(0x3e4a5b),
            selection_foreground: Some(0xcdcecf),
            ansi: [
                0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0,
                0x465780, 0xd06f79, 0xb1d196, 0xf0d399, 0x8cafd2, 0xc895bf, 0x93ccdc, 0xe7ecf4,
            ],
        }),
    },
    Builtin {
        info: info("Terafox", "Nightfox", "Terafox", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xe6eaea,
            background: 0x152528,
            cursor: Some(0xe6eaea),
            cursor_text: Some(0x152528),
            selection_background: Some(0x293e40),
            selection_foreground: Some(0xe6eaea),
            ansi: [
                0x2f3239, 0xe85c51, 0x7aa4a1, 0xfda47f, 0x5a93aa, 0xad5c7c, 0xa1cdd8, 0xebebeb,
                0x4e5157, 0xeb746b, 0x8eb2af, 0xfdb292, 0x73a3b7, 0xb97490, 0xafd4de, 0xeeeeee,
            ],
        }),
    },
    Builtin {
        info: info("Carbonfox", "Nightfox", "Carbonfox", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xf2f4f8,
            background: 0x161616,
            cursor: Some(0xf2f4f8),
            cursor_text: Some(0x161616),
            selection_background: Some(0x2a2a2a),
            selection_foreground: Some(0xf2f4f8),
            ansi: [
                0x282828, 0xee5396, 0x25be6a, 0x08bdba, 0x78a9ff, 0xbe95ff, 0x33b1ff, 0xdfdfe0,
                0x484848, 0xf16da6, 0x46c880, 0x2dc7c4, 0x8cb6ff, 0xc8a5ff, 0x52bdff, 0xe4e4e5,
            ],
        }),
    },
    // Nord (MIT): https://github.com/nordtheme/alacritty (src/nord.yaml); Nord keeps the
    // selection meltty had for it before this table (#434c5e).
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
    // One (MIT): https://github.com/navarasu/onedark.nvim (lua/onedark/palette.lua: the styles;
    // lua/onedark/terminal.lua: their terminal colours; selection bg3).
    Builtin {
        info: info("One Light", "One", "One Light", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x383a42,
            background: 0xfafafa,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0xdcdcdc),
            selection_foreground: None,
            ansi: [
                0xdcdcdc, 0xe45649, 0x50a14f, 0x986801, 0x4078f2, 0xa626a4, 0x0184bc, 0x818387,
                0xa0a1a7, 0xe45649, 0x50a14f, 0x986801, 0x4078f2, 0xa626a4, 0x0184bc, 0x383a42,
            ],
        }),
    },
    Builtin {
        info: info("One Dark", "One", "One Dark", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xabb2bf,
            background: 0x282c34,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0x3b3f4c),
            selection_foreground: None,
            ansi: [
                0x181a1f, 0xe86671, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xabb2bf,
                0x5c6370, 0xe86671, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xabb2bf,
            ],
        }),
    },
    Builtin {
        info: info("One Dark Darker", "One", "Darker", Dark),
        aliases: &["One Darker"],
        colors: Derived(Palette {
            foreground: 0xa0a8b7,
            background: 0x1f2329,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0x323641),
            selection_foreground: None,
            ansi: [
                0x0e1013, 0xe55561, 0x8ebd6b, 0xe2b86b, 0x4fa6ed, 0xbf68d9, 0x48b0bd, 0xa0a8b7,
                0x535965, 0xe55561, 0x8ebd6b, 0xe2b86b, 0x4fa6ed, 0xbf68d9, 0x48b0bd, 0xa0a8b7,
            ],
        }),
    },
    Builtin {
        info: info("One Dark Cool", "One", "Cool", Dark),
        aliases: &["One Cool"],
        colors: Derived(Palette {
            foreground: 0xa5b0c5,
            background: 0x242b38,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0x363c51),
            selection_foreground: None,
            ansi: [
                0x151820, 0xef5f6b, 0x97ca72, 0xebc275, 0x5ab0f6, 0xca72e4, 0x4dbdcb, 0xa5b0c5,
                0x546178, 0xef5f6b, 0x97ca72, 0xebc275, 0x5ab0f6, 0xca72e4, 0x4dbdcb, 0xa5b0c5,
            ],
        }),
    },
    Builtin {
        info: info("One Dark Deep", "One", "Deep", Dark),
        aliases: &["One Deep"],
        colors: Derived(Palette {
            foreground: 0x93a4c3,
            background: 0x1a212e,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0x2a324a),
            selection_foreground: None,
            ansi: [
                0x0c0e15, 0xf65866, 0x8bcd5b, 0xefbd5d, 0x41a7fc, 0xc75ae8, 0x34bfd0, 0x93a4c3,
                0x455574, 0xf65866, 0x8bcd5b, 0xefbd5d, 0x41a7fc, 0xc75ae8, 0x34bfd0, 0x93a4c3,
            ],
        }),
    },
    Builtin {
        info: info("One Dark Warm", "One", "Warm", Dark),
        aliases: &["One Warm"],
        colors: Derived(Palette {
            foreground: 0xb1b4b9,
            background: 0x2c2d30,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0x404247),
            selection_foreground: None,
            ansi: [
                0x191a1c, 0xe16d77, 0x99bc80, 0xdfbe81, 0x68aee8, 0xc27fd7, 0x5fafb9, 0xb1b4b9,
                0x646568, 0xe16d77, 0x99bc80, 0xdfbe81, 0x68aee8, 0xc27fd7, 0x5fafb9, 0xb1b4b9,
            ],
        }),
    },
    Builtin {
        info: info("One Dark Warmer", "One", "Warmer", Dark),
        aliases: &["One Warmer"],
        colors: Derived(Palette {
            foreground: 0xa7aab0,
            background: 0x232326,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0x37383d),
            selection_foreground: None,
            ansi: [
                0x101012, 0xde5d68, 0x8fb573, 0xdbb671, 0x57a5e5, 0xbb70d2, 0x51a8b3, 0xa7aab0,
                0x5a5b5e, 0xde5d68, 0x8fb573, 0xdbb671, 0x57a5e5, 0xbb70d2, 0x51a8b3, 0xa7aab0,
            ],
        }),
    },
    // PaperColor (MIT): https://github.com/NLKNguyen/papercolor-theme (colors/PaperColor.vim:
    // color00 to color15 are the terminal colours, background color00, foreground color07; cursor
    // and visual colours).
    Builtin {
        info: info("PaperColor Light", "PaperColor", "Light", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x444444,
            background: 0xeeeeee,
            cursor: Some(0x005f87),
            cursor_text: Some(0xeeeeee),
            selection_background: Some(0x0087af),
            selection_foreground: Some(0xeeeeee),
            ansi: [
                0xeeeeee, 0xaf0000, 0x008700, 0x5f8700, 0x0087af, 0x878787, 0x005f87, 0x444444,
                0xbcbcbc, 0xd70000, 0xd70087, 0x8700af, 0xd75f00, 0xd75f00, 0x005faf, 0x005f87,
            ],
        }),
    },
    Builtin {
        info: info("PaperColor Dark", "PaperColor", "Dark", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xd0d0d0,
            background: 0x1c1c1c,
            cursor: Some(0xc6c6c6),
            cursor_text: Some(0x1c1c1c),
            selection_background: Some(0x8787af),
            selection_foreground: Some(0x000000),
            ansi: [
                0x1c1c1c, 0xaf005f, 0x5faf00, 0xd7af5f, 0x5fafd7, 0x808080, 0xd7875f, 0xd0d0d0,
                0x585858, 0x5faf5f, 0xafd700, 0xaf87d7, 0xffaf00, 0xff5faf, 0x00afaf, 0x5f8787,
            ],
        }),
    },
    // Rosé Pine (MIT): https://github.com/rose-pine/kitty (dist/rose-pine-dawn.conf,
    // dist/rose-pine.conf, dist/rose-pine-moon.conf).
    Builtin {
        info: info("Rosé Pine Dawn", "Rosé Pine", "Dawn", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x575279,
            background: 0xfaf4ed,
            cursor: Some(0xcecacd),
            cursor_text: Some(0x575279),
            selection_background: Some(0xdfdad9),
            selection_foreground: Some(0x575279),
            ansi: [
                0xf2e9e1, 0xb4637a, 0x286983, 0xea9d34, 0x56949f, 0x907aa9, 0xd7827e, 0x575279,
                0x9893a5, 0xb4637a, 0x286983, 0xea9d34, 0x56949f, 0x907aa9, 0xd7827e, 0x575279,
            ],
        }),
    },
    Builtin {
        info: info("Rosé Pine", "Rosé Pine", "Main", Dark),
        aliases: &["Rosé Pine Main"],
        colors: Derived(Palette {
            foreground: 0xe0def4,
            background: 0x191724,
            cursor: Some(0x524f67),
            cursor_text: Some(0xe0def4),
            selection_background: Some(0x403d52),
            selection_foreground: Some(0xe0def4),
            ansi: [
                0x26233a, 0xeb6f92, 0x31748f, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xebbcba, 0xe0def4,
                0x6e6a86, 0xeb6f92, 0x31748f, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xebbcba, 0xe0def4,
            ],
        }),
    },
    Builtin {
        info: info("Rosé Pine Moon", "Rosé Pine", "Moon", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xe0def4,
            background: 0x232136,
            cursor: Some(0x56526e),
            cursor_text: Some(0xe0def4),
            selection_background: Some(0x44415a),
            selection_foreground: Some(0xe0def4),
            ansi: [
                0x393552, 0xeb6f92, 0x3e8fb0, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xea9a97, 0xe0def4,
                0x6e6a86, 0xeb6f92, 0x3e8fb0, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xea9a97, 0xe0def4,
            ],
        }),
    },
    // Selenized (MIT): https://github.com/jan-warchol/selenized
    // (terminals/kitty/kitty-selenized-*.conf).
    Builtin {
        info: info("Selenized Light", "Selenized", "Light", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x53676d,
            background: 0xfbf3db,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0xcfcebe),
            selection_foreground: None,
            ansi: [
                0xe9e4d0, 0xd2212d, 0x489100, 0xad8900, 0x0072d4, 0xca4898, 0x009c8f, 0x909995,
                0xcfcebe, 0xcc1729, 0x428b00, 0xa78300, 0x006dce, 0xc44392, 0x00978a, 0x3a4d53,
            ],
        }),
    },
    Builtin {
        info: info("Selenized White", "Selenized", "White", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x474747,
            background: 0xffffff,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0xcdcdcd),
            selection_foreground: None,
            ansi: [
                0xebebeb, 0xd6000c, 0x1d9700, 0xc49700, 0x0064e4, 0xdd0f9d, 0x00ad9c, 0x878787,
                0xcdcdcd, 0xbf0000, 0x008400, 0xaf8500, 0x0054cf, 0xc7008b, 0x009a8a, 0x282828,
            ],
        }),
    },
    Builtin {
        info: info("Selenized Dark", "Selenized", "Dark", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xadbcbc,
            background: 0x103c48,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0x325b66),
            selection_foreground: None,
            ansi: [
                0x174956, 0xfa5750, 0x75b938, 0xdbb32d, 0x4695f7, 0xf275be, 0x41c7b9, 0x72898f,
                0x325b66, 0xff665c, 0x84c747, 0xebc13d, 0x58a3ff, 0xff84cd, 0x53d6c7, 0xcad8d9,
            ],
        }),
    },
    Builtin {
        info: info("Selenized Black", "Selenized", "Black", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xb9b9b9,
            background: 0x181818,
            cursor: None,
            cursor_text: None,
            selection_background: Some(0x3b3b3b),
            selection_foreground: None,
            ansi: [
                0x252525, 0xed4a46, 0x70b433, 0xdbb32d, 0x368aeb, 0xeb6eb7, 0x3fc5b7, 0x777777,
                0x3b3b3b, 0xff5e56, 0x83c746, 0xefc541, 0x4f9cfe, 0xff81ca, 0x56d8c9, 0xdedede,
            ],
        }),
    },
    // Solarized (MIT): https://github.com/altercation/solarized (README.md: the palette and its
    // 16-colour terminal mapping).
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
    // Tokyo Night (MIT): https://github.com/folke/tokyonight.nvim
    // (extras/kitty/tokyonight_{day,night,storm,moon}.conf);
    // https://github.com/tokyo-night/tokyo-night-vscode-theme (Light:
    // themes/tokyo-night-light-color-theme.json, the terminal.* colours).
    Builtin {
        info: info("Tokyo Night Day", "Tokyo Night", "Day", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x3760bf,
            background: 0xe1e2e7,
            cursor: Some(0x3760bf),
            cursor_text: Some(0xe1e2e7),
            selection_background: Some(0xb7c1e3),
            selection_foreground: Some(0x3760bf),
            ansi: [
                0xb4b5b9, 0xf52a65, 0x587539, 0x8c6c3e, 0x2e7de9, 0x9854f1, 0x007197, 0x6172b0,
                0xa1a6c5, 0xff4774, 0x5c8524, 0xa27629, 0x358aff, 0xa463ff, 0x007ea8, 0x3760bf,
            ],
        }),
    },
    Builtin {
        info: info("Tokyo Night Light", "Tokyo Night", "Light", Light),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0x343b58,
            background: 0xd6d8df,
            cursor: Some(0x707280),
            cursor_text: None,
            selection_background: Some(0xcbced7),
            selection_foreground: None,
            ansi: [
                0x343b58, 0x8c4351, 0x33635c, 0x8f5e15, 0x2959aa, 0x7b43ba, 0x006c86, 0x707280,
                0x343b58, 0x8c4351, 0x33635c, 0x8f5e15, 0x2959aa, 0x7b43ba, 0x006c86, 0x707280,
            ],
        }),
    },
    // Tokyo Night keeps the colours meltty had for it before this table: selected text keeps
    // its colour, and the bright colours repeat the normal ones.
    Builtin {
        info: info("Tokyo Night", "Tokyo Night", "Night", Dark),
        aliases: &["Tokyo Night Night"],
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
    Builtin {
        info: info("Tokyo Night Storm", "Tokyo Night", "Storm", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xc0caf5,
            background: 0x24283b,
            cursor: Some(0xc0caf5),
            cursor_text: Some(0x24283b),
            selection_background: Some(0x2e3c64),
            selection_foreground: Some(0xc0caf5),
            ansi: [
                0x1d202f, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6,
                0x414868, 0xff899d, 0x9fe044, 0xfaba4a, 0x8db0ff, 0xc7a9ff, 0xa4daff, 0xc0caf5,
            ],
        }),
    },
    Builtin {
        info: info("Tokyo Night Moon", "Tokyo Night", "Moon", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xc8d3f5,
            background: 0x222436,
            cursor: Some(0xc8d3f5),
            cursor_text: Some(0x222436),
            selection_background: Some(0x2d3f76),
            selection_foreground: Some(0xc8d3f5),
            ansi: [
                0x1b1d2b, 0xff757f, 0xc3e88d, 0xffc777, 0x82aaff, 0xc099ff, 0x86e1fc, 0x828bb8,
                0x444a73, 0xff8d94, 0xc7fb6d, 0xffd8ab, 0x9ab8ff, 0xcaabff, 0xb2ebff, 0xc8d3f5,
            ],
        }),
    },
    // Tomorrow (MIT): https://github.com/chriskempson/tomorrow-theme (iTerm2/*.itermcolors; the
    // night variants' bright black is #666666, as in the repository's Xdefaults ports, because
    // the iTerm2 files' #000000 is Night Bright's background and close to the others').
    Builtin {
        info: info("Tomorrow", "Tomorrow", "Tomorrow", Light),
        aliases: &["Tomorrow Light"],
        colors: Derived(Palette {
            foreground: 0x4d4d4c,
            background: 0xffffff,
            cursor: Some(0x4d4d4c),
            cursor_text: Some(0xffffff),
            selection_background: Some(0xd6d6d6),
            selection_foreground: Some(0x4d4d4c),
            ansi: [
                0x000000, 0xc82829, 0x718c00, 0xeab700, 0x4271ae, 0x8959a8, 0x3e999f, 0xffffff,
                0x000000, 0xc82829, 0x718c00, 0xeab700, 0x4271ae, 0x8959a8, 0x3e999f, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info("Tomorrow Night", "Tomorrow", "Night", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xc5c8c6,
            background: 0x1d1f21,
            cursor: Some(0xc5c8c6),
            cursor_text: Some(0x1d1f21),
            selection_background: Some(0x373b41),
            selection_foreground: Some(0xc5c8c6),
            ansi: [
                0x000000, 0xcc6666, 0xb5bd68, 0xf0c674, 0x81a2be, 0xb294bb, 0x8abeb7, 0xffffff,
                0x666666, 0xcc6666, 0xb5bd68, 0xf0c674, 0x81a2be, 0xb294bb, 0x8abeb7, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info(
            "Tomorrow Night Eighties",
            "Tomorrow",
            "Night Eighties",
            Dark,
        ),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xcccccc,
            background: 0x2d2d2d,
            cursor: Some(0xcccccc),
            cursor_text: Some(0x2d2d2d),
            selection_background: Some(0x515151),
            selection_foreground: Some(0xcccccc),
            ansi: [
                0x000000, 0xf2777a, 0x99cc99, 0xffcc66, 0x6699cc, 0xcc99cc, 0x66cccc, 0xffffff,
                0x666666, 0xf2777a, 0x99cc99, 0xffcc66, 0x6699cc, 0xcc99cc, 0x66cccc, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info("Tomorrow Night Blue", "Tomorrow", "Night Blue", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xffffff,
            background: 0x002451,
            cursor: Some(0xffffff),
            cursor_text: Some(0x003f8e),
            selection_background: Some(0x003f8e),
            selection_foreground: Some(0xffffff),
            ansi: [
                0x000000, 0xff9da4, 0xd1f1a9, 0xffeead, 0xbbdaff, 0xebbbff, 0x99ffff, 0xffffff,
                0x666666, 0xff9da4, 0xd1f1a9, 0xffeead, 0xbbdaff, 0xebbbff, 0x99ffff, 0xffffff,
            ],
        }),
    },
    Builtin {
        info: info("Tomorrow Night Bright", "Tomorrow", "Night Bright", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xeaeaea,
            background: 0x000000,
            cursor: Some(0xeaeaea),
            cursor_text: Some(0x000000),
            selection_background: Some(0x424242),
            selection_foreground: Some(0xeaeaea),
            ansi: [
                0x000000, 0xd54e53, 0xb9ca4a, 0xe7c547, 0x7aa6da, 0xc397d8, 0x70c0b1, 0xffffff,
                0x666666, 0xd54e53, 0xb9ca4a, 0xe7c547, 0x7aa6da, 0xc397d8, 0x70c0b1, 0xffffff,
            ],
        }),
    },
    // Zenburn (GPL): https://github.com/kovidgoyal/kitty-themes (themes/Zenburn.conf, the port
    // kitty ships, crediting https://github.com/jnurmine/Zenburn; the terminal list in Zenburn's
    // own colors/zenburn.vim repeats colours in its bright half; selected text keeps its colour,
    // as the port's #3f3f3f is unreadable on its selection).
    Builtin {
        info: info("Zenburn", "Zenburn", "Zenburn", Dark),
        aliases: &[],
        colors: Derived(Palette {
            foreground: 0xdcdccc,
            background: 0x3f3f3f,
            cursor: Some(0x73635a),
            cursor_text: None,
            selection_background: Some(0x21322f),
            selection_foreground: None,
            ansi: [
                0x4d4d4d, 0x705050, 0x60b48a, 0xf0deae, 0x506070, 0xdc8cc3, 0x8cd0d3, 0xdcdccc,
                0x709080, 0xdca3a3, 0xc3bf9f, 0xdfcf9f, 0x94bff3, 0xec93d3, 0x93e0e3, 0xffffff,
            ],
        }),
    },
];
