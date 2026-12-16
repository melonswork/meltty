//! The `theme` option: one theme, or a light and a dark one picked by the
//! system appearance (`theme = { mode = "system", light = "…", dark = "…" }`,
//! as in Zed).

use std::fmt;

use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};

use super::{Appearance, DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME, builtin_theme};
use crate::schema::Colors;

/// Which of the two themes of a [`ThemeSetting::ByAppearance`] is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    /// Follow the system's light or dark appearance, live.
    #[default]
    System,
    /// Always the light theme.
    Light,
    /// Always the dark theme.
    Dark,
}

impl ThemeMode {
    /// Every mode, in documentation order.
    pub const ALL: [ThemeMode; 3] = [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark];

    /// The name in the config: `"system"`, `"light"` or `"dark"`.
    pub fn name(self) -> &'static str {
        match self {
            ThemeMode::System => "system",
            ThemeMode::Light => "light",
            ThemeMode::Dark => "dark",
        }
    }

    /// The mode called `name` in the config.
    pub fn from_name(name: &str) -> Option<ThemeMode> {
        ThemeMode::ALL.into_iter().find(|m| m.name() == name)
    }
}

/// The `theme` option.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeSetting {
    /// `theme = "Nord"`: one theme, whatever the system appearance.
    Single(String),
    /// `theme = { mode = "system", light = "…", dark = "…" }`: a light and
    /// a dark theme, `mode` picks which one is used.
    ByAppearance {
        /// Which theme is used.
        mode: ThemeMode,
        /// The theme for a light appearance.
        light: String,
        /// The theme for a dark appearance.
        dark: String,
    },
}

impl Default for ThemeSetting {
    /// meltty Light and meltty Dark, following the system.
    fn default() -> ThemeSetting {
        ThemeSetting::ByAppearance {
            mode: ThemeMode::System,
            light: DEFAULT_LIGHT_THEME.to_owned(),
            dark: DEFAULT_DARK_THEME.to_owned(),
        }
    }
}

impl ThemeSetting {
    /// Whose theme's colours are in effect while the system appearance is
    /// `system`.
    pub fn appearance(&self, system: Appearance) -> Appearance {
        match self {
            // Both appearances have the same colours.
            ThemeSetting::Single(_) => system,
            ThemeSetting::ByAppearance { mode, .. } => match mode {
                ThemeMode::System => system,
                ThemeMode::Light => Appearance::Light,
                ThemeMode::Dark => Appearance::Dark,
            },
        }
    }

    /// The name of the theme in effect while the system appearance is
    /// `system`.
    pub fn active(&self, system: Appearance) -> &str {
        match self {
            ThemeSetting::Single(name) => name,
            ThemeSetting::ByAppearance { light, dark, .. } => match self.appearance(system) {
                Appearance::Light => light,
                Appearance::Dark => dark,
            },
        }
    }

    /// Whether the system appearance decides the colours.
    pub fn follows_system(&self) -> bool {
        matches!(
            self,
            ThemeSetting::ByAppearance {
                mode: ThemeMode::System,
                ..
            }
        )
    }
}

impl fmt::Display for ThemeSetting {
    /// `Nord`, or `meltty Light / meltty Dark (system)`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ThemeSetting::Single(name) => f.write_str(name),
            ThemeSetting::ByAppearance { mode, light, dark } => {
                write!(f, "{light} / {dark} ({})", mode.name())
            }
        }
    }
}

impl Serialize for ThemeSetting {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            ThemeSetting::Single(name) => serializer.serialize_str(name),
            ThemeSetting::ByAppearance { mode, light, dark } => {
                let mut map = serializer.serialize_map(Some(3))?;
                map.serialize_entry("mode", mode)?;
                map.serialize_entry("light", light)?;
                map.serialize_entry("dark", dark)?;
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for ThemeSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<ThemeSetting, D::Error> {
        struct SettingVisitor;

        impl<'de> Visitor<'de> for SettingVisitor {
            type Value = ThemeSetting;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a theme name or a table { mode = …, light = …, dark = … }")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<ThemeSetting, E> {
                Ok(ThemeSetting::Single(v.to_owned()))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<ThemeSetting, A::Error> {
                let (mut mode, mut light, mut dark) = (None, None, None);
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "mode" => mode = Some(map.next_value()?),
                        "light" => light = Some(map.next_value()?),
                        "dark" => dark = Some(map.next_value()?),
                        other => return Err(de::Error::unknown_field(other, KEYS)),
                    }
                }
                Ok(ThemeSetting::ByAppearance {
                    mode: mode.unwrap_or_default(),
                    light: light.unwrap_or_else(|| DEFAULT_LIGHT_THEME.to_owned()),
                    dark: dark.unwrap_or_else(|| DEFAULT_DARK_THEME.to_owned()),
                })
            }
        }

