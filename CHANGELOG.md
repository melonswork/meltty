# Changelog

Notable changes to meltty, newest first, in the spirit of
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## 0.1.0 (2026-12-18)

The first public version, for macOS 12 or later and Linux (X11 and
Wayland), built from source with `mise run install`, or on macOS with
Homebrew from melonswork's tap.

- GPU rendering with wgpu (Metal, Vulkan or OpenGL) on meltty's own VT
  parser and terminal core, with no UI framework.
- Pane splits and tabs with Terminator's shortcuts, minimal chrome, a
  command palette, rebindable keys and macOS text navigation
  (`cmd+left`/`right`, `alt+left`/`right`).
- Images through the kitty graphics protocol, iTerm2's inline images and
  sixel, with `icat` and `imgcat` included.
- kitty's text sizing protocol (OSC 66), as presenterm uses it.
- Progress bars on tabs and the app icon (OSC 9;4).
- One TOML file for the configuration, a settings window and 93 built-in
  themes.
