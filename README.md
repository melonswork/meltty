# meltty

A fast, GPU-accelerated terminal emulator for macOS and Linux, written in
Rust: pane splits with Terminator's shortcuts, minimal chrome, the kitty
graphics protocol, iTerm2 inline images and sixel, kitty's text sizing
protocol, progress bars on tabs, rebindable keys, sane macOS text
navigation and one TOML file for its configuration.

> [!NOTE]
> meltty is a personal, experimental project. It is built first of all
> for its author's own use and taste, and published as a curiosity rather
> than as a product: there are no binary releases and no promises, and it
> changes as its author's needs do. Building it from source takes three
> commands (see [Install](#install)).

![meltty with three panes: a heading drawn with the text sizing protocol and an inline image, colours and text styles, and a build reporting progress to the tab bar](docs/images/screenshot.png)

<sub>Two tabs, one with three panes. Left: a heading three rows tall (OSC
66) and an image shown with iTerm2's `imgcat` protocol. Top right:
colours, underline styles, a hyperlink and powerline glyphs. Bottom right:
a build whose progress (OSC 9;4) fills the active tab; the other tab
reports an error. Made with `meltty --snapshot` by
[`docs/images/screenshot.sh`](docs/images/screenshot.sh).</sub>

## Features

- **Fast**: wgpu (Metal on macOS, Vulkan or OpenGL on Linux), instanced
  quads, its own VT parser with a fast path for plain text, and no drawing
  at all while nothing changes.
- **Splits and tabs**: split right or down, focus by direction, resize
  with keys or by dragging a divider, zoom a pane, equalize, swap panes
  (with a neighbour, or with any pane of any window picked from a list),
  rotate the layout as Terminator does, move a pane into a tab or a
  window of its own (a whole tab too) or beside any pane of any window
  (with keys, a list to pick from, or by dragging it by the handle in its
  corner, by a Terminator-style title bar or with cmd+alt+shift /
  ctrl+alt+shift held), broadcast input
  to every pane of a tab, several windows. New panes start in the
  focused pane's directory.
- **Minimal chrome**: no toolbars or scrollbars, a tab bar only once there
  are two tabs, thin dividers, dimmed inactive panes; a title bar unified
  with the tab bar in one row (the window buttons, the tabs, "+"; the
  default on macOS), a transparent one or none at all.
- **Themes**: 96 built in, from Ayu, Catppuccin, Dracula, Everforest,
  GitHub, Gruvbox, Kanagawa, Modus, Nord, Rosé Pine, Solarized, Tokyo
  Night and more (`docs/THEMES.md`); a light and a dark one that follow
  the system's appearance, live; theme files of your own, and iTerm2
  `.itermcolors`, kitty, Ghostty and Alacritty themes as they are
  (Dracula PRO, which may not be shared, from your copy's kitty files). The
  command palette's Select Theme… shows each theme in the windows as you
  move through the list.
- **Images**: the kitty graphics protocol (including Unicode placeholders
  and animation), iTerm2 inline images (`imgcat`) and sixel, in one image
  store with a memory limit; and an image viewer of its own
  ([below](#viewing-images)).
- **Text sizing**: kitty's OSC 66 (scaled, wide, fractional and aligned
  text), as presenterm uses for large headings.
- **Progress bars** from OSC 9;4 on the tab, on the pane when the tab bar
  is hidden, and on the app icon (the Dock on macOS, launchers such as
  KDE's task manager and Dash to Dock on Linux).
- **iTerm2's everyday features**: regex search with highlights, vi-style
  copy mode, smart double-click selection, block selection, Option-click to
  move the cursor, a context menu about what was right-clicked, copy on
  select/find, copy with colours, use the selection for find, paste
  history (forget one text or clear them all; never what a password
  manager copied), paste confirmation with a
  preview (before any line break, only without bracketed paste, or never),
  jumping to any pane of any window by typing,
  cmd+click on URLs and file names, OSC 8 hyperlinks, shell integration
  (prompt marks, jump to prompt, select the last output, notify when a long
  command ends), marks, triggers, notifications, watching a pane for
  activity or silence, tab and pane colours,
  tab and pane names,
  each tab's shortcut on it, OSC 52 clipboard with a read policy, Option
  as Meta, minimum contrast, secure keyboard entry, timestamps (when each
  line was written), a global hotkey, fullscreen, transparency and blur,
  file drops, confirm before closing a running program, undo close,
  session restoration (windows, tabs, splits and directories), named
  layouts (windows, tabs and splits with each pane's directory and
  program, opened with `meltty --layout NAME` or the palette's Open
  Layout…, saved from a window with Save Layout As…), a password
  manager on the Keychain or the Secret Service.
- **Quick select**: a key puts a short hint on every link, file, git
  hash, address and long number on the screen (kitty's hints, WezTerm's
  Quick Select); typing one copies it, with Shift opens or pastes it.
- **Scrollback in a pager**: a key opens the pane's scrollback, colours
  and all, in `less` (or your editor) in a new tab, at the end.
- **Menus**: every action is in the menu bar on macOS, with its keys,
  so even unbound ones can be found (Help's search finds any item); on
  Linux the title row's menu button opens the same menus (with the
  window manager's title bar, the context menu's Menus ▸). A right
  click on a tab or a pane's title bar opens a menu about it (rename,
  move, close; a pane's colour).
- **Keys**: every shortcut can be rebound or removed, the menu bar's
  too. Keyboard layouts that type letters with Option (Polish Pro)
  keep working, and shortcuts work on non-Latin layouts.
- **Modern terminal protocols**: 24-bit colour, styled and coloured
  underlines, the kitty keyboard protocol, SGR mouse, bracketed paste,
  synchronized output, in-band resize, colour scheme reports, desktop
  notifications (OSC 9, 777, 99).

The full checklist, with what is deliberately left out, is in
[docs/FEATURES.md](docs/FEATURES.md).

## Viewing images

meltty comes with an image viewer, so there is nothing else to install.
In a meltty window:

```sh
icat photo.png                     # as wide as the window at most, centred
icat --align left *.jpg            # several, one below the other
icat --place 40x10@0x0 a.gif       # in a box of 40x10 cells; GIFs play
curl -s https://example.com/a.png | icat
imgcat -W 50% photo.jpg            # iTerm2 imgcat's options
```

`icat` and `imgcat` are links to the `meltty` binary in a directory of
meltty's own (`meltty.app/Contents/Resources/bin`, `PREFIX/lib/meltty/bin`,
or `target/*/meltty-bin` in a checkout), which meltty appends to the
`PATH` of the programs it runs: an `icat` or `imgcat` of your own earlier
in `PATH` (kitty's, iTerm2's, The Sleuth Kit's) still wins, and nothing
lands in your `bin`. A startup file that sets `PATH` outright (Debian's
`/etc/profile` in login shells) would drop it, so the shell integration
appends it again after them (zsh, bash, fish and sh). Elsewhere, `meltty
icat` and `meltty imgcat` do the same. `icat` takes the options of
kitty's `kitten icat` (directories too; `--engine` is accepted and
changes nothing, and animations loop as the file says unless `--loop`
says otherwise, where kitten icat loops them forever) and `imgcat` those
of iTerm2's `imgcat` (`icat --help`). PNG, JPEG, GIF, WebP,
BMP and TIFF of up to 67 megapixels (8192 × 8192); images are never
scaled up unless asked (`--scale-up`), and shown with at most 33
megapixels (8192 × 4096), which a terminal's image memory holds. It
asks the terminal what it supports and shows images with the kitty
graphics protocol, by file or shared memory when the terminal is on the
same machine and in the escape codes otherwise, so it works in kitty,
Ghostty, WezTerm and Konsole too. In tmux it uses Unicode placeholders,
which needs `set -g allow-passthrough on` in `~/.tmux.conf`. A terminal
without the kitty protocol that says it is iTerm2 gets iTerm2 inline
images, and one with only sixel (xterm, foot, Windows Terminal) gets
sixel in 256 colours.

## Install

meltty is built from source. [mise](https://mise.jdx.dev) installs the
pinned Rust toolchain and runs the build tasks:

```sh
git clone https://github.com/melonswork/meltty && cd meltty
mise trust && mise install
mise run install
```

The sections below say what `mise run install` does on each system and
what it needs first.

### Homebrew (macOS)

[melonswork's tap](https://github.com/melonswork/homebrew-tap) builds
meltty from the source of its latest release, without mise or a
checkout:

```sh
brew tap melonswork/tap
brew trust --tap melonswork/tap       # Homebrew loads only taps you trust
brew install melonswork/tap/meltty
```

This builds `meltty.app` in Homebrew's prefix and puts `meltty` on the
`PATH`; `ln -sfn "$(brew --prefix)/opt/meltty/meltty.app"
/Applications/meltty.app` puts it in `/Applications` too. The first
install brings Homebrew's Rust, with LLVM about 2 GB, to build with, and
Homebrew keeps it for `brew upgrade`, which builds newer releases;
`brew install --HEAD melonswork/tap/meltty` builds `main`.

### macOS

macOS 12 or later, with the Xcode command line tools
(`xcode-select --install`).

```sh
mise run install                      # APPDIR=/Applications, BINDIR=~/.local/bin
```

This builds `target/release/meltty.app` (`mise run bundle` alone stops
there), installs it as `APPDIR/meltty.app` and registers it with Launch
Services, so Spotlight, Launchpad and the Dock show the new version.
An installed copy is replaced only once the new one is complete next to
it: a failed install leaves it as it was. A meltty running from there
keeps running; its windows have the old version until meltty is quit
and started again. `APPDIR=~/Applications` installs without writing to
`/Applications`. Run it as yourself, not with `sudo` (cargo would build
as root in the checkout, so the task refuses): where only an
administrator can write to `APPDIR`, run `mise run bundle`, then
`sudo packaging/macos/install-app target/release/meltty.app`.

`BINDIR/meltty` becomes a link to the app's binary, so `meltty` (and
`meltty --config …`) runs from a shell; a file of your own there, or a
link to something else, is left alone. `icat` and `imgcat` stay inside
the app: meltty puts them on the `PATH` of its shells.

The app bundle is what the notification centre needs: started outside it
(`mise run run`), meltty shows notifications through `osascript` instead.

### Linux

Besides Rust the build only needs a C toolchain (`gcc` or `clang`), which
Rust links with: the system libraries are loaded when meltty starts, so
no `-dev` packages are needed.

```sh
mise run install                      # PREFIX=~/.local by default
```

This installs `bin/meltty`, the `icat` and `imgcat` links to it in
`lib/meltty/bin`, the desktop entry, the icons and the documentation
(`share/doc/meltty`, which Help opens) under `PREFIX`
(`DESTDIR` is honoured for packaging). At run time meltty needs
libxkbcommon, X11 (libX11, libXcursor, libXrandr, libXi,
libxkbcommon-x11) or Wayland (libwayland-client, libwayland-egl), a
Vulkan driver or EGL/OpenGL (Mesa; on Wayland meltty uses OpenGL through
XWayland), a D-Bus notification service and fontconfig's fonts; desktop
installs have all of them. The package names
per distribution are in
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#building-and-installing).

It has been run on Debian 13 (aarch64) under X11 (Xvfb) and Wayland
(weston), with bash, zsh and fish, Mesa's software Vulkan driver and
dunst for notifications, in the container described below; what was
checked is listed in [docs/FEATURES.md](docs/FEATURES.md#linux).

### From a checkout

```sh
mise run run              # debug build (extra arguments go to meltty)
mise run run:release      # optimized build
mise run links            # the icat and imgcat links (target/*/meltty-bin);
                          # build and run tasks make them too
mise run pre-commit       # what every commit must pass (the git hook runs it):
                          # fmt, clippy for macOS and Linux, unit tests
mise run check            # what a merge into main must pass: all of it with
                          # every test (the pre-merge-commit hook runs it)
mise run test:unit        # the fast unit tests only
mise run bench            # parser and renderer benchmarks
```

```
meltty [-e COMMAND [ARGS...]] [-d DIR] [--config PATH] [--no-restore]
meltty --layout NAME [-d DIR] [--config PATH]
meltty --print-default-config
meltty --check-config [--config PATH]
meltty --snapshot OUT.png [--size COLSxROWS] (--input FILE | -e COMMAND ...)
meltty --settings-snapshot OUT.png [--size WxH] [--settings-page NAME] [--steps STEPS]
```

Started without `-e`, `-d`, `--layout` or `--no-restore`, meltty opens
the windows, tabs and splits that were open when it quit, with fresh
shells in the same directories (`window.restore_session`; nothing else is
saved). `--layout NAME` opens the windows of a named layout
(`[layouts.NAME]`, see [CONFIG.md](docs/CONFIG.md#layouts)) instead.
`--snapshot` renders headlessly into a PNG (see `meltty --help`).
`--settings-snapshot` does the same for the settings window, after
playing `--steps` (clicks, keys, typing and `appearance=light|dark`
switches of the system appearance, as in `MELTTY_DEBUG_ACTIONS`)
against it; changes they make are written to the `--config` file.

### Testing on Linux from any machine

`mise run test:linux` runs the workspace tests on Linux in a container:
a Debian image with the pinned toolchain, Mesa's software Vulkan driver
(lavapipe), Xvfb, a headless weston, D-Bus with a notification daemon,
common fonts and bash, zsh and fish
([`packaging/linux/Dockerfile.test`](packaging/linux/Dockerfile.test)).
A command after `--` runs there instead, in the checkout (mounted at the
same path as on the host):

```sh
mise run test:linux                                       # cargo test --workspace
mise run test:linux -- cargo clippy --workspace --all-targets -- -D warnings
mise run test:linux -- bash                               # a shell
```

mise keeps the first `--` for itself: without it, a command's own `--`
(the one before clippy's `-D warnings`) would be dropped.

It uses whichever Docker engine the `docker` command talks to (Docker
Desktop, colima, Docker on Linux), so `DOCKER_HOST` and `DOCKER_CONTEXT`
pick another one. With [colima](https://github.com/abiosoft/colima) on a
Mac, a separate profile keeps it apart from other containers (it mounts
your home directory; add `--mount PATH:w` for a checkout elsewhere):

```sh
colima start meltty-linux --cpu 6 --memory 10 --vm-type vz --mount-type virtiofs
DOCKER_CONTEXT=colima-meltty-linux mise run test:linux
colima stop meltty-linux
```

`colima start` also makes its profile the current Docker context;
`docker context use NAME` with the name `docker context show` gave
before switches back.

Each checkout keeps its builds in a Docker volume of its own
(`meltty-linux-target-` with the checkout's directory name and a checksum
of its path), so later runs only rebuild what changed and worktrees never
run each other's test binaries; cargo's downloads are shared. `docker
volume ls --filter name=meltty-linux-target` lists the volumes, `docker
volume rm` drops one. The container runs as a user with uid 1000 and only
writes to the checkout what you tell it to.

## Configuration

meltty reads `~/.config/meltty/meltty.toml` (`$XDG_CONFIG_HOME/meltty/`
when set), on macOS too. A missing file means the defaults, every option
is optional, and saving the file applies it to running windows. Mistakes
never stop meltty: a bad value falls back to its default and the problem
is shown at the bottom of the window.

`cmd+,` (macOS, also the meltty menu's Settings…) or `ctrl+,`
(Linux) opens the settings window, Zed-style: pages of every option
with search, a reset button per option and a keybinding editor. The
file stays the only storage: each change is written to it at once,
changing only that key and keeping your comments, so the file can be
synced between machines. `cmd+alt+,` (macOS) or `ctrl+shift+,` (Linux)
opens the file itself in an editor, creating it with every option and
its default commented out; `meltty --print-default-config` prints the
same.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/settings-light.png">
  <img src="docs/images/settings-dark.png" alt="The settings window on its Appearance page: a search field and the list of pages on the left; on the right the theme mode, the light and dark themes and the font options, where the two themes and the font size are changed, each marked with a dot and a reset button">
</picture>

<sub>The Appearance page, with the themes and the font size changed; the
window follows the system's light or dark appearance and the theme's
colours. Made with `meltty --settings-snapshot` by
[`docs/images/settings.sh`](docs/images/settings.sh).</sub>

```toml
theme = "Tokyo Night"            # top-level keys before the first [section]

[font]
family = "JetBrains Mono"
size = 14.0

[window]
decorations = "unified"          # "full", "unified", "transparent" (macOS) or "none"
opacity = 0.95
blur = true

[macos]
option_as_alt = "left"           # left Option is Alt, right Option types characters

[keybindings]
"cmd+k" = "none"                                # give cmd+k to the program
"shift+enter" = { send_text = "\u001b\r" }      # type text

[keybindings.macos]
"cmd+e" = "split_right"

[keybindings.linux]
"super+e" = "split_right"

[[triggers]]                     # arrays of tables go last
regex = '\b(error|FAILED)\b'
color = "#ec6a72"
```

Profiles are config files of their own: `meltty --config
~/.config/meltty/work.toml` runs a meltty with that file (its own
windows, session and settings window, beside one with the usual file);
on macOS `open -na meltty --args --config ~/.config/meltty/work.toml`
does that from Finder or the Dock. See
[Profiles](docs/CONFIG.md#profiles) for what the two share.

Every option, action and default binding is in
[docs/CONFIG.md](docs/CONFIG.md).

## Default keybindings

Terminator's shortcuts work on both platforms. On top of them macOS gets
iTerm2's and the system's conventions, Linux the rest of Terminator's set
and keys for what macOS puts on Command. Every binding can be changed or
removed in `[keybindings]`.

| | macOS | Linux |
| --- | --- | --- |
| Split right / down | `cmd+d` / `cmd+shift+d` | `ctrl+shift+e` / `ctrl+shift+o` |
| Close pane | `cmd+w` | `ctrl+shift+w` |
| Bring back the pane or tab closed last | `cmd+z` | `ctrl+alt+shift+z` |
| Focus pane left/right/up/down | `cmd+alt+arrows` | `alt+arrows` |
| Next / previous pane | `cmd+]` / `cmd+[` | `ctrl+shift+n` / `ctrl+shift+p`, `ctrl+tab` / `ctrl+shift+tab` |
| Resize pane | `cmd+ctrl+arrows` | `ctrl+shift+arrows` |
| Zoom pane | `cmd+shift+enter` | `ctrl+shift+x`, `ctrl+shift+z` |
| Swap pane left/right/up/down | `cmd+alt+shift+arrows` | |
| Broadcast input to the tab | `cmd+alt+i` | `super+t` |
| New tab / window | `cmd+t` / `cmd+n` | `ctrl+shift+t` / `ctrl+shift+i` |
| Next / previous tab | `cmd+shift+]` / `cmd+shift+[`, `ctrl+tab` / `ctrl+shift+tab` | `ctrl+pagedown` / `ctrl+pageup` |
| Go to tab 1–9 | `cmd+1` … `cmd+9` | `alt+1` … `alt+9` |
| Move tab right / left | `cmd+shift+right` / `cmd+shift+left`, `ctrl+shift+pagedown` / `ctrl+shift+pageup` | `ctrl+shift+pagedown` / `ctrl+shift+pageup` |
| Name the tab | `cmd+shift+i` | `ctrl+alt+a` |
| Name the pane | `cmd+i` | `ctrl+alt+shift+x` |
| Close window | `ctrl+shift+q` | `ctrl+shift+q` |
| Copy / paste | `cmd+c` / `cmd+v` | `ctrl+shift+c` / `ctrl+shift+v` |
| Select all | `cmd+a` | `ctrl+shift+a` |
| Paste the primary selection | | `shift+insert` |
| Find, next, previous | `cmd+f`, `cmd+g`, `cmd+shift+g` | `ctrl+shift+f`, then Enter / Shift+Enter |
| Find in all panes (this tab or every tab) | `cmd+shift+f` | `super+shift+f`, `ctrl+alt+shift+g` |
| Copy mode (vi keys) | `cmd+shift+c` | `ctrl+shift+space` |
| Quick select: hints to copy, open or paste what is on screen | `cmd+shift+j` | `ctrl+shift+j` |
| Paste history | `cmd+shift+h` | `ctrl+shift+h` |
| Password manager | `cmd+alt+f` | `ctrl+alt+shift+f` |
| Command palette (every command, found by typing) | `cmd+p` | `super+p`, `ctrl+alt+shift+p` |
| Jump to any pane of any window (the one before first) | `cmd+e` | `super+e`, `ctrl+alt+shift+e` |
| Show when each line was written | `cmd+shift+e` | `ctrl+shift+d` |
| Previous / next prompt | `cmd+shift+up` / `cmd+shift+down` | `alt+shift+up` / `alt+shift+down` |
| Select and copy the last output | `cmd+shift+a` | `alt+shift+a` |
| Set a mark | `cmd+shift+m` | `alt+shift+m` |
| Clear scrollback | `cmd+k` | `ctrl+shift+k` |
| Open the scrollback in a pager (less) | `cmd+shift+o` | `ctrl+alt+shift+o` |
| Scroll a page / to top / to bottom | `shift+pageup` / `cmd+home` / `cmd+end` | `shift+pageup` / `ctrl+shift+home` / `ctrl+shift+end` |
| Font size bigger / smaller / reset | `cmd+=` / `cmd+-` / `cmd+0` | `ctrl+=` / `ctrl+-` / `ctrl+0` |
| Reset terminal / reset and clear | `ctrl+shift+r` / `ctrl+shift+g` | `ctrl+shift+r` / `ctrl+shift+g` |
| Fullscreen | `cmd+ctrl+f`, `f11` | `f11` |
| Open the settings window | `cmd+,` | `ctrl+,` |
| Open the config file | `cmd+alt+,` | `ctrl+shift+,` |
| Minimize, hide, hide others, quit | `cmd+m`, `cmd+h`, `cmd+alt+h`, `cmd+q` | (closing the last window quits) |

On macOS the Terminator keys (`ctrl+shift+e`, `ctrl+shift+o`, …) work as
well, and the system's text editing keys send what shells and other
readline-style line editors understand:

| macOS keys | Sends | Does |
| --- | --- | --- |
| `cmd+left` / `cmd+right` | `^A` / `^E`, Home / End in full-screen programs (vim, less, tmux) | start / end of the line |
| `alt+left` / `alt+right` | `Esc b` / `Esc f` | word back / forward |
| `alt+backspace` | `Esc Backspace` | delete the word before the cursor |
| `alt+delete` | `Esc d` | delete the word after the cursor |
| `cmd+backspace` | `^U` | delete to the start of the line |

These work with the default `macos.option_as_alt = "none"`, where Option
still types characters such as `ą` or `ć`.

## Shell integration

For zsh, bash (4.4 or later) and fish meltty loads its shell integration
by itself, without changes to your startup files (turn it off with
`terminal.shell_integration = false`); for sh it only keeps `icat` on
`PATH`. The shell then marks its prompts,
commands and their exit status (OSC 133) and reports its working
directory (OSC 7), which gives you:

- a short bar next to each prompt, red when the command failed;
- jumping between prompts, and selecting and copying the last command's
  output;
- new tabs and panes in the current directory;
- a notification when a long command finishes in the background
  (`terminal.notify_command_after_ms`);
- progress bars that go away at the next prompt.

Over ssh, or in a shell started with `-e`, source the script for that
shell from [`shell-integration/`](shell-integration/).

## Graphics

All three common image protocols work, so most image tools work without
configuration:

```sh
imgcat photo.jpg           # iTerm2's imgcat (or wezterm imgcat)
kitten icat photo.jpg      # kitty's protocol: also yazi, timg, chafa, presenterm
img2sixel photo.png        # sixel: also lsix, chafa -f sixels, gnuplot
```

iTerm2 images may be PNG, JPEG, GIF, BMP, WebP or TIFF (animated GIF, PNG
and WebP play). kitty images can be sent directly, as files, as
temporary files or through shared memory, with placements above or below
the text, Unicode placeholders and animation. Images scroll and reflow
with the text. Each pane keeps at most `terminal.image_memory_limit_mb`
(320 MB) of images, evicting those off screen first; `0` turns images
off.

## Text sizing

meltty implements kitty's [text sizing
protocol](https://sw.kovidgoyal.net/kitty/text-sizing-protocol/)
(OSC 66): text scaled up to seven rows tall, a fixed width, fractional
scales and their alignment. presenterm uses it for large slide titles
(`font_size` in its themes). Try it:

```sh
printf '\e]66;s=2;Hello, meltty\a\n\n'
```

## Progress bars

Programs report progress with ConEmu's OSC 9;4, which Windows Terminal,
iTerm2 and ghostty also show: `0` removes it, `1` is normal with a
percentage, `2` an error, `3` indeterminate, `4` paused.

```sh
for p in 10 40 70 100; do printf '\e]9;4;1;%d\a' "$p"; sleep 1; done
printf '\e]9;4;0\a'
```

The bar runs under the tab's title, or along the top of the pane while
the tab bar is hidden, and on the app icon: over the Dock icon on macOS,
in launchers that show progress on Linux. A tab with
several busy panes shows the most urgent state.

## Performance

A comparison with [Ghostty](https://ghostty.org) 1.4.0, measured on the
author's laptop: a MacBook Pro with an Apple M1 Max (8 performance and 2
efficiency cores) and 32 GB of memory, on macOS 26.6.2. Nothing else was
actively using the CPU or memory during the runs, but it is an ordinary
working machine with the usual background processes, so read the numbers
as indicative rather than as a rigorous measurement.

| Throughput | meltty | Ghostty |
|---|--:|--:|
| `cat` of a 65 MB text file, MB/s (higher is better) | 207 | 188 |

| vtebench, ms per sample (lower is better) | meltty | Ghostty |
|---|--:|--:|
| `cursor_motion` | 6 | 7 |
| `dense_cells` | 5 | 6 |
| `light_cells` | 3 | 4 |
| `scrolling` | 27 | 38 |
| `scrolling_fullscreen` | 4 | 4 |
| `scrolling_bottom_region` | 32.5 | 19 |
| `scrolling_bottom_small_region` | 31 | 19 |
| `scrolling_top_region` | 33 | 19 |
| `scrolling_top_small_region` | 32 | 19 |
| `unicode` | 4 | 3 |

| Startup and memory | meltty | Ghostty |
|---|--:|--:|
| Launch until the first command runs, ms | 168 | 183 |
| Resident memory when idle, MiB | 106 | 111 |

meltty is ahead on plain output, cursor movement and `scrolling`, level
on `scrolling_fullscreen`, and clearly behind when scrolling inside a
scroll region (the `scrolling_*_region` rows), where it takes about 1.7
times as long as Ghostty. Ghostty is also faster on `unicode`.

How the numbers were taken:

- Both terminals used Menlo 13 pt in a 100×30 window with no shell
  integration and otherwise default settings: Ghostty started with
  `--config-default-files=false` and a config file holding only those
  settings and a few for scripted runs (no close confirmation, saved
  state or update checks), and meltty ran with a scratch home directory.
- vtebench 0.3.1 ran its standard benchmarks for 10 seconds each. Each
  terminal had three runs, in alternating order, and the table shows the
  median of the three runs' medians.
- `cat` was timed with hyperfine 2.0.0 (`hyperfine -N --warmup 2 --runs
  10 'cat FILE'`, three times for each terminal) on 65 MB of Markdown
  whose lines average 35 bytes.
- Startup is the median of 10 launches, from starting the binary until
  the command it runs writes a timestamp. Memory is the resident set size
  6 seconds after launch, running `sleep`.

None of this says much about which terminal is better. meltty
deliberately does not set out to do what Ghostty does: it follows one
person's preferences, which sometimes go beyond what Ghostty offers and
often leave out what it has. A terminal is also much more than its
throughput, and these numbers take nothing away from Ghostty, a mature
and carefully engineered project. They are an interesting observation,
though, of what a large language model and Rust can get to in five
days: meltty was built between 14 and 18 December 2026 by directing an
LLM coding agent.

## Limitations

- No accessibility tree: VoiceOver and screen readers cannot read the
  terminal.
- On Wayland: dropped files are not accepted (winit 0.30 has no drag and
  drop there), there is no global hotkey (meltty does not use the
  desktop's GlobalShortcuts portal yet), and a notification click asks
  for attention instead of raising the window (meltty does not take the
  notification server's activation token yet). The clipboard needs the compositor's data-control
  protocol (wlroots compositors, KDE) or XWayland.
- Window blur is macOS only. On Linux only launchers that show progress
  (KDE Plasma, Ubuntu Dock, Dash to Dock, Plank) show it on the icon.
- No profiles within one config file (one file per profile, each its
  own meltty process), tmux control mode integration, badges or status
  bar.
  Session restoration brings back the layout and directories with new
  shells, not the programs or their output.
- Text sizing does not draw parts of a character (the protocol's `x`,
  `y`, `c` and `r` keys).
- Keys inside copy mode, quick select, the search bar, find in all
  panes, the paste history list and the password manager (its list,
  form and delete question) are fixed.
- macOS and Linux only.

## Documentation

- [docs/FEATURES.md](docs/FEATURES.md): the feature checklist.
- [docs/CONFIG.md](docs/CONFIG.md): every option, action and keybinding.
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): crates, threading,
  rendering, packaging.
- [docs/adr/](docs/adr/): design decisions (no UI framework, own terminal
  core, graphics protocols, fonts, keybindings, the settings window, the
  image viewer, menus).
- [AGENTS.md](AGENTS.md): rules for working on the code.
- [CHANGELOG.md](CHANGELOG.md): what changed in each version.

## Contributing

Bug reports and ideas are welcome as issues; pull requests only after an
issue that agrees on the change. [CONTRIBUTING.md](CONTRIBUTING.md) has
the details, and [SECURITY.md](SECURITY.md) says how to report a
vulnerability privately.

## License

Licensed under either of the [Apache License, Version 2.0](LICENSE-APACHE)
or the [MIT license](LICENSE-MIT), at your option.

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in meltty by you, as defined in the Apache-2.0
license, shall be dual licensed as above, without any additional terms
or conditions.

The colours of the built-in themes come from the projects listed in
[docs/THEMES.md](docs/THEMES.md), each under its own licence.
