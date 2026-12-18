# meltty architecture

meltty is a GPU-accelerated terminal emulator for macOS and Linux. It draws
everything itself with `wgpu` into a `winit` window: there is no UI toolkit.
This document is the contract between crates. Change it in the same commit as
any change to a crate boundary.

## Goals, in priority order

1. **Correct and robust** terminal emulation (xterm-compatible, modern
   extensions), never crashing on hostile input.
2. **Fast**: low input latency, high throughput (`cat` of a 100 MB file must
   not be the bottleneck), idle CPU ≈ 0, frames only when something changed.
3. **The feature set nobody else has in one place**: Terminator-style splits
   and shortcuts, minimal chrome, kitty graphics + iTerm2 images + sixel,
   kitty text sizing, tab progress bars, rebindable keys, sane macOS text
   navigation, TOML config with live reload.
4. **Opinionated**: where iTerm2 has a preference with five values, meltty
   picks one good behaviour and maybe offers a toggle.

## Crate map

```
crates/
  meltty-vt       VT/ANSI parser state machine (bytes → actions). No deps.
  meltty-term     Terminal state: grid, scrollback, modes, SGR, OSC, graphics
                  state, text sizing, selection, search. Depends on vt, input.
  meltty-input    Key/mouse event model + encoding to bytes (legacy xterm,
                  kitty keyboard protocol, SGR mouse). Key combo parsing.
  meltty-font     Font discovery, fallback, shaping, rasterization, metrics,
                  built-in box-drawing/powerline glyphs. fontdb + swash.
  meltty-render   wgpu renderer: glyph atlas, image textures, instanced quad
                  pipelines, offscreen render + readback. Knows nothing about
                  terminals or fonts: it draws a `Scene`.
  meltty-config   TOML schema, defaults (per platform), loading, validation,
                  keybinding table, actions, live-reload watcher.
  meltty-pty      PTY spawn/resize/IO threads, child exit, foreground process
                  cwd/name lookup.
  meltty-mux      Window/tab/pane model: split layout tree, geometry,
                  directional focus, resize, zoom. Pure data, no IO.
  meltty-icat     The image viewer `icat` / `imgcat` / `meltty icat`:
                  kitty graphics protocol client (chunks, files, shared
                  memory, animation, tmux, Unicode placeholders), terminal
                  queries over /dev/tty, image decoding and sizing.
  meltty          The binary: winit event loop, wires everything, painter
                  (terminal snapshot + font → Scene), clipboard, IME,
                  notifications, platform glue.
```

Allowed dependency direction (arrow = "may depend on"):

```
meltty ──► mux, config, pty, render, font, term, input, vt, icat
config ──► input
term   ──► vt, input
vt, input, font, render, pty, mux, icat ──► (no meltty crates)
```

`term` must never depend on `winit`, `wgpu`, a font library or the PTY.
`render` must never depend on `term` or `font`: the binary translates.
`icat` has no GUI dependencies (no `winit`, `wgpu`, AppKit) and no
other meltty crate, so it builds on its own (a static binary to copy
to other machines); its tests check its output with `term` (a
dev-dependency).

## Threading model

```
main thread ── winit event loop (App)
  │   windows → tabs → mux layout tree → panes
  │   input handling, keybinding dispatch, painting, GPU submit
  │
  ├── per pane: PTY gatherer thread (meltty-pty-gather)
  │     wait (a kqueue made once on macOS, poll on Linux) → read the pty
  │     until EAGAIN (after a burst, and while the reader keeps up, for
  │     10 µs more: a streaming child refills the queue that fast) →
  │     append to the pending batch (≤ 1 MiB; full, it waits, which
  │     throttles the child); a waiting reader is woken for 64 KiB or
  │     when the gatherer is about to wait
  ├── per pane: PTY reader thread
  │     take the whole pending batch (two buffers swapped, nothing
  │     allocated) → lock Terminal → term.advance_until_image
  │     → unlock; an image is decoded unlocked (locking only for
  │     make_image_room), then placed (lock → finish_image) before the rest
  │     is parsed
  │     drain term events → replies go to the writer channel,
  │     UI events go to the main thread via EventLoopProxy
  │     wake-ups are coalesced with an AtomicBool "dirty" flag; during
  │     synchronized output (mode 2026) wake-ups are held until the update
  │     ends or a 150 ms timeout passes
  ├── per pane: PTY writer thread (channel of byte buffers → write_all,
  │     each buffer wiped once written or dropped unwritten: input can be
  │     a password)
  ├── per pane: child waiter (reports exit → PaneExited)
  ├── password store thread, once the password manager opens: runs the
  │     store's calls (which can wait for an unlock or access prompt) and
  │     sends the replies to the main thread via EventLoopProxy
  └── meltty-scrollback, for each open_scrollback: reads a pane's lines
        newest first, 2000 rows per lock of its Terminal, writes them to
        a private temporary file and sends UserEvent::Scrollback (the
        file, or why not) to the main thread via EventLoopProxy
```

- Reading and parsing run on two threads because a tty hands out its
  output about 1 KiB per read (macOS): the system calls for one piece
  overlap the parsing of the last, and output that arrives while a batch is
  parsed is read meanwhile, so the child is not stalled on the tty's small
  queue, and parsed in one go after.
