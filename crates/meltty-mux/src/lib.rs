//! Window, tab and pane layout model for meltty.
//!
//! See `docs/ARCHITECTURE.md` for this crate's responsibilities.
//!
//! Pure data: no IO, no rendering, no terminal state.
//!
//! - A [`Window`] holds [`Tab`]s in tab bar order, one of them active.
//! - A [`Tab`] arranges panes in a binary split tree, with a focused pane,
//!   a focus history and an optional zoom.
//! - [`Tab::layout`] turns the tree into integer pixel rectangles that
//!   tile the area exactly, optionally snapped to the cell grid, plus the
//!   dividers to draw and drag.
//! - Focus moves by direction on screen ([`Tab::focus_direction`]) or in
//!   tree order; panes resize by keyboard ([`Tab::resize_pane`]) or by
//!   dragging a divider ([`Tab::begin_drag`]).
//! - Panes move next to other panes, in the same tab or another one
//!   ([`Window::move_pane`]), into tabs of their own
//!   ([`Window::move_pane_to_new_tab`]), and a tab's layout turns a
//!   quarter turn ([`Tab::rotate`]). [`Layout::drop_target`] says where
//!   a pane dragged over another one would go.
//! - A closed pane can be put back where it was ([`Tab::place_of`],
//!   [`Tab::reopen`]); a layout can be saved and rebuilt
//!   ([`Tab::split_tree`], [`Tab::from_split_tree`]).
//!
//! Pane ids are the caller's (any `Copy + Eq` type, unique in the
//! window); the mux never invents them. Operations that take pixel
//! geometry get the same [`LayoutParams`] the layout is drawn with.
//!
//! ```
//! use meltty_mux::{Direction, LayoutParams, Rect, Tab, Window};
//!
//! let mut window = Window::new(Tab::new(1));
//! window.split(1, Direction::Right, 2)?; // 1 | 2, focus on 2
//! window.split(2, Direction::Down, 3)?; // 1 | (2 / 3), focus on 3
//! let params = LayoutParams {
//!     divider: 1,
//!     ..LayoutParams::new(Rect::new(0, 0, 801, 601))
//! };
//! let tab = window.active_tab_mut();
//! let layout = tab.layout(&params);
//! assert_eq!(layout.pane(1).unwrap().rect, Rect::new(0, 0, 400, 601));
//! assert_eq!(layout.pane(3).unwrap().rect, Rect::new(401, 301, 400, 300));
//! assert_eq!(tab.focus_direction(Direction::Left, &params), Some(1));
//! assert_eq!(window.focused_pane(), 1);
//! # Ok::<(), meltty_mux::MuxError>(())
//! ```

mod drop;
mod error;
mod geometry;
mod layout;
mod tab;
mod tree;
mod window;

pub use drop::{DropZone, EDGE_SHARE};
pub use error::MuxError;
pub use geometry::{Axis, Direction, Point, Rect};
pub use layout::{Divider, Layout, LayoutParams, PaneLayout, Size};
pub use tab::{Closed, DividerDrag, Place, SplitTree, Tab, TabId};
pub use tree::SplitId;
pub use window::{Moved, PaneClosed, TabClosed, Window};
