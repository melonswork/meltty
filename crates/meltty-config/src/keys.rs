//! The set of keys the schema accepts, taken from the serde derives so it
//! cannot drift from the structs. Used for "did you mean" suggestions on
//! unknown keys and to check that the documentation covers every option.

use serde::Deserialize;
use serde::de::{self, Deserializer, Visitor};

use crate::schema::{
    AnsiColors, Colors, Config, ContextMenuConfig, CursorConfig, FindConfig, FontConfig,
    LinksConfig, MacosConfig, MouseConfig, PaneTitleColors, PanesConfig, ProgressColors,
    QuickSelectConfig, SearchColors, TabBarColors, TabsConfig, TerminalConfig, WindowConfig,
};
use crate::theme;

/// Top-level key of the keybinding table, which the loader handles itself
/// (it is `#[serde(skip)]` in [`Config`]).
pub(crate) const KEYBINDINGS: &str = "keybindings";

/// Top-level key of the named layouts, which the loader reads itself
/// (see [`crate::layouts`]).
pub(crate) const LAYOUTS: &str = "layouts";

/// Tables whose keys are free-form (palette indices, variable names), not
/// options.
#[cfg(test)]
pub(crate) const FREE_FORM_TABLES: &[&str] = &["colors.indexed", "terminal.env"];

/// A deserializer that only records the field list serde passes to
/// `deserialize_struct`, then fails.
struct FieldRecorder<'a>(&'a mut &'static [&'static str]);

impl<'de> Deserializer<'de> for FieldRecorder<'_> {
    type Error = de::value::Error;

    fn deserialize_any<V: Visitor<'de>>(self, _visitor: V) -> Result<V::Value, Self::Error> {
        Err(de::Error::custom("not a struct"))
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        fields: &'static [&'static str],
        _visitor: V,
    ) -> Result<V::Value, Self::Error> {
        *self.0 = fields;
        Err(de::Error::custom("fields recorded"))
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map enum identifier ignored_any
    }
}

/// The field names of a struct deriving `Deserialize`, in declaration
/// order (fields with `#[serde(skip)]` excluded).
fn struct_fields<T: for<'de> Deserialize<'de>>() -> &'static [&'static str] {
    let mut fields: &'static [&'static str] = &[];
    // The recorder always fails after recording, by design.
    let _ = T::deserialize(FieldRecorder(&mut fields));
    fields
}

/// Every table of the schema with the keys it accepts, in documentation
/// order. `""` is the top level.
pub(crate) fn schema_tables() -> Vec<(&'static str, Vec<&'static str>)> {
    let mut top = struct_fields::<Config>().to_vec();
    top.push(LAYOUTS);
    top.push(KEYBINDINGS);
    vec![
        ("", top),
        // `ThemeSetting` has a hand-written deserializer (name or table).
        ("theme", theme::SETTING_KEYS.to_vec()),
        ("font", struct_fields::<FontConfig>().to_vec()),
        ("window", struct_fields::<WindowConfig>().to_vec()),
        // `Padding` has a hand-written deserializer (number or table).
        ("window.padding", vec!["x", "y"]),
        ("tabs", struct_fields::<TabsConfig>().to_vec()),
        ("panes", struct_fields::<PanesConfig>().to_vec()),
        ("colors", struct_fields::<Colors>().to_vec()),
        ("colors.normal", struct_fields::<AnsiColors>().to_vec()),
        ("colors.bright", struct_fields::<AnsiColors>().to_vec()),
        ("colors.tab_bar", struct_fields::<TabBarColors>().to_vec()),
        ("colors.search", struct_fields::<SearchColors>().to_vec()),
        (
            "colors.progress",
            struct_fields::<ProgressColors>().to_vec(),
        ),
        (
            "colors.pane_title",
            struct_fields::<PaneTitleColors>().to_vec(),
        ),
        ("cursor", struct_fields::<CursorConfig>().to_vec()),
        ("terminal", struct_fields::<TerminalConfig>().to_vec()),
        ("mouse", struct_fields::<MouseConfig>().to_vec()),
        ("find", struct_fields::<FindConfig>().to_vec()),
        ("links", struct_fields::<LinksConfig>().to_vec()),
        (
            "context_menu",
            struct_fields::<ContextMenuConfig>().to_vec(),
        ),
        (
            "quick_select",
            struct_fields::<QuickSelectConfig>().to_vec(),
        ),
        ("macos", struct_fields::<MacosConfig>().to_vec()),
    ]
}

