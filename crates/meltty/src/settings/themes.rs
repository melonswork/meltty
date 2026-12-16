//! The themes the settings window's theme picker offers, with what it
//! shows of each: its family and variant (for grouping), whether it is
//! light or dark (its section) and the colours of its swatch strip.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use meltty_config::theme::file::THEMES_DIR;
use meltty_config::{Appearance, Colors, Rgb};

/// A theme in the picker.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeChoice {
    /// The name the config file uses.
    pub name: String,
    /// The family it is grouped under.
    pub family: String,
    /// Its name within the family.
    pub variant: String,
    /// Whether it is a dark theme.
    pub dark: bool,
    /// The colours of its swatch strip (see [`strip`]).
    pub strip: [Rgb; 8],
    /// The theme file, `None` for a built-in theme.
    pub path: Option<PathBuf>,
}

impl ThemeChoice {
    fn new(name: &str, family: &str, variant: &str, dark: bool, colors: &Colors) -> ThemeChoice {
        ThemeChoice {
            name: name.to_owned(),
            family: family.to_owned(),
            variant: variant.to_owned(),
            dark,
            strip: strip(colors),
            path: None,
        }
    }

    /// Whether `query` (lowercase) finds the theme.
    pub fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || self.name.to_lowercase().contains(query)
            || self.family.to_lowercase().contains(query)
    }
}

/// The colours of a theme's swatch strip: background, foreground, then
/// red, green, yellow, blue, magenta and cyan.
pub fn strip(colors: &Colors) -> [Rgb; 8] {
    let n = &colors.normal;
    [
        colors.background,
        colors.foreground,
        n.red,
        n.green,
        n.yellow,
        n.blue,
        n.magenta,
        n.cyan,
    ]
}

/// Every built-in theme, in the order the picker lists them within a
/// section (light or dark): by family, the family's variants in order.
pub fn choices() -> &'static [ThemeChoice] {
    static CHOICES: OnceLock<Vec<ThemeChoice>> = OnceLock::new();
    CHOICES.get_or_init(|| {
        meltty_config::builtin_themes()
            .iter()
            .filter_map(|info| {
                let colors = meltty_config::builtin_theme(info.name)?;
                let dark = info.appearance == Appearance::Dark;
                Some(ThemeChoice::new(
                    info.name,
                    info.family,
                    info.variant,
                    dark,
                    &colors,
                ))
            })
            .collect()
    })
}

/// The theme files of the themes directory next to the config file at
/// `config` that can be read, by name: the name `theme = "…"` selects
/// them by, or for a file named like a built-in theme (which the name
/// selects) its path, `themes/Nord.toml`. They are read now: call it when
/// the picker opens.
pub fn file_choices(config: &Path) -> Vec<ThemeChoice> {
    let Some(dir) = meltty_config::themes_dir(config) else {
        return Vec::new();
    };
    meltty_config::theme_files(&dir)
        .into_iter()
        .filter_map(|file| {
            let colors = match meltty_config::load_theme_file(&file.path) {
                Ok(colors) => colors,
                Err(e) => {
                    log::debug!("settings: theme file {}: {e}", file.path.display());
                    return None;
                }
            };
            let name = if meltty_config::builtin_theme_info(&file.name).is_some() {
                let file_name = file.path.file_name()?.to_str()?;
                format!("{THEMES_DIR}/{file_name}")
            } else {
                file.name
            };
            let dark = Appearance::of_background(colors.background) == Appearance::Dark;
            let choice = ThemeChoice::new(&name, "", "", dark, &colors);
            Some(ThemeChoice {
                path: Some(file.path),
                ..choice
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_theme_is_offered_with_its_colours() {
        let names: Vec<&str> = meltty_config::builtin_themes()
            .iter()
            .map(|t| t.name)
            .collect();
        let offered: Vec<&str> = choices().iter().map(|c| c.name.as_str()).collect();
        assert_eq!(offered, names);
        for choice in choices() {
            let colors = meltty_config::builtin_theme(&choice.name).unwrap();
            assert_eq!(choice.strip[0], colors.background, "{}", choice.name);
            assert_eq!(choice.strip[1], colors.foreground, "{}", choice.name);
            let info = meltty_config::builtin_theme_info(&choice.name).unwrap();
            assert_eq!(choice.dark, info.appearance == Appearance::Dark);
            assert_eq!(choice.family, info.family);
            assert_eq!(choice.variant, info.variant);
        }
    }

    #[test]
    fn theme_files_are_offered_by_the_name_that_selects_them() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("meltty.toml");
        assert!(file_choices(&config).is_empty(), "no themes directory");
        let themes = dir.path().join(THEMES_DIR);
        std::fs::create_dir(&themes).unwrap();
        let light = meltty_config::builtin_theme("meltty Light").unwrap();
        let ghostty = format!(
            "background = {}\nforeground = {}\n{}",
            light.background,
            light.foreground,
            light
                .normal
                .to_array()
                .iter()
                .chain(&light.bright.to_array())
                .enumerate()
                .map(|(i, c)| format!("palette = {i}={c}\n"))
                .collect::<String>()
        );
        std::fs::write(themes.join("Ember"), &ghostty).unwrap();
        std::fs::write(themes.join("Nord.conf"), &ghostty).unwrap();
        std::fs::write(themes.join("Broken.toml"), "nothing = 1").unwrap();
        let files = file_choices(&config);
        let names: Vec<&str> = files.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Ember", "themes/Nord.conf"]);
        assert!(!files[0].dark);
        assert_eq!(files[0].strip[0], light.background);
        assert_eq!(files[0].path, Some(themes.join("Ember")));
        assert!(choices().iter().all(|c| c.path.is_none()), "built in");
    }

    #[test]
    fn the_search_matches_names_and_families() {
        let dark = choices().iter().find(|c| c.dark).unwrap();
        assert!(dark.matches(""));
        assert!(dark.matches(&dark.family.to_lowercase()));
        assert!(dark.matches(&dark.name.to_lowercase()));
        assert!(!dark.matches("no such theme"));
    }
}
