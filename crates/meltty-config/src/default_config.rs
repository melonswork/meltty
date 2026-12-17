//! The commented example config: every option with its default value.
//!
//! The text comes from `default_config.toml` in this directory, with the
//! few platform-dependent defaults, the theme and action lists and the
//! default keybindings filled in. Tests keep it in sync with
//! [`Config::default_for`]: uncommented, it must load without diagnostics
//! into exactly the defaults, and it must mention every option.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::Path;

use crate::action::{Action, SIMPLE_ACTIONS};
use crate::keybindings::{Binding, common_defaults, format_combo, linux_defaults, macos_defaults};
use crate::platform::Platform;
use crate::schema::{Config, modifiers_to_string};
use crate::theme::{self, Appearance};
use crate::util::toml_string;

const TEMPLATE: &str = include_str!("default_config.toml");

/// Width that generated comment lists are wrapped to.
const WRAP: usize = 76;

/// The example config for the current platform. See
/// [`default_config_toml_for`].
pub fn default_config_toml() -> String {
    default_config_toml_for(Platform::current())
}

/// A fully commented config file listing every option with its default on
/// `platform`, ready to be written to a new config file (the
/// `open_config_file` action creates the file with it).
pub fn default_config_toml_for(platform: Platform) -> String {
    let defaults = Config::default_for(platform);
    let actions: Vec<_> = SIMPLE_ACTIONS
        .iter()
        .map(|(name, _, _)| *name)
        .chain(["send_text", "goto_tab"])
        .collect();
    TEMPLATE
        .replace("@THEMES@", &theme_lines())
        .replace("@ACTIONS@", &wrap_list("#   ", "#   ", &actions))
        .replace("@FONT_FAMILY@", &toml_string(&defaults.font.family))
        .replace("@FONT_SIZE@", &float(defaults.font.size))
        .replace(
            "@COPY_ON_SELECT@",
            &defaults.mouse.copy_on_select.to_string(),
        )
        .replace(
            "@URL_MODIFIER@",
            &toml_string(&modifiers_to_string(defaults.mouse.url_modifier, platform)),
        )
        .replace(
            "@MOVE_PANE_MODIFIERS@",
            &toml_string(&modifiers_to_string(
                defaults.mouse.move_pane_modifiers,
                platform,
            )),
        )
        .replace(
            "@SHOW_SHORTCUTS@",
            &defaults.tabs.show_shortcuts.to_string(),
        )
        .replace(
            "@DECORATIONS@",
            &toml_string(defaults.window.decorations.name()),
        )
        .replace("@PLATFORM@", platform.name())
        .replace("@KEYBINDINGS@", &keybinding_lines(platform))
}

/// Create the config file at `path` with [`default_config_toml_for`] if it
/// does not exist, creating missing parent directories. Never overwrites
/// anything (not even through a dangling symlink): returns `Ok(false)` when
/// `path` already exists. Meant for the `open_config_file` action.
pub fn create_config_file(path: &Path, platform: Platform) -> io::Result<bool> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(mut file) => {
            file.write_all(default_config_toml_for(platform).as_bytes())?;
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

/// `13.0`, `0.5`: always with a decimal point, so it reads as a float.
fn float(v: f32) -> String {
    if v.fract() == 0.0 {
        format!("{v:.1}")
    } else {
        v.to_string()
    }
}

/// Comma-separated `items` as comment lines of at most [`WRAP`] columns.
fn wrap_list(first: &str, rest: &str, items: &[&str]) -> String {
    let pieces: Vec<String> = items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let sep = if i + 1 == items.len() { "" } else { "," };
            format!("{item}{sep}")
        })
        .collect();
    wrap_words(first, rest, &pieces)
}

