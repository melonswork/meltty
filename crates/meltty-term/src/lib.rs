//! Terminal state machine for meltty: grid, scrollback, modes and the
//! handlers that turn parsed escape sequences into screen changes.
//!
//! - [`Terminal`] owns a [`meltty_vt::Parser`] and implements its
//!   `Perform` trait. Feed it PTY output with [`Terminal::advance`] and
//!   drain [`TermEvent`]s (replies, bell, mode changes) afterwards.
//! - [`Grid`] holds the screen and scrollback as [`Row`]s of [`Cell`]s,
//!   with stable absolute line indices.
//! - [`RenderSnapshot`] copies the visible rows, cursor and palette out
//!   for the painter, with per-row damage.
//!
//! See `docs/ARCHITECTURE.md` for this crate's responsibilities.

mod base64;
pub mod cell;
mod charset;
pub mod color;
pub mod command;
pub mod config;
pub mod cursor;
pub mod event;
pub mod graphics;
pub mod grid;
pub mod hyperlink;
pub mod links;
pub mod modes;
pub mod notification;
pub mod point;
pub mod pointer;
pub mod row;
pub mod search;
pub mod selection;
pub mod snapshot;
mod tabs;
mod term;
mod unicode;

pub use cell::{
    Cell, CellExtra, CellFlags, CellRef, HyperlinkId, MAX_GRAPHEME_TAIL, Multicell, OwnedCell,
    UnderlineStyle,
};
pub use charset::Charset;
pub use color::{CellColors, Color, NamedColor, Palette, Rgb};
pub use command::{CommandInfo, MAX_FINISHED_COMMANDS};
pub use config::TermConfig;
pub use cursor::{CursorShape, CursorState, CursorStyle};
pub use event::{
    Attention, ClipboardKind, ClipboardRequest, NotificationQuery, Progress, ProgressState,
    TermEvent, Terminator, WorkingDirectory,
};
pub use grid::{Grid, MulticellBlock, Scroll};
pub use hyperlink::Hyperlink;
pub use links::{Link, UrlMatch, find_urls};
pub use modes::{ColorScheme, TermModes};
pub use notification::{Notification, NotificationTimeout, NotifyWhen, Urgency};
pub use point::Point;
pub use pointer::PointerShape;
pub use row::{Row, RowFlags};
pub use search::{
    Direction, Match, MatchScan, RegexSearch, ScanHit, SearchError, SearchJob, SearchStep,
};
pub use selection::{Selection, SelectionRange, SelectionType, Side};
pub use snapshot::{CursorColors, RenderCursor, RenderRow, RenderSnapshot};
pub use term::{TermSize, Terminal};
