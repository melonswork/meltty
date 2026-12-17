//! The rows of the settings pages: which options a page (or a search)
//! shows, how a value reads in its control, and what typed text means.

use meltty_config::Platform;
use meltty_config::options::{Axis, OptionInfo, OptionKind, Page, clean_float, options};
use meltty_input::KeyCombo;

use crate::tabs::title::shortcut_label;

/// A line of a page: a section header or an option.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Item {
    /// A section header (with the page's title in search results).
    Header(Option<Page>, &'static str),
    /// An option, by index in [`options`].
    Row(usize),
}

/// What a page shows: its options under section headers; with a search
/// `query`, the matching options of every page.
pub fn items(page: Page, query: &str) -> Vec<Item> {
    let query = query.trim();
    let mut out = Vec::new();
    let mut last: Option<(Page, &str)> = None;
    for (i, o) in options().iter().enumerate() {
        let shown = if query.is_empty() {
            o.page == page && o.kind != OptionKind::Keybindings
        } else {
            o.matches(query)
        };
        if !shown {
            continue;
        }
        if last != Some((o.page, o.section)) {
            let page = (!query.is_empty()).then_some(o.page);
            out.push(Item::Header(page, o.section));
            last = Some((o.page, o.section));
        }
        out.push(Item::Row(i));
    }
    out
}

/// The pages with options matching `query` (all of them without one).
pub fn pages_matching(query: &str) -> Vec<Page> {
    let query = query.trim();
    Page::ALL
        .into_iter()
        .filter(|p| query.is_empty() || options().iter().any(|o| o.page == *p && o.matches(query)))
        .collect()
}

/// A number as the field shows it: `13`, `0.85`.
pub fn number_text(v: f64) -> String {
    let v = clean_float(v);
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        v.to_string()
    }
}

