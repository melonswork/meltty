//! Linux (and other freedesktop Unix) defaults.

use std::path::PathBuf;

pub(super) const DEFAULT_SIZE_PT: f32 = 11.0;

/// Linux follows the 96 DPI convention: one point is 96/72 pixels at scale 1.
pub(super) const PIXELS_PER_POINT: f32 = 96.0 / 72.0;

pub(super) fn cache_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| super::home_dir().map(|h| h.join(".cache")))
        .map(|d| d.join("meltty"))
}
