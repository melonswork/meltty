//! Font discovery, fallback, shaping and rasterization for meltty.
//!
//! See `docs/ARCHITECTURE.md` for this crate's responsibilities.

mod bitmap;
mod builtin;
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