/// The built-in themes, one family per line (wrapped): `#   Family: light
/// themes | dark themes`.
fn theme_lines() -> String {
    let themes = theme::builtin_themes();
    let mut lines = Vec::new();
    let mut i = 0;
    while i < themes.len() {
        let family = themes[i].family;
        let end = themes[i..]
            .iter()
            .position(|t| t.family != family)
            .map_or(themes.len(), |n| i + n);
        let group = &themes[i..end];
        let names = |appearance| -> Vec<&str> {
            group
                .iter()
                .filter(|t| t.appearance == appearance)
                .map(|t| t.name)
                .collect()
        };
        let (light, dark) = (names(Appearance::Light), names(Appearance::Dark));
        let mut pieces: Vec<String> = Vec::new();
        for (n, side) in [light, dark].iter().enumerate() {
            if n == 1 {
                pieces.push("|".to_owned());
            }
            if side.is_empty() {
                pieces.push("-".to_owned());
            }
            for (k, name) in side.iter().enumerate() {
                let sep = if k + 1 == side.len() { "" } else { "," };
                pieces.push(format!("{name}{sep}"));
            }
        }
        lines.push(wrap_words(&format!("#   {family}: "), "#       ", &pieces));
        i = end;
    }
    lines.join("\n")
}

/// `pieces` joined by spaces as comment lines of at most [`WRAP`]
/// columns, the first starting with `first`, the others with `rest`.
fn wrap_words(first: &str, rest: &str, pieces: &[String]) -> String {
    let mut out = String::new();
    let mut line = first.to_owned();
    let mut fresh = true;
    for piece in pieces {
        if !fresh && line.chars().count() + 1 + piece.chars().count() > WRAP {
            out.push_str(&line);
            out.push('\n');
            line = rest.to_owned();
            fresh = true;
        }
        if !fresh {
            line.push(' ');
        }
        line.push_str(piece);
        fresh = false;
    }
    out.push_str(&line);
    out
}

/// What the default `send_text` bindings type, for a trailing comment.
fn text_description(text: &str) -> Option<&'static str> {
    Some(match text {
        "\u{1b}b" => "Esc b: word back",
        "\u{1b}f" => "Esc f: word forward",
        "\u{1b}\u{7f}" => "Esc Backspace: delete word back",
        "\u{15}" => "Ctrl-U: delete to start of line",
        "\u{1b}d" => "Esc d: delete word forward",
        _ => return None,
    })
}

