# Feature checklist

What meltty must do, traced back to the original requirements. Status is kept
up to date as features land: `[x]` done, `[ ]` planned, `[-]` deliberately
not done (with the reason).

## Original requirements

1. **Fast, GPU accelerated**
   - [x] wgpu renderer (Metal on macOS, Vulkan/GL on Linux), instanced quads
   - [x] Own VT parser with a printable fast path; throughput benchmark
     (`mise run bench`)
   - [x] Frames only on change, no busy loop when idle
   - [x] Output parsed in bounded slices per lock hold and images decoded
     without the terminal lock, so drawing is never starved
2. **UI stack decision** (gpui vs none): [x] winit + wgpu, no framework — ADR 0001
3. **Sane macOS navigation**
   - [x] cmd+left/right → line start/end, alt+left/right → word back/forward,
     also with `macos.option_as_alt = "none"` (Option still types characters
     elsewhere, e.g. on Polish Pro)
   - [x] cmd+left/right are `^A`/`^E` at a shell and Home/End in
     full-screen programs on the alternate screen (`line_start`,
     `line_end`), so vim's insert mode does not insert the last text
     on `^A`
   - [x] a held key repeats (vim's `hjkl`, less): macOS's press and hold
     accent menu is off for meltty only, as in kitty and iTerm2; Option
     characters, dead keys and input methods work as before
   - [x] alt+backspace, cmd+backspace, alt+delete word/line deletion (zsh's
     Ctrl-U is rebound to delete to the line start by the shell integration)
4. **Graphics protocol** — ADR 0003
   - [x] kitty graphics protocol (incl. unicode placeholders, animation,
     file/temp file/shared memory transfer) — primary, what `kitten icat` speaks
   - [x] iTerm2 inline images (OSC 1337 File=, multipart), so `imgcat` works
   - [x] sixel
   - [x] one image store with a per-pane memory quota and LRU eviction
   - [x] an image viewer in the binary (ADR 0007): `icat` and `imgcat` in every
     meltty shell (links in meltty's own directory, appended to `PATH`, and
     by the shell integration again after startup files that set `PATH`),
     `meltty icat` / `meltty imgcat` elsewhere (`meltty-icat`): kitty
     icat's and iTerm2 imgcat's options, support
     detected by asking the terminal (with a timeout), file, temp file,
     shared memory or direct transfer, animated GIF/PNG/WebP, tmux
     passthrough with Unicode placeholders, iTerm2 inline images as the
     fallback
   - [x] sixel output in the viewer (for terminals with neither protocol),
     quantized to 256 colours
5. **kitty text sizing protocol** (OSC 66, as used by presenterm)
   - [x] scaled text (s=1–7), width (w=), fractional scale (n/d), alignment (v/h):
     every key the spec defines
6. **Pane splits with Terminator shortcuts**
   - [x] split right/down, close, directional focus, resize, zoom, tabs — ADR 0005
   - [x] swap panes by direction or with one picked from every window's
     panes (`swap_pane_with`, the session picker's list; across tabs and
     windows), rotate a tab's layout (Terminator's
     rotate; no default key, as the desktops record the screen on its
     super+r), move a pane into a tab
     or a window of its own (still running), or beside a pane picked
     from every window's panes (`move_pane_to`; a window it leaves
     empty closes)
   - [x] Terminator-style title bars on panes (`panes.handles =
     "title_bars"`): title or program and directory, bell mark, drag
     handle; the grid shrinks to make room
   - [x] name a pane (`rename_pane`, cmd+i / ctrl+alt+shift+x, or a
     double click on its title bar): over its program's title, kept in
     the session
   - [x] a right click on a pane's title bar opens its menu: rename,
     colour, watches, its place (splits, Move Pane ▸), its scrollback
   - [x] colour a pane (`pane_color`: a list of the theme's colours or
     any `#rrggbb` typed in it, or the program's OSC 6): its title bar or handle and its tab take it,
     kept in the session
   - [x] drag a pane by the handle in its corner (shown on hover) or its
     title bar, or with cmd+alt+shift (macOS) / ctrl+alt+shift (Linux)
     from anywhere: onto another pane's edge or middle, a tab, "+" or the
     empty tab bar or title row, or out of the window, with a preview of
     where it lands; title bars and
     handles in Terminator's colours
     (`[colors.pane_title]`: focused red, broadcast receivers blue, muted
     into the theme by default)
   - [x] Terminator's keys on both platforms (ctrl+shift+o/e/w/t/x/z …), its
     alt+arrows focus and super+t broadcast on Linux; macOS uses iTerm2's
     cmd+d / cmd+shift+d / cmd+alt+arrows instead
7. **Minimal chrome**
   - [x] no toolbars/scrollbars; tab bar only with ≥ 2 tabs; thin dividers
   - [x] macOS transparent titlebar option, borderless option
   - [x] unified title row (title bar and tab bar in one row, like
     iTerm2's compact themes): window buttons, tabs or the title, "+";
     client-side decorations on Linux (`window.decorations = "unified"`,
     the default on macOS)
8. **Most iTerm2 features, opinionated** (see below)
   - [x] every key rebindable, the menu bar's too (the keys inside
     copy mode, the search bar and the lists are fixed)
9. **Progress bar on tab like iTerm2** (OSC 9;4)
   - [x] in the tab bar, on the pane when the tab bar is hidden, macOS dock,
     Linux launchers (KDE Plasma, Ubuntu Dock, Dash to Dock, Plank: the
     `com.canonical.Unity.LauncherEntry` D-Bus signal)
10. **TOML config** at `~/.config/meltty/meltty.toml`
   - [x] defaults, validation, unknown-key warnings, live reload; problems
     show in the window, not only on stderr; `meltty --check-config`
     lists them all
   - [x] commented example with every default (`meltty
     --print-default-config`, written by `open_config_file`)
   - [x] settings window like Zed's (`open_settings`, `cmd+,` / `ctrl+,`,
     the macOS menu's Settings…): every option on searchable pages, a
     reset per option, a keybinding editor that records combos and
     shows conflicts, Zed's theme mode with a light and a dark theme
     picked from lists that preview in the terminal windows (the theme
     files of `themes/`, then every built-in theme in Light and Dark
     sections, grouped by family with a colour strip each, searched by
     name, family, variant or alias); it follows the system's light or
     dark appearance and edits the file in place (comments and order
     kept, defaults removed), so the file stays the one thing to sync
   - [x] `meltty --settings-snapshot OUT.png` draws the settings window
     headlessly, on any page (`--settings-page`), after scripted clicks,
     keys, typing and switches of the system appearance (`--steps`),
     which write to the `--config` file

## iTerm2 feature parity

| iTerm2 feature | meltty |
| --- | --- |
| Split panes, tabs, multiple windows | [x] |
| Dim inactive panes, focus follows mouse | [x] |
| Maximize pane (zoom), resize with keys and mouse | [x] |
| Broadcast input to all panes in a tab | [x] each pane gets keys and pastes encoded for its own modes; a paste asks first if it would run in any of them |
| Broadcast input to all panes of all tabs | [x] `toggle_broadcast_input_all_tabs` (Pane menu, palette), the window's tabs only |
| Find with regex, highlights, next/previous | [x] |
| Use Selection for Find | [x] `use_selection_for_find` (Edit menu, context menu, palette; no key, as cmd+e jumps to a session): the search bar's query, and find in all panes' |
| Find Globally (every pane of the tab, or of every tab) | [x] `find_in_all_panes` (cmd+shift+f / super+shift+f, ctrl+alt+shift+g): matches listed by pane (in jump to session's order and words, the focused pane first, each headed by its tab, name and directory, numbered as `Pane 2` when two panes of a tab would read the same) with their line, case and regex toggles, following new output (searched again at most twice a second), Enter goes to the match |
| Grow the find match with Tab / Shift+Tab (mouseless copy) | [x] by words, across wrapped rows and line ends |
| Copy mode (keyboard selection) | [x] |
| Open scrollback in pager (kitty's show_scrollback) | [x] `open_scrollback` (cmd+shift+o / ctrl+alt+shift+o): the pane's scrollback and screen in `terminal.scrollback_pager` (`less -R +G` by default, `{file}` for an editor) in a new tab named after the pane, at the end; colours as SGR when less shows them; a private temporary file (mode 600) written off the UI thread, removed with the pager's pane or when meltty quits; a notice when the pager does not start; left out of a restored session |
| Quick select / hints (kitty's hints, WezTerm's Quick Select) | [x] `quick_select` (cmd+shift+j / ctrl+shift+j): a one- or two-letter hint, home row first and shortest nearest the cursor, on every link (OSC 8 too), existing file (with `:line`), git hash, UUID, IP address and number of 4+ digits in view, plus `quick_select.patterns`; the rest dimmed; typing a hint copies it, with Shift opens a link or file (a `file:line` in `$VISUAL`/`$EDITOR` at that line, in a split) or pastes the rest into the pane |
| Smart selection (double-click words, URLs, paths), triple-click lines, block selection | [x] |
| Option-click moves the cursor | [x] on the cursor's line (a shell prompt), with arrow keys like iTerm2 |
| Copy on select, paste history | [x] in memory only; forget one text or clear them all (asked first); never a paste refused at its question or a password a password manager copied (marked concealed on macOS, with `x-kde-passwordManagerHint` on Linux) |
| Copy on find (the match chosen in a search) | [x] `find.copy_on_find`, on by default: the match Enter takes or goes to, as Tab grows it; never as the query is typed, never on Escape (which only closes); one paste history entry a search |
| Copy with Styles (the selection in its colours) | [x] `copy_with_colors`: HTML and RTF on macOS, HTML on Linux, with the plain text |
| Context menu (right click) | [x] about what was clicked, not everything: a header naming it (an OSC 8 link's real target, a URL, a file, a git commit, an image, the command block with its exit status and time), then Open/Copy Link; Open, Reveal, Open in Editor (`links.editor`, else `$VISUAL`/`$EDITOR` also from `terminal.env` and the login shell, else VS Code, Zed, Sublime Text or vim; at the line of `file:line`, as does a cmd+click on it) and Copy Path for files; New Split/Tab Here for directories; Copy Hash and `git show` in a split; Copy, Save and Open an image; Copy Command/Output, Select Output and Run Again in New Split for a command block; Copy, Copy with Colours, Search the Web (`context_menu.search_url`), Use Selection for Find and Find in All Panes for the selection; Paste, Paste from History (and Clear History), Quick Select; the pane (splits, zoom, broadcast, Move Pane ▸: to a new tab or window, swap with or move beside a pane picked from a list, close) with the rest of it in Pane ▸ to keep the menu short (Rename Pane…, Pane Colour ▸ with its own checked, the watches, rotate, Open Scrollback in Pager); Terminal State (the modes a program left on, unchecked to turn them off); items of your own (`[[context_menu.actions]]`: a program run on the link, file, hash, selection or command, never through a shell); Shift+right click while a program reports the mouse, `context_menu` (Menu key, Shift+F10 on Linux) at the cursor |
| Menus (every action findable, Help search) | [x] Help opens the README, the configuration reference and the feature list (shipped with the app) in a new tab, and the keyboard shortcuts; the macOS menu bar lists every action, unbound ones too, with the keys bound to it (shown, never taken from the keybinding table) and check marks (Zoom Pane, Broadcast Input, Watch for Activity, Watch for Silence, Timestamps, Full Screen, Copy Mode, Quick Select, Secure Keyboard Entry); Help has macOS's search field; on macOS Window lists the tabs and the windows (Linux: the tabs only, the windows are the window manager's). Linux has no menu bar: the unified title row's menu button (`window.menu_button`) and a right click on its empty part open the same menus, drawn by meltty (without macOS's Help search: the command palette finds any item there); with the window manager's title bar (`window.decorations = "full"`) the context menu's last item, Menus ▸, holds them |
| Warn before pasting line breaks or control characters | [x] `terminal.confirm_paste`: `"always"` (the default, as in iTerm2) before any line break, `"auto"` only where the program has no bracketed paste, or `"never"`; shows the first lines with control characters made visible |
| cmd+click URLs and file paths | [x] |
| OSC 8 hyperlinks | [x] |
| Shell integration: prompt marks, jump between prompts, select last output, command exit status | [x] zsh, bash 4.4+ and fish, loaded without editing startup files |
| Set Mark, jump between marks (they are stops for the prompt jumps) | [x] a yellow bar in the left padding shows each mark |
| Alert on next mark | [-] `notify_command_after_ms` notifies when a long command ends |
| Alert on activity / silence (Terminator ActivityWatch, tmux monitor-activity / monitor-silence) | [x] `watch_activity` and `watch_silence` (palette, Pane menu, context menu): a pane watched for activity that prints out of sight marks its tab, its title bar or the ring in its corner (and the title row while that shows the window title) and notifies once until looked at; one watched for silence notifies once when its program printed (the echo of what you type does not count) and then nothing for `terminal.silence_seconds` (default 30), its next output arming it again, and is marked the same way when that happened out of sight; a ring marks watched panes (after the tab's or window's title, in the title bar, else in the pane's top-right corner, so the default single-tab window with splits shows which pane is watched); the watch moves with the pane (not saved in the session or layouts) |
| Notifications (OSC 9, OSC 777, kitty OSC 99), bell, dock bounce | [x] a click focuses the pane; on Wayland it asks the compositor for attention instead of raising the window (meltty does not take the notification server's activation token yet) |
| Inline images (OSC 1337), sixel, plus kitty graphics | [x] |
| Tab progress bars (OSC 9;4) | [x] |
| Tab colors (OSC 6 tab color escape) | [x] (per pane: its title bar or handle too) |
| Name a tab (Terminator's edit tab title) | [x] |
| Tab shortcuts shown on the tabs (⌘1 …) | [x] `tabs.show_shortcuts`, on by default on macOS |
| Titles from escape sequences, cwd tracking (OSC 7, OSC 1337 CurrentDir) | [x] |
| New tab/pane in the same directory | [x] |
| Clipboard escape (OSC 52) with a read/write policy | [x] |
| Option as Meta (left/right/both/none) | [x] |
| 24-bit color, colored/styled underlines, ligatures, emoji | [x] |
| Transparency and blur | [x] blur on macOS only |
| Fullscreen | [x] |
| Drag and drop files → quoted path | [x] macOS and X11 (also XWayland); not on Wayland, which winit 0.30 has no drag and drop for |
| Secure keyboard entry (macOS) | [x] `toggle_secure_input` and the meltty menu's item; off while meltty is in the background |
| Hotkey window (global show/hide) | [x] shows and hides meltty's windows (no separate drop-down window); macOS and X11; not on Wayland, where apps get global shortcuts only through the desktop's GlobalShortcuts portal (KDE Plasma 5.27+, GNOME 48+, Hyprland), which meltty does not use yet |
| Triggers (regex on output → highlight / notify / bell) | [x] |
| Minimum contrast | [x] |
| Color presets | [x] 96 built-in themes in 24 families, light and dark (sources in `docs/THEMES.md`); Dracula PRO, whose licence forbids sharing it, from a bought copy's kitty files in `themes/` (a `theme` naming it and a search for it say so) |
| Separate colours for light and dark mode | [x] `theme = { mode = "system", light = …, dark = … }`, switched live (macOS; Linux through the XDG settings portal) |
| Color presets: import `.itermcolors` | [x] theme files in `themes/` or by path: iTerm2 `.itermcolors`, kitty, Ghostty, Alacritty and meltty's own TOML, reloaded when edited |
| Confirm before closing a pane with a running process | [x] |
| Profiles | [x] one config file per profile: `meltty --config ~/.config/meltty/work.toml` (macOS: `open -na meltty --args --config …`) runs a meltty with that file, its own session and settings window, beside the usual one; a running window never switches files (CONFIG.md, Profiles) |
| Accessibility (VoiceOver, screen readers) | [-] not in v1: everything is drawn with wgpu, so there is no accessibility tree (ADR 0001) |
| Timestamps (when each line was written) | [x] `toggle_timestamps` (cmd+shift+e / ctrl+shift+d) shows each line's time at the right of the panes, with the date for older lines; rows keep the time through scrolling, the scrollback and reflow; `terminal.timestamps_format` |
| Password manager | [x] `password_manager` (cmd+alt+f / ctrl+alt+shift+f): accounts in the Keychain (macOS) or the Secret Service (Linux), filtered by typing; enter types the password (shift+enter adds Enter), ctrl+a / ctrl+e / ctrl+d add, edit and delete; never pasted, logged or kept in the paste history, wiped after use, secure keyboard entry on while open |
| Open Quickly (find commands and sessions by typing) | [x] `command_palette` (cmd+p / super+p, ctrl+alt+shift+p): every action and the window's tabs, fuzzy matched with the matched letters marked, each with its keys, the ones run last first; its Select Theme… (`select_theme`) lists the themes under Light and Dark with their colours, previewed in every window as you move, written to the config file with Enter |
| Jump to any pane of any window | [x] `jump_to_session` (cmd+e / super+e, ctrl+alt+shift+e): every pane of every window with its program and arguments, its name or title and colour, the command it runs or ran last (OSC 133), directory, tab and window (labelled as find in all panes labels them, `Pane 2` telling apart panes of a tab that would read the same); running, idle or the last command's exit status, progress, bell and activity, the remote host and the git branch; matched field by field, most recently focused first (the key then Enter goes back to the pane before), with the last lines of the chosen pane's screen |
| Close Other Tabs | [x] `close_other_tabs` (Shell menu, palette, a tab's menu; asks while programs run, each tab undoable) |
| A tab's menu (right click on a tab) | [x] New Tab, Rename Tab…, Move Tab Left/Right, Move Tab to New Window, Close Tab, Close Other Tabs (Menus ▸ on Linux without the menu button); native on macOS, drawn on Linux |
| Move a tab to a new window | [x] `move_tab_to_new_window` (Window menu, palette, a tab's menu): its splits, name and running programs go with it |
| Undo close (bring back a closed pane or tab) | [x] `undo_close` (cmd+z / ctrl+alt+shift+z) within `window.undo_close_seconds`: the closed panes keep running, hidden, and come back where they were |
| Window arrangements / layouts (Terminator layouts, iTerm2 arrangements) | [x] `[layouts.NAME]` in the config file: windows, tabs (names, colours) and nested splits with sizes, each pane's directory (`~` and relative paths), program (without a shell), name and colour, and the pane with the focus; `meltty --layout NAME` opens one in new windows instead of restoring the session, and so does the palette's Open Layout… (`open_layout`); Save Layout As… (`save_layout`) writes the current window as one (with each pane's directory from OSC 7 and its foreground program when not a shell) into the config file, keeping its comments, a second Enter to replace one; invalid layouts are reported and left out alone |
| Session restoration on relaunch | [x] windows (frame), tabs with names, splits, focus and each pane's directory are saved (on changes, every 30 s, on quit) and opened again with fresh login shells (`window.restore_session`, `--no-restore`); scrollback and commands are never saved or run again (tmux or zellij keep running programs) |
| tmux integration, instant replay, Python API, AI, badges, annotations, status bar | [-] out of scope (minimal chrome, not needed) |
| Session logging to a file (Session ▸ Log, automatic logging) | [-] a terminal that logs everything it shows stores passwords and secrets without being asked; `script` or `tee` in the shell does it where wanted, and `open_scrollback` saves what is on the screen and in the scrollback |
| Autocomplete from the screen (cmd+;) | [-] the shell's own completion does the job; quick select (`quick_select`) picks any word on the screen |
| Command history and recent directories pickers (cmd+shift+;, cmd+opt+/) | [-] the shell's history (and tools such as fzf or atuin) knows more than a terminal that only saw this session; `jump_to_session` finds the panes and their commands |
| Advanced Paste / Paste Special (base64, escaping, paste slowly) | [-] the paste history (`paste_history`) and `terminal.confirm_paste` cover pasting; transforming text belongs to a pipe in the shell |
| Find Cursor (cmd+/), cursor guide | [-] the cursor is always shown (`cursor.unfocused`, blink); a guide line adds drawing to every frame for little |
| Composer (a text box for composing commands) | [-] the shell's line editor (and `$EDITOR` through the shell) does it, with its own keys |
| Background image | [-] window opacity and blur (`window.opacity`, `window.blur`) are there; an image behind the text costs readability and a texture in every frame |
| Snippets, coprocesses, Touch Bar | [-] not needed: `[[context_menu.actions]]` and shell aliases run programs, there is no Touch Bar on current Macs |

## Linux

Checked on Debian 13 (aarch64) in the `mise run test:linux` container,
on Mesa's software Vulkan driver (lavapipe), driven by
`MELTTY_DEBUG_ACTIONS` and by real X11 input (xdotool):

- [x] the workspace tests, and clippy with warnings as errors
- [x] without a Vulkan driver (`VK_ICD_FILENAMES` pointing nowhere)
  windows open on OpenGL (llvmpipe) under X11, as `--snapshot` does; on
  Wayland, where wgpu's OpenGL finds no EGL config on Mesa (it asks for
  pbuffers, which Mesa's Wayland platform has none of), meltty starts
  again under XWayland (weston with `--xwayland`)
- [x] `--snapshot`: text, colours and styles, box drawing, CJK (Noto CJK),
  colour emoji from Noto Color Emoji both as bitmaps (CBDT, Debian) and
  as COLRv1 alone (Fedora 43), OSC 66 headings, kitty, sixel and iTerm2
  images, a `--snapshot-layout` of splits with the tab bar and progress
  bars
- [x] X11 (Xvfb): the login shell from `$SHELL`; shell integration in
  bash 5.2, zsh 5.9 and fish 4.0 (prompt marks, failed commands, prompt
  jumps, select last output, new panes in the shell's directory); the
  program name and directory from `/proc`; the Linux default keys for
  splits, focus, tabs, search, copy mode, zoom and paste; triple and
  double click to the primary selection, `ctrl+shift+c`/`v`, middle
  click and `shift+insert`; window resizing reaching the shell; the
  question before closing a pane with a running program; `exit` in the
  last pane quitting meltty; `WM_CLASS` `meltty`; the global hotkey
- [x] Wayland (weston's headless backend): the scripted X11 session
  (splits, tabs, search, copy mode, zoom, prompt jumps, live reload,
  notifications), except the clipboard (below)
- [x] `$XDG_CONFIG_HOME/meltty/meltty.toml`, or `~/.config/meltty/meltty.toml`
  without it, and live reload
- [x] notifications over D-Bus (dunst): finished and failed commands,
  OSC 9 and OSC 99 (also closing one by id), a click showing the pane

On Wayland the clipboard needs the compositor's data-control protocol
(wlroots compositors, KDE) or XWayland, which meltty falls back to; under
weston without XWayland meltty keeps copies in memory, so copy and paste
work within meltty only, and the window says so once. Not checked yet: GPU
drivers other than lavapipe, x86_64 (only linted by `mise run check`),
and full desktops (GNOME, KDE).

## Protocols

See the protocol matrix in `docs/ARCHITECTURE.md`.
