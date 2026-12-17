//! Keeps `docs/CONFIG.md` in sync with the code: every option is
//! documented in its section with its default, and the keybinding, action
//! and theme tables list exactly what the code has.

use crate::action::{Action, SIMPLE_ACTIONS};
use crate::keybindings::{Binding, common_defaults, format_combo, linux_defaults, macos_defaults};
use crate::keys;
use crate::options;
use crate::platform::Platform;
use crate::schema::{Config, modifiers_to_string};
use crate::theme;
use crate::util::toml_string;

const CONFIG_MD: &str = include_str!("../../../docs/CONFIG.md");

/// `(heading, body)` of every section, at any heading level. Lines in
/// fenced code blocks are never headings.
fn sections() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut in_code = false;
    for line in CONFIG_MD.lines() {
        if line.starts_with("```") {
            in_code = !in_code;
        }
        if !in_code && line.starts_with('#') {
            out.push((
                line.trim_start_matches('#').trim().to_owned(),
                String::new(),
            ));
        } else if let Some((_, body)) = out.last_mut() {
            body.push_str(line);
            body.push('\n');
        }
    }
    out
}

/// The body of the section whose heading names the table `table`
/// (`""` is the top level).
fn table_section(table: &str) -> Option<String> {
    sections()
        .into_iter()
        .find(|(heading, _)| {
            if table.is_empty() {
                heading == "Top-level options"
            } else {
                heading.contains(&format!("`[{table}]`"))
            }
        })
        .map(|(_, body)| body)
}

fn section(heading: &str) -> String {
    sections()
        .into_iter()
        .find(|(h, _)| h == heading)
        .map(|(_, body)| body)
        .unwrap_or_else(|| panic!("no section `{heading}` in CONFIG.md"))
}

/// The table row documenting `key`.
fn row<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let prefix = format!("| `{key}` |");
    body.lines().find(|l| l.starts_with(&prefix))
}

fn table_rows(body: &str) -> usize {
    body.lines().filter(|l| l.starts_with("| `")).count()
}

/// Split an option path into the deepest documented table and the key in
/// it: `window.padding.x` → (`window`, `padding`).
fn documented_in(path: &str) -> Option<(String, String, String)> {
    let segs: Vec<&str> = path.split('.').collect();
    (0..segs.len()).rev().find_map(|n| {
        let table = segs[..n].join(".");
        table_section(&table).map(|body| (table, segs[n].to_owned(), body))
    })
}

#[test]
fn every_option_has_a_row_in_its_section() {
    for option in keys::option_paths() {
        if table_section(&option).is_some() {
            // A table option with its own section ([keybindings]).
            continue;
        }
        let Some((table, key, body)) = documented_in(&option) else {
            panic!("no section for `{option}`");
        };
        assert!(
            row(&body, &key).is_some(),
            "`{option}`: no row for `{key}` in the [{table}] section"
        );
    }
}

/// A default as CONFIG.md writes it in backticks; `None` for arrays and
/// tables.
fn value(v: &toml::Value) -> Option<String> {
    Some(match v {
        toml::Value::Float(f) => {
            let f = *f as f32;
            if f.fract() == 0.0 {
                format!("{f:.1}")
            } else {
                f.to_string()
            }
        }
        toml::Value::String(s) => toml_string(s),
        toml::Value::Integer(i) => i.to_string(),
        toml::Value::Boolean(b) => b.to_string(),
        _ => return None,
    })
}

#[test]
fn documented_defaults_match_the_code() {
    fn walk(platform: Platform, prefix: &str, table: &toml::Table, checked: &mut usize) {
        for (key, v) in table {
            let path = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            if let toml::Value::Table(t) = v {
                walk(platform, &path, t, checked);
                continue;
            }
            let Some(body) = table_section(prefix) else {
                // Inside an inline table such as window.padding.
                continue;
            };
            let mut want = match value(v) {
                Some(want) if !want.contains('|') => want,
                _ => continue,
            };
            let mouse = Config::default_for(platform).mouse;
            let mods = match path.as_str() {
                "mouse.url_modifier" => Some(mouse.url_modifier),
                "mouse.move_pane_modifiers" => Some(mouse.move_pane_modifiers),
                _ => None,
            };
            if let Some(mods) = mods {
                want = toml_string(&modifiers_to_string(mods, platform));
            }
            let row = row(&body, key).unwrap_or_else(|| panic!("no row for `{path}`"));
            assert!(
                row.contains(&format!("`{want}`")),
                "`{path}`: the {platform} default is `{want}`, CONFIG.md says: {row}"
            );
            *checked += 1;
        }
    }

    for platform in Platform::ALL {
        let defaults = toml::Table::try_from(Config::default_for(platform)).unwrap();
        let mut checked = 0;
        walk(platform, "", &defaults, &mut checked);
        assert!(checked > 60, "only {checked} defaults checked");
    }
}

