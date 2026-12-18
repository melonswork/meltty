# Contributing to meltty

meltty is a personal project. It is built first of all for its author's
own use and taste, and published as a curiosity, so it moves at its own
pace and follows one person's preferences. Feedback is welcome all the
same.

## Issues

Bug reports and ideas are welcome as
[issues](https://github.com/melonswork/meltty/issues).

- **Bugs**: say what you did, what you expected and what happened, with
  the version (`meltty --version`), the operating system, on Linux the
  display server (X11 or Wayland) and the GPU driver, and the part of
  your `meltty.toml` that matters. `meltty --check-config` validates the
  config; `RUST_LOG=meltty=debug meltty` logs what meltty does. A file
  of the bytes that reproduce a terminal bug is the best report of all:
  `meltty --snapshot out.png --input FILE` renders one without a window.
- **Ideas**: describe the problem as well as the solution. An idea may be
  turned down because it does not fit how its author uses meltty, not
  because it is a bad idea.

Security issues are not reported here: see [SECURITY.md](SECURITY.md).

## Pull requests

Please open an issue first and agree on the change there. Pull requests
nobody asked for may be closed without a review, however good they are:
reviewing takes time this project does not always have.

When a change is agreed:

- [mise](https://mise.jdx.dev) installs the toolchain (`mise trust &&
  mise install`); the tasks are listed in the
  [README](README.md#from-a-checkout).
- [AGENTS.md](AGENTS.md) has the rules for the code, for people and
  coding agents alike: atomic commits in the Conventional Commits format,
  each passing `mise run pre-commit`, tests in the same commit as the
  code, no panics on terminal input, benchmarks for hot paths.
- `mise run check` must pass, and `mise run test:linux` too for platform,
  PTY, font or renderer changes.

## Licence

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in meltty by you, as defined in the Apache-2.0
license, shall be dual licensed under the
[MIT](LICENSE-MIT) and [Apache-2.0](LICENSE-APACHE) licenses, without
any additional terms or conditions.