/// How the value of an option reads in its control.
pub fn value_text(option: &OptionInfo, value: Option<&toml::Value>, platform: Platform) -> String {
    use toml::Value as V;
    match (option.kind, value) {
        (_, None) => String::new(),
        (OptionKind::Choice(choices), Some(V::String(s))) => choices
            .iter()
            .find(|c| c.value == s)
            .map_or_else(|| s.clone(), |c| c.label.to_owned()),
        (OptionKind::KeyCombo, Some(V::String(s))) => match s.parse::<KeyCombo>() {
            Ok(combo) if !s.is_empty() => shortcut_label(&combo, platform),
            _ => s.clone(),
        },
        (_, Some(V::String(s))) => s.clone(),
        (_, Some(V::Float(f))) => number_text(*f),
        (_, Some(V::Integer(i))) => i.to_string(),
        (_, Some(V::Boolean(b))) => b.to_string(),
        (OptionKind::Padding(axis), Some(V::Table(t))) => {
            let key = match axis {
                Axis::X => "x",
                Axis::Y => "y",
            };
            match t.get(key) {
                Some(V::Float(f)) => number_text(*f),
                Some(V::Integer(i)) => i.to_string(),
                _ => String::new(),
            }
        }
        (OptionKind::Table, Some(V::Table(t))) if option.path == "layouts" => {
            count(t.len(), "layout", "layouts")
        }
        (OptionKind::Table, Some(V::Table(t))) => count(t.len(), "entry", "entries"),
        (OptionKind::Table, Some(V::Array(a))) => count(a.len(), "trigger", "triggers"),
        (OptionKind::List { .. }, Some(V::Array(items))) => list_text(items),
        (_, Some(V::Array(items))) => items
            .iter()
            .map(|v| match v {
                V::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect::<Vec<_>>()
            .join(", "),
        (_, Some(other)) => other.to_string(),
    }
}

/// A list as one line: the items joined by `, `. An item that would not
/// read back as itself (it holds a comma, starts with a quote, starts or
/// ends with a space, or is empty) is quoted, with `\"` and `\\` for a
/// quote and a backslash inside.
fn list_text(items: &[toml::Value]) -> String {
    let mut out = String::new();
    for (n, item) in items.iter().enumerate() {
        if n > 0 {
            out.push_str(", ");
        }
        let text = match item {
            toml::Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let quote =
            text.is_empty() || text.contains(',') || text.starts_with('"') || text.trim() != text;
        if quote {
            out.push('"');
            for c in text.chars() {
                if matches!(c, '"' | '\\') {
                    out.push('\\');
                }
                out.push(c);
            }
            out.push('"');
        } else {
            out.push_str(&text);
        }
    }
    out
}

/// The items of a list typed as one line (as [`list_text`] writes it):
/// separated by commas, each trimmed, empty ones left out, unless quoted.
fn parse_list(text: &str) -> Result<Vec<String>, String> {
    let mut items = Vec::new();
    let mut chars = text.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        match chars.peek() {
            None => return Ok(items),
            Some(',') => {
                chars.next();
            }
            Some('"') => {
                chars.next();
                let mut item = String::new();
                loop {
                    match chars.next() {
                        None => return Err("A quote is not closed".to_owned()),
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(c @ ('"' | '\\')) => item.push(c),
                            Some(c) => {
                                item.push('\\');
                                item.push(c);
                            }
                            None => return Err("A quote is not closed".to_owned()),
                        },
                        Some(c) => item.push(c),
                    }
                }
                while chars.next_if(|c| c.is_whitespace()).is_some() {}
                if chars.next().is_some_and(|c| c != ',') {
                    return Err("Expected a comma after a quoted item".to_owned());
                }
                items.push(item);
            }
            Some(_) => {
                let mut item = String::new();
                while let Some(c) = chars.next_if(|c| *c != ',') {
                    item.push(c);
                }
                chars.next();
                items.push(item.trim_end().to_owned());
            }
        }
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    match n {
        0 => "None".to_owned(),
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    }
}

/// What typed `text` means for an option: the value to write (`None`:
/// unset it), or why it cannot be. `padding` is the current padding, for
/// the side not edited.
pub fn parse_input(
    option: &OptionInfo,
    text: &str,
    padding: Option<&toml::Value>,
) -> Result<Option<toml::Value>, String> {
    use toml::Value as V;
    let trimmed = text.trim();
    match option.kind {
        OptionKind::Float { min, max, .. } => {
            let v = parse_number(trimmed)?;
            in_range(v, min, max)?;
            Ok(Some(V::Float(clean_float(v))))
        }
        OptionKind::Int { min, max, .. } => {
            let v: i64 = trimmed
                .replace('_', "")
                .parse()
                .map_err(|_| "Expected a whole number".to_owned())?;
            in_range(v as f64, min as f64, max as f64)?;
            Ok(Some(V::Integer(v)))
        }
        OptionKind::Padding(axis) => {
            let v = parse_number(trimmed)?;
            in_range(v, 0.0, 1000.0)?;
            let side = |key: &str| match padding.and_then(|p| p.get(key)) {
                Some(V::Float(f)) => *f,
                Some(V::Integer(i)) => *i as f64,
                _ => 0.0,
            };
            let (x, y) = match axis {
                Axis::X => (v, side("y")),
                Axis::Y => (side("x"), v),
            };
            let mut table = toml::Table::new();
            table.insert("x".into(), V::Float(clean_float(x)));
            table.insert("y".into(), V::Float(clean_float(y)));
            Ok(Some(V::Table(table)))
        }
        OptionKind::Text { empty_unsets, .. } => {
            if trimmed.is_empty() && empty_unsets {
                Ok(None)
            } else {
                Ok(Some(V::String(text.to_owned())))
            }
        }
        OptionKind::Color { optional } => {
            if trimmed.is_empty() {
                return if optional {
                    Ok(None)
                } else {
                    Err("Expected a colour such as #1e1e2e".to_owned())
                };
            }
            let with_hash = if trimmed.starts_with('#') {
                trimmed.to_owned()
            } else {
                format!("#{trimmed}")
            };
            let rgb: meltty_config::Rgb = with_hash
                .parse()
                .map_err(|_| "Expected a colour such as #1e1e2e".to_owned())?;
            Ok(Some(V::String(rgb.to_string())))
        }
        OptionKind::FontFamily { optional } => {
            if trimmed.is_empty() && optional {
                Ok(None)
            } else if trimmed.is_empty() {
                Err("Expected a font family".to_owned())
            } else {
                Ok(Some(V::String(trimmed.to_owned())))
            }
        }
        OptionKind::Modifiers => Ok(Some(V::String(trimmed.to_lowercase()))),
        OptionKind::KeyCombo => Ok(Some(V::String(trimmed.to_owned()))),
        OptionKind::List { .. } => {
            let items = parse_list(text)?;
            Ok(Some(V::Array(items.into_iter().map(V::String).collect())))
        }
        OptionKind::Bool
        | OptionKind::Choice(_)
        | OptionKind::Theme(_)
        | OptionKind::Table
        | OptionKind::Keybindings => Err("Not edited as text".to_owned()),
    }
}

fn parse_number(text: &str) -> Result<f64, String> {
    text.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| "Expected a number".to_owned())
}

fn in_range(v: f64, min: f64, max: f64) -> Result<(), String> {
    if (min..=max).contains(&v) {
        Ok(())
    } else {
        Err(format!(
            "Between {} and {}",
            number_text(min),
            number_text(max)
        ))
    }
}

/// The value one stepper click away: `up` adds the step; clamped to the
/// range.
pub fn step(option: &OptionInfo, value: Option<&toml::Value>, up: bool) -> Option<toml::Value> {
    use toml::Value as V;
    let current = match value {
        Some(V::Float(f)) => *f,
        Some(V::Integer(i)) => *i as f64,
        _ => return None,
    };
    match option.kind {
        OptionKind::Float { min, max, step } => {
            // Snap to the step grid, so 0.93 + 0.05 is 0.95.
            let at = current / step;
            let next = if up {
                (at + 1e-6).floor() + 1.0
            } else {
                (at - 1e-6).ceil() - 1.0
            };
            Some(V::Float(clean_float(round_to(
                (next * step).clamp(min, max),
                step,
            ))))
        }
        OptionKind::Int { min, max, step } => {
            let next = (current as i64).saturating_add(if up { step } else { -step });
            Some(V::Integer(next.clamp(min, max)))
        }
        _ => None,
    }
}

/// `v` without the binary noise of repeated steps (`0.30000000000000004`).
fn round_to(v: f64, step: f64) -> f64 {
    let decimals = (-step.log10().floor()).max(0.0) as i32 + 1;
    let p = 10f64.powi(decimals);
    (v * p).round() / p
}

#[cfg(test)]
mod tests {
    use meltty_config::options::option;

    use super::*;

    #[test]
    fn every_schema_option_has_a_row_in_the_settings_window() {
        // Without a search: every option is on its page.
        let mut seen = vec![false; options().len()];
        for page in Page::ALL {
            for item in items(page, "") {
                if let Item::Row(i) = item {
                    assert_eq!(options()[i].page, page);
                    seen[i] = true;
                }
            }
        }
        for (i, o) in options().iter().enumerate() {
            let editor = o.kind == OptionKind::Keybindings;
            assert!(seen[i] || editor, "{} is on no page", o.path);
            // And a search for its key finds it.
            let found = items(Page::Appearance, o.path).contains(&Item::Row(i));
            assert!(found, "searching for {} does not find it", o.path);
        }
    }

    #[test]
    fn search_results_are_grouped_under_their_page() {
        let found = items(Page::Appearance, "blink");
        assert_eq!(found[0], Item::Header(Some(Page::Appearance), "Cursor"));
        assert!(found.len() >= 3);
        assert!(items(Page::Appearance, "zzzz").is_empty());
        assert_eq!(
            pages_matching("bell"),
            [Page::Colors, Page::Notifications, Page::Advanced]
        );
        assert_eq!(pages_matching("terminal.bell"), [Page::Notifications]);
        assert_eq!(pages_matching("").len(), Page::ALL.len());
    }

    #[test]
    fn values_read_naturally() {
        use toml::Value as V;
        let size = option("font.size").unwrap();
        assert_eq!(
            value_text(size, Some(&V::Float(13.0)), Platform::MacOs),
            "13"
        );
        let opacity = option("window.opacity").unwrap();
        assert_eq!(
            value_text(opacity, Some(&V::Float(0.85f32 as f64)), Platform::MacOs),
            "0.85"
        );
        let style = option("cursor.style").unwrap();
        assert_eq!(
            value_text(style, Some(&V::String("bar".into())), Platform::MacOs),
            "Bar"
        );
        let hotkey = option("hotkey").unwrap();
        assert_eq!(
            value_text(
                hotkey,
                Some(&V::String("cmd+grave".into())),
                Platform::MacOs
            ),
            "⌘`"
        );
        assert_eq!(
            value_text(hotkey, Some(&V::String(String::new())), Platform::MacOs),
            ""
        );
        let fallback = option("font.fallback").unwrap();
        let list = V::Array(vec![V::String("A".into()), V::String("B C".into())]);
        assert_eq!(value_text(fallback, Some(&list), Platform::Linux), "A, B C");
        let env = option("terminal.env").unwrap();
        assert_eq!(
            value_text(env, Some(&V::Table(toml::Table::new())), Platform::Linux),
            "None"
        );
        let mut padding = toml::Table::new();
        padding.insert("x".into(), V::Float(6.0));
        padding.insert("y".into(), V::Float(4.5));
        let y = option("window.padding.y").unwrap();
        assert_eq!(
            value_text(y, Some(&V::Table(padding)), Platform::Linux),
            "4.5"
        );
        assert_eq!(value_text(size, None, Platform::Linux), "");
    }

    #[test]
    fn typed_text_is_checked() {
        use toml::Value as V;
        let size = option("font.size").unwrap();
        assert_eq!(parse_input(size, " 14 ", None), Ok(Some(V::Float(14.0))));
        assert_eq!(
            parse_input(size, "2", None),
            Err("Between 4 and 256".into())
        );
        assert!(parse_input(size, "big", None).is_err());
        assert!(parse_input(size, "inf", None).is_err());
        let lines = option("terminal.scrollback_lines").unwrap();
        assert_eq!(
            parse_input(lines, "10_000", None),
            Ok(Some(V::Integer(10_000)))
        );
        assert!(parse_input(lines, "1.5", None).is_err());
        let shell = option("terminal.shell").unwrap();
        assert_eq!(parse_input(shell, "  ", None), Ok(None), "empty unsets");
        let color = option("colors.foreground").unwrap();
        assert_eq!(
            parse_input(color, "FFAA00", None),
            Ok(Some(V::String("#ffaa00".into())))
        );
        assert!(parse_input(color, "", None).is_err());
        assert!(parse_input(color, "#zzz", None).is_err());
        let sel = option("colors.selection_foreground").unwrap();
        assert_eq!(parse_input(sel, "", None), Ok(None));
        let features = option("font.features").unwrap();
        assert_eq!(
            parse_input(features, "+ss01, ,-calt", None),
            Ok(Some(V::Array(vec![
                V::String("+ss01".into()),
                V::String("-calt".into())
            ])))
        );
        // Padding: the other side is kept.
        let mut padding = toml::Table::new();
        padding.insert("x".into(), V::Integer(6));
        padding.insert("y".into(), V::Float(4.0));
        let x = option("window.padding.x").unwrap();
        let Ok(Some(V::Table(t))) = parse_input(x, "9", Some(&V::Table(padding))) else {
            panic!();
        };
        assert_eq!(t.get("x"), Some(&V::Float(9.0)));
        assert_eq!(t.get("y"), Some(&V::Float(4.0)));
    }

    #[test]
    fn list_items_with_commas_and_spaces_are_quoted() {
        use toml::Value as V;
        let args = option("terminal.shell_args").unwrap();
        let list =
            |items: &[&str]| V::Array(items.iter().map(|s| V::String((*s).into())).collect());
        let cases: &[(&[&str], &str)] = &[
            (
                &["-c", "exec tmux new -s a,b"],
                r#"-c, "exec tmux new -s a,b""#,
            ),
            (&[" lead", "", "trail "], r#"" lead", "", "trail ""#),
            (&[r#""q"#, r#"--opt="x""#], r#""\"q", --opt="x""#),
            (&[r"C:\dir,x", r"a\b"], r#""C:\\dir,x", a\b"#),
            (&[], ""),
        ];
        for (items, text) in cases {
            let value = list(items);
            assert_eq!(value_text(args, Some(&value), Platform::Linux), *text);
            // What the field shows reads back as the same list.
            assert_eq!(parse_input(args, text, None), Ok(Some(value)), "{text}");
        }
        // Typed by hand.
        assert_eq!(
            parse_input(args, r#"-c, "exec tmux new -s a,b", -x"#, None),
            Ok(Some(list(&["-c", "exec tmux new -s a,b", "-x"])))
        );
        assert_eq!(
            parse_input(args, " a ,, b,", None),
            Ok(Some(list(&["a", "b"])))
        );
        assert!(parse_input(args, r#"-c, "unclosed"#, None).is_err());
        assert!(parse_input(args, r#""a" b"#, None).is_err());
    }

    #[test]
    fn regular_expressions_with_commas_are_quoted() {
        use toml::Value as V;
        let patterns = option("quick_select.patterns").unwrap();
        let list =
            |items: &[&str]| V::Array(items.iter().map(|s| V::String((*s).into())).collect());
        // As the option's description says to type them.
        assert_eq!(
            parse_input(
                patterns,
                r#""[A-Z]{2,5}-\d+", \bTODO\b, "C:\\\\x{1,2}""#,
                None
            ),
            Ok(Some(list(&[r"[A-Z]{2,5}-\d+", r"\bTODO\b", r"C:\\x{1,2}"])))
        );
        // Unquoted, a comma splits it.
        assert_eq!(
            parse_input(patterns, r"\d{2,5}", None),
            Ok(Some(list(&[r"\d{2", "5}"])))
        );
        let value = list(&[r"[A-Z]{2,5}-\d+", r"C:\\x"]);
        let text = value_text(patterns, Some(&value), Platform::Linux);
        assert_eq!(text, r#""[A-Z]{2,5}-\\d+", C:\\x"#);
        assert_eq!(parse_input(patterns, &text, None), Ok(Some(value)));
    }

    #[test]
    fn steppers_snap_to_the_step_and_stay_in_range() {
        use toml::Value as V;
        let opacity = option("window.opacity").unwrap();
        assert_eq!(
            step(opacity, Some(&V::Float(0.93)), true),
            Some(V::Float(0.95))
        );
        assert_eq!(
            step(opacity, Some(&V::Float(0.95)), true),
            Some(V::Float(1.0))
        );
        assert_eq!(
            step(opacity, Some(&V::Float(1.0)), true),
            Some(V::Float(1.0))
        );
        assert_eq!(
            step(opacity, Some(&V::Float(0.3)), false),
            Some(V::Float(0.25))
        );
        let size = option("font.size").unwrap();
        assert_eq!(
            step(size, Some(&V::Float(13.0)), true),
            Some(V::Float(14.0))
        );
        let lines = option("terminal.scrollback_lines").unwrap();
        assert_eq!(
            step(lines, Some(&V::Integer(500)), false),
            Some(V::Integer(0))
        );
        assert_eq!(
            step(lines, Some(&V::Integer(10_000)), true),
            Some(V::Integer(11_000))
        );
        assert_eq!(step(option("font.family").unwrap(), None, true), None);
    }
}
