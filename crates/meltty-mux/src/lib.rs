//! Window, tab and pane layout model for meltty.
//!
//! See `docs/ARCHITECTURE.md` for this crate's responsibilities.
//!
//! Pure data: no IO, no rendering, no terminal state. A [`Tab`] arranges
//! panes in a binary split tree; [`Tab::layout`] turns it into integer
//! pixel rectangles that tile the area exactly. Pane ids are the caller's
//! (any `Copy + Eq` type), see [`Tab`].
//!
//! ```
//! use meltty_mux::{Direction, LayoutParams, Rect, Tab};
//!
//! let mut tab = Tab::new(1);
//! tab.split(1, Direction::Right, 2)?; // 1 | 2, focus on 2
//! tab.split(2, Direction::Down, 3)?; // 1 | (2 / 3), focus on 3
//! let params = LayoutParams {
//!     divider: 1,
//!     ..LayoutParams::new(Rect::new(0, 0, 801, 601))
//! };
//! let layout = tab.layout(&params);
//! assert_eq!(layout.pane(1).unwrap().rect, Rect::new(0, 0, 400, 601));
//! assert_eq!(layout.pane(3).unwrap().rect, Rect::new(401, 301, 400, 300));
//! # Ok::<(), meltty_mux::MuxError>(())
//! ```

mod error;
mod geometry;
mod layout;
mod tab;
mod tree;

pub use error::MuxError;
pub use geometry::{Axis, Direction, Point, Rect};
pub use layout::{Divider, Layout, LayoutParams, PaneLayout, Size};
pub use tab::{Closed, DividerDrag, Tab};
pub use tree::SplitId;
