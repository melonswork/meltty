//! Regex search over the screen and scrollback.
//!
//! Text is searched one logical line at a time: soft-wrapped rows are
//! joined (a match can span them), trailing blanks are trimmed, `^` and
//! `$` match at the start and end of the logical line, wide characters
//! and grapheme clusters are matched as the text they show. Logical lines
//! longer than [`MAX_CHUNK_ROWS`] rows are searched in chunks of that many
//! rows; a match across a chunk boundary is not found.
//!
//! Searching is incremental so that a huge scrollback never blocks the
//! terminal for long: a [`SearchJob`] remembers where it stopped, and each
//! [`Terminal::search_step`](crate::Terminal::search_step) call scans at
//! most about the number of rows it is given. Start a new job after the
//! terminal is resized (reflow renumbers lines).
//!
//! To show a match, [`Terminal::reveal_line`](crate::Terminal::reveal_line)
//! scrolls it into view and [`Match::range`] selects it.
//!
//! ```
//! use meltty_term::{Direction, Point, RegexSearch, SearchJob, SearchStep, Terminal};
//!
//! let mut term = Terminal::default();
//! term.advance(b"error: one\r\nok\r\nerror: two");
//! let regex = RegexSearch::new("error: \\w+").unwrap();
//! // The most recent match: search backwards from the end.
//! let mut job = SearchJob::new(Point::new(u64::MAX, 0), Direction::Backward);
//! let SearchStep::Found(m) = term.search_step(&regex, &mut job, 1000) else {
//!     panic!("no match");
//! };
//! assert_eq!(term.text_between(m.start, m.end), "error: two");
//! ```

use std::ops::Range;

use regex::{Regex, RegexBuilder};
use regex_syntax::ast::{self, Ast, ClassSetItem, Visitor};

use crate::cell::CellFlags;
use crate::grid::Grid;
use crate::point::Point;
use crate::selection::{self, SelectionRange};
use crate::term::Terminal;

/// Longest chunk of a logical line searched as one text.
pub const MAX_CHUNK_ROWS: usize = 1000;
/// Longest pattern accepted, in bytes.
const MAX_PATTERN_BYTES: usize = 16 * 1024;
/// Memory limit for compiling a pattern.
const REGEX_SIZE_LIMIT: usize = 8 << 20;
/// Most matches [`Terminal::visible_matches`](crate::Terminal::visible_matches)
/// returns.
pub const MAX_VISIBLE_MATCHES: usize = 10_000;

/// A search pattern could not be used.
#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    /// The pattern is not a valid regex, or compiles too big.
    #[error("invalid search pattern: {0}")]
    Regex(#[from] regex::Error),
    /// The pattern is longer than the limit.
    #[error("search pattern too long")]
    TooLong,
    /// The pattern is empty.
    #[error("empty search pattern")]
    Empty,
}

/// A compiled search pattern.
#[derive(Debug, Clone)]
pub struct RegexSearch {
    regex: Regex,
    case_sensitive: bool,
}

impl RegexSearch {
    /// Compile `pattern` with smart case: the search ignores case unless
    /// the pattern contains an upper case letter (escapes like `\W` and
    /// flags do not count). `(?i)` and `(?-i)` override it.
    pub fn new(pattern: &str) -> Result<RegexSearch, SearchError> {
        let case_sensitive = has_uppercase_literal(pattern);
        RegexSearch::with_case(pattern, case_sensitive)
    }

    /// Compile `pattern`, matching case only if `case_sensitive`.
    pub fn with_case(pattern: &str, case_sensitive: bool) -> Result<RegexSearch, SearchError> {
        if pattern.is_empty() {
            return Err(SearchError::Empty);
        }
        if pattern.len() > MAX_PATTERN_BYTES {
            return Err(SearchError::TooLong);
        }
        let regex = RegexBuilder::new(pattern)
            .case_insensitive(!case_sensitive)
            .size_limit(REGEX_SIZE_LIMIT)
            .dfa_size_limit(REGEX_SIZE_LIMIT)
            .build()?;
        Ok(RegexSearch {
            regex,
            case_sensitive,
        })
    }

    /// `true` if the search matches case.
    pub fn is_case_sensitive(&self) -> bool {
        self.case_sensitive
    }

    /// The regex.
    pub fn regex(&self) -> &Regex {
        &self.regex
    }
}

