//! wgpu renderer for meltty.
//!
//! The renderer knows nothing about terminals or fonts: callers describe a
//! frame as a [`Scene`](crate) of primitives (rectangles, glyph quads from
//! the glyph atlas, image quads) in physical pixels, and the renderer draws
//! it into a window surface or an offscreen texture.
//!
//! See `docs/ARCHITECTURE.md` for this crate's responsibilities.

#![warn(missing_docs)]

mod color;
mod geom;

pub use color::{Color, unpremultiply_rgba8};
pub use geom::{ClipRect, Rect};
