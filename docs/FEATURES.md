# Feature checklist

What meltty must do, traced back to the original requirements. Status is kept
up to date as features land: `[x]` done, `[ ]` planned, `[-]` deliberately
not done (with the reason).

## Original requirements

1. **Fast, GPU accelerated**
   - [x] wgpu renderer (Metal on macOS, Vulkan/GL on Linux), instanced quads
   - [x] Own VT parser with a printable fast path; throughput benchmark
   - [x] Frames only on change, no busy loop when idle
2. **UI stack decision** (gpui vs none): [x] winit + wgpu, no framework — ADR 0001
3. **Sane macOS navigation**
   - [x] cmd+left/right → line start/end, alt+left/right → word back/forward
   - [x] alt+backspace, cmd+backspace, alt+delete word/line deletion
4. **Graphics protocol** — ADR 0003
   - [x] kitty graphics protocol (incl. unicode placeholders) — primary
   - [x] iTerm2 inline images (OSC 1337 File=), so `imgcat` works
   - [x] sixel
5. **kitty text sizing protocol** (OSC 66, as used by presenterm)
   - [x] scaled text (s=1–7), width (w=), fractional scale (n/d), alignment (v/h)
6. **Pane splits with Terminator shortcuts**
   - [x] split right/down, close, directional focus, resize, zoom, tabs — ADR 0005
7. **Minimal chrome**
   - [x] no toolbars/scrollbars; tab bar only with ≥ 2 tabs; thin dividers
   - [x] macOS transparent titlebar option, borderless option
8. **Most iTerm2 features, opinionated** (see below)
   - [x] every key rebindable, the application menu's too (the keys inside
     copy mode, the search bar and the lists are fixed)
9. **Progress bar on tab like iTerm2** (OSC 9;4)
   - [x] in the tab bar, on the pane when the tab bar is hidden, macOS dock
10. **TOML config** at `~/.config/meltty/meltty.toml`
   - [x] defaults, validation, unknown-key warnings, live reload

## iTerm2 feature parity

| iTerm2 feature | meltty |
| --- | --- |
| Split panes, tabs, multiple windows | [x] |
| Dim inactive panes, focus follows mouse | [x] |
| Maximize pane (zoom), resize with keys and mouse | [x] |
| Broadcast input to all panes in a tab | [x] |
| Find with regex, highlights, next/previous | [x] |
| Copy mode (keyboard selection) | [x] |
| Smart selection (double-click words, URLs, paths), triple-click lines, block selection | [x] |
| Option-click moves the cursor | [x] |
| Copy on select, paste history | [x] |
| cmd+click URLs and file paths | [x] |
| OSC 8 hyperlinks | [x] |
| Shell integration: prompt marks, jump between prompts, select last output, command exit status | [x] |
| Set Mark, jump between marks (they are stops for the prompt jumps) | [x] |
| Alert on next mark | [-] `notify_command_after_ms` notifies when a long command ends |
| Notifications (OSC 9, OSC 777, kitty OSC 99), bell, dock bounce | [x] |
| Inline images (OSC 1337), sixel, plus kitty graphics | [x] |
| Tab progress bars (OSC 9;4) | [x] |
| Tab colors (OSC 6 tab color escape) | [x] |
| Name a tab (Terminator's edit tab title) | [x] |
| Titles from escape sequences, cwd tracking (OSC 7, OSC 1337 CurrentDir) | [x] |
| New tab/pane in the same directory | [x] |
| Clipboard escape (OSC 52) with a read/write policy | [x] |
| Option as Meta (left/right/both/none) | [x] |
| 24-bit color, colored/styled underlines, ligatures, emoji | [x] |
| Transparency and blur | [x] |
| Fullscreen | [x] |
| Drag and drop files → quoted path | [x] macOS and X11 (also XWayland); not on Wayland, which winit 0.30 has no drag and drop for |
| Secure keyboard entry (macOS) | [x] |
| Hotkey window (global show/hide) | [x] |
| Triggers (regex on output → highlight / notify) | [x] |
| Minimum contrast | [x] |
| Confirm before closing a pane with a running process | [x] |
| Profiles | [-] one config file; opinionated |
| Timestamps (when each line was written) | [-] rows keep no time; a prompt that shows the time, and the command durations in `notify_command_after_ms`, cover the common uses |
| Password manager | [-] secrets stay in the system keychain or a password manager; meltty never stores them (secure keyboard entry protects typing them) |
| Session restoration on relaunch, undo close | [-] the shells end with meltty, so restoring layouts and directories would only bring back fresh shells; tmux or zellij keep sessions |
| tmux integration, instant replay, Python API, AI, badges, annotations, status bar | [-] out of scope (minimal chrome, not needed) |

## Protocols

See the protocol matrix in `docs/ARCHITECTURE.md`.
