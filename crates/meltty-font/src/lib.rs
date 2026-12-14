//! Font discovery, fallback, shaping and rasterization for meltty.
//!
//! See `docs/ARCHITECTURE.md` for this crate's responsibilities.

mod discovery;
mod face;
mod metrics;
mod platform;
mod spec;
mod system;

pub use discovery::{DiscoveryOptions, FaceDescriptor, FontIndex, INDEX_FILE_NAME, IndexStats};
pub use metrics::CellMetrics;
pub use platform::{cache_dir, points_to_pixels};
pub use spec::{FeatureParseError, FeatureSetting, FontSpec, Style};
pub use system::{FontError, FontSystem, StyleFace};