        deserializer.deserialize_any(SettingVisitor)
    }
}

/// The keys of `theme = { … }`.
pub(crate) const KEYS: &[&str] = &["mode", "light", "dark"];

/// The colours for each appearance, `[colors]` applied:
/// [`Config::colors`](crate::Config::colors) is one of them.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeColors {
    /// For a light appearance.
    pub light: Colors,
    /// For a dark appearance.
    pub dark: Colors,
}

impl ThemeColors {
    /// The colours for `appearance`.
    pub fn get(&self, appearance: Appearance) -> &Colors {
        match appearance {
            Appearance::Light => &self.light,
            Appearance::Dark => &self.dark,
        }
    }

    /// The same colours for both appearances.
    pub fn both(colors: Colors) -> ThemeColors {
        ThemeColors {
            light: colors.clone(),
            dark: colors,
        }
    }
}

impl Default for ThemeColors {
    /// meltty Light and meltty Dark.
    fn default() -> ThemeColors {
        // Invariant: the default themes are built in (tested in `theme`).
        let light = builtin_theme(DEFAULT_LIGHT_THEME).expect("default light theme exists");
        ThemeColors {
            light,
            dark: Colors::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_pick_a_theme() {
        let both = |mode| ThemeSetting::ByAppearance {
            mode,
            light: "Day".into(),
            dark: "Night".into(),
        };
        let system = both(ThemeMode::System);
        assert_eq!(system.active(Appearance::Light), "Day");
        assert_eq!(system.active(Appearance::Dark), "Night");
        assert!(system.follows_system());
        let light = both(ThemeMode::Light);
        assert_eq!(light.active(Appearance::Dark), "Day");
        assert_eq!(light.appearance(Appearance::Dark), Appearance::Light);
        assert!(!light.follows_system());
        let dark = both(ThemeMode::Dark);
        assert_eq!(dark.active(Appearance::Light), "Night");
        let single = ThemeSetting::Single("Nord".into());
        assert_eq!(single.active(Appearance::Light), "Nord");
        assert!(!single.follows_system());
        assert_eq!(ThemeMode::from_name("dark"), Some(ThemeMode::Dark));
        assert_eq!(ThemeMode::from_name("Dark"), None);
    }

    #[test]
    fn serializes_as_a_name_or_a_table() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct T {
            theme: ThemeSetting,
        }
        let single = T {
            theme: ThemeSetting::Single("Nord".into()),
        };
        let text = toml::to_string(&single).unwrap();
        assert_eq!(text, "theme = \"Nord\"\n");
        assert_eq!(toml::from_str::<T>(&text).unwrap(), single);

        let default = T {
            theme: ThemeSetting::default(),
        };
        let text = toml::to_string(&default).unwrap();
        assert_eq!(toml::from_str::<T>(&text).unwrap(), default);
        let partial: T = toml::from_str("theme = { dark = \"Nord\" }").unwrap();
        assert_eq!(
            partial.theme,
            ThemeSetting::ByAppearance {
                mode: ThemeMode::System,
                light: DEFAULT_LIGHT_THEME.into(),
                dark: "Nord".into(),
            }
        );
        assert!(toml::from_str::<T>("theme = { tone = \"dark\" }").is_err());
        assert!(toml::from_str::<T>("theme = { mode = \"dusk\" }").is_err());
        assert_eq!(
            ThemeSetting::default().to_string(),
            "meltty Light / meltty Dark (system)"
        );
    }

    #[test]
    fn default_colours_are_meltty_s() {
        let colors = ThemeColors::default();
        assert_eq!(colors.light, builtin_theme(DEFAULT_LIGHT_THEME).unwrap());
        assert_eq!(colors.dark, builtin_theme(DEFAULT_DARK_THEME).unwrap());
        assert_eq!(colors.get(Appearance::Light), &colors.light);
    }
}
