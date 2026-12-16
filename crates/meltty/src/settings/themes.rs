//! The themes the settings window's theme picker offers, with what it
//! shows of each: its family and variant (for grouping), whether it is
//! light or dark (its section) and the colours of its swatch strip.

use std::sync::OnceLock;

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
    /// The colours of its swatch strip: background, foreground, then
    /// red, green, yellow, blue, magenta and cyan.
    pub strip: [Rgb; 8],
}

impl ThemeChoice {
    fn new(name: &str, family: &str, variant: &str, dark: bool, colors: &Colors) -> ThemeChoice {
        let n = &colors.normal;
        ThemeChoice {
            name: name.to_owned(),
            family: family.to_owned(),
            variant: variant.to_owned(),
            dark,
            strip: [
                colors.background,
                colors.foreground,
                n.red,
                n.green,
                n.yellow,
                n.blue,
                n.magenta,
                n.cyan,
            ],
        }
    }

    /// Whether `query` (lowercase) finds the theme.
    pub fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || self.name.to_lowercase().contains(query)
            || self.family.to_lowercase().contains(query)
    }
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
    fn the_search_matches_names_and_families() {
        let dark = choices().iter().find(|c| c.dark).unwrap();
        assert!(dark.matches(""));
        assert!(dark.matches(&dark.family.to_lowercase()));
        assert!(dark.matches(&dark.name.to_lowercase()));
        assert!(!dark.matches("no such theme"));
    }
}
