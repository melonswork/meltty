//! macOS defaults.

use std::path::PathBuf;

use super::CjkLocale;

pub(super) const DEFAULT_SIZE_PT: f32 = 13.0;

/// One point is one logical pixel on macOS.
pub(super) const PIXELS_PER_POINT: f32 = 1.0;

pub(super) const DEFAULT_FAMILIES: &[&str] = &[
    "JetBrains Mono",
    "JetBrainsMono Nerd Font Mono",
    "JetBrainsMono Nerd Font",
    "SF Mono",
    "Menlo",
    "Monaco",
];

pub(super) const EMOJI_FAMILIES: &[&str] = &["Apple Color Emoji"];

/// Monospace symbols first (Nerd Font icons, Menlo's wide Unicode
/// coverage), then general symbols, then CJK in locale order, then the
/// wide-coverage system fonts.
pub(super) fn fallback_families(cjk: CjkLocale) -> Vec<&'static str> {
    let mut families = vec![
        "Symbols Nerd Font Mono",
        "Symbols Nerd Font",
        "Menlo",
        "SF Mono",
        "Apple Symbols",
        "STIX Two Math",
    ];
    let han: &[&str] = match cjk {
        CjkLocale::SimplifiedChinese => &["PingFang SC", "Hiragino Sans GB", "Hiragino Sans"],
        CjkLocale::TraditionalChinese => &["PingFang TC", "PingFang HK", "Hiragino Sans"],
        CjkLocale::HongKong => &["PingFang HK", "PingFang TC", "Hiragino Sans"],
        CjkLocale::Japanese => &["Hiragino Sans", "Hiragino Kaku Gothic ProN", "PingFang SC"],
        CjkLocale::Korean => &["Apple SD Gothic Neo", "PingFang SC", "Hiragino Sans"],
    };
    families.extend_from_slice(han);
    families.extend_from_slice(&[
        "PingFang SC",
        "Hiragino Sans",
        "Apple SD Gothic Neo",
        "Arial Unicode MS",
        "Geneva",
        "Lucida Grande",
    ]);
    dedup(families)
}

fn dedup(mut families: Vec<&'static str>) -> Vec<&'static str> {
    let mut seen = Vec::with_capacity(families.len());
    families.retain(|f| {
        let new = !seen.contains(f);
        seen.push(*f);
        new
    });
    families
}

/// The PingFang CJK fonts live outside the public font directories.
const RESERVED_FONTS: &str =
    "/System/Library/PrivateFrameworks/FontServices.framework/Versions/A/Resources/Reserved";

pub(super) fn font_roots() -> Vec<PathBuf> {
    let mut roots = vec![
        PathBuf::from("/System/Library/Fonts"),
        PathBuf::from("/Library/Fonts"),
        PathBuf::from("/Network/Library/Fonts"),
        PathBuf::from(RESERVED_FONTS),
    ];
    if let Some(home) = super::home_dir() {
        roots.push(home.join("Library/Fonts"));
    }
    // Fonts the system downloads on demand (Font Book "Download").
    if let Ok(entries) = std::fs::read_dir("/System/Library/AssetsV2") {
        let mut assets: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("com_apple_MobileAsset_Font")
            })
            .map(|e| e.path())
            .collect();
        assets.sort();
        roots.extend(assets);
    }
    roots
}

/// macOS has no font configuration beyond the font directories.
pub(super) fn system_font_config() -> super::SystemFontConfig {
    super::SystemFontConfig::default()
}

pub(super) fn cache_dir() -> Option<PathBuf> {
    super::home_dir().map(|h| h.join("Library/Caches/meltty"))
}