/// `true` if `pattern` has an upper case letter in a literal or a class.
fn has_uppercase_literal(pattern: &str) -> bool {
    struct Upper;
    impl Visitor for Upper {
        type Output = ();
        type Err = ();
        fn finish(self) -> Result<(), ()> {
            Ok(())
        }
        fn visit_pre(&mut self, ast: &Ast) -> Result<(), ()> {
            match ast {
                Ast::Literal(l) if l.c.is_uppercase() => Err(()),
                _ => Ok(()),
            }
        }
        fn visit_class_set_item_pre(&mut self, item: &ClassSetItem) -> Result<(), ()> {
            match item {
                ClassSetItem::Literal(l) if l.c.is_uppercase() => Err(()),
                ClassSetItem::Range(r) if r.start.c.is_uppercase() || r.end.c.is_uppercase() => {
                    Err(())
                }
                _ => Ok(()),
            }
        }
    }
    match ast::parse::Parser::new().parse(pattern) {
        Ok(ast) => ast::visit(&ast, Upper).is_err(),
        // Invalid patterns fail to compile anyway.
        Err(_) => pattern.chars().any(char::is_uppercase),
    }
}

/// A match: the cells from `start` to `end`, both included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Match {
    /// The first cell.
    pub start: Point,
    /// The last cell (the spacer of a wide character).
    pub end: Point,
}

impl Match {
    /// The cells as a (non-block) selection range.
    pub fn range(&self) -> SelectionRange {
        SelectionRange::new(self.start, self.end, false)
    }

    /// `true` if the cell at `p` is part of the match.
    pub fn contains(&self, p: Point) -> bool {
        self.range().contains(p)
    }

    /// The matched columns of `line` in a grid `cols` wide, if any.
    pub fn columns(&self, line: u64, cols: usize) -> Option<Range<usize>> {
        self.range().columns(line, cols)
    }
}

/// Which way to search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Direction {
    /// Towards the end of the buffer (newer output).
    Forward,
    /// Towards the start of the history (older output).
    #[default]
    Backward,
}

/// The outcome of a [`search_step`](crate::Terminal::search_step).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchStep {
    /// The next match.
    Found(Match),
    /// The whole buffer was searched without a match.
    NotFound,
    /// The row budget ran out: call again with the same job.
    Pending,
}

/// An incremental search for the match after (or before) a point. The
/// search wraps around the buffer once and ends where it started. A job
/// finds one match; to find the one after it, start a new job from it.
#[derive(Debug, Clone)]
pub struct SearchJob {
    direction: Direction,
    origin: Point,
    /// The first (forward) or last (backward) line of the next chunk;
    /// `None` before the first step.
    next: Option<u64>,
    /// Past the end of the buffer and restarted from the other end.
    wrapped: bool,
    done: bool,
    text: LineText,
}

impl SearchJob {
    /// A search for the first match that starts after `origin`
    /// ([`Forward`](Direction::Forward)) or the last one that starts
    /// before it ([`Backward`](Direction::Backward)). If there is none,
    /// the search wraps around, and finally finds a match at `origin`
    /// itself. To find the most recent match, search backwards from
    /// `Point::new(u64::MAX, 0)`.
    pub fn new(origin: Point, direction: Direction) -> SearchJob {
        SearchJob {
            direction,
            origin,
            next: None,
            wrapped: false,
            done: false,
            text: LineText::default(),
        }
    }

    /// The point the search started from.
    pub fn origin(&self) -> Point {
        self.origin
    }

    /// The direction.
    pub fn direction(&self) -> Direction {
        self.direction
    }

    /// Search on, scanning about `max_rows` rows (at least one chunk).
    pub(crate) fn step(
        &mut self,
        grid: &Grid,
        search: &RegexSearch,
        max_rows: usize,
    ) -> SearchStep {
        if self.done {
            return SearchStep::NotFound;
        }
        let step = match self.direction {
            Direction::Forward => self.step_forward(grid, search, max_rows),
            Direction::Backward => self.step_backward(grid, search, max_rows),
        };
        if step == SearchStep::NotFound {
            self.done = true;
        }
        step
    }

    fn step_forward(&mut self, grid: &Grid, search: &RegexSearch, max_rows: usize) -> SearchStep {
        let (first, end) = (grid.first_line(), grid.end_line());
        let origin_line = self.origin.line.clamp(first, end - 1);
        let mut next = self
            .next
            .unwrap_or_else(|| selection::logical_line_start(grid, origin_line));
        let mut scanned = 0;
        loop {
            if scanned >= max_rows.max(1) {
                self.next = Some(next);
                return SearchStep::Pending;
            }
            next = next.max(first);
            if next >= end {
                if self.wrapped {
                    return SearchStep::NotFound;
                }
                self.wrapped = true;
                next = first;
            }
            let last = chunk_end(grid, next);
            self.text.fill(grid, next, last);
            scanned += (last - next + 1) as usize;
            for m in search.regex.find_iter(&self.text.text) {
                let Some(found) = self.text.match_points(grid, m.range()) else {
                    continue;
                };
                let wanted = if self.wrapped {
                    found.start <= self.origin
                } else {
                    found.start > self.origin
                };
                if wanted {
                    self.done = true;
                    return SearchStep::Found(found);
                }
            }
            if self.wrapped && last >= origin_line {
                return SearchStep::NotFound;
            }
            next = last + 1;
        }
    }

