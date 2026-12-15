//! Small helpers shared by the parsers: "did you mean" suggestions and
//! TOML string quoting.

use std::fmt::Write as _;

/// Edit distance between two short strings, by `char`: insertions,
/// deletions, substitutions and transpositions of adjacent characters
/// (`cpoy` → `copy`) each cost 1 (optimal string alignment distance).
pub(crate) fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    // Rows i-2, i-1 and i of the distance matrix.
    let mut before: Vec<usize> = vec![0; b.len() + 1];
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut d = (prev[j - 1] + cost).min(prev[j] + 1).min(cur[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d = d.min(before[j - 2] + 1);
            }
            cur[j] = d;
        }
        std::mem::swap(&mut before, &mut prev);
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// The candidate closest to `input`, if it is close enough to be a likely
/// typo (at most a third of the input's length, minimum 1, maximum 3 edits).
pub(crate) fn suggest<'a>(
    input: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    let limit = (input.chars().count() / 3).clamp(1, 3);
    candidates
        .into_iter()
        .map(|c| (edit_distance(input, c), c))
        .filter(|&(d, _)| d <= limit)
        .min_by_key(|&(d, _)| d)
        .map(|(_, c)| c)
}

/// `" (did you mean `x`?)"` or an empty string.
pub(crate) fn did_you_mean<'a>(
    input: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> String {
    match suggest(input, candidates) {
        Some(s) => format!(" (did you mean `{s}`?)"),
        None => String::new(),
    }
}

/// [`did_you_mean`] for names that are matched without regard to case:
/// the suggestion is the candidate as written.
pub(crate) fn did_you_mean_ignoring_case<'a>(
    input: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> String {
    let candidates: Vec<(String, &str)> = candidates
        .into_iter()
        .map(|c| (c.to_lowercase(), c))
        .collect();
    let input = input.to_lowercase();
    let found = suggest(&input, candidates.iter().map(|(lower, _)| lower.as_str()));
    match found.and_then(|lower| candidates.iter().find(|(l, _)| l == lower)) {
        Some((_, c)) => format!(" (did you mean `{c}`?)"),
        None => String::new(),
    }
}

/// Quote a string as a TOML basic string, escaping quotes, backslashes and
/// control characters (`"\u001bb"` for ESC b).
pub(crate) fn toml_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => {
                // Writing to a String cannot fail.
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_distance_basics() {
        assert_eq!(edit_distance("", ""), 0);
        assert_eq!(edit_distance("abc", ""), 3);
        assert_eq!(edit_distance("kitten", "sitting"), 3);
        assert_eq!(edit_distance("split_rigth", "split_right"), 1);
        assert_eq!(edit_distance("cpoy", "copy"), 1);
        assert_eq!(edit_distance("ab", "ba"), 1);
        assert_eq!(edit_distance("abc", "ca"), 3);
        assert_eq!(edit_distance("ż", "z"), 1);
    }

    #[test]
    fn suggests_close_names_only() {
        let names = ["split_right", "split_down", "new_tab"];
        assert_eq!(suggest("split_rigt", names), Some("split_right"));
        assert_eq!(suggest("new_tba", names), Some("new_tab"));
        assert_eq!(suggest("cpoy", ["copy", "paste"]), Some("copy"));
        assert_eq!(suggest("quit", names), None);
        assert_eq!(did_you_mean("quit", names), "");
        assert_eq!(
            did_you_mean("new_tabs", names),
            " (did you mean `new_tab`?)"
        );
    }

    #[test]
    fn quotes_toml_strings() {
        assert_eq!(toml_string("plain"), "\"plain\"");
        assert_eq!(toml_string("\u{1b}b"), "\"\\u001bb\"");
        assert_eq!(toml_string("\u{7f}"), "\"\\u007f\"");
        assert_eq!(toml_string("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
    }
}
