//! macOS defaults.

use std::path::PathBuf;

pub(super) const DEFAULT_SIZE_PT: f32 = 13.0;

/// One point is one logical pixel on macOS.
pub(super) const PIXELS_PER_POINT: f32 = 1.0;

pub(super) fn cache_dir() -> Option<PathBuf> {
    super::home_dir().map(|h| h.join("Library/Caches/meltty"))
}
