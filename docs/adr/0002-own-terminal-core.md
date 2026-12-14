# ADR 0002: Own VT parser and terminal core

Status: accepted

## Context

The obvious shortcut is `alacritty_terminal` (with `vte`). It is solid, but:

- `vte` drops APC strings, so the kitty graphics protocol (`ESC _ G … ESC \`)
  never reaches us; OSC payload limits also get in the way of large
  OSC 1337 inline images.
- Its `Cell` has no room for kitty text-sizing multicell data or unicode
  image placeholders, and the grid has no notion of image placements that
  scroll and reflow with text.
- Extending it means a long-lived fork of a crate that does not want these
  features.

## Decision

Write `meltty-vt` (a DEC ANSI parser with APC, large OSC, colon
sub-parameters and a printable fast path) and `meltty-term` (grid,
scrollback, reflow, modes, all handlers). Use alacritty, kitty, ghostty and
xterm behaviour as references and test against the same sequences.

## Consequences

- More code to own, so it gets a big test suite and a throughput benchmark.
- We can shape the grid around our features: absolute line indices for
  anchoring, cell extras for multicell text and placeholders, prompt marks.
- `TERM` defaults to `xterm-256color` (works everywhere, also over ssh), with
  `COLORTERM=truecolor`, `TERM_PROGRAM=meltty`, `TERM_PROGRAM_VERSION`.
  Feature detection by modern apps happens through queries (DA, XTVERSION,
  kitty graphics query, kitty keyboard query), which we answer.
