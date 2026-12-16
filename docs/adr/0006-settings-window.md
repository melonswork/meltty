# ADR 0006: A settings window drawn by meltty, over the TOML file

Status: accepted

## Context

Users asked for a configuration window like Zed's (a sidebar with a
search field and categories, a page of rows with a title, a dimmed
description and a control, a keymap editor), while `meltty.toml` stays
the one place settings are stored, so it can be synchronized between
machines like any dotfile.

ADR 0001 rejected a UI framework for the terminal. A settings window is
the one place meltty needs real widgets: switches, dropdowns, number
fields with steppers, text fields with selection, clipboard and input
methods, colour swatches, searchable lists, a key recorder, scrolling and
keyboard focus. Options considered:

1. **egui** with `egui-wgpu` and `egui-winit`. A complete immediate-mode
   toolkit, but its newest release (0.38) is built on wgpu 30 while the
   workspace is on wgpu 31: a second wgpu (and its naga, wgpu-hal, Metal
   and Vulkan bindings) would land in `Cargo.lock`, doubling the largest
   part of the binary and the build, and two devices could not share the
   glyph atlas. Its text would also look different from the rest of
   meltty (its own font rasterizer and layout), and it brings its own
   theme rather than the terminal's colours.
2. **A small widget layer of our own** on `meltty-render` (instanced quads
   with corner radii and borders, glyphs from the shared atlas, clipped
   layers) and `meltty-font` (the platform's interface font, laid out by
   glyph advances).
3. **A native window per platform** (AppKit, GTK). Best integration, but
   two implementations, a GTK dependency on Linux, and none of it
   testable headlessly.

## Decision

Option 2. The settings window is a second kind of winit window drawn with
the shared renderer. Its code lives in `crates/meltty/src/settings/`:

- `meltty-config` describes every option for the window
  (`options.rs`: page, section, title, description, kind of control) and
  edits the file in place (`edit.rs`, `toml_edit`). Values, defaults,
  ranges and choices come from the schema and the loader, and tests keep
  the table complete, so a new option cannot be forgotten.
- The view is immediate mode: every frame lays out the page from the
  model and records where each control went; input is matched against
  the last frame. It knows nothing about windows, so the same code draws
  the real window and `meltty --settings-snapshot`, and tests drive it
  with clicks and keys.
- Every change is checked by loading the edited text before it is
  written, then written at once (a typed value on Enter or when its
  field is left, never halfway through typing), changing only that key
  and keeping the user's comments, ordering and formatting. A value
  set back to its default is removed, so the file stays a minimal diff
  from the defaults (but not one whose default differs by platform
  that the file sets: a shared file keeps it for the other platform). Writes are atomic and go through symlinks. A file
  that does not parse is never written; the window shows the error.
- The window applies nothing itself: what it wrote is loaded and applied
  like an edit made in an editor, and edits made elsewhere (an editor,
  file synchronization) reach it through the config watcher. A theme
  highlighted in a theme list is only previewed in the terminal
  windows, from the edited text loaded in memory, until it is chosen.
- One table-valued option has rows of its own: `theme`, Zed's
  `{ mode, light, dark }`, is three dropdowns (Mode, Light theme, Dark
  theme), as in Zed. The editor sets such a table key by key in the
  form the file wrote it (inline, with a header, dotted), leaves
  defaults out and removes the table, comments kept, when nothing is
  left in it. A file that names one theme (`theme = "Nord"`) keeps
  that form until a row changes; then it becomes the table it amounts
  to (`{ mode = "dark", dark = "Nord" }`), as Zed's own theme toggle
  does.

## Consequences

- One renderer, one glyph atlas and one font stack for everything meltty
  draws; no new GPU or windowing dependencies; the window uses the
  terminal theme's colours, light or dark.
- We own a few widgets (about 2,000 lines): text editing, focus order,
  hit testing and scrolling are ours to keep working. The terminal's hot
  paths are untouched: the settings code runs only while its window is
  open.
- No accessibility tree, as for the terminal (ADR 0001).
- Other options whose values are tables (`[terminal.env]`,
  `[[triggers]]`) are shown with an "Edit in meltty.toml" button rather
  than editors of their own.