    fn step_backward(&mut self, grid: &Grid, search: &RegexSearch, max_rows: usize) -> SearchStep {
        let (first, end) = (grid.first_line(), grid.end_line());
        let origin_line = self.origin.line.clamp(first, end - 1);
        let mut next = self
            .next
            .unwrap_or_else(|| selection::logical_line_end(grid, origin_line));
        let mut scanned = 0;
        loop {
            if scanned >= max_rows.max(1) {
                self.next = Some(next);
                return SearchStep::Pending;
            }
            next = next.min(end - 1);
            if next < first {
                if self.wrapped {
                    return SearchStep::NotFound;
                }
                self.wrapped = true;
                next = end - 1;
            }
            let start = chunk_start(grid, next);
            self.text.fill(grid, start, next);
            scanned += (next - start + 1) as usize;
            let mut best = None;
            for m in search.regex.find_iter(&self.text.text) {
                let Some(found) = self.text.match_points(grid, m.range()) else {
                    continue;
                };
                let wanted = if self.wrapped {
                    found.start >= self.origin
                } else {
                    found.start < self.origin
                };
                if wanted {
                    best = Some(found);
                }
            }
            if let Some(found) = best {
                self.done = true;
                return SearchStep::Found(found);
            }
            if self.wrapped && start <= origin_line {
                return SearchStep::NotFound;
            }
            if start == 0 {
                // Line 0 is the first line: nothing above it.
                if self.wrapped {
                    return SearchStep::NotFound;
                }
                self.wrapped = true;
                next = end - 1;
            } else {
                next = start - 1;
            }
        }
    }
}

impl Terminal {
    /// Continue `job` on the active screen, scanning about `max_rows`
    /// rows (at least one logical line or chunk). Call again while it
    /// returns [`SearchStep::Pending`].
    pub fn search_step(
        &self,
        search: &RegexSearch,
        job: &mut SearchJob,
        max_rows: usize,
    ) -> SearchStep {
        job.step(self.grid(), search, max_rows)
    }

    /// The next match from `origin` in `direction` (see
    /// [`SearchJob::new`]), searching the whole buffer at once. Prefer
    /// [`search_step`](Terminal::search_step) with a budget for large
    /// scrollbacks.
    pub fn search(
        &self,
        search: &RegexSearch,
        origin: Point,
        direction: Direction,
    ) -> Option<Match> {
        let mut job = SearchJob::new(origin, direction);
        loop {
            match self.search_step(search, &mut job, usize::MAX) {
                SearchStep::Found(m) => return Some(m),
                SearchStep::NotFound => return None,
                SearchStep::Pending => {}
            }
        }
    }

    /// Every match that is at least partly in the viewport, in order (at
    /// most [`MAX_VISIBLE_MATCHES`]), for highlighting.
    pub fn visible_matches(&self, search: &RegexSearch) -> Vec<Match> {
        let grid = self.grid();
        let top = grid.viewport_top_line();
        let bottom = top + grid.rows() as u64 - 1;
        let mut text = LineText::default();
        let mut matches = Vec::new();
        let mut line = chunk_start(grid, top);
        while line <= bottom && line < grid.end_line() {
            let last = chunk_end(grid, line);
            text.fill(grid, line, last);
            for m in search.regex.find_iter(&text.text) {
                let Some(found) = text.match_points(grid, m.range()) else {
                    continue;
                };
                if found.start.line > bottom {
                    break;
                }
                if found.end.line >= top {
                    matches.push(found);
                    if matches.len() >= MAX_VISIBLE_MATCHES {
                        return matches;
                    }
                }
            }
            line = last + 1;
        }
        matches
    }
}

/// The last line of the chunk starting at `line`: the end of its logical
/// line, at most [`MAX_CHUNK_ROWS`] rows on.
pub(crate) fn chunk_end(grid: &Grid, line: u64) -> u64 {
    let mut last = line;
    while last + 1 < grid.end_line()
        && last - line + 1 < MAX_CHUNK_ROWS as u64
        && selection::is_wrapped(grid, last)
    {
        last += 1;
    }
    last
}

