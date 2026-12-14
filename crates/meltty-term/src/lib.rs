//! Terminal state machine for meltty: grid, scrollback, modes and the
//! handlers that turn parsed escape sequences into screen changes.
//!
//! See `docs/ARCHITECTURE.md` for this crate's responsibilities.

pub mod cell;
pub mod color;
pub mod row;

pub use cell::{
    Cell, CellExtra, CellFlags, HyperlinkId, MAX_GRAPHEME_TAIL, Multicell, UnderlineStyle,
};
pub use color::{Color, NamedColor, Palette, Rgb};
pub use row::{Row, RowFlags};
