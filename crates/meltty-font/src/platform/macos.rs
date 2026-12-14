//! macOS defaults.

use std::path::PathBuf;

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

pub(super) fn font_roots() -> Vec<PathBuf> {
    let mut roots = vec![
        PathBuf::from("/System/Library/Fonts"),
        PathBuf::from("/Library/Fonts"),
        PathBuf::from("/Network/Library/Fonts"),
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
