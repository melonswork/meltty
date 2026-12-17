# ADR 0003: Graphics protocols

Status: accepted

## Decision

Support all three widely used protocols, with the kitty graphics protocol as
the primary one:

1. **kitty graphics protocol** — the most capable and best specified: image
   ids and placements, z-index above/below text, chunked transfer, direct
   (base64), file, temporary file and shared memory transmission, PNG and raw
   RGB/RGBA, zlib compression, deletion, animation frames, and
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

### Inline images (iTerm2 files and sixel)

iTerm2 files and sixel images have no ids: they are anonymous images with
one placement at the cursor, in the same store and quota, scrolling with
the text.

- **Stacking**: drawn under the text (so text written over an image stays
  readable) and above the cell backgrounds (z = -1 in kitty's terms).
- **iTerm2** files are decoded with the `image` crate (PNG, JPEG, GIF, BMP,
  WebP, TIFF; animated GIF/PNG/WebP play) and sized like iTerm2 (cells,
  pixels, percent or automatic, shrunk to the rest of the line and to 255
  rows, aspect ratio kept unless `preserveAspectRatio=0`). The image takes
  over the cells it covers (they are blanked) and the cursor ends right of
  its last row, as in iTerm2. Downloads (`inline=0`) are ignored.
- **sixel** is decoded while it streams in, never buffered whole, and shown
  at its own pixel size (square pixels, like xterm). Text under it is kept;
  the cursor ends on its last row like xterm (modes 80, 1070 and 8452 are
  supported). DA1 advertises sixel (attribute 4) while images are enabled.
  Its canvas counts toward the image memory quota as it grows, and the
  pixels it allocates and writes are paid for by its data (about a
  thousand per byte, beyond a reserve for the odd big image drawn in a
  few bytes), so a few kilobytes of repeats cannot keep the terminal busy.
- **Redrawing in place**: a new opaque image removes the older inline
  images it hides completely (an iTerm2 image, those inside its cells), so
  programs that redraw frames in place (video players, image viewers) do
  not pile up images.

Text written over an inline image does not erase it (iTerm2 replaces the
image cells); erasing the screen or scrolling it away does.
