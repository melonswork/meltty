# AGENTS.md

Instructions for any agent (human or AI) working in this repository.

## Hard rules

These are not suggestions. Breaking one is a bug in your work.

1. **Atomic commits.** Every commit is exactly one logical, self-contained change.
   - One concern per commit: a feature, a fix, a refactor, a dependency bump,
     a formatting pass and a docs change are separate commits. Never mix a
     refactor with a behaviour change.
   - Every commit builds and passes `mise run pre-commit` (fmt, clippy
     with warnings as errors for macOS and Linux, unit tests) on its own;
     the git pre-commit hook runs it. No "fix the previous commit"
     commits, no WIP commits, no broken intermediate states.
   - Commit as you go: when a logical unit is done and green, commit it before
     starting the next one. Do not save everything for one big commit at the end.
   - Stage by explicit path and read `git diff --cached` before committing.
     Never `git add -A` / `git add .` blindly; never commit files you did not
     mean to change.
   - Message format: [Conventional Commits](https://www.conventionalcommits.org/),
     `type(scope): imperative summary` (≤ 72 chars), e.g.
     `feat(term): handle DECSTBM scroll regions`. Types: `feat`, `fix`,
     `refactor`, `perf`, `test`, `docs`, `build`, `chore`, `style`.
     Scope is the crate name without the `meltty-` prefix (`vt`, `term`,
     `font`, `render`, `config`, `input`, `pty`, `mux`, `app`) or a short
     area name. Add a body explaining *why* when it is not obvious.
   - Tests belong in the same commit as the code they test.
   - Merge commits only merge. Subject `Merge branch '<name>': <short
     summary>` within 72 characters. A conflict resolution keeps both
     sides' intent and changes no behaviour; anything else the merged code
     needs (a fix, a behaviour change, a refactor) is its own atomic commit
     right after the merge. The merge commit must pass `mise run check`
     (everything, all tests included); the git pre-merge-commit hook runs
     it, and a merge with conflicts must run it by hand before committing.
2. **Use mise.** Run the toolchain through mise tasks (`mise run build`,
   `mise run test`, `mise run lint`, `mise run check`, `mise run run`).
   Do not install a different toolchain; the version is pinned in `mise.toml`.
3. **Stay inside your crate's boundaries.** Crate responsibilities and the
   allowed dependency direction are in `docs/ARCHITECTURE.md`. Do not add a
   dependency that points the wrong way (for example `meltty-term` must never
   depend on `wgpu` or `winit`).
4. **No panics on terminal input.** Bytes coming from the PTY are untrusted.
   Malformed escape sequences, huge parameters, bogus image data and invalid
   UTF-8 must never panic, allocate without bound, or hang. Cap every buffer.
5. **Keep it fast.** Hot paths (parsing, grid writes, building render
   instances) must not allocate per cell or per byte. If you touch a hot path,
   check `mise run bench` before and after. If you touch the PTY path or the
   threads around it, measure the app end to end as well (see Testing): the
   criterion benches do not see it, and a change that sped them up by a
   third once slowed `cat` in the app by a sixth.

## Project

meltty is a GPU-accelerated terminal emulator for macOS and Linux, written in
Rust, with minimal chrome, pane splits, the kitty graphics protocol, iTerm2
inline images, sixel, the kitty text sizing protocol and tab progress bars.

- Architecture, crate map and threading model: `docs/ARCHITECTURE.md`
- Design decisions and their reasons: `docs/adr/`
- User configuration reference: `docs/CONFIG.md`

## Conventions

- Rust edition 2024, workspace in `crates/`. Shared lints live in the root
  `Cargo.toml` `[workspace.lints]`.
- Errors: `thiserror` in library crates, `anyhow` only in the `meltty` app
  crate.
- Logging: the `log` facade; the binary installs `env_logger`
  (`RUST_LOG=meltty=debug`).
- No `unwrap()`/`expect()` in library code paths reachable from terminal
  input; they are fine in tests and for true invariants (with a comment).
- `unsafe` only for FFI (macOS/Linux APIs, PTY), each block with a
  `// SAFETY:` comment.
- Public items in library crates get a doc comment.
- Platform-specific code lives behind `#[cfg(target_os = "macos")]` /
  `#[cfg(target_os = "linux")]` in a dedicated module, never sprinkled
  through generic code.

## Testing

- Unit tests next to the code; integration tests in `crates/<crate>/tests/`.
- Terminal behaviour is tested by feeding byte strings into a `Terminal` and
  asserting on the grid, cursor and emitted events. Prefer many small tests,
  each named after the sequence it covers.
- Rendering is tested headlessly: the renderer can draw to an offscreen
  texture and read it back (`meltty --snapshot`), so changes can be checked
  without a window.
- Linux for real: `mise run test:linux` runs the workspace tests in a
  Debian container (`packaging/linux/Dockerfile.test`: Mesa's software
  Vulkan, Xvfb, headless weston, D-Bus with dunst, bash, zsh and fish)
  through whatever Docker engine the docker CLI points at; `mise run
  test:linux -- COMMAND…` runs anything else there (`-- bash` for a
  shell; the leading `--` keeps the command's own `--`). Run
  it before committing platform code, `cfg(target_os = "linux")` code or
  anything that touches fonts, the PTY or the renderer: `mise run check`
  on macOS only cross-checks that Linux code builds. The checkout is
  bind-mounted at its own path, so the engine's VM must share that path
  (a colima profile with a `mounts` list of its own must include it;
  otherwise cargo finds no `Cargo.toml`).
- Running the app (scripted runs, benchmarks, manual checks) never touches
  the developer's own meltty: give it scratch `HOME`, `XDG_CONFIG_HOME`,
  `XDG_STATE_HOME` and `XDG_CACHE_HOME` directories, `--no-restore`,
  `MELTTY_SESSION_FILE` in the scratch directory, a shell without rc files
  (`bash --norc --noprofile`), `[mouse] copy_on_select = false`, and in
  debug builds `MELTTY_TEST_CLIPBOARD=memory` and
  `MELTTY_TEST_PASSWORD_STORE=memory`, so neither the clipboard nor the
  keychain is used.
- Benchmarking the app: compare against a build of the base commit made in
  its own target directory (a checkout building into another's `target/`
  can leave cargo thinking that one is up to date), in the same
  conditions: alternate the order, repeat the runs (the region-scroll
  benchmarks vary by up to a quarter between runs), keep the display awake
  (macOS throttles an app behind a sleeping display) and note what else
  was running. The README's Performance section says how its numbers were
  measured.
