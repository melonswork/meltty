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

/// Whether `c` can be part of a path: no spaces, quotes or brackets.
fn is_path_char(c: char) -> bool {
    !c.is_whitespace() && !c.is_control() && !"\"'`()[]{}<>|;&,=".contains(c)
}

/// Punctuation that ends a sentence rather than a path.
const PATH_TRAILERS: [char; 5] = ['.', ':', ';', '!', '?'];

/// The run of path characters (no spaces, quotes or brackets) around
/// byte `at`, trailing punctuation dropped, if it still contains `at`.
fn path_token(text: &str, at: usize) -> Option<Range<usize>> {
    let range = trim_end(text, run(text, at, is_path_char), &PATH_TRAILERS);
    range.contains(&at).then_some(range)
}

/// The byte ranges of the text in `text` that may name a file: runs of
/// path characters, trailing punctuation dropped, with a `/` or a `.`
/// in them (`src/main.rs:12`, `Cargo.toml`), in order. Whether the
/// files exist is for the caller to find out
/// ([`crate::links::path_target`]).
pub fn file_names(text: &str) -> impl Iterator<Item = Range<usize>> {
    let mut rest = 0;
    std::iter::from_fn(move || {
        while rest < text.len() {
            let tail = &text[rest..];
            let start = rest + tail.find(is_path_char)?;
            let end = text[start..]
                .find(|c: char| !is_path_char(c))
                .map_or(text.len(), |i| start + i);
            rest = end;
            let range = trim_end(text, start..end, &PATH_TRAILERS);
            if names_a_file(&text[range.clone()]) {
                return Some(range);
            }
        }
        None
    })
}

/// Whether a run of path characters may name a file: it has a `/` or a
/// `.` and a letter or digit.
fn names_a_file(token: &str) -> bool {
    token.contains(['/', '.']) && token.chars().any(char::is_alphanumeric)
}

/// Text under `point` that may name a file (one of its
/// [`file_names`]), with its first and last cell.
pub fn path_at(term: &Terminal, point: Point) -> Option<(Point, Point, String)> {
    let grid = term.grid();
    let line = LineText::around(grid, point.line);
    let at = line.offset_of(point)?;
    if at >= line.text.len() || !line.text.is_char_boundary(at) {
        return None;
    }
    let range = file_names(&line.text).find(|r| r.contains(&at))?;
    let text = line.text[range.clone()].to_owned();
    let (start, end) = line.points(grid, range)?;
    Some((start, end, text))
}

