//! Font discovery, fallback, shaping and rasterization for meltty.
//!
//! See `docs/ARCHITECTURE.md` for this crate's responsibilities.

mod platform;
mod spec;

pub use platform::{cache_dir, points_to_pixels};
pub use spec::{FeatureParseError, FeatureSetting, FontSpec, Style};