/// The keys accepted directly in the table at `path` (dotted, `""` for the
/// top level), or `None` if it is not a schema table.
pub(crate) fn keys_of(path: &str) -> Option<Vec<&'static str>> {
    schema_tables()
        .into_iter()
        .find(|(p, _)| *p == path)
        .map(|(_, keys)| keys)
}

/// Every option as a dotted path (`"font.size"`), in documentation order.
/// Sub-tables of the schema are expanded; free-form tables
/// (`colors.indexed`) and `keybindings` are listed as one option each.
pub(crate) fn option_paths() -> Vec<String> {
    let tables = schema_tables();
    let mut out = Vec::new();
    for (table, keys) in &tables {
        for key in keys {
            let path = if table.is_empty() {
                (*key).to_owned()
            } else {
                format!("{table}.{key}")
            };
            if !tables.iter().any(|(t, _)| *t == path) {
                out.push(path);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Platform;

    #[test]
    fn records_struct_fields_in_order() {
        let fields = struct_fields::<TabsConfig>();
        assert_eq!(
            fields,
            ["visibility", "position", "show_progress", "show_shortcuts"]
        );
        let top = keys_of("").unwrap();
        assert_eq!(top.first(), Some(&"theme"));
        assert!(top.contains(&KEYBINDINGS));
        assert!(keys_of("font").unwrap().contains(&"bold_family"));
        assert_eq!(keys_of("nope"), None);
    }

    /// Every sub-table of the serialized defaults is either a schema table
    /// or a known free-form table, so `schema_tables` is complete.
    #[test]
    fn schema_tables_cover_every_sub_table() {
        fn walk(prefix: &str, table: &toml::Table, out: &mut Vec<String>) {
            for (key, value) in table {
                let path = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                if let toml::Value::Table(t) = value {
                    out.push(path.clone());
                    walk(&path, t, out);
                }
            }
        }
        let mut config = Config::default_for(Platform::Linux);
        config.colors.indexed.insert(16, Default::default());
        config.terminal.env.insert("A".into(), "b".into());
        let value = toml::Table::try_from(&config).unwrap();
        let mut sub_tables = Vec::new();
        walk("", &value, &mut sub_tables);
        let tables = schema_tables();
        for path in sub_tables {
            let free_form = FREE_FORM_TABLES.iter().any(|f| path.starts_with(f));
            assert!(
                free_form || tables.iter().any(|(t, _)| *t == path),
                "`{path}` is missing from schema_tables()"
            );
        }
        // And every listed table exists.
        for (t, keys) in &tables {
            assert!(!keys.is_empty(), "{t}");
        }
    }

    #[test]
    fn option_paths_are_leaves() {
        let paths = option_paths();
        assert!(paths.contains(&"theme.mode".to_owned()));
        assert!(!paths.contains(&"theme".to_owned()));
        assert!(paths.contains(&"font.size".to_owned()));
        assert!(paths.contains(&"window.padding.x".to_owned()));
        assert!(paths.contains(&"colors.normal.red".to_owned()));
        assert!(paths.contains(&"colors.indexed".to_owned()));
        assert!(paths.contains(&"keybindings".to_owned()));
        assert!(!paths.contains(&"colors".to_owned()));
        assert!(!paths.contains(&"window.padding".to_owned()));
    }
}
