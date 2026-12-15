# ADR 0004: Fonts with fontdb + swash

Status: accepted

## Context

Options: native rasterizers (CoreText / FreeType+fontconfig via `crossfont`,
like Alacritty), or pure Rust (`fontdb` + `swash`, like Rio).

## Decision

Pure Rust: `fontdb` for discovery, `swash` for shaping (ligatures,
features) and rasterization (outlines, COLRv0, sbix/CBDT colour emoji). One
code path on both platforms, no system library version skew, and arbitrary
sizes for text sizing. Fallback is our own chain with a per-codepoint cache.

swash does not draw COLRv1 (gradients, transforms, blend modes), the only
format of Noto Color Emoji on Fedora 43 and later. Those glyphs are walked
with `skrifa` (which swash is built on) and drawn with `tiny-skia`.

## Consequences

- Rendering will not be byte-identical to Terminal.app; we tune gamma and
  offer `font.thicken` for macOS users who like heavier strokes.
- Box drawing and powerline glyphs are procedural, so they are pixel exact
  regardless of font.
