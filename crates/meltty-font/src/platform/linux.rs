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

/// Families for user interface text (the settings window), in order:
/// the faces GNOME, KDE, Ubuntu and most distributions ship for their
/// interface.
pub(super) const UI_FAMILIES: &[&str] = &[
    "Inter",
    "Cantarell",
    "Adwaita Sans",
    "Noto Sans",
    "Ubuntu",
    "Roboto",
    "Open Sans",
    "DejaVu Sans",
    "Liberation Sans",
    "FreeSans",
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
    let data_home = super::absolute(std::env::var_os("XDG_DATA_HOME"))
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
        let config_home = super::absolute(std::env::var_os("XDG_CONFIG_HOME"))
            .or_else(|| super::home_dir().map(|h| h.join(".config")));
        if let Some(dir) = config_home {
            // Already read if fonts.conf includes it; merge_config skips
            // files it has seen.
            merge(&mut fc, &dir.join("fontconfig/fonts.conf"));
        }
    }
    let monospace = monospace_families(&fc);
    let mut files: Vec<PathBuf> = fc.config_files.into_iter().collect();
    files.sort();
    super::SystemFontConfig {
        dirs: fc.dirs.into_iter().map(|d| d.path).collect(),
        files,
        monospace,
    }
}

/// The families the configuration prefers for `monospace`, most preferred
/// first: those `<match>` rules on `monospace` put in its place or before
/// it (how most user configurations choose a font; `50-user.conf` is read
/// before the system's aliases in `60-latin.conf`), then those of
/// `<alias>` rules, in the order fontconfig reads them. Rules that also
/// test something else (a language, say) are skipped.
fn monospace_families(fc: &fontconfig_parser::FontConfig) -> Vec<String> {
    use fontconfig_parser::{EditMode, Expression, MatchTarget, Property, TestCompare, Value};
    let string = |e: &Expression| match e {
        Expression::Simple(Value::String(s)) => Some(s.trim().to_owned()),
        _ => None,
    };
    let is_monospace =
        |e: &Expression| string(e).is_some_and(|s| s.eq_ignore_ascii_case("monospace"));
    let mut families: Vec<String> = Vec::new();
    for rule in &fc.matches {
        let on_monospace = rule.target == MatchTarget::Pattern
            && !rule.tests.is_empty()
            && rule.tests.iter().all(|t| {
                t.compare == TestCompare::Eq
                    && matches!(&t.value, Property::Family(e) if is_monospace(e))
            });
        if !on_monospace {
            continue;
        }
        for edit in &rule.edits {
            let first = matches!(
                edit.mode,
                EditMode::Assign
                    | EditMode::AssignReplace
                    | EditMode::Prepend
                    | EditMode::PrependFirst
            );
            if let (true, Property::Family(e)) = (first, &edit.value)
                && let Some(name) = string(e)
            {
                families.push(name);
            }
        }
    }
    for alias in &fc.aliases {
        if alias.alias.eq_ignore_ascii_case("monospace") {
            families.extend(
                alias
                    .prefer
                    .iter()
                    .chain(&alias.accept)
                    .chain(&alias.default)
                    .cloned(),
            );
        }
    }
    let mut seen = Vec::with_capacity(families.len());
    families.retain(|f| {
        let new = !f.is_empty() && !seen.contains(f);
        seen.push(f.clone());
        new
    });
    families
}

fn merge(fc: &mut fontconfig_parser::FontConfig, path: &Path) {
    if let Err(e) = fc.merge_config(path) {
        log::debug!("font: cannot read fontconfig file {}: {e}", path.display());
    }
}

/// `$XDG_CACHE_HOME/meltty`, else `~/.cache/meltty`, like the cache
/// directory of the `meltty` binary.
pub(super) fn cache_dir() -> Option<PathBuf> {
    super::absolute(std::env::var_os("XDG_CACHE_HOME"))
        .or_else(|| super::home_dir().map(|h| h.join(".cache")))
        .map(|d| d.join("meltty"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn families(xml: &str) -> Vec<String> {
        let dir = std::env::temp_dir().join(format!("meltty-fc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("{}.conf", xml.len()));
        std::fs::write(&file, xml).unwrap();
        let mut fc = fontconfig_parser::FontConfig::default();
        fc.merge_config(&file).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        monospace_families(&fc)
    }

    #[test]
    fn monospace_comes_from_match_rules_then_aliases() {
        let xml = r#"<?xml version="1.0"?>
            <fontconfig>
              <alias><family>monospace</family>
                <prefer><family>DejaVu Sans Mono</family><family>Fira Code</family></prefer>
                <default><family>Courier</family></default>
              </alias>
              <alias><family>sans-serif</family><prefer><family>Arial</family></prefer></alias>
              <match target="pattern">
                <test qual="any" name="family"><string>monospace</string></test>
                <edit name="family" mode="prepend" binding="strong"><string>Fira Code</string></edit>
              </match>
              <match target="pattern">
                <test name="family"><string>monospace</string></test>
                <test name="lang" compare="contains"><string>ja</string></test>
                <edit name="family" mode="prepend"><string>Noto Sans Mono CJK JP</string></edit>
              </match>
              <match target="pattern">
                <test name="family"><string>monospace</string></test>
                <edit name="family" mode="append"><string>Unifont</string></edit>
              </match>
            </fontconfig>"#;
        assert_eq!(
            families(xml),
            ["Fira Code", "DejaVu Sans Mono", "Courier"].map(String::from)
        );
    }
}
