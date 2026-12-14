//! Linux (and other freedesktop Unix) defaults.

use std::path::{Path, PathBuf};

use super::CjkLocale;

pub(super) const DEFAULT_SIZE_PT: f32 = 11.0;

/// Linux follows the 96 DPI convention: one point is 96/72 pixels at scale 1.
pub(super) const PIXELS_PER_POINT: f32 = 96.0 / 72.0;

pub(super) const DEFAULT_FAMILIES: &[&str] = &[
    "JetBrains Mono",
    "JetBrainsMono Nerd Font Mono",
    "JetBrainsMono Nerd Font",
    "DejaVu Sans Mono",
    "Noto Sans Mono",
    "Liberation Mono",
    "Ubuntu Mono",
    "Hack",
    "Source Code Pro",
    "Cascadia Mono",
    "Fira Mono",
    "Inconsolata",
];

pub(super) const EMOJI_FAMILIES: &[&str] = &[
    "Noto Color Emoji",
    "Twemoji",
    "Twitter Color Emoji",
    "JoyPixels",
    "EmojiOne",
    "Apple Color Emoji",
];

/// Monospace symbols first (Nerd Font icons, DejaVu's wide coverage), then
/// general symbols, then CJK in locale order, then last-ditch coverage.
pub(super) fn fallback_families(cjk: CjkLocale) -> Vec<&'static str> {
    let mut families = vec![
        "Symbols Nerd Font Mono",
        "Symbols Nerd Font",
        "DejaVu Sans Mono",
        "Noto Sans Mono",
        "Liberation Mono",
        "DejaVu Sans",
        "Noto Sans Symbols",
        "Noto Sans Symbols 2",
        "Noto Sans Math",
    ];
    let han: &[&str] = match cjk {
        CjkLocale::SimplifiedChinese => &[
            "Noto Sans Mono CJK SC",
            "Noto Sans CJK SC",
            "Source Han Sans SC",
        ],
        CjkLocale::TraditionalChinese => &[
            "Noto Sans Mono CJK TC",
            "Noto Sans CJK TC",
            "Source Han Sans TC",
        ],
        CjkLocale::HongKong => &[
            "Noto Sans Mono CJK HK",
            "Noto Sans CJK HK",
            "Source Han Sans HC",
        ],
        CjkLocale::Japanese => &[
            "Noto Sans Mono CJK JP",
            "Noto Sans CJK JP",
            "Source Han Sans",
        ],
        CjkLocale::Korean => &[
            "Noto Sans Mono CJK KR",
            "Noto Sans CJK KR",
            "Source Han Sans K",
        ],
    };
    families.extend_from_slice(han);
    families.extend_from_slice(&[
        "Noto Sans CJK SC",
        "Noto Sans CJK JP",
        "WenQuanYi Zen Hei Mono",
        "WenQuanYi Micro Hei Mono",
        "WenQuanYi Zen Hei",
        "WenQuanYi Micro Hei",
        "Droid Sans Fallback",
        "Noto Sans",
        "FreeMono",
        "FreeSerif",
        "Unifont",
    ]);
    let mut seen = Vec::with_capacity(families.len());
    families.retain(|f| {
        let new = !seen.contains(f);
        seen.push(*f);
        new
    });
    families
}

/// The XDG font directories. fontconfig usually lists exactly these; any
/// extra `<dir>` entries come from [`system_font_config`].
pub(super) fn font_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let home = super::home_dir();
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".local/share")));
    if let Some(dir) = data_home {
        roots.push(dir.join("fonts"));
    }
    if let Some(home) = &home {
        roots.push(home.join(".fonts"));
    }
    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
    for dir in data_dirs.split(':').filter(|d| !d.is_empty()) {
        roots.push(PathBuf::from(dir).join("fonts"));
    }
    roots
}

/// Reads fontconfig's configuration the way fontconfig itself does:
/// `$FONTCONFIG_FILE`, else `/etc/fonts/fonts.conf` (which includes
/// `conf.d` and the user's `~/.config/fontconfig/fonts.conf`).
pub(super) fn system_font_config() -> super::SystemFontConfig {
    let mut fc = fontconfig_parser::FontConfig::default();
    if let Some(file) = std::env::var_os("FONTCONFIG_FILE").filter(|v| !v.is_empty()) {
        merge(&mut fc, Path::new(&file));
    } else {
        merge(&mut fc, Path::new("/etc/fonts/fonts.conf"));
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| super::home_dir().map(|h| h.join(".config")));
        if let Some(dir) = config_home {
            // Already read if fonts.conf includes it; merge_config skips
            // files it has seen.
            merge(&mut fc, &dir.join("fontconfig/fonts.conf"));
        }
    }
    let mut monospace = Vec::new();
    for alias in &fc.aliases {
        if alias.alias.eq_ignore_ascii_case("monospace") {
            for name in alias
                .prefer
                .iter()
                .chain(&alias.accept)
                .chain(&alias.default)
            {
                if !monospace.contains(name) {
                    monospace.push(name.clone());
                }
            }
        }
    }
    let mut files: Vec<PathBuf> = fc.config_files.into_iter().collect();
    files.sort();
    super::SystemFontConfig {
        dirs: fc.dirs.into_iter().map(|d| d.path).collect(),
        files,
        monospace,
    }
}

fn merge(fc: &mut fontconfig_parser::FontConfig, path: &Path) {
    if let Err(e) = fc.merge_config(path) {
        log::debug!("font: cannot read fontconfig file {}: {e}", path.display());
    }
}

pub(super) fn cache_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| super::home_dir().map(|h| h.join(".cache")))
        .map(|d| d.join("meltty"))
}
