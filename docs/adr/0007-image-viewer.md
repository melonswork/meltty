# ADR 0007: An image viewer in the binary

Status: accepted

## Context

meltty shows images from the kitty graphics protocol, iTerm2 inline
images and sixel, but showing one needs a program that speaks one of
them: `kitten icat` (kitty installed), iTerm2's `imgcat` script,
`img2sixel`, `chafa`. On a fresh machine none is there, and the first
thing people try in a new terminal with image support is to show an
image.

## Decision

The `meltty` binary is also the image viewer.

- **One binary, three names.** `meltty icat FILE…` is the documented
  form; run as `icat` or `imgcat` (links to the binary) it is the viewer
  too. `main` checks this first (`meltty_icat::multicall`) and returns
  before the logger, winit, AppKit or the GPU are touched: no window, no
  application object, no Dock icon, and the start costs what `meltty
  --version` costs (about 6 ms). `icat` takes every option of kitten
  icat (`--engine` is accepted and changes nothing: there is one
  decoder), `imgcat` iTerm2's `imgcat` ones, so habits and scripts carry
  over.
- **Links in a directory of meltty's own, appended to `PATH`.** The links
  live in `meltty.app/Contents/Resources/bin`, `PREFIX/lib/meltty/bin` or
  `target/*/meltty-bin`, and meltty appends that directory (found
  relative to its own binary) to the `PATH` of every program it runs.
  Not shell aliases: those reach neither scripts, nor other shells, nor
  `-e`. Not `/usr/bin/icat`: The Sleuth Kit ships an `icat`, and a
  terminal should not take a name in everyone's `PATH`. Appended rather
  than prepended, so a user's own `icat` or `imgcat` (kitty's, iTerm2's)
  wins.
- **The kitty graphics protocol, detected by asking.** Like kitty's
  `icat`: graphics queries with a direct, a file and a shared memory
  transmission, then the device attributes, whose answer ends the wait
  (2 s at most; never without a controlling terminal or in a background
  job). The answers say whether the terminal is on this machine: then
  PNG files go by path and other images by temporary file or shared
  memory, else base64 in the escape codes. Inside tmux the escape codes
  are wrapped for passthrough and the image placed with Unicode
  placeholders. A terminal that answers neither but says it is iTerm2
  (XTVERSION, `LC_TERMINAL`) gets iTerm2 inline images, and one that
  only has sixel (device attribute 4: xterm, foot, Windows Terminal)
  gets sixel, quantized to 256 colours by median cut, without
  dithering.
- **Its own crate.** `meltty-icat` depends on no other meltty crate and no
  GUI library, so it can become a small static binary to copy to remote
  machines (where `meltty` itself is not installed) without the
  terminal's dependencies.

## Consequences

- Over ssh the viewer is only there if it is installed there; a static
  build of `meltty-icat` is the way to get it there.
- A package must keep the links' directory where the binary looks for
  it (relative to the binary), or `icat` is not found in meltty.
- The viewer's output is the protocols meltty itself reads, so its tests
  feed that output to `meltty-term` and check the image that results.
