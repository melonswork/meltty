//! Terminal state machine for meltty: grid, scrollback, modes and the
//! handlers that turn parsed escape sequences into screen changes.
//!
//! See `docs/ARCHITECTURE.md` for this crate's responsibilities.

pub mod color;

pub use color::{Color, NamedColor, Palette, Rgb};
