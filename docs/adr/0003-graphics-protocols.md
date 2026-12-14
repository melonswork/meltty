# ADR 0003: Graphics protocols

Status: accepted

## Decision

Support all three widely used protocols, with the kitty graphics protocol as
the primary one:

1. **kitty graphics protocol** — the most capable and best specified: image
   ids and placements, z-index above/below text, chunked transfer, direct
   (base64), file, temporary file and shared memory transmission, PNG and raw
   RGB/RGBA, zlib compression, deletion, animation frames (later), and
   **unicode placeholders** (U+10EEEE) so images survive tmux and scrolling.
   Used by `kitten icat`, presenterm, yazi, timg, chafa, notcurses, ...
2. **iTerm2 inline images** (OSC 1337 `File=` and multipart
   `MultipartFile`/`FilePart`/`FileEnd`) — so iTerm2's `imgcat` (and
   `wezterm imgcat`) work unchanged.
3. **sixel** — oldest and least capable, but many tools only speak it
   (`img2sixel`, `lsix`, gnuplot, matplotlib backends), and iTerm2 supports it.

All three feed one image store: decoded RGBA images and placements anchored
to absolute grid lines, rendered by one image pipeline. Memory is bounded by
a configurable quota (default 320 MB, like kitty) with LRU eviction of
images that have no visible placements.
