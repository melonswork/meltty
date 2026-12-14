//! Platform-specific defaults: unit conversion and the cache directory.
//!
//! macOS lives in `macos.rs`; Linux (and other freedesktop Unixes) in
//! `linux.rs`. Everything else in the crate is platform independent.

use std::path::PathBuf;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as imp;

#[cfg(not(target_os = "macos"))]
mod linux;
#[cfg(not(target_os = "macos"))]
use linux as imp;

/// Default font size in points.
pub(crate) const DEFAULT_SIZE_PT: f32 = imp::DEFAULT_SIZE_PT;

/// Converts a size in points to physical pixels for a display with the
/// given scale factor (device pixels per logical pixel).
///
/// macOS defines one point as one logical pixel, so `px = pt × scale`.
/// Linux follows the 96 DPI convention, so `px = pt × scale × 96/72`.
pub fn points_to_pixels(points: f32, scale_factor: f32) -> f32 {
    points * scale_factor * imp::PIXELS_PER_POINT
}

/// Directory for meltty's caches (`~/Library/Caches/meltty` on macOS,
/// `$XDG_CACHE_HOME/meltty` or `~/.cache/meltty` on Linux).
pub fn cache_dir() -> Option<PathBuf> {
    imp::cache_dir()
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_to_pixels_follows_platform_convention() {
        let px = points_to_pixels(12.0, 2.0);
        if cfg!(target_os = "macos") {
            assert_eq!(px, 24.0);
        } else {
            assert_eq!(px, 32.0);
        }
        assert_eq!(points_to_pixels(10.0, 1.5), points_to_pixels(15.0, 1.0));
    }

    #[test]
    fn cache_dir_is_named_after_the_app() {
        if let Some(dir) = cache_dir() {
            assert!(dir.ends_with("meltty"));
        }
    }
}