#[test]
fn every_option_with_a_default_per_platform_is_listed_as_one() {
    let mut paths: Vec<&str> = options::options()
        .iter()
        .map(options::OptionInfo::write_path)
        .filter(|path| options::default_differs_by_platform(path))
        .collect();
    paths.dedup();
    assert!(paths.len() >= 7, "{paths:?}");
    // In the table at the end, with both defaults.
    let table = section("Platform differences");
    for path in &paths {
        let row = row(&table, path)
            .unwrap_or_else(|| panic!("`{path}` missing from Platform differences"));
        for platform in Platform::ALL {
            let values = options::OptionValues::new(&Config::default_for(platform), platform);
            let want = values.get(path).and_then(value).expect("a plain value");
            assert!(
                row.contains(&format!("`{want}`")),
                "`{path}`: the {platform} default is `{want}`: {row}"
            );
        }
    }
    // And in the settings window's list of them.
    let list = CONFIG_MD
        .split("\n- ")
        .find(|item| item.contains("a default of their own on each platform"))
        .expect("the settings window's list");
    for path in &paths {
        assert!(
            list.contains(&format!("`{path}`")),
            "`{path}` missing: {list}"
        );
    }
    let count = [
        "", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine", "Ten",
    ];
    let said = count.get(paths.len()).expect("a number word");
    assert!(list.starts_with(said), "{} options: {list}", paths.len());
}

fn binding_row(b: &Binding, platform: Platform) -> String {
    let action = match &b.action {
        Action::GotoTab(_) | Action::SendText(_) => b.action.to_toml(),
        simple => simple.name().to_owned(),
    };
    format!("| `{}` | `{action}` |", format_combo(&b.combo, platform))
}

#[test]
fn default_keybinding_tables_match_the_code() {
    for (heading, bindings, platform) in [
        ("Both platforms", common_defaults(), Platform::Linux),
        ("Linux only", linux_defaults(), Platform::Linux),
        ("macOS only", macos_defaults(), Platform::MacOs),
    ] {
        let body = section(heading);
        for b in &bindings {
            let want = binding_row(b, platform);
            assert!(
                body.lines().any(|l| l.starts_with(&want)),
                "{heading}: missing `{want}`"
            );
        }
        assert_eq!(table_rows(&body), bindings.len(), "{heading}: extra rows");
    }
}

#[test]
fn actions_table_matches_the_code() {
    let body = section("Actions");
    for (name, _, description) in SIMPLE_ACTIONS {
        let row = row(&body, name).unwrap_or_else(|| panic!("action `{name}` missing"));
        assert!(row.contains(description), "`{name}`: {row}");
    }
    for name in ["goto_tab", "send_text"] {
        assert!(row(&body, name).is_some(), "action `{name}` missing");
    }
    assert_eq!(table_rows(&body), Action::all_names().count());
}

#[test]
fn themes_table_matches_the_code() {
    let body = section("Themes");
    let rows: Vec<&str> = body
        .lines()
        .filter(|l| l.starts_with("| "))
        .skip(2)
        .collect();
    let mut families: Vec<&str> = theme::builtin_themes().iter().map(|t| t.family).collect();
    families.dedup();
    assert_eq!(rows.len(), families.len(), "one row per family");
    for (row, family) in rows.iter().zip(&families) {
        let cells: Vec<&str> = row.split('|').map(str::trim).collect();
        assert_eq!(cells.get(1), Some(family), "{row}");
        for t in theme::builtin_themes()
            .iter()
            .filter(|t| t.family == *family)
        {
            let cell = match t.appearance {
                theme::Appearance::Light => cells[2],
                theme::Appearance::Dark => cells[3],
            };
            assert!(
                cell.contains(&format!("`{}`", t.name)),
                "`{}` missing from its {} column: {row}",
                t.name,
                t.appearance.name()
            );
        }
        let listed = row.matches('`').count() / 2;
        let themes = theme::builtin_themes()
            .iter()
            .filter(|t| t.family == *family)
            .count();
        assert_eq!(listed, themes, "extra names: {row}");
    }
}

#[test]
fn theme_aliases_table_matches_the_code() {
    let body = section("Other theme names");
    let rows: Vec<(String, String)> = body
        .lines()
        .filter(|l| l.starts_with("| `"))
        .map(|row| {
            let cells: Vec<&str> = row.split('|').map(str::trim).collect();
            let name = |cell: &str| cell.trim_matches('`').to_owned();
            (name(cells[1]), name(cells[2]))
        })
        .collect();
    let aliases: Vec<(String, String)> = theme::builtin_aliases()
        .map(|(alias, name)| (alias.to_owned(), name.to_owned()))
        .collect();
    assert_eq!(rows, aliases);
}
