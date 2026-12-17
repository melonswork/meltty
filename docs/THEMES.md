# Built-in themes: sources and licences

Every built-in theme except meltty's own two (`meltty Light`, `meltty
Dark`) is a port of the theme's own terminal colours: its official
terminal port (kitty, iTerm2, Alacritty), the terminal colours of its
official VS Code theme, or the palette and terminal mapping in its main
repository. This page names the source of each family and its licence;
the same is in the comments of `crates/meltty-config/src/theme/data.rs`.
How to choose a theme is in [CONFIG.md](CONFIG.md#themes).

Each theme takes from its source the 16 ANSI colours, the foreground and
the background, and the cursor, cursor text and selection colours where
the source has them. A colour the source gives with transparency (VS
Code themes do) is composited over the background. What a source leaves
out is derived: the cursor is the foreground, the cursor text the
background (or the foreground, if that is more readable on the cursor),
the selection the background a quarter of the way to the foreground,
and selected text keeps its colour. Tab bar, divider, search and
progress colours are always derived from the palette.

| Family | Source | Licence |
| --- | --- | --- |
| Ayu | [ayu-theme/vscode-ayu](https://github.com/ayu-theme/vscode-ayu): `ayu-light.json`, `ayu-dark.json`, `ayu-mirage.json`, their `terminal.*` colours, cursor and selection | MIT |
| Catppuccin | [catppuccin/kitty](https://github.com/catppuccin/kitty): `themes/{latte,frappe,macchiato,mocha}.conf` | MIT |
| Dracula | [dracula/kitty](https://github.com/dracula/kitty) (Dracula); the [Dracula specification](https://spec.draculatheme.com) (Alucard, its light theme); [dracula/visual-studio-code](https://github.com/dracula/visual-studio-code) (Dracula Soft: the ANSI colours and foreground desaturated by 20 %, as its build script does) | MIT |
| Everforest | [sainnhe/everforest](https://github.com/sainnhe/everforest): the palettes in `autoload/everforest.vim` and the terminal colours of `colors/everforest.vim`; selection `bg_visual`. Its bright colours are the normal ones and its black, bright black included, is close to the background, as in the author's own Alacritty and iTerm2 ports | MIT |
| Flexoki | [kepano/flexoki](https://github.com/kepano/flexoki): `kitty/flexoki_{light,dark}.conf` | MIT |
| GitHub | [primer/primitives](https://github.com/primer/primitives) 11.10.1, GitHub's design tokens: `ansi-*`, `fgColor-default`, `bgColor-default` and `fgColor-accent` (cursor) of each theme, as [GitHub's VS Code theme](https://github.com/primer/github-vscode-theme) uses them; selection the accent at 20 % (high contrast: `bgColor-emphasis` with `fgColor-onEmphasis` text) | MIT |
| Gruvbox | [morhetz/gruvbox](https://github.com/morhetz/gruvbox): the palette and terminal colours of `colors/gruvbox.vim`; selection `bg2` | MIT |
| Iceberg | [cocopon/iceberg.vim](https://github.com/cocopon/iceberg.vim): `Normal`, `Visual`, `Cursor` and the terminal colours of `colors/iceberg.vim` | MIT |
| Kanagawa | [rebelot/kanagawa.nvim](https://github.com/rebelot/kanagawa.nvim): `extras/kitty/kanagawa_light.conf` (Lotus), `kanagawa.conf` (Wave), `kanagawa_dragon.conf` | MIT |
| Material | Mattia Astorino's [vsc-material-theme](https://github.com/antfu/vsc-material-theme) 33 (as preserved by antfu and shiki): the `terminal.*` and `terminalCursor.*` colours and selection of each variant; Lighter's text is `#546e7a`, as the theme's `#90a4ae` editor default is too faint for terminal text. Deep Ocean, the name the Material Theme uses in other editors, comes from [marko-cerovac/material.nvim](https://github.com/marko-cerovac/material.nvim)'s `deep ocean` style, its terminal colours and cursor | Apache-2.0; material.nvim GPL-2.0 |
| Modus | [protesilaos/modus-themes](https://github.com/protesilaos/modus-themes): each palette's `bg-main`, `fg-main`, `cursor` and `bg-region`, and the terminal mappings of `modus-themes-common-palette-mappings` in `modus-themes.el` | GPL-3.0-or-later |
| Monokai | [kirlovon/monokai-ghostty](https://github.com/kirlovon/monokai-ghostty), generated from the official [Monokai Pro](https://monokai.pro) iTerm2 colour schemes: Monokai Classic and the Octagon and Ristretto filters | MIT (the port); the colour schemes © Monokai |
| Night Owl | [sdras/night-owl-vscode-theme](https://github.com/sdras/night-owl-vscode-theme): the `terminal.*` colours, cursor and selection of `Night Owl-Light-color-theme.json` (Light Owl) and `Night Owl-color-theme.json` | MIT |
| Nightfox | [EdenEast/nightfox.nvim](https://github.com/EdenEast/nightfox.nvim): `extra/*/kitty.conf` | MIT |
| Nord | [nordtheme/alacritty](https://github.com/nordtheme/alacritty): `src/nord.yaml` | MIT |
| One | [navarasu/onedark.nvim](https://github.com/navarasu/onedark.nvim): the styles of `lua/onedark/palette.lua` with the terminal colours of `lua/onedark/terminal.lua`; selection `bg3` | MIT |
| PaperColor | [NLKNguyen/papercolor-theme](https://github.com/NLKNguyen/papercolor-theme): `color00`–`color15` (the terminal colours), cursor and visual colours of `colors/PaperColor.vim` | MIT |
| Rosé Pine | [rose-pine/kitty](https://github.com/rose-pine/kitty): `dist/rose-pine-dawn.conf`, `rose-pine.conf`, `rose-pine-moon.conf` | MIT |
| Selenized | [jan-warchol/selenized](https://github.com/jan-warchol/selenized): `terminals/kitty/kitty-selenized-{light,white,dark,black}.conf` | MIT |
| Solarized | [altercation/solarized](https://github.com/altercation/solarized): the palette and its 16-colour terminal mapping in the README | MIT |
| Tokyo Night | [folke/tokyonight.nvim](https://github.com/folke/tokyonight.nvim): `extras/kitty/tokyonight_{day,night,storm,moon}.conf`; Light from [tokyo-night/tokyo-night-vscode-theme](https://github.com/tokyo-night/tokyo-night-vscode-theme), the `terminal.*` colours of `tokyo-night-light-color-theme.json` | MIT |
| Tomorrow | [chriskempson/tomorrow-theme](https://github.com/chriskempson/tomorrow-theme): `iTerm2/*.itermcolors`, their numbers taken as sRGB: they are the hex colours of the repository's other ports (`vim`, `Xdefaults`), though iTerm2 reads these files, which name no colour space, as calibrated RGB and shows them a little lighter. The night variants' bright black is `#666666`, as in the repository's `Xdefaults` ports: the iTerm2 files' `#000000` is Night Bright's background and close to the others', which hid dimmed text such as shell autosuggestions | MIT |
| Zenburn | [kovidgoyal/kitty-themes](https://github.com/kovidgoyal/kitty-themes): `themes/Zenburn.conf`, the port of [jnurmine/Zenburn](https://github.com/jnurmine/Zenburn) that kitty ships; Zenburn's own `colors/zenburn.vim` repeats colours in the bright half of its terminal list. Selected text keeps its colour, as the port's `#3f3f3f` is unreadable on its selection | GPL |

## Not built in

Dracula PRO is a paid theme whose licence forbids sharing it, so meltty
does not ship it, though it was asked for. Its owners copy the kitty
`.conf` files it comes with (or its iTerm2 or Alacritty files) into the
`themes` folder next to the config file and use them as [theme
files](CONFIG.md#theme-files): `theme = "Dracula Pro"` for
`themes/dracula-pro.conf`. A `theme` that names it before the files are
there, and a search for it in the theme lists, say where they go. Any
other theme in those formats or Ghostty's works the same way.