- `Terminal` lives in `Arc<FairMutex<Terminal>>`. The reader parses in bounded
  chunks (≤ 64 KiB per lock hold) so the renderer is never starved. Image
  files (iTerm2 files, kitty transmissions) take tens of milliseconds to
  decode, so the parser stops after one (`advance_until_image`); the reader
  decodes it without the lock, taking it only to make room for the pixels in
  the image memory quota (`make_image_room`), and shows it (`finish_image`)
  before parsing on. Sixel images are decoded as their data arrives, under
  the lock.
- The renderer holds the lock only to copy the visible region into a reusable
  snapshot buffer, then builds instances without the lock.
- Frames are drawn on `RedrawRequested` only, at most once per vsync. Idle
  windows draw nothing. Cursor blink uses a timer, not continuous redraw.

## Terminal core (meltty-vt, meltty-term)

- `meltty-vt` is a DEC ANSI parser (https://vt100.net/emu/dec_ansi_parser)
  with: colon sub-parameters (`38:2::r:g:b`, `4:3`), OSC (BEL or ST
  terminated, large payloads up to a configurable cap for OSC 1337 images),
  DCS hook/put/unhook (sixel, XTGETTCAP, DECRQSS), **APC dispatch** (kitty
  graphics `ESC _ G … ESC \`), and a fast path that hands runs of printable
  ASCII/UTF-8 to the performer as `&str` without per-byte dispatch. The
  performer can stop the parse after an escape sequence or string
  (`Perform::paused`); `advance_until_paused` returns how many bytes it
  parsed.
- `meltty-term::Terminal` owns the parser and implements its `Perform` trait.
  Public surface (shape, not exact signatures):
  `advance(&[u8])` (or `advance_until_image` + `finish_image`),
  `resize(cols, rows, cell_px)`, `drain_events()`,
  viewport/scrollback access, `modes()`, `cursor()`, selection API, regex
  search (the next match, or every match from the newest line up in
  bounded steps: `scan_matches`), hyperlink lookup, prompt marks,
  graphics state, dynamic colors.
- Grid: rows of cells, scrollback as a ring buffer with a configurable line
  limit (a reflow to a narrower width keeps every line, in more rows, until
  the width grows again). Every line has a stable **absolute line index**
  (monotonic counter of lines ever scrolled off + row) so images, marks,
  selections and search hits can be anchored to text and survive scrolling.
  Every row also records when text was last written into it (`Row::time`,
  Unix seconds read once per `advance`, one store per row written, the
  newest of a line's rows after a reflow) for the timestamps view.
- Cells are 16 bytes and `Copy` (character, colours, flags, underline
  style), so clearing, scrolling and copying rows are plain memory moves.
  Rare data lives in a copy-on-write extra (`Arc<CellExtra>`, so one pen
  can be stamped onto many cells without allocating) that the row keeps
  in a side table by column, flagged on the cell: grapheme cluster tail
  (combining marks, ZWJ sequences, VS16), underline colour, hyperlink id,
  kitty unicode-placeholder data and text-sizing multicell data. Rows
  hand out a cell with its extra as a `CellRef`.
- Reflow on resize (wrapped lines rejoin and rewrap), like kitty and iTerm2.
- Terminal → app communication is an event queue (`TermEvent`): replies to
  write back (DA, DSR, XTVERSION, kitty graphics responses …), title, bell,
  clipboard store/load (OSC 52), notification, progress (OSC 9;4), cwd
  (OSC 7), colours changed (`ColorsChanged`), tab colour (OSC 6,
  `TabColorChanged`), command finished (OSC 133 D), user vars (OSC 1337
  SetUserVar). Prompt marks are not events: they are row flags
  (`RowFlags::PROMPT`, `INPUT`, `OUTPUT`, …) plus per-command info.

## Rendering (meltty-render + painter in meltty)

- `wgpu` (Metal on macOS, Vulkan or GL on Linux). Non-sRGB surface, blending
  in gamma space like native text rendering. Present mode Fifo by default.
- Pipelines, all instanced quads: solid rects (backgrounds, selection,
  cursor, underlines, borders, progress bars, tab bar), glyphs (mask atlas
  tinted by colour + colour atlas for emoji), images (one texture per image).
- Draw order per pane, each pane scissored to its rect: images below the
  background (z < i32::MIN/2, kitty's range) → background → images with
  z < 0 → text → images with z ≥ 0 → cursor/selection overlays. Then an
  unclipped window-level UI layer (split borders, tab bar, progress, search).
- Glyph atlas keyed by an opaque `u64` chosen by the painter; the atlas packs,
  grows and evicts. Images keyed by an opaque `u64`.
- Headless: the renderer can draw a `Scene` into an offscreen texture and read
  it back as RGBA. `meltty --snapshot out.png` feeds bytes into a terminal
  and writes a PNG, used by tests and agents to check rendering.

## Fonts (meltty-font)

- Discovery with `fontdb` (the system font directories; on Linux the ones
  fontconfig's configuration lists, whose `monospace` choice is read too),
  cached in an on-disk index keyed by the directories' modification
  times. Rasterization and shaping with `swash`; COLRv1 colour glyphs,
  which swash cannot draw, are walked with `skrifa` and drawn with
  `tiny-skia` (`colr.rs`). Fallback chain: configured family →
  configured fallbacks → platform emoji/symbol/CJK families → scan of all
  faces by coverage (cached per codepoint).
- Cell metrics from the primary font (advance of `M`/`0`, ascent+descent+gap
  × line-height factor), all values in physical pixels.
- Box drawing and block elements (U+2500–U+259F), legacy computing
  sextants, smooth mosaics and eighth blocks, braille and powerline
  (U+E0B0–U+E0BF) are drawn procedurally at exact cell size so lines
  connect seamlessly; the rest of U+1FB00–U+1FBFF comes from fonts.
- Glyph keys come from `FontSystem::glyph_key` and are only meaningful per
  `FontSystem`: the painter namespaces atlas keys per font system.
- Underline styles (single, double, curly, dotted, dashed) are produced as
  cell-sized sprites.
- Text sizing (kitty OSC 66) only needs glyphs at a scaled pixel size; the
  font crate rasterizes any size.

## Input (meltty-input)

- Own `KeyEvent` model (logical key, unshifted key, base-layout key, text,
  modifiers, press/repeat/release). The binary converts from winit.
- Encoders: legacy xterm (incl. application cursor/keypad modes,
  modifyOtherKeys-style CSI for modified keys) and the full kitty keyboard
  protocol (all five progressive enhancement flags).
- Mouse reporting: X10/normal/button/any-event tracking with default,
  UTF-8 (1005), SGR (1006), URXVT (1015) and SGR-pixel (1016) encodings,
  plus alternate scroll (1007).
- Paste encoding (bracketed paste with control-character sanitising,
  "dangerous paste" detection) and focus in/out reports.

## Configuration (meltty-config)

- File: `$XDG_CONFIG_HOME/meltty/meltty.toml`, falling back to
  `~/.config/meltty/meltty.toml` on both macOS and Linux. `--config PATH`
  overrides. Missing file = defaults. Unknown keys warn, never fail.
- Live reload: a file watcher re-reads the file; changes apply to running
  windows (colors, fonts, keybindings, opacity …).
- Themes (`theme.rs`, the table in `theme/data.rs`): `theme` names one
  theme or a light and a dark one. The loader derives the colours of both
  (only the themes named are built) with `[colors]` applied to each and
  keeps them in `Config::theme_colors`; `Config::colors` is the pair's
  member for the current appearance, which the app sets
  (`Config::set_system_appearance`) when it starts, reloads and when the
  system's appearance changes (winit's `ThemeChanged` on macOS, the XDG
  settings portal on Linux: `platform/appearance_linux.rs`).
- Theme files (`theme/file.rs`): a `theme` that is a path, or the name of
  a file in `themes/` next to the config file, is read in meltty's,
  Alacritty's, iTerm2's, kitty's or Ghostty's format (capped at 1 MiB,
  never panicking on a bad file). The loader lists the files it read
  (`LoadedConfig::theme_files`) and the watcher watches their
  directories, so an edited theme reloads the config.
- Keybindings map key combos (`"cmd+shift+d"`, `"ctrl+shift+o"`) to actions
  or `{ send_text = "…" }`. Defaults are per platform (see ADR 0005);
  every default is rebindable or unbindable (`"none"`).
- Named layouts (`layouts.rs`): the loader reads each `[layouts.NAME]`
  on its own (serde into a raw form, then checked and resolved: `cwd`
  expanded and inherited, colours parsed, sizes made shares), so an
  invalid layout is reported and left out alone. `Layout::to_toml` writes
  one back, what its panes share written once; `ConfigEditor::set_layout`
  puts it at the end of the file as `[layouts.NAME]` with
  `[[layouts.NAME.tabs]]`.

## Multiplexing (meltty-mux)

- A window has tabs; a tab has a binary split tree of panes with ratios.
  A layout of several panes can give each a title bar across its top
  (`LayoutParams::title_bar`), which counts like padding for the cell
  grid.
- Operations: split (right/down), close, directional focus by geometry,
  next/previous, resize by keyboard or mouse drag on dividers, zoom (maximize
  one pane, Terminator's "toggle zoom"), equalize, broadcast input,
  moving a pane next to another one in any tab of the window or into a
  tab of its own (`Window::move_pane`, `Window::move_pane_to_new_tab`;
  a tab left empty closes; the binary moves a running pane into a new
  window, `window/move_pane.rs`), rotating a tab's layout a quarter turn
  (`Tab::rotate`, Terminator's rotate), swapping two panes of one tab
  or of two (`Window::swap_panes`), putting a pane from another window
  in one's place (`Window::replace_pane`, for swaps between windows),
  where a pane dragged over
  another one lands (`Layout::drop_target`: an edge quarter puts it on
  that side, the middle swaps the two), and
  reopening a closed pane where it was (`Tab::place_of` before the close,
  `Tab::reopen` after: next to what is left of its sibling subtree), and
  saving a layout as plain data and rebuilding it (`SplitTree`, for
  session restoration).
- New panes/tabs start in the focused pane's working directory (OSC 7 when
  it names this host, else the foreground process's cwd).
- Pane ids are always allocated by the caller (the binary). Closing the
  active tab returns to the previously active tab (like kitty). Broadcast
  input is per-tab state (`Tab::input_panes`).
- `meltty-pty` talks to the OS through `libc` directly rather than
  `portable-pty` (reasons in `crates/meltty-pty/src/lib.rs`).

## The application (meltty)

The binary is a thin `main.rs` over the `meltty_app` library (so
integration tests can drive the painter and panes directly). Its first
step is `meltty_icat::multicall`: run as `meltty icat …` or `meltty
imgcat …` (or through a link named `icat` or `imgcat`) the binary is the
image viewer and returns before the logger, the event loop, AppKit or
the GPU are touched, so the viewer starts quickly and never shows a Dock
icon.

- `cli.rs`: the command line (hand-rolled; `-e` takes the rest).
  `config.rs`: loads the config and turns it into the other crates'
  settings (terminal, fonts, program to run), says what a reload changed
  and words the notices for problems in the file.
- `app.rs`: the winit `ApplicationHandler`, `UserEvent`s from pane threads
  and the config watcher, the windows and the state they share (`Shared`:
  config, renderer and its glyph atlas, font index, clipboard). It loads
  the config after starting the `ConfigWatcher` and applies reloads to
  every window; a broken file keeps the config in effect. Problems in
  the file are shown in the active window (`window/notice.rs`). When
  the GPU device is lost it moves every window to a new device
  (`Renderer::recover`), keeping the panes. `app/settings_window.rs`
  opens the settings window (one per app), routes its events and
  scripted steps, and carries out what it asks for: a change it wrote
  is applied like a reload, and every reload refreshes it.
  `app/palette_theme.rs` previews the theme a command palette theme
  list has chosen in every window (checked before the loop waits, back
  to the config in effect once no list is open or the theme in effect
  is chosen) and writes the one chosen with the settings window's
  `Model`.
- `window/`: one OS window (`TermWindow`): surface, `meltty_mux::Window`,
  the panes it owns (in every tab), its own `FontSystem` (scale and font
  zoom are per window), keyboard/IME state, cursor blink and redraw
  scheduling. `panes.rs` starts and closes panes and reports focus
  changes, `undo.rs` closes panes and tabs the user closes into the
  window's `undo_close::ClosedPanes` (alive, hidden, their events
  dropped, hung up when `window.undo_close_seconds` is over) and puts
  them back for `undo_close`, `pointer.rs` the mouse (wheel, reports, click focus, divider
  drags, pointer shape, resizing undecorated windows from their edges on
  Linux), `select.rs` mouse selection, copying and
  autoscroll, `links.rs` hovering and opening links, `pane_drag.rs`
  moving a pane by dragging it (the handle in its corner, whose
  geometry and colours are in `pane_title.rs`; where it lands, the
  preview, the drop), `title_bars.rs` pane title bars (what they say,
  a press on one),
  `reconfigure.rs`
  applies a reloaded config, `tab_bar.rs` decides where the tab bar goes,
  keeps tab titles fresh (and the names `rename_tab` gives, which
  `confirm.rs` asks for in its question bar) and handles clicks and drags
  on it, `title_row.rs` the rest of the unified title row (fitting the
  title bar to it, "+", the menu button and the window buttons meltty
  draws on Linux,
  moving and zooming the window from its empty space, switching title
  bars on a reload),
  `progress.rs` keeps the progress programs report (OSC 9;4) and animates
  it. `overlays.rs` routes keys, IME text and pastes to the modes that
  take the keyboard from a pane's program, in order: find in all panes
  over the whole window (`find_all.rs`: gathers the panes the
  application offers it, searches a little every frame, scrolls the
  chosen match into view and asks the application to go to it), the
  command palette over the whole window (`command_palette.rs`: builds
  its entries, runs the chosen one through `perform` on the pane it
  opened on, takes the mouse over its box), the jump-to-session picker
  over the whole window (`sessions.rs`), quick select
  (`quick_select.rs`: starts on the focused pane's view, copies, opens
  or pastes the chosen hint's text, ends when the pane loses the focus,
  its lines change or one of the modes after it opens), the password
  manager (`passwords.rs`), the paste history picker (`history.rs`),
  the search bar (`find.rs`) and copy mode (`copy.rs`). `events.rs`
  handles the terminal events beyond the basics: clipboard access
  (`osc52.rs`, as `terminal.osc52` allows) and desktop notifications
  (`notifications.rs`); `shell.rs` what the OSC 133
  marks drive (copying the last output, notifying about long commands);
  `bell.rs` the bell; `scrollback.rs` starts `open_scrollback`'s thread
  and opens the pager's tab when the file is written (the pane keeps
  the file); `appearance.rs` the dark or light appearance: the
  system's, which a theme with `mode = "system"` follows (the app keeps
  it and re-applies the config when it changes), and the background's,
  which programs ask for (`CSI ? 996 n`, mode 2031).
- `session.rs`: session restoration: the state file's format (serde,
  checked when read back: sizes, counts, ratios, names, directories),
  where it is (`platform::state_dir`, `MELTTY_SESSION_FILE`), when it is
  written (`SessionFile`: a second after a change, every 30 s, on quit,
  atomically) and `WindowSetup`, what a new or restored window opens
  with. `window/session.rs` captures a window (without the scrollback
  pager's panes, `session::prune`); `app.rs` saves and, at launch,
  restores. `named_layouts.rs` makes the `WindowSetup`s of a named layout
  (`--layout NAME`): splits of several parts become chains of two-part
  splits, and back when `window/session.rs` captures a window as a layout
  (Save Layout As…). `state_file.rs` reads and writes such state files:
  only regular files, never waiting on one, written atomically through a
  temporary file, readable by the user only.
- `find.rs`, `copy_mode.rs`, `paste_history.rs`: the pure state of the
  search bar (query editing, incremental search and match counting with
  a time budget per frame), vi-style copy mode (motions on the grid) and
  the paste history; the window glue only applies what they decide.
- `quick_select.rs`: quick select's pure state. `Screen::read` copies
  the view's text under the terminal's lock (soft wraps joined, blanks
  at row ends left out, each OSC 8 target once, nearest first, within a
  byte budget); `Screen::hints` finds the matches once, without the
  lock: links, files (looked up on disk nearest the cursor first, at
  most 256), hashes as the context menu finds them (`smart.rs`,
  `menu/context.rs`), UUIDs, IP addresses, numbers and
  `quick_select.patterns`, every kind capped; then it gives the nearest
  ones prefix-free labels, the shortest nearest the cursor.
  `QuickSelect` follows the letters typed.
- `command_palette/`: the command palette's pure state (`mod.rs`: the
  entries, filtering and ranking, keys, the mouse, what to draw; the
  theme list's Light and Dark headers, its theme in effect, never
  previewed or written, and which key of the file a chosen theme goes
  to), its
  fuzzy matcher (`fuzzy.rs`: subsequence scoring by dynamic programming
  in reused buffers, word starts and runs preferred), the query matched
  against an entry's fields (`query.rs`: the title, search words and
  config name one at a time, word by word, exact titles first; the
  settings window's theme lists rank with it too), its geometry
  (`layout.rs`) and the commands run last (`recent.rs`: kept in
  `command-history.json` in the state directory through `state_file.rs`,
  `MELTTY_COMMAND_HISTORY_FILE`, read back as untrusted input).
- `sessions/`: the jump-to-session picker (`jump_to_session`): its pure
  state (`mod.rs`: the panes of every window as rows, ordered by when
  each last had the focus, matched field by field with the palette's
  matcher, keys, the mouse, what to draw, the preview lines; a mode that
  chooses a pane for something else instead of going there, turning it
  into the request the feature that opened it asks for), its
  geometry (`layout.rs`), what a thread looks up when it opens
  (`probe.rs`: the arguments of the program in the foreground through
  meltty-pty, a directory the shell did not report, branches) and
  `git.rs`, which reads the branch a directory is on from the
  repository's `HEAD` (through `.git` files of worktrees and submodules,
  bounded reads, no git). `window/sessions.rs` lists a window's panes,
  opens the picker and goes to the chosen pane; `app/sessions.rs`
  gathers the panes of every window and runs the lookup
  (`open_session_picker`, which other features call with a mode of
  their own: `app/rearrange.rs` picks the pane to swap the focused one
  with, `swap_pane_with`, or to move it beside, `move_pane_to`, and
  swaps or moves them within a window or between two, each window
  giving up its pane for the other's or making room beside the picked
  one, `window/move_pane.rs`).
- `find_all/`: find in all panes. `engine.rs` searches many terminals
  one after the other, newest match first in each, a slice of about
  1000 rows (one terminal locked) at a time within a time budget per
  frame (`Terminal::scan_matches`), keeping at most 2000 matches (200 a
  pane) with a snippet of their line and counting the rest; a pane whose
  lines are renumbered (`Terminal::lines_epoch`: a resize) or that
  switches screens is searched again, after the panes left. `mod.rs` is
  its list (the query, the toggles, the rows drawn in the command
  palette's box).
- `menu/`: menus as data (ADR 0008). `mod.rs` the model (entries
  running an action, titled as in the palette with its keys as chips,
  headers, separators, submenus, check marks), `bar.rs` the menu bar's
  tree (every action in some menu) and the Linux menu button's menus,
  `context.rs` the context menu: what is under the pointer (a link, an
  existing file or directory, a git hash, an image, a command block, the
  selection), the items for it and the user's own actions with their
  placeholders, and a pane's title bar menu, `tab.rs` a tab's menu,
  `modes.rs` Terminal State (the modes a program left on
  and the sequences that turn them off), `drawn.rs` the menus meltty
  draws (layout, submenus, keys, pointer), painted by `paint/menu.rs`.
  `window/context_menu.rs` opens a context menu and carries out what is
  chosen, `window/menu_bar.rs` gives the menu bar the state of the
  window in front and opens the menu button's menus; on macOS
  `platform/macos_menu.rs` makes `NSMenu`s of the model.
- `links.rs`: which link-opening requests are allowed (URL schemes, local
  `file:` URLs, paths relative to the pane's cwd) and opening them.
- `scrollback.rs`: the scrollback in a pager: the dump of a pane's main
  screen (plain text, or SGR colours for `less -R`; at most 64 MiB, the
  newest lines), the private file it goes to (mode 600, created anew,
  removed when its `TempFile` drops: with the pager's pane or at quit)
  and the pager's command line (`{file}`).
- `layout.rs`: pure window geometry (padding, the title bar over the
  content or the unified title row, tab bar, cell-snapped tiles, the
  size of a new window) and `LayoutCommand`s (split, focus, resize,
  zoom, tabs …) applied to the mux model; the window and
  `--snapshot-layout` snapshots share it.
- `tabs/`: pure tab logic: titles, ellipsizing and shortcut labels
  (`title.rs`), tab bar geometry and hit testing (`bar.rs`), the unified
  title row's geometry, hit testing and double clicks (`row.rs`: the
  title bar and the tab bar in one row, with the system's window buttons
  on macOS and meltty's own on Linux), combining and animating progress
  (`progress.rs`), and what each pane contributes to its tab
  (`PaneChrome`).
- `watch.rs`: watching a pane for activity and silence
  (`watch_activity`, `watch_silence`), pure, with the time passed in:
  what is watched and what was seen, kept in the pane's `PaneChrome` so
  it moves with the pane; `window/watch.rs` feeds it the pane's output,
  focus and timer (silence counts the reader's reads, `IoShared::reads`,
  so output in a window that draws nothing still breaks it), sends
  the notification and picks the panes whose watch shows as a ring in
  their corner (those without a title bar; `pane_title::watch_badge`
  places it).
- `actions.rs`: every config `Action` → a `Command`, and one `perform`
  that carries it out in a window (every action is implemented; one
  waiting for a terminal feature would map to `Command::Unavailable` and
  log "not available yet"). `prompts.rs` finds the OSC 133 prompt marks
  and OSC 1337 marks the prompt jumps scroll to.
- `input/`: winit → input model; `keyboard.rs` converts key events (with
  what Option types when it is not Alt, the US-layout key for bindings on
  other layouts, lock states), `mouse.rs` has the pure mouse decisions
  (hit testing, cell mapping, wheel routing and accumulation, pointer
  shapes), `selection.rs` click counting and selection gestures,
  `smart.rs` the units a double click selects (URLs, emails, quoted
  strings, paths), `drop.rs` shell quoting of dropped files, `typed.rs`
  typed input (keys, input method text, pastes) encoded for each pane
  that receives it with that pane's own modes (broadcast input).
- `pane.rs` (terminal + PTY + painter state), `io.rs` (reader thread,
  wake-up coalescing, synchronized output hold), `clipboard.rs` (with
  the paste history; a paste whose owner marked it secret stays out,
  which `platform` finds out: the pasteboard's types on macOS,
  `platform/clipboard_linux.rs` asking the Wayland compositor or the X
  server for the MIME types offered, which arboard does not read).
- `platform/`: one interface (`mod.rs`) over the platform specifics in
  `macos.rs` and `linux.rs` (window attributes, Option as Alt, lock
  states, opening files and links, the primary selection, raising a
  window with the launcher's startup token, the cache directory, the
  title bar a window has and what a double click on it does; on Linux a
  unified row replaces the window manager's decorations). macOS also has
  `macos/dock.rs` (progress on the Dock tile), `macos/titlebar.rs` (the
  system's window buttons in a unified row: where they are, the taller
  title bar a big font gets, and a content view that does not let tab
  drags move the window), `macos_menu.rs` (the menu bar and context
  menus as `NSMenu`s built from the menu model, ADR 0008: items that show
  their keys without taking them, menus brought up to date as they
  open, the system's Services, Window and Help menus), `macos_app.rs`
  (the alert sound, hiding the app) and
  `secure_input_macos.rs`;
  `notify_{macos,linux}.rs` are below.
- `hotkey.rs`: the global `hotkey` (the `global-hotkey` crate: Carbon on
  macOS, a key grab on the X11 root window; nothing on Wayland).
  `secure_input.rs`: secure keyboard entry, switched off whenever meltty
  loses the focus, held on while the password manager is open.
- `passwords/`: the password manager. `PasswordStore` is the store
  (`keychain.rs` on macOS with `security-framework`, `secret_service.rs`
  on Linux with the `secret-service` crate, `MemoryStore` for tests and
  `MELTTY_TEST_PASSWORD_STORE` in debug builds); `worker.rs` runs it on a
  thread of its own, the requests the picker makes and their replies
  matched by ticket; `picker.rs` the overlay's pure state (filter,
  add/edit form, delete question, waiting for a reply). Passwords are
  `Zeroizing` strings and never logged; `window/passwords.rs` types one
  into its pane as text, past the paste history.
- `triggers.rs`: `[[triggers]]`, run by each pane's reader thread on
  the lines a parsed slice completed (text copied under the terminal
  lock, matched after it); highlights are read by the painter every
  frame, notify and bell matches become terminal events.
- `notify.rs`: desktop notifications (rate limits, clean text, what was
  shown for which pane) over a platform backend
  (`platform/notify_{macos,linux}.rs`: notification centre or
  `osascript`, D-Bus); clicks and closes come back as user events.
- `bin_dir.rs`: finds the directory of the `icat` and `imgcat` links
  next to the running binary (below), which `pane.rs` appends to every
  child's `PATH` (`SpawnOptions::path_append`).
- `shell_integration.rs`: writes the scripts of `shell-integration/`
  (built into the binary) to the cache directory and changes a shell's
  spawn options so it loads them (zsh `ZDOTDIR`, bash `--posix` + `ENV`,
  fish `XDG_DATA_DIRS`, sh `ENV`) without touching the user's startup
  files. It passes `path_append` to the scripts (`MELTTY_PATH_APPEND`),
  which append it to `PATH` again after the startup files.
- `paint/`: `snapshot.rs` copies changed rows (keyed by absolute line and
  row generation) with resolved colours under the lock; `cells.rs` builds
  and caches per-row instances (merged backgrounds, glyphs, decorations);
  `cursor.rs` the cursor and IME preedit; `highlight.rs` marks the
  selection, search matches and hovered links on snapshot rows (rows
  whose marks change are rebuilt); `overlay.rs` the boxes over a pane
  (search bar, lists, copy mode's cursor); `command_palette.rs` the
  command palette and `sessions.rs` the jump-to-session picker (with its
  preview box), in a layer over everything else; `timestamps.rs` the strip of
  row times (`toggle_timestamps`, formatted by `crate::timestamps` with
  the C library's `localtime_r`/`strftime`); `ui.rs` window-level drawing
  (dividers, dimming, broadcast outlines, the corner handle and the
  rings of watched panes); `tab_bar.rs` the tab bar, the
  unified title row and progress bars; `fonts.rs` salts each window's
  glyph keys so windows share one atlas; `text_size.rs` draws kitty text
  sizing characters one row of their block at a time (scaled glyphs
  clipped to the row); `images.rs` uploads the images placed in a pane
  and draws them by z-index; `decor.rs` prompt marks, trigger
  highlights, the visual bell and the banner of questions and notices
  (with the start of a paste above it, `crate::paste_preview`);
  `contrast.rs` `colors.minimum_contrast`; `hints.rs` quick select's
  letters over its matches, the rest of the pane dimmed.
- `settings/`: the settings window (ADR 0006), a page of controls for
  every option that edits `meltty.toml` in place. `view.rs` is an
  immediate-mode view (layout, hit testing, focus, scrolling, popups,
  the keybinding editor) fed pointer, key and text input; `widgets.rs`
  and `draw.rs` paint its controls into clipped layers of quads and
  glyphs in the platform's interface font and the theme's colours;
  `model.rs` holds the values and defaults (from
  `meltty_config::options`), checks a change by loading the edited text
  and writes it (`meltty_config::edit`; the theme as Zed's mode and
  light and dark themes, a single theme turned into that table);
  `rows.rs` turns options into
  rows, values into text and typed text into values; `themes.rs` lists
  the themes of the theme picker and the palette's theme list (family,
  light or dark, colours, search words) and ranks a search in them;
  `text_field.rs` and `keymap.rs` are the text field (the command
  palette's query too) and the keybinding editor's model;
  `window.rs` is the OS window (surface, input method, pointer shape,
  the clipboard; scripted runs get a private one).
  `snapshot.rs`: `meltty --settings-snapshot OUT.png [--size WxH]
  [--settings-page NAME] [--steps STEPS]` draws it headlessly after
  playing scripted input (writing to the `--config` file).
- `snapshot_mode.rs`: `meltty --snapshot OUT.png [--size 100x30]
  [--input FILE | -e CMD …] [--wait-ms N] [--scale F]
  [--snapshot-layout ACTIONS] [--timestamps]`
  renders headlessly with the real painter; `--snapshot-layout
  split_right,…` splits the area first and paints every pane like a window, with the
  tab bar when the actions open tabs. Progress (OSC 9;4) in the input is
  drawn too, indeterminate bars caught mid-animation.
- Debugging the GUI: `MELTTY_DEBUG_FRAME_PNG=/path.png` writes every drawn
  frame to that file; `MELTTY_DEBUG_ACTIONS="split_right,sleep=200,
  send_text=ls\r,move=400x300,press=left,release=left,wheel=-3,
  key=enter,type=hello,mods=cmd+alt+shift,drop=/tmp/f,menu=View/Zoom Pane,
  quit"` (`script.rs`) runs actions, simulated mouse, keyboard (`mods=`
  holds modifiers for the mouse steps after it) and file drop input and
  menu bar items in the window, which then opens without taking the
  keyboard focus. `MELTTY_TEST_CLIPBOARD=memory` (debug builds) keeps the
  clipboard and the primary selection in memory, so such runs never read
  or replace what the user copied. `MELTTY_DRAWN_MENU=1` shows meltty's
  drawn context menu on macOS too, so scripted keys can choose in it.

## Building and installing

`mise run release` builds `target/release/meltty`. On macOS `mise run
bundle` wraps it in `target/release/meltty.app`
(`packaging/macos/make-app`), which the notification centre needs, and
`mise run install` installs that (`packaging/macos/install-app`): it
copies the bundle next to the installed one, as
`APPDIR/.meltty.app.new.NNNN` (`APPDIR` defaults to `/Applications`;
`ditto` keeps the links, and the copy's signature is checked), then
swaps the two, so a failed copy never leaves a broken or missing app (an
old copy that cannot be removed stays as `.meltty.app.old.NNNN`, with
a warning, until an install can remove it); registers
the new one with `lsregister -f`; and links `BINDIR/meltty` (default
`~/.local/bin`) to its binary, unless a file or a link of the user's is
there. Programs running the old binary (`lsof` finds them) keep it until
they end: a file removed while it runs lives on. macOS finds a program's
bundle from the path it was started by, without resolving links, so a
meltty started through a link to `meltty.app/Contents/MacOS/meltty`
(from a shell, as `meltty`) runs that binary again by its own path
before it opens a window (`platform::run_from_bundle`); otherwise it
would have no icon in the Dock and no notification centre.
`crates/meltty/tests/install_macos.rs` runs both scripts on the test
build, into scratch directories.

On Linux `mise run install` builds it and installs the binary,
`meltty.desktop` and the icon (`packaging/linux`)
under `PREFIX` (default `~/.local`; `DESTDIR` for packages). The desktop entry gives meltty its name and icon in
launchers, taskbars and notifications; on Wayland, where a window only
carries the app id `meltty`, it is the only source of the icon. `mise
run icon` regenerates `packaging/macos/meltty.icns` and
`packaging/linux/meltty.png` from the artwork in
`packaging/icon/meltty.webp`, placed in Apple's icon grid (it needs
ImageMagick).

The image viewer is the same binary under the names `icat` and
`imgcat`: relative links to it in a directory of meltty's own, never in
a shared `bin` (The Sleuth Kit installs an `icat` of its own):

| Build | Links |
| --- | --- |
| `meltty.app` (`mise run bundle`, `mise run install`) | `Contents/Resources/bin/{icat,imgcat}` → `../../MacOS/meltty` |
| Linux install (`mise run install`) | `PREFIX/lib/meltty/bin/{icat,imgcat}` → `../../../bin/meltty` |
| a checkout (`mise run build`, `release`, `run`, `run:release`, or `mise run links`) | `target/{debug,release}/meltty-bin/{icat,imgcat}` → `../meltty` |

meltty appends the first of these directories found relative to its
own binary (links resolved) to the `PATH` of every program it runs, after
the user's directories, and nothing when there is none (a plain `cargo
build`). A package should keep these paths relative to the binary.

Help opens the README, `docs/CONFIG.md` and `docs/FEATURES.md` from
`Contents/Resources/doc` (the bundle), `PREFIX/share/doc/meltty` (Linux)
or the checkout, found relative to the binary the same way
(`crates/meltty/src/docs.rs`).

On Linux meltty loads these libraries when it starts (desktop installs
have them): libxkbcommon; libX11, libXcursor, libXrandr, libXi and
libxkbcommon-x11 on X11; libwayland-client and libwayland-egl on
Wayland; a Vulkan loader and driver, or EGL and OpenGL (Mesa). wgpu's
OpenGL finds no EGL config on Mesa's Wayland platform (it asks for
pbuffers, which that platform has none of): on Wayland without a Vulkan
driver meltty starts again under XWayland, where OpenGL works
(`platform::restart_if_no_gpu`). It also
needs a D-Bus notification service for notifications, and fonts, found
through fontconfig's configuration. Optional: `xdg-open` (opening links
and files) and `canberra-gtk-play` (the audible bell).

| Distribution | Packages |
| --- | --- |
| Debian, Ubuntu | `libxkbcommon-x11-0 libxcursor1 libxrandr2 libxi6 libwayland-client0 libwayland-egl1 libvulkan1 mesa-vulkan-drivers libegl1 xdg-utils`, bell: `gnome-session-canberra` |
| Fedora | `libxkbcommon-x11 libXcursor libXrandr libXi libwayland-client libwayland-egl vulkan-loader mesa-vulkan-drivers mesa-libEGL xdg-utils`, bell: `libcanberra-gtk3` |
| Arch | `libxkbcommon-x11 libxcursor libxrandr libxi wayland vulkan-icd-loader mesa xdg-utils` and the Vulkan driver for the GPU (`vulkan-radeon`, `vulkan-intel`, `nvidia-utils`), bell: `libcanberra` |

## Protocol support matrix

| Protocol | Spec |
| --- | --- |
| xterm control sequences | https://invisible-island.net/xterm/ctlseqs/ctlseqs.html |
| kitty graphics (incl. unicode placeholders) | https://sw.kovidgoyal.net/kitty/graphics-protocol/ |
| iTerm2 inline images (OSC 1337 File=, multipart) | https://iterm2.com/documentation-images.html |
| sixel (DCS q) | https://vt100.net/docs/vt3xx-gp/chapter14.html |
| kitty text sizing (OSC 66) | https://sw.kovidgoyal.net/kitty/text-sizing-protocol/ |
| kitty keyboard protocol | https://sw.kovidgoyal.net/kitty/keyboard-protocol/ |
| progress (OSC 9;4, ConEmu/Windows Terminal/iTerm2) | https://learn.microsoft.com/en-us/windows/terminal/tutorials/progress-bar-sequences |
| hyperlinks (OSC 8) | https://gist.github.com/egmontkob/eb114294efbcd5adb1944c9f3cb5feda |
| semantic prompts (OSC 133) | https://gitlab.freedesktop.org/Per_Bothner/specifications/blob/master/proposals/semantic-prompts.md |
| synchronized output (mode 2026) | https://gist.github.com/christianparpart/d8a62cc1ab659194337d73e399004036 |
| styled/colored underlines (SGR 4:x, 58/59) | https://sw.kovidgoyal.net/kitty/underlines/ |
| desktop notifications (OSC 9, OSC 777, OSC 99) | https://sw.kovidgoyal.net/kitty/desktop-notifications/ |
| clipboard (OSC 52) | xterm ctlseqs |
| iTerm2 extras (OSC 1337 SetUserVar, CurrentDir, …) | https://iterm2.com/documentation-escape-codes.html |
| in-band resize (mode 2048), color scheme reports (mode 2031) | https://gist.github.com/rockorager/e695fb2924d36b2bcf1fff4a3704bd83 |