/// The text of rows of a grid and the cells it came from: soft-wrapped
/// rows joined, a line break after the others.
#[derive(Debug, Default)]
pub(crate) struct LineText {
    /// The text.
    pub text: String,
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
        out.fill(grid, first, last);
        out
    }

    /// Hold the text of lines `first..=last` of `grid` (reusing the
    /// buffers): wide spacers skipped, a line break after every row that
    /// does not wrap and after the last.
    pub fn fill(&mut self, grid: &Grid, first: u64, last: u64) {
        self.fill_rows(grid, first, last, false);
    }

    /// [`fill`](Self::fill), without the blanks at the end of the rows
    /// that do not wrap (as a selection copies them).
    pub fn fill_trimmed(&mut self, grid: &Grid, first: u64, last: u64) {
        self.fill_rows(grid, first, last, true);
    }

    fn fill_rows(&mut self, grid: &Grid, first: u64, last: u64, trim: bool) {
        self.text.clear();
        self.cells.clear();
        for l in first..=last {
            let Some(row) = grid.line(l) else {
                continue;
            };
            let cells = row.cells();
            let len = if trim && !row.is_wrapped() {
                cells
                    .iter()
                    .rposition(|c| c.c != ' ' || !c.grapheme_tail().is_empty())
                    .map_or(0, |i| i + 1)
            } else {
                cells.len()
            };
            for (col, cell) in cells[..len].iter().enumerate() {
                if cell
                    .flags
                    .intersects(CellFlags::WIDE_SPACER | CellFlags::LEADING_WIDE_SPACER)
                {
                    continue;
                }
                self.cells.push((self.text.len(), Point::new(l, col)));
                cell.push_text(&mut self.text);
            }
            if !row.is_wrapped() || l == last {
                // Keeps strings from running into the next line.
                self.text.push('\n');
            }
        }
    }

    /// The byte offset of the text of the cell at `p` (or of the wide
    /// character it is the spacer of).
    pub fn offset_of(&self, p: Point) -> Option<usize> {
        let i = self.cells.partition_point(|&(_, q)| q <= p);
        self.cells.get(i.checked_sub(1)?).map(|&(o, _)| o)
    }

    /// The first and last cell of the byte range `range` (the last one
    /// the wide character's own cell, not its spacer).
    pub fn cells_of(&self, range: Range<usize>) -> Option<(Point, Point)> {
        let cell = |offset: usize| {
            let i = self.cells.partition_point(|&(o, _)| o <= offset);
            self.cells.get(i.checked_sub(1)?).map(|&(_, p)| p)
        };
        Some((cell(range.start)?, cell(range.end.checked_sub(1)?)?))
    }

    /// The bytes of the text of the cells from `start` to `end`; `None`
    /// when they have none (blanks trimmed off).
    pub fn byte_range(&self, start: Point, end: Point) -> Option<Range<usize>> {
        let first = self.cells.partition_point(|&(_, q)| q < start);
        let from = self.cells.get(first)?.0;
        let after = self.cells.partition_point(|&(_, q)| q <= end);
        let to = self.cells.get(after).map_or(self.text.len(), |&(o, _)| o);
        // Not the line breaks after the row (and the blank rows after it).
        let to = self.text[..to].trim_end_matches('\n').len();
        (from < to).then_some(from..to)
    }

    /// The first and last cell of the byte range `range`, the last one
    /// widened to cover a wide character.
    pub fn points(&self, grid: &Grid, range: Range<usize>) -> Option<(Point, Point)> {
        let (start, mut end) = self.cells_of(range)?;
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
    fn every_file_name_of_a_text() {
        let text = "see Cargo.toml, src/a.rs:3 or (x) at ~/n.txt. / .. e.g.";
        let names: Vec<&str> = file_names(text).map(|r| &text[r]).collect();
        assert_eq!(names, ["Cargo.toml", "src/a.rs:3", "~/n.txt", "e.g"]);
        assert_eq!(file_names("").count(), 0);
        assert_eq!(file_names("   ").count(), 0);
        let wide = "(日本/語.txt)";
        let names: Vec<&str> = file_names(wide).map(|r| &wide[r]).collect();
        assert_eq!(names, ["日本/語.txt"]);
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
    fn trimmed_text_leaves_out_the_blanks_at_the_ends_of_rows() {
        // Row 0 wraps onto row 1, row 2 is blank.
        let t = term(10, "abcdefghij kl  \r\n\r\nmn ");
        let grid = t.grid();
        let top = grid.screen_top_line();
        let mut line = LineText::default();
        line.fill(grid, top, top + 3);
        assert_eq!(line.text, "abcdefghij kl       \n          \nmn        \n");
        line.fill_trimmed(grid, top, top + 3);
        assert_eq!(line.text, "abcdefghij kl\n\nmn\n");
        let p = |row: u64, col| Point::new(top + row, col);
        let text = |range: Option<Range<usize>>| range.map(|r| line.text[r].to_owned());
        assert_eq!(
            text(line.byte_range(p(0, 8), p(1, 1))).as_deref(),
            Some("ij k")
        );
        assert_eq!(
            text(line.byte_range(p(1, 1), p(1, 9))).as_deref(),
            Some("kl"),
            "not the blanks nor the line break"
        );
        assert_eq!(line.byte_range(p(1, 5), p(1, 9)), None, "only blanks");
        assert_eq!(line.byte_range(p(2, 0), p(2, 9)), None, "a blank row");
        assert_eq!(
            text(line.byte_range(p(1, 1), p(2, 9))).as_deref(),
            Some("kl"),
            "not the blank row after it"
        );
        assert_eq!(
            text(line.byte_range(p(1, 5), p(3, 1))).as_deref(),
            Some("mn")
        );
        assert_eq!(line.cells_of(15..17), Some((p(3, 0), p(3, 1))));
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