/// The first line of the chunk ending at `line`: the start of its logical
/// line, at most [`MAX_CHUNK_ROWS`] rows back.
pub(crate) fn chunk_start(grid: &Grid, line: u64) -> u64 {
    let mut start = line;
    while start > grid.first_line()
        && line - start + 1 < MAX_CHUNK_ROWS as u64
        && selection::is_wrapped(grid, start - 1)
    {
        start -= 1;
    }
    start
}

/// The text of a few rows and where each cell's text starts in it.
#[derive(Debug, Clone, Default)]
pub(crate) struct LineText {
    /// The text.
    pub text: String,
    /// `(byte offset, cell)` for each cell with text, ascending.
    cells: Vec<(usize, Point)>,
}

impl LineText {
    /// Fill with the text of lines `first..=last` of `grid`: soft wraps
    /// joined, other line ends as `\n`, trailing blanks of unwrapped rows
    /// trimmed, wide spacers skipped.
    pub fn fill(&mut self, grid: &Grid, first: u64, last: u64) {
        self.text.clear();
        self.cells.clear();
        for line in first..=last {
            let Some(row) = grid.line(line) else {
                continue;
            };
            let cells = row.cells();
            let joined = row.is_wrapped() && line != last;
            let len = if joined {
                cells.len()
            } else {
                cells
                    .iter()
                    .rposition(|c| c.c != ' ' || !c.grapheme_tail().is_empty())
                    .map_or(0, |i| i + 1)
            };
            for (col, cell) in cells[..len].iter().enumerate() {
                if cell
                    .flags
                    .intersects(CellFlags::WIDE_SPACER | CellFlags::LEADING_WIDE_SPACER)
                {
                    continue;
                }
                self.cells.push((self.text.len(), Point::new(line, col)));
                cell.push_text(&mut self.text);
            }
            if !joined && line != last {
                self.text.push('\n');
            }
        }
    }

    /// The cell whose text contains byte `offset`.
    pub fn point_at(&self, offset: usize) -> Option<Point> {
        let i = self.cells.partition_point(|&(o, _)| o <= offset);
        self.cells.get(i.checked_sub(1)?).map(|&(_, p)| p)
    }

    /// The byte offset where the text of the cell at `p` (or of the wide
    /// character `p` is the spacer of) starts.
    pub fn offset_of(&self, p: Point) -> Option<usize> {
        let i = self.cells.partition_point(|&(_, q)| q <= p);
        self.cells.get(i.checked_sub(1)?).map(|&(o, _)| o)
    }

    /// The cells of the non-empty byte range `range`, the end widened to
    /// cover a wide character.
    pub fn match_points(&self, grid: &Grid, range: Range<usize>) -> Option<Match> {
        if range.is_empty() {
            return None;
        }
        let start = self.point_at(range.start)?;
        let mut end = self.point_at(range.end - 1)?;
        if selection::cell(grid, end).is_some_and(|c| c.flags.contains(CellFlags::WIDE))
            && end.col + 1 < grid.cols()
        {
            end.col += 1;
        }
        Some(Match { start, end })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smart_case() {
        assert!(!has_uppercase_literal("hello"));
        assert!(has_uppercase_literal("Hello"));
        assert!(!has_uppercase_literal(r"\W\S\D\pL\p{Greek}"));
        assert!(has_uppercase_literal("[A-Z]"));
        assert!(has_uppercase_literal("[aB]"));
        assert!(!has_uppercase_literal("(?P<Name>x)"));
        assert!(
            !has_uppercase_literal(r"\x{6E}"),
            "the escaped character counts, not its spelling"
        );
        assert!(has_uppercase_literal(r"\x{4e}"));
        assert!(RegexSearch::new("hello").unwrap().regex().is_match("HELLO"));
        assert!(!RegexSearch::new("Hello").unwrap().regex().is_match("HELLO"));
        assert!(
            RegexSearch::new("(?i)Hello")
                .unwrap()
                .regex()
                .is_match("HELLO")
        );
        assert!(
            !RegexSearch::new("(?-i)hello")
                .unwrap()
                .regex()
                .is_match("HELLO")
        );
    }

    #[test]
    fn bad_patterns() {
        assert!(matches!(RegexSearch::new(""), Err(SearchError::Empty)));
        assert!(matches!(RegexSearch::new("("), Err(SearchError::Regex(_))));
        assert!(matches!(
            RegexSearch::new(&"a".repeat(20_000)),
            Err(SearchError::TooLong)
        ));
        assert!(matches!(
            RegexSearch::new(r"\w{1000}{1000}"),
            Err(SearchError::Regex(_))
        ));
    }
}
