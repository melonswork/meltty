# ADR 0001: winit + wgpu, no UI framework (not gpui)

Status: accepted

## Context

meltty needs GPU rendering on macOS and Linux, a custom glyph pipeline
(grid-aligned text, procedurally drawn box drawing, scaled multicell text for
the kitty text sizing protocol), image textures for three graphics protocols,
and almost no widgets: minimal chrome means a thin tab bar, split dividers,
progress bars and a search box.

Options considered:

1. **gpui** (Zed's framework). Mature text system, Metal/Vulkan backends, Zed
   proves a terminal works in it. But: the API is unstable and tied to Zed's
   release cadence; it is a very large dependency (compile times, binary
   size); its retained element tree and per-frame layout are built for editor
   UIs, not a dense cell grid; and it abstracts away raw key events we need
   for the kitty keyboard protocol. Its widgets would be mostly unused.
2. **winit + wgpu** (what Rio and others do; Alacritty uses winit + OpenGL).
   Full control over every pixel and every key event, small dependency set,
   one code path for Metal and Vulkan/GL.
3. **Native per-platform** (AppKit + Metal, Wayland/X11 + Vulkan). Best
   possible integration, double the code, no shared renderer.

## Decision

Option 2. `winit` for windows, events and IME; `wgpu` for rendering; our own
small immediate-mode drawing for the few UI elements. Platform niceties that
winit lacks (macOS dock progress, notifications, secure input) are done with
small targeted FFI modules (`objc2`) in the binary.

## Consequences

- We own text layout in the grid and every UI element (cheap: there are few).
- No accessibility tree for free; acceptable for v1.
- Startup cost of wgpu adapter/device creation (~tens of ms) is paid once per
  process; new windows reuse the device.
