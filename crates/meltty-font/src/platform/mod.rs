//! Platform-specific defaults: unit conversion, font directories and the
//! cache directory.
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

/// Primary families tried in order when none is configured or the
/// configured one is not installed.
pub(crate) fn default_families() -> &'static [&'static str] {
    imp::DEFAULT_FAMILIES
}

/// Proportional families for user interface text, tried in order.
pub(crate) fn ui_families() -> &'static [&'static str] {
    imp::UI_FAMILIES
}

/// Families with colour emoji, tried first for emoji presentation.
pub(crate) fn emoji_families() -> &'static [&'static str] {
    imp::EMOJI_FAMILIES
}

/// Symbol, CJK and wide-coverage families tried, in order, after the
/// configured fallbacks. The CJK order follows the locale.
pub(crate) fn fallback_families() -> Vec<&'static str> {
    imp::fallback_families(cjk_locale())
}

/// Faces that claim to cover everything with placeholder glyphs and must
/// never be picked by coverage.
pub(crate) fn is_placeholder_family(family: &str) -> bool {
    let name = family.trim_start_matches('.');
    name.eq_ignore_ascii_case("LastResort") || name.eq_ignore_ascii_case("Last Resort")
}

/// Which regional Han glyph forms the user most likely wants.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum CjkLocale {
    SimplifiedChinese,
    TraditionalChinese,
    HongKong,
    Japanese,
    Korean,
}

/// The CJK preference from `LC_ALL`, `LC_CTYPE` or `LANG` (first set
/// wins), defaulting to Simplified Chinese.
pub(crate) fn cjk_locale() -> CjkLocale {
    let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .find(|v| !v.is_empty())
        .unwrap_or_default();
    cjk_locale_from(&locale)
}

fn cjk_locale_from(locale: &str) -> CjkLocale {
    let locale = locale.to_ascii_lowercase();
    if locale.starts_with("ja") {
        CjkLocale::Japanese
    } else if locale.starts_with("ko") {
        CjkLocale::Korean
    } else if locale.starts_with("zh_hk") || locale.starts_with("zh-hk") {
        CjkLocale::HongKong
    } else if locale.starts_with("zh_tw") || locale.starts_with("zh-tw") || locale.contains("hant")
    {
        CjkLocale::TraditionalChinese
    } else {
        CjkLocale::SimplifiedChinese
    }
}

/// System font directories, scanned recursively.
pub(crate) fn font_roots() -> Vec<PathBuf> {
    imp::font_roots()
}

/// Font configuration of the desktop environment (fontconfig on Linux).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SystemFontConfig {
    /// Additional font directories configured there.
    pub dirs: Vec<PathBuf>,
    /// Configuration files read; a change to any of them invalidates the
    /// on-disk face index.
    pub files: Vec<PathBuf>,
    /// Families preferred for the generic `monospace` family.
    pub monospace: Vec<String>,
}

/// Reads the desktop font configuration. Slow-ish (XML parsing on Linux),
/// so only called when the face index has to be rebuilt.
pub(crate) fn system_font_config() -> SystemFontConfig {
    imp::system_font_config()
}

/// Directory for meltty's caches (`~/Library/Caches/meltty` on macOS,
/// `$XDG_CACHE_HOME/meltty` or `~/.cache/meltty` on Linux).
pub fn cache_dir() -> Option<PathBuf> {
    imp::cache_dir()
}

fn home_dir() -> Option<PathBuf> {
    absolute(std::env::var_os("HOME"))
}

/// A directory from an environment variable, if it is an absolute path.
/// The XDG base directory spec says relative (and empty) values are
/// invalid and must be ignored; a relative `$HOME` is as useless.
fn absolute(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    value.map(PathBuf::from).filter(|p| p.is_absolute())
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
    fn default_families_are_listed() {
        assert!(default_families().contains(&"JetBrains Mono"));
    }

    #[test]
    fn fallback_lists_are_not_empty() {
        assert!(!emoji_families().is_empty());
        assert!(fallback_families().len() > 3);
    }

    #[test]
    fn cjk_locale_parsing() {
        assert_eq!(cjk_locale_from("ja_JP.UTF-8"), CjkLocale::Japanese);
        assert_eq!(cjk_locale_from("ko_KR"), CjkLocale::Korean);
        assert_eq!(
            cjk_locale_from("zh_TW.UTF-8"),
            CjkLocale::TraditionalChinese
        );
        assert_eq!(cjk_locale_from("zh-Hant"), CjkLocale::TraditionalChinese);
        assert_eq!(cjk_locale_from("zh_HK"), CjkLocale::HongKong);
        assert_eq!(cjk_locale_from("zh_CN.UTF-8"), CjkLocale::SimplifiedChinese);
        assert_eq!(cjk_locale_from("pl_PL.UTF-8"), CjkLocale::SimplifiedChinese);
        assert_eq!(cjk_locale_from(""), CjkLocale::SimplifiedChinese);
    }

    #[test]
    fn last_resort_is_a_placeholder() {
        assert!(is_placeholder_family("LastResort"));
        assert!(is_placeholder_family(".LastResort"));
        assert!(!is_placeholder_family("Menlo"));
    }

    #[test]
    fn only_absolute_directories_are_used() {
        let dir = |s: &str| absolute(Some(s.into()));
        assert_eq!(
            dir("/home/me/.cache"),
            Some(PathBuf::from("/home/me/.cache"))
        );
        assert_eq!(dir("cache"), None);
        assert_eq!(dir("./cache"), None);
        assert_eq!(dir(""), None);
        assert_eq!(absolute(None), None);
    }

    #[test]
    fn cache_dir_is_named_after_the_app() {
        if let Some(dir) = cache_dir() {
            assert!(dir.ends_with("meltty"));
            assert!(dir.is_absolute());
        }
    }
}
