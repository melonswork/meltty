//! wgpu renderer for meltty.
//!
//! The renderer knows nothing about terminals or fonts: callers describe a
//! frame as a [`Scene`] of primitives in physical pixels, and the renderer
//! draws it into a window ([`WindowSurface`]) or an offscreen texture
//! ([`OffscreenTarget`]).
//!
//! - [`Renderer`] is the GPU context shared by all windows: instance,
//!   adapter, device, queue and pipelines. Create one per process.
//! - [`Scene`] is plain data, rebuilt (and reused) every frame: a clear
//!   colour and clipped [`Layer`]s of quads, glyphs and images.
//! - Glyph bitmaps are cached in a texture atlas under keys the caller
//!   chooses ([`Renderer::glyph`]); the scene refers to them by the
//!   returned [`AtlasGlyph`] handles.
//! - Images are textures under keys the caller chooses
//!   ([`Renderer::image`]), evicted least recently used first beyond a byte
//!   budget; the scene refers to them by key ([`ImageQuad`]).
//!
//! Colours are sRGB-encoded and blended in gamma space on a non-sRGB
//! target, like native text rendering; [`TextRendering`] adjusts glyph
//! weight on top of that.
//!
//! See `docs/ARCHITECTURE.md` for this crate's responsibilities.

#![warn(missing_docs)]

mod atlas;
mod color;
mod error;
mod frame;
mod geom;
mod hash;
mod images;
mod offscreen;
mod pipelines;
mod renderer;
pub mod scene;
mod surface;
mod text;

pub use atlas::{AtlasGlyph, AtlasOptions, AtlasReset, AtlasStats, GlyphBitmap, GlyphFormat};
pub use color::{Color, unpremultiply_rgba8};
pub use error::RenderError;
pub use geom::{ClipRect, Rect};
pub use images::{ImageData, ImageInfo};
pub use offscreen::{OffscreenTarget, RgbaImage};
pub use renderer::{FrameStatus, GpuPreference, Renderer, RendererOptions};
pub use scene::{ImageQuad, Layer, Quad, Scene};
pub use surface::{PresentMode, SurfaceOptions, WindowSurface};
pub use text::TextRendering;

/// The wgpu version the renderer is built on, for callers that need to name
/// wgpu types (backends, adapter info, raw window handles).
pub use wgpu;
