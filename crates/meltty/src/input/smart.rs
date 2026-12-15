//! Smart selection: what a double click selects.
//!
//! A double click selects the unit under the pointer, trying in turn:
//!
//! 1. a URL (the terminal's [`url_at`](Terminal::url_at)),
//! 2. an email address (`name@example.com`),
//! 3. a quoted string (`"…"`, `'…'` or `` `…` ``): its contents when the
//!    click is inside, the quotes too when it is on one of them,
//! 4. a file path (a run of path characters with a `/` in it, such as
//!    `~/src/main.rs:12`),
//!
//! and falls back to the terminal's word selection (which stops at
//! `mouse.word_separators`). The text searched is the logical line around
//! the click (soft-wrapped rows joined), at most [`MAX_ROWS`] rows each
//! way.

use std::ops::Range;

use meltty_term::{CellFlags, Grid, Point, Terminal};

/// Rows looked at around a double click, in each direction.
pub const MAX_ROWS: u64 = 32;

/// The unit a double click at `point` selects (first and last cell), or
/// `None` for an ordinary word.
pub fn unit_at(term: &Terminal, point: Point) -> Option<(Point, Point)> {
    if let Some(url) = term.url_at(point) {
        return Some((url.start, url.end));
    }
    let grid = term.grid();
    let line = LineText::around(grid, point.line);
    let at = line.offset_of(point)?;
    let range = text_unit(&line.text, at)?;
    line.points(grid, range)
}

/// The byte range of the email address, quoted string or path around
/// byte `at` of `text` (in that order of preference).
pub fn text_unit(text: &str, at: usize) -> Option<Range<usize>> {
    if !text.is_char_boundary(at) || at >= text.len() {
        return None;
    }
    email(text, at)
        .or_else(|| quoted(text, at))
        .or_else(|| path(text, at))
}

/// The run of characters accepted by `keep` around byte `at`.
fn run(text: &str, at: usize, keep: impl Fn(char) -> bool) -> Range<usize> {
    let start = text[..at]
        .char_indices()
        .rev()
        .take_while(|&(_, c)| keep(c))
        .last()
        .map_or(at, |(i, _)| i);
    let end = text[at..]
        .char_indices()
        .find(|&(_, c)| !keep(c))
        .map_or(text.len(), |(i, _)| at + i);
    start..end
}

/// `range` without the trailing characters in `trim`.
fn trim_end(text: &str, mut range: Range<usize>, trim: &[char]) -> Range<usize> {
    while let Some(c) = text[range.clone()].chars().next_back()
        && trim.contains(&c)
    {
        range.end -= c.len_utf8();
    }
    range
}

/// An email address: `local@domain.tld`.
fn email(text: &str, at: usize) -> Option<Range<usize>> {
    let is_email = |c: char| c.is_ascii_alphanumeric() || "._%+-@".contains(c);
    let range = trim_end(text, run(text, at, is_email), &['.', '-']);
    let token = &text[range.clone()];
    let (local, domain) = token.split_once('@')?;
    let valid = !local.is_empty()
        && !local.starts_with('.')
        && !domain.contains('@')
        && domain.rsplit_once('.').is_some_and(|(name, tld)| {
            !name.is_empty() && tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())
        });
    (valid && range.contains(&at)).then_some(range)
}

/// Characters that quote a string.
const QUOTES: [char; 3] = ['"', '\'', '`'];

/// A quoted string around byte `at`: the innermost pair of one kind of
/// quote that contains it. A `'` between two letters is an apostrophe,
/// and a pair whose contents are empty or start or end with a space is
/// not a string (`5" and 7"`).
fn quoted(text: &str, at: usize) -> Option<Range<usize>> {
    let mut best: Option<Range<usize>> = None;
    for quote in QUOTES {
        let mut open = None;
        let mut prev = None;
        let mut chars = text.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            let next = chars.peek().map(|&(_, c)| c);
            let apostrophe = c == '\''
                && prev.is_some_and(char::is_alphanumeric)
                && next.is_some_and(char::is_alphanumeric);
            prev = Some(c);
            if c == '\n' {
                open = None;
                continue;
            }
            if c != quote || apostrophe {
                continue;
            }
            let Some(start) = open.take() else {
                open = Some(i);
                continue;
            };
            if start > at {
                break;
            }
            let end = i + c.len_utf8();
            let inner = start + c.len_utf8()..i;
            let contents = &text[inner.clone()];
            if at >= end
                || contents.is_empty()
                || contents.starts_with(char::is_whitespace)
                || contents.ends_with(char::is_whitespace)
            {
                continue;
            }
            let range = if at == start || at == i {
                start..end
            } else {
                inner
            };
            if best.as_ref().is_none_or(|b| range.len() < b.len()) {
                best = Some(range);
            }
        }
    }
    best
}

/// A file path around byte `at`: a run without spaces, quotes and
/// brackets that has a `/` and something besides slashes, trailing
/// punctuation dropped.
fn path(text: &str, at: usize) -> Option<Range<usize>> {
    let range = path_token(text, at)?;
    let token = &text[range.clone()];
    let valid = token.contains('/') && token.chars().any(|c| c != '/' && c != '.');
    valid.then_some(range)
}

