//! Font discovery, fallback, shaping and rasterization for meltty.
//!
//! See `docs/ARCHITECTURE.md` for this crate's responsibilities and
//! `docs/adr/0004-fonts.md` for why it is built on fontdb and swash.
//!
//! # Using it from the painter
//!
//! A [`FontSystem`] is built from a [`FontSpec`] and the window's scale
//! factor. Its [`CellMetrics`] define the pixel grid. To draw a row, the
//! painter shapes each run of cells sharing a [`Style`] (or takes the
//! [`glyph_for_char`](FontSystem::glyph_for_char) fast path for single
//! characters), asks for a [`glyph_key`](FontSystem::glyph_key) per glyph
//! and rasterizes only glyphs its atlas lacks. Decorations
//! ([`Decoration`]) work the same way, in the same key space.
//!
//! ```no_run
//! use meltty_font::{BitmapKind, Decoration, FontSpec, FontSystem, Style};
//!
//! let mut fonts = FontSystem::new(&FontSpec::default(), 2.0)?;
//! let m = *fonts.metrics();
//! // A row "a->b 中": the cluster byte offsets of each cell.
//! let text = "a->b 中";
//! let run = fonts.shape_run(text, Style::Regular);
//! for glyph in run.iter() {
//!     // Look up the cell of `glyph.cluster` (中 is two cells wide).
//!     let cells = if text[glyph.cluster as usize..].starts_with('中') { 2 } else { 1 };
//!     let key = fonts.glyph_key(glyph.glyph, cells, 1.0);
//!     // On an atlas miss:
//!     if let Some(bitmap) = fonts.rasterize(glyph.glyph, cells, 1.0) {
//!         // Draw at (cell x + glyph.x + bitmap.left,
//!         //          cell y + m.baseline - glyph.y - bitmap.top);
//!         // tint masks with the text colour, draw colour bitmaps as is.
//!         let _ = (key, bitmap.kind == BitmapKind::Mask);
//!     }
//! }
//! let underline = fonts.rasterize_decoration(Decoration::CurlyUnderline, 1, 1.0);
//! # let _ = (m, underline);
//! # Ok::<(), meltty_font::FontError>(())
//! ```
//!
//! Font zoom and moving to another monitor are
//! [`set_size`](FontSystem::set_size) and
//! [`set_scale_factor`](FontSystem::set_scale_factor): cheap, faces stay
//! loaded. Text drawn larger by the kitty text sizing protocol passes the
//! scale to `glyph_key`/`rasterize` and multiplies glyph offsets by it.
//!
//! All windows of a process can share one [`FontIndex`] through
//! [`FontSystem::with_index`]; discovery itself is cached on disk (see
//! [`FontIndex::load`]). Once the first frame is up, call
//! [`prepare_fallback_scan`](FontSystem::prepare_fallback_scan) so the
//! first character no fallback family has does not stall a frame.

mod bitmap;
mod builtin;
mod colr;
mod decoration;
mod discovery;
mod emoji;
mod face;
mod fallback;
mod glyph;
mod metrics;
mod platform;
mod raster;
mod shape;
mod spec;
mod system;

pub use bitmap::{BitmapKind, GlyphBitmap};
pub use decoration::Decoration;
pub use discovery::{DiscoveryOptions, FaceDescriptor, FontIndex, INDEX_FILE_NAME, IndexStats};
pub use face::FaceId;
pub use glyph::{GlyphRef, ShapedGlyph, ShapedRun};
pub use metrics::CellMetrics;
pub use platform::{cache_dir, points_to_pixels};
pub use spec::{FeatureParseError, FeatureSetting, FontSpec, Style};
pub use system::{FontError, FontSystem, StyleFace};