/// The default keybindings of `platform` as commented TOML entries.
fn keybinding_lines(platform: Platform) -> String {
    let (own, heading) = match platform {
        Platform::MacOs => (
            macos_defaults(),
            "# macOS only: natural text editing and iTerm2 shortcuts.",
        ),
        Platform::Linux => (
            linux_defaults(),
            "# Linux only: Terminator's pane focus and the rest of its shortcuts.",
        ),
    };
    let entry = |b: &Binding| {
        format!(
            "{} = {}",
            toml_string(&format_combo(&b.combo, platform)),
            b.action.to_toml()
        )
    };
    let width = common_defaults()
        .iter()
        .chain(&own)
        .map(|b| entry(b).chars().count())
        .max()
        .unwrap_or(0);
    let line = |b: &Binding| {
        let text = entry(b);
        let desc = match &b.action {
            Action::SendText(s) => text_description(s),
            Action::LineStart => Some("Ctrl-A; Home in full-screen programs"),
            Action::LineEnd => Some("Ctrl-E; End in full-screen programs"),
            _ => None,
        };
        match desc {
            Some(desc) => format!("# {text:<width$}  # {desc}"),
            None => format!("# {text}"),
        }
    };
    let mut lines: Vec<String> = common_defaults().iter().map(line).collect();
    lines.push("#".to_owned());
    lines.push(heading.to_owned());
    lines.extend(own.iter().map(line));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::keys;
    use crate::load::parse_for;

    /// A line of the example that is an option (or table header) once its
    /// leading `# ` is removed: `key = …`, `"combo" = …` or `[table]`.
    fn option_line(line: &str) -> Option<&str> {
        let rest = line.strip_prefix("# ")?;
        if rest.starts_with('[') {
            return Some(rest);
        }
        let key_end = if let Some(quoted) = rest.strip_prefix('"') {
            quoted.find('"').map(|i| i + 2)
        } else {
            rest.find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
        };
        key_end
            .filter(|&i| i > 0 && rest[i..].starts_with(" = "))
            .map(|_| rest)
    }

    /// An `# e.g. key = value` example line, as `key = value`.
    fn example_line(line: &str) -> Option<&str> {
        line.strip_prefix("# e.g. ")
    }

    /// The example with every option line uncommented.
    fn uncomment(text: &str) -> String {
        text.lines()
            .filter_map(option_line)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// `(table, line)` for every option and example line, `table` being
    /// the dotted name of the enclosing `[table]` (`""` at the top).
    fn lines_by_table(text: &str) -> Vec<(String, String, bool)> {
        let mut table = String::new();
        let mut out = Vec::new();
        for line in text.lines() {
            if let Some(opt) = option_line(line) {
                if let Some(header) = opt.strip_prefix('[') {
                    table = header.trim_end_matches(']').to_owned();
                } else {
                    out.push((table.clone(), opt.to_owned(), false));
                }
            } else if let Some(example) = example_line(line) {
                out.push((table.clone(), example.to_owned(), true));
            }
        }
        out
    }

    fn line_key(line: &str) -> &str {
        line.split(" = ").next().unwrap_or_default()
    }

    #[test]
    fn uncommented_example_is_exactly_the_defaults() {
        for platform in Platform::ALL {
            let text = uncomment(&default_config_toml_for(platform));
            let loaded = parse_for(&text, platform).unwrap_or_else(|e| panic!("{platform}: {e}"));
            assert_eq!(loaded.diagnostics, [], "{platform}");
            let mut want = Config::default_for(platform);
            // The [colors] values are meltty Dark's; uncommented, they
            // apply in the light appearance too.
            want.theme_colors.light = want.theme_colors.dark.clone();
            assert_eq!(loaded.config, want, "{platform}");
        }
    }

    #[test]
    fn examples_are_valid() {
        for platform in Platform::ALL {
            let text = default_config_toml_for(platform);
            let examples: Vec<_> = lines_by_table(&text)
                .into_iter()
                .filter(|(_, _, example)| *example)
                .collect();
            assert!(examples.len() >= 8);
            for (table, line, _) in examples {
                let doc = if table.is_empty() {
                    line.clone()
                } else {
                    format!("[{table}]\n{line}")
                };
                let loaded = parse_for(&doc, platform).unwrap();
                assert_eq!(loaded.diagnostics, [], "{doc}");
                assert_ne!(loaded.config, Config::default_for(platform), "{doc}");
            }
        }
    }

    #[test]
    fn documents_every_option() {
        let text = default_config_toml_for(Platform::MacOs);
        let documented: BTreeSet<String> = lines_by_table(&text)
            .into_iter()
            .map(|(table, line, _)| {
                let key = line_key(&line).to_owned();
                if table.is_empty() {
                    key
                } else {
                    format!("{table}.{key}")
                }
            })
            .collect();
        for option in keys::option_paths() {
            let covered = documented.iter().any(|d| {
                *d == option
                    // An inline table (padding = { x = …, y = … }).
                    || option.starts_with(&format!("{d}."))
                    // Entries of a table option ([keybindings] "cmd+d" = …).
                    || d.starts_with(&format!("{option}."))
            });
            assert!(covered, "`{option}` is not in default_config.toml");
        }
    }

    #[test]
    fn options_appear_once_and_exist() {
        let text = default_config_toml_for(Platform::Linux);
        let mut seen = BTreeSet::new();
        for (table, line, example) in lines_by_table(&text) {
            if table.starts_with("keybindings") {
                continue;
            }
            let key = line_key(&line);
            assert!(
                example || seen.insert(format!("{table}.{key}")),
                "{table}.{key} is documented twice"
            );
            let known = keys::keys_of(&table).unwrap_or_default();
            assert!(known.contains(&key), "{table}.{key} is not an option");
        }
    }

    #[test]
    fn lists_the_platform_defaults() {
        let mac = default_config_toml_for(Platform::MacOs);
        assert!(mac.contains("# family = \"Menlo\"\n"));
        assert!(mac.contains("# size = 13.0\n"));
        assert!(mac.contains("# url_modifier = \"cmd\"\n"));
        assert!(mac.contains("# move_pane_modifiers = \"cmd+alt+shift\"\n"));
        assert!(mac.contains("# copy_on_select = true\n"));
        assert!(mac.contains("# \"cmd+d\" = \"split_right\"\n"));
        assert!(mac.contains("# \"cmd+1\" = { goto_tab = 1 }\n"));
        assert!(mac.contains("# \"alt+left\" = { send_text = \"\\u001bb\" }"));
        assert!(mac.contains("# Esc b: word back"));
        assert!(mac.contains("The defaults on macOS:"));
        let linux = default_config_toml_for(Platform::Linux);
        assert!(linux.contains("# family = \"monospace\"\n"));
        assert!(linux.contains("# url_modifier = \"ctrl\"\n"));
        assert!(linux.contains("# move_pane_modifiers = \"ctrl+alt+shift\"\n"));
        assert!(linux.contains("# \"alt+left\" = \"focus_pane_left\"\n"));
        assert!(!linux.lines().any(|l| l.starts_with("# \"cmd+")));
        assert_eq!(
            default_config_toml(),
            default_config_toml_for(Platform::current())
        );
    }

    #[test]
    fn lists_every_theme_and_action() {
        let text = default_config_toml_for(Platform::Linux);
        for t in theme::builtin_themes() {
            let name = t.name;
            assert!(text.contains(name), "theme {name}");
        }
        for name in Action::all_names() {
            assert!(text.contains(&format!(" {name}")), "action {name}");
        }
    }

    #[test]
    fn is_tidy() {
        for platform in Platform::ALL {
            let text = default_config_toml_for(platform);
            assert!(!text.contains('@'), "unfilled placeholder");
            for line in text.lines() {
                assert!(
                    line.chars().count() <= 90,
                    "line too long ({}): {line}",
                    line.chars().count()
                );
                assert_eq!(line.trim_end(), line, "trailing space: {line:?}");
                assert!(
                    line.is_empty() || line.starts_with('#'),
                    "not a comment: {line}"
                );
            }
            assert!(text.ends_with('\n'));
        }
    }

    #[test]
    fn wrap_list_wraps() {
        let items = ["aaaa"; 30];
        let text = wrap_list("# X: ", "#   ", &items);
        assert!(text.lines().count() > 1);
        assert!(text.lines().all(|l| l.len() <= WRAP));
        assert!(text.ends_with("aaaa"));
        assert_eq!(wrap_list("# ", "# ", &["a", "b"]), "# a, b");
    }

    #[test]
    fn creates_a_missing_config_file_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config/meltty/meltty.toml");
        assert!(create_config_file(&path, Platform::MacOs).unwrap());
        let loaded = crate::load::load_for(&path, Platform::MacOs).unwrap();
        assert_eq!(loaded, crate::load::LoadedConfig::defaults(Platform::MacOs));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            default_config_toml_for(Platform::MacOs)
        );

        fs::write(&path, "theme = \"nord\"\n").unwrap();
        assert!(!create_config_file(&path, Platform::MacOs).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), "theme = \"nord\"\n");
    }

    #[cfg(unix)]
    #[test]
    fn does_not_write_through_a_dangling_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meltty.toml");
        let target = dir.path().join("elsewhere.toml");
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(!create_config_file(&path, Platform::Linux).unwrap());
        assert!(!target.exists());
    }

    #[test]
    fn floats_keep_a_decimal_point() {
        assert_eq!(float(13.0), "13.0");
        assert_eq!(float(0.5), "0.5");
    }
}