/// The run of path characters (no spaces, quotes or brackets) around
/// byte `at`, trailing punctuation dropped, if it still contains `at`.
fn path_token(text: &str, at: usize) -> Option<Range<usize>> {
    let is_path =
        |c: char| !c.is_whitespace() && !c.is_control() && !"\"'`()[]{}<>|;&,=".contains(c);
    let range = trim_end(text, run(text, at, is_path), &['.', ':', ';', '!', '?']);
    range.contains(&at).then_some(range)
}

/// Text under `point` that may name a file (a run of path characters
/// with a `/` or a `.` in it, such as `src/main.rs:12` or `Cargo.toml`),
/// with its first and last cell. Whether the file exists is for the
/// caller to find out ([`crate::links::path_target`]).
pub fn path_at(term: &Terminal, point: Point) -> Option<(Point, Point, String)> {
    let grid = term.grid();
    let line = LineText::around(grid, point.line);
    let at = line.offset_of(point)?;
    if at >= line.text.len() || !line.text.is_char_boundary(at) {
        return None;
    }
    let range = path_token(&line.text, at)?;
    let token = &line.text[range.clone()];
    let named = token.contains(['/', '.']) && token.chars().any(char::is_alphanumeric);
    if !named {
        return None;
    }
    let text = token.to_owned();
    let (start, end) = line.points(grid, range)?;
    Some((start, end, text))
}

/// The text of a logical line and the cells it came from.
#[derive(Debug, Default)]
struct LineText {
    text: String,
    /// `(byte offset, cell)` of each character, ascending.
    cells: Vec<(usize, Point)>,
}

impl LineText {
    /// The logical line around `line`, at most [`MAX_ROWS`] each way.
    fn around(grid: &Grid, line: u64) -> LineText {
        let wrapped = |l: u64| grid.line(l).is_some_and(|row| row.is_wrapped());
        let mut first = line;
        while first > grid.first_line() && line - first < MAX_ROWS && wrapped(first - 1) {
            first -= 1;
        }
        let mut last = line;
        while last + 1 < grid.end_line() && last - line < MAX_ROWS && wrapped(last) {
            last += 1;
        }
        let mut out = LineText::default();
        for l in first..=last {
            let Some(row) = grid.line(l) else {
                continue;
            };
            for (col, cell) in row.cells().iter().enumerate() {
                if cell
                    .flags
                    .intersects(CellFlags::WIDE_SPACER | CellFlags::LEADING_WIDE_SPACER)
                {
                    continue;
                }
                out.cells.push((out.text.len(), Point::new(l, col)));
                cell.push_text(&mut out.text);
            }
            if !row.is_wrapped() || l == last {
                // Keeps strings from running into the next line.
                out.text.push('\n');
            }
        }
        out
    }

    /// The byte offset of the text of the cell at `p` (or of the wide
    /// character it is the spacer of).
    fn offset_of(&self, p: Point) -> Option<usize> {
        let i = self.cells.partition_point(|&(_, q)| q <= p);
        self.cells.get(i.checked_sub(1)?).map(|&(o, _)| o)
    }

    /// The first and last cell of the byte range `range`, the last one
    /// widened to cover a wide character.
    fn points(&self, grid: &Grid, range: Range<usize>) -> Option<(Point, Point)> {
        let cell = |offset: usize| {
            let i = self.cells.partition_point(|&(o, _)| o <= offset);
            self.cells.get(i.checked_sub(1)?).map(|&(_, p)| p)
        };
        let start = cell(range.start)?;
        let mut end = cell(range.end.checked_sub(1)?)?;
        let wide = grid
            .line(end.line)
            .and_then(|row| row.cells().get(end.col))
            .is_some_and(|c| c.flags.contains(CellFlags::WIDE));
        if wide && end.col + 1 < grid.cols() {
            end.col += 1;
        }
        Some((start, end))
    }
}

#[cfg(test)]
mod tests {
    use meltty_term::{TermConfig, TermSize};

    use super::*;

    /// The unit `text_unit` finds when clicking the first `^` of `marks`
    /// (aligned under `text`).
    fn unit(text: &str, marks: &str) -> Option<String> {
        let at = marks.find('^').expect("a mark");
        text_unit(text, at).map(|r| text[r].to_owned())
    }

    #[test]
    fn email_addresses() {
        let text = "mail me at ann.lee+tag@example.co.uk. thanks";
        assert_eq!(
            unit(text, "                 ^").as_deref(),
            Some("ann.lee+tag@example.co.uk")
        );
        assert_eq!(unit("x@y", "^"), None, "no domain");
        assert_eq!(unit("@example.com", " ^"), None, "no name");
        assert_eq!(unit("a@b.c", "^"), None, "short top-level domain");
    }

    #[test]
    fn quoted_strings() {
        let text = r#"echo "hello world" and 'it''s' done"#;
        // Inside: the contents.
        assert_eq!(unit(text, "            ^").as_deref(), Some("hello world"));
        // On a quote: the quotes too.
        assert_eq!(unit(text, "     ^").as_deref(), Some("\"hello world\""));
        assert_eq!(
            unit(text, "                 ^").as_deref(),
            Some("\"hello world\"")
        );
        // Outside any string: nothing.
        assert_eq!(unit(text, "                    ^"), None);
        assert_eq!(unit(text, "^"), None);
        // An apostrophe is not a quote.
        assert_eq!(unit("don't 'go' x", "        ^").as_deref(), Some("go"));
        assert_eq!(unit("don't stop", "  ^"), None);
        // Backticks; the innermost of nested strings.
        assert_eq!(
            unit(r#"run `ls "a b"` now"#, "         ^").as_deref(),
            Some("a b")
        );
        assert_eq!(
            unit(r#"run `ls "a b"` now"#, "     ^").as_deref(),
            Some(r#"ls "a b""#)
        );
    }

    #[test]
    fn quotes_that_are_not_strings() {
        // Inches: the "string" would start with a space.
        assert_eq!(unit(r#"a 5" and 7" screen"#, "     ^"), None);
        assert_eq!(unit(r#"say """#, "    ^"), None, "empty");
        assert_eq!(unit("a \"b\nc\" d", "    ^"), None, "across lines");
    }

    #[test]
    fn file_paths() {
        let text = "error at ~/src/main.rs:12:5: oops";
        assert_eq!(
            unit(text, "            ^").as_deref(),
            Some("~/src/main.rs:12:5")
        );
        assert_eq!(
            unit("see (./a/b.txt).", "      ^").as_deref(),
            Some("./a/b.txt")
        );
        assert_eq!(
            unit("cd /usr/local/bin;", "    ^").as_deref(),
            Some("/usr/local/bin")
        );
        assert_eq!(unit("--out=/tmp/x", "        ^").as_deref(), Some("/tmp/x"));
        assert_eq!(unit("a / b", "  ^"), None, "a lone slash");
        assert_eq!(unit("plain words", "  ^"), None);
        assert_eq!(unit("x /tmp", "^"), None, "the click is not on it");
    }

    #[test]
    fn clicks_off_the_text_find_nothing() {
        assert_eq!(text_unit("abc", 3), None);
        assert_eq!(text_unit("abc", 99), None);
        assert_eq!(text_unit("é/x", 1), None, "not a character boundary");
        assert_eq!(text_unit("", 0), None);
    }

    fn term(cols: u16, input: &str) -> Terminal {
        let size = TermSize {
            cols,
            rows: 4,
            cell_width: 10,
            cell_height: 20,
        };
        let mut t = Terminal::new(size, TermConfig::default());
        t.advance(input.as_bytes());
        t
    }

    fn unit_text(t: &Terminal, point: Point) -> Option<String> {
        unit_at(t, point).map(|(start, end)| t.text_between(start, end))
    }

    #[test]
    fn urls_come_first() {
        let t = term(40, "open \"https://example.com/a?b=c\" now");
        let top = t.grid().screen_top_line();
        assert_eq!(
            unit_text(&t, Point::new(top, 12)).as_deref(),
            Some("https://example.com/a?b=c")
        );
        // The opening quote is not part of the URL.
        assert_eq!(
            unit_text(&t, Point::new(top, 5)).as_deref(),
            Some("\"https://example.com/a?b=c\"")
        );
        assert_eq!(unit_text(&t, Point::new(top, 1)), None, "a word");
    }

    #[test]
    fn file_names_under_the_pointer() {
        let t = term(40, "see Cargo.toml, src/a.rs:3 or (x)");
        let top = t.grid().screen_top_line();
        let at = |col| path_at(&t, Point::new(top, col)).map(|(_, _, text)| text);
        assert_eq!(at(6).as_deref(), Some("Cargo.toml"));
        assert_eq!(at(18).as_deref(), Some("src/a.rs:3"));
        assert_eq!(at(1), None, "no dot or slash");
        assert_eq!(at(32), None, "a bracket");
        assert_eq!(at(39), None, "a blank");
        let (start, end, _) = path_at(&t, Point::new(top, 4)).expect("a name");
        assert_eq!((start, end), (Point::new(top, 4), Point::new(top, 13)));
    }

    #[test]
    fn units_continue_across_soft_wraps() {
        // 10 columns: the path wraps onto the second row.
        let t = term(10, "cat /usr/share/dict/words x");
        let top = t.grid().screen_top_line();
        let unit = unit_at(&t, Point::new(top + 1, 2)).expect("a path");
        assert_eq!(unit, (Point::new(top, 4), Point::new(top + 2, 4)));
        assert_eq!(t.text_between(unit.0, unit.1), "/usr/share/dict/words");
    }

    #[test]
    fn a_unit_ending_in_a_wide_character_covers_both_cells() {
        let t = term(20, "'日本' x");
        let top = t.grid().screen_top_line();
        // Columns: ' 日 _ 本 _ '
        let unit = unit_at(&t, Point::new(top, 1)).expect("a string");
        assert_eq!(unit, (Point::new(top, 1), Point::new(top, 4)));
        // Clicking a wide character's spacer finds it too.
        assert_eq!(unit_at(&t, Point::new(top, 2)), Some(unit));
    }
}
