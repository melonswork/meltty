//! The search behind find in all panes: every match of a pattern in
//! many terminals, newest first in each, found a slice at a time so that
//! no frame waits long and no terminal stays locked for long. A slice
//! holds one terminal's lock for about [`SLICE_ROWS`] rows.
//!
//! Panes are searched one after the other, in the order given. What is
//! kept is capped ([`MAX_RESULTS`] in all, [`MAX_PER_PANE`] a pane),
//! each with up to [`SNIPPET_CHARS`] characters of its line; matches
//! past the caps are only counted.
//!
//! A pane whose lines are renumbered (a resize reflows them) or that
//! switches screens is searched again, whether it was being searched or
//! searched to the end: what was found in it no longer names its cells.
//! It is searched again after the panes left to search, so one whose
//! lines keep changing holds up no other.
//!
//! A pane searched to the end that shows new output is searched again
//! too, at most every [`REFRESH_EVERY`], so the results follow a log
//! being tailed; what it found before stays listed until that search
//! ends, so the list does not flicker.

use std::fmt;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use meltty_term::{Match, MatchScan, RegexSearch, ScanHit, Terminal};
use parking_lot::FairMutex;

use crate::pane::PaneId;

/// Rows a slice scans (at least a chunk of a logical line).
pub const SLICE_ROWS: usize = 1000;

/// Most matches kept in all.
pub const MAX_RESULTS: usize = 2000;

/// Most matches kept of one pane.
pub const MAX_PER_PANE: usize = 200;

/// Most characters kept of a match's line, the ellipses included.
pub const SNIPPET_CHARS: usize = 160;

/// Characters of the line kept before the match.
const CONTEXT_BEFORE: usize = 20;

/// Shortest time between two searches of a pane for its new output.
pub const REFRESH_EVERY: Duration = Duration::from_millis(500);

/// A pane to search.
#[derive(Clone)]
pub struct Target {
    /// The pane.
    pub pane: PaneId,
    /// Its terminal.
    pub term: Arc<FairMutex<Terminal>>,
    /// What its results are listed under.
    pub label: String,
}

impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Target")
            .field("pane", &self.pane)
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

/// A match kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// Its cells.
    pub found: Match,
    /// Its line around it, in [`PaneResults::text`].
    snippet: Range<usize>,
    /// The indexes of the snippet's characters it matched, in
    /// [`PaneResults::marks`].
    marks: Range<usize>,
}

/// What was found in one pane.
#[derive(Debug)]
pub struct PaneResults {
    target: Target,
    scan: MatchScan,
    /// The lines the scan started on (see [`Lines`]), once it did.
    lines: Option<Lines>,
    /// When the scan started, and the terminal's
    /// [`generation`](Terminal::generation) then.
    started: Option<(Instant, u64)>,
    /// What the last search found, listed while the pane is searched
    /// again for its new output.
    before: Option<Box<Found>>,
    hits: Vec<Hit>,
    /// The snippets of the hits.
    text: String,
    /// The marked characters of the hits.
    marks: Vec<usize>,
    /// Matches found, kept or not.
    count: usize,
}

impl PaneResults {
    fn new(target: Target) -> PaneResults {
        PaneResults {
            target,
            scan: MatchScan::new(),
            lines: None,
            started: None,
            before: None,
            hits: Vec::new(),
            text: String::new(),
            marks: Vec::new(),
            count: 0,
        }
    }

    /// Start over.
    fn reset(&mut self) {
        self.scan = MatchScan::new();
        self.lines = None;
        self.started = None;
        self.before = None;
        self.hits.clear();
        self.text.clear();
        self.marks.clear();
        self.count = 0;
    }

    /// The pane.
    pub fn pane(&self) -> PaneId {
        self.target.pane
    }

    /// What its results are listed under.
    pub fn label(&self) -> &str {
        &self.target.label
    }

    /// Its terminal.
    pub fn term(&self) -> &Arc<FairMutex<Terminal>> {
        &self.target.term
    }

    /// Search again for new output: the scan starts over, what it found
    /// listed until the new one is done.
    fn refresh(&mut self) {
        let before = Found {
            hits: std::mem::take(&mut self.hits),
            text: std::mem::take(&mut self.text),
            marks: std::mem::take(&mut self.marks),
            count: std::mem::take(&mut self.count),
        };
        self.reset();
        self.before = Some(Box::new(before));
    }

    /// The matches kept, newest first.
    pub fn hits(&self) -> &[Hit] {
        self.before.as_ref().map_or(&self.hits, |b| &b.hits)
    }

    /// Matches found so far, kept or not.
    pub fn count(&self) -> usize {
        self.before.as_ref().map_or(self.count, |b| b.count)
    }

    /// Whether the whole pane was searched.
    pub fn is_done(&self) -> bool {
        self.scan.is_done()
    }

    /// Rows searched so far.
    pub fn rows_scanned(&self) -> u64 {
        self.scan.rows_scanned()
    }

    /// The line of `hit` around it.
    pub fn snippet(&self, hit: &Hit) -> &str {
        let text = self.before.as_ref().map_or(&self.text, |b| &b.text);
        text.get(hit.snippet.clone()).unwrap_or("")
    }

    /// The indexes of the characters of [`snippet`](Self::snippet) that
    /// `hit` matched.
    pub fn marks(&self, hit: &Hit) -> &[usize] {
        let marks = self.before.as_ref().map_or(&self.marks, |b| &b.marks);
        marks.get(hit.marks.clone()).unwrap_or(&[])
    }
}

/// What a search of a pane found: the hits kept, their snippets and
/// marks, and how many there were.
#[derive(Debug)]
struct Found {
    hits: Vec<Hit>,
    text: String,
    marks: Vec<usize>,
    count: usize,
}

/// Which lines of a terminal a scan is over: its
/// [`lines_epoch`](Terminal::lines_epoch) and whether the alternate
/// screen is the active one. When either changes, the line numbers
/// found no longer name the same cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Lines {
    epoch: u64,
    alt: bool,
}

impl Lines {
    fn of(term: &Terminal) -> Lines {
        Lines {
            epoch: term.lines_epoch(),
            alt: term.is_alt_screen(),
        }
    }
}

/// A search of many panes.
#[derive(Debug)]
pub struct PanesSearch {
    regex: Option<Arc<RegexSearch>>,
    panes: Vec<PaneResults>,
    /// The pane being searched, or the one to look at first for a pane
    /// left to search (going round to the first).
    next: usize,
    /// Hits kept in all.
    kept: usize,
    /// Changes whenever what was found does.
    changes: u64,
}

impl PanesSearch {
    /// A search of `targets` for `regex` (none: nothing to find).
    pub fn new(targets: Vec<Target>, regex: Option<Arc<RegexSearch>>) -> PanesSearch {
        PanesSearch {
            regex,
            panes: targets.into_iter().map(PaneResults::new).collect(),
            next: 0,
            kept: 0,
            changes: 0,
        }
    }

    /// Search again, for `regex`.
    pub fn restart(&mut self, regex: Option<Arc<RegexSearch>>) {
        self.regex = regex;
        self.next = 0;
        self.kept = 0;
        self.changes += 1;
        for pane in &mut self.panes {
            pane.reset();
        }
    }

    /// The pattern searched for.
    pub fn regex(&self) -> Option<&Arc<RegexSearch>> {
        self.regex.as_ref()
    }

    /// What was found, pane by pane in the order searched.
    pub fn panes(&self) -> &[PaneResults] {
        &self.panes
    }

    /// Matches found so far, kept or not.
    pub fn total(&self) -> usize {
        self.panes.iter().map(|p| p.count).sum()
    }

    /// Matches kept.
    pub fn kept(&self) -> usize {
        self.kept
    }

    /// A number that changes whenever what was found does (matches come
    /// in, a pane is searched again), to know when to list them again.
    pub fn changes(&self) -> u64 {
        self.changes
    }

    /// Whether every pane was searched (or there is nothing to find).
    pub fn is_done(&self) -> bool {
        self.regex.is_none() || self.panes.iter().all(PaneResults::is_done)
    }

    /// Search for about `budget`, a slice at a time, after looking at
    /// `now` for panes searched to the end whose lines changed since
    /// ([`recheck`](Self::recheck)). Returns whether there is more to do.
    pub fn step(&mut self, now: Instant, budget: Duration) -> bool {
        self.recheck(now);
        let start = Instant::now();
        while self.slice() {
            if start.elapsed() >= budget {
                return true;
            }
        }
        false
    }

    /// Search again the panes searched to the end whose lines were
    /// renumbered or that switched screens since, after the pane being
    /// searched and the others left (that one is looked at as it is
    /// searched), and at `now` those with new output searched
    /// [`REFRESH_EVERY`] ago or longer. A pane whose lock is taken is
    /// looked at the next time: this never waits for a terminal.
    pub fn recheck(&mut self, now: Instant) {
        if self.regex.is_none() {
            return;
        }
        for pane in &mut self.panes {
            let Some(lines) = pane.lines.filter(|_| pane.is_done()) else {
                continue;
            };
            let Some((lines_now, generation)) = pane
                .target
                .term
                .try_lock()
                .map(|t| (Lines::of(&t), t.generation()))
            else {
                continue;
            };
            let output = pane.started.is_some_and(|(at, was)| {
                was != generation && now.saturating_duration_since(at) >= REFRESH_EVERY
            });
            if lines_now != lines {
                self.kept -= pane.hits.len();
                pane.reset();
                self.changes += 1;
            } else if output {
                self.kept -= pane.hits.len();
                pane.refresh();
            }
        }
    }

    /// Search one slice: about [`SLICE_ROWS`] rows of one pane, holding
    /// its lock for that long. Returns whether there is more to do.
    pub fn slice(&mut self) -> bool {
        let Some(regex) = self.regex.clone() else {
            return false;
        };
        let n = self.panes.len();
        // The pane being searched, else the next one left, going round.
        let Some(i) = (0..n)
            .map(|k| (self.next + k) % n)
            .find(|&i| !self.panes[i].is_done())
        else {
            return false;
        };
        self.next = i;
        let pane = &mut self.panes[i];
        let term = pane.target.term.clone();
        let term = term.lock();
        let lines = Lines::of(&term);
        if pane.lines.is_some_and(|l| l != lines) {
            // Searched again after the others.
            self.kept -= pane.hits.len();
            pane.reset();
            self.changes += 1;
            self.next = (i + 1) % n;
            return true;
        }
        pane.lines = Some(lines);
        if pane.started.is_none() {
            pane.started = Some((Instant::now(), term.generation()));
        }
        let before = pane.count;
        let PaneResults {
            scan,
            hits,
            text,
            marks,
            count,
            ..
        } = pane;
        let kept = &mut self.kept;
        term.scan_matches(&regex, scan, SLICE_ROWS, |hit| {
            *count += 1;
            if hits.len() < MAX_PER_PANE && *kept < MAX_RESULTS {
                *kept += 1;
                hits.push(keep(&hit, text, marks));
            }
        });
        drop(term);
        let refreshed = pane.is_done() && pane.before.take().is_some();
        if pane.count != before || refreshed {
            self.changes += 1;
        }
        !self.is_done()
    }
}

/// Keep `hit`: its line around it into `text`, the characters it
/// matched into `marks`.
fn keep(hit: &ScanHit<'_>, text: &mut String, marks: &mut Vec<usize>) -> Hit {
    let line = hit.text;
    let range = hit.range.clone();
    // A little of the line before the match, without leading blanks.
    let mut start = line[..range.start]
        .char_indices()
        .rev()
        .take(CONTEXT_BEFORE)
        .last()
        .map_or(range.start, |(i, _)| i);
    let cut_before = start > 0;
    if !cut_before {
        start = line[..range.start]
            .find(|c: char| !c.is_whitespace())
            .unwrap_or(range.start);
    }
    let snippet_start = text.len();
    let marks_start = marks.len();
    let mut chars = 0;
    if cut_before {
        text.push('…');
        chars += 1;
    }
    let mut cut = false;
    for (i, c) in line[start..].char_indices() {
        if chars + 1 >= SNIPPET_CHARS {
            cut = true;
            break;
        }
        let at = start + i;
        if (range.start..range.end).contains(&at) {
            marks.push(chars);
        }
        text.push(if c.is_control() { ' ' } else { c });
        chars += 1;
    }
    if cut {
        text.push('…');
    }
    Hit {
        found: hit.found,
        snippet: snippet_start..text.len(),
        marks: marks_start..marks.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meltty_term::{TermConfig, TermSize};

    fn size(cols: u16, rows: u16) -> TermSize {
        TermSize {
            cols,
            rows,
            cell_width: 10,
            cell_height: 20,
        }
    }

    fn target(text: &str) -> Target {
        target_sized(text, 40, 5)
    }

    fn target_sized(text: &str, cols: u16, rows: u16) -> Target {
        let mut t = Terminal::new(size(cols, rows), TermConfig::default());
        t.advance(text.as_bytes());
        Target {
            pane: PaneId::next(),
            term: Arc::new(FairMutex::new(t)),
            label: String::from("pane"),
        }
    }

    fn regex(pattern: &str) -> Option<Arc<RegexSearch>> {
        Some(Arc::new(RegexSearch::new(pattern).unwrap()))
    }

    fn finish(search: &mut PanesSearch) {
        for _ in 0..100_000 {
            if !search.slice() {
                return;
            }
        }
        panic!("the search does not end");
    }

    fn snippets(results: &PaneResults) -> Vec<&str> {
        results.hits().iter().map(|h| results.snippet(h)).collect()
    }

    #[test]
    fn panes_in_order_and_the_newest_match_first() {
        let a = target("one apple\r\ntwo apples\r\n");
        let b = target("no fruit here\r\n");
        let c = target("apple pie");
        let mut search = PanesSearch::new(vec![a, b, c], regex("apple"));
        finish(&mut search);
        assert!(search.is_done());
        let panes = search.panes();
        assert_eq!(snippets(&panes[0]), ["two apples", "one apple"]);
        assert_eq!(panes[1].count(), 0);
        assert_eq!(snippets(&panes[2]), ["apple pie"]);
        assert_eq!(search.total(), 3);
        assert_eq!(search.kept(), 3);
        let hit = &panes[0].hits()[0];
        assert_eq!(panes[0].marks(hit), [4, 5, 6, 7, 8]);
        let term = panes[0].target.term.lock();
        assert_eq!(term.text_between(hit.found.start, hit.found.end), "apple");
    }

    #[test]
    fn snippets_keep_a_little_before_and_cut_long_lines() {
        let long = format!("{}needle{}", "x".repeat(100), "y".repeat(300));
        let t = target_sized(&long, 200, 5);
        let mut search = PanesSearch::new(vec![t], regex("needle"));
        finish(&mut search);
        let results = &search.panes()[0];
        let hit = &results.hits()[0];
        let snippet = results.snippet(hit);
        assert!(
            snippet.starts_with('…') && snippet.ends_with('…'),
            "{snippet}"
        );
        assert_eq!(snippet.chars().count(), SNIPPET_CHARS);
        let marks = results.marks(hit);
        assert_eq!(marks.len(), 6);
        let marked: String = marks
            .iter()
            .map(|&i| snippet.chars().nth(i).unwrap())
            .collect();
        assert_eq!(marked, "needle");
        assert_eq!(
            marks[0],
            1 + CONTEXT_BEFORE,
            "the ellipsis, then the context"
        );
    }

    #[test]
    fn snippets_drop_leading_blanks_and_mark_wide_characters() {
        let t = target("    indented 日本語 text");
        let mut search = PanesSearch::new(vec![t], regex("日本"));
        finish(&mut search);
        let results = &search.panes()[0];
        let hit = &results.hits()[0];
        assert_eq!(results.snippet(hit), "indented 日本語 text");
        assert_eq!(results.marks(hit), [9, 10]);
    }

    #[test]
    fn what_is_kept_is_capped_and_the_rest_counted() {
        let many: String = (0..500).map(|i| format!("hit {i}\r\n")).collect();
        let t = target_sized(&many, 20, 5);
        let mut search = PanesSearch::new(vec![t], regex("hit"));
        finish(&mut search);
        let results = &search.panes()[0];
        assert_eq!(results.count(), 500);
        assert_eq!(results.hits().len(), MAX_PER_PANE);
        assert_eq!(results.snippet(&results.hits()[0]), "hit 499", "newest");
        // Twelve such panes: 2400 matches, 2000 kept.
        let targets = (0..12).map(|_| target_sized(&many, 20, 5)).collect();
        let mut search = PanesSearch::new(targets, regex("hit"));
        finish(&mut search);
        assert_eq!(search.total(), 6000);
        assert_eq!(search.kept(), MAX_RESULTS);
        let kept: usize = search.panes().iter().map(|p| p.hits().len()).sum();
        assert_eq!(kept, MAX_RESULTS);
        assert!(search.panes()[11].hits().is_empty());
        assert_eq!(search.panes()[11].count(), 500);
    }

    #[test]
    fn a_slice_searches_a_bounded_number_of_rows_of_one_pane() {
        let lines: String = (0..10_000).map(|i| format!("line {i}\r\n")).collect();
        let big = target_sized(&lines, 20, 5);
        let small = target("line x");
        let mut search = PanesSearch::new(vec![big, small], regex("line 9"));
        assert!(search.slice());
        let rows = search.panes()[0].rows_scanned();
        assert!(rows > 0 && rows <= SLICE_ROWS as u64, "{rows}");
        assert_eq!(search.panes()[1].rows_scanned(), 0, "one pane a slice");
        let mut slices = 1;
        while search.slice() {
            slices += 1;
        }
        assert!(slices >= 10, "{slices} slices");
        assert_eq!(search.panes()[0].count(), 1111);
        assert_eq!(search.panes()[1].count(), 0);
        assert!(search.is_done());
    }

    #[test]
    fn a_step_stops_when_its_time_is_up() {
        let lines: String = (0..8000).map(|i| format!("line {i}\r\n")).collect();
        let mut search = PanesSearch::new(vec![target_sized(&lines, 20, 5)], regex("line"));
        assert!(
            search.step(Instant::now(), Duration::ZERO),
            "one slice, then the time is up"
        );
        assert!(search.panes()[0].rows_scanned() <= SLICE_ROWS as u64);
        while search.step(Instant::now(), Duration::from_millis(5)) {}
        assert_eq!(search.panes()[0].count(), 8000);
    }

    #[test]
    fn a_reflow_searches_the_pane_again() {
        let lines: String = (0..3000)
            .map(|i| format!("word {i} and more\r\n"))
            .collect();
        let t = target_sized(&lines, 40, 5);
        let term = t.term.clone();
        let mut search = PanesSearch::new(vec![t], regex("word"));
        assert!(search.slice());
        term.lock().resize(size(10, 5));
        finish(&mut search);
        assert_eq!(search.panes()[0].count(), 3000, "not counted twice");
        assert_eq!(search.kept(), MAX_PER_PANE);
    }

    /// Every hit of `results` names the cells of the text it marks.
    fn hits_name_their_cells(results: &PaneResults) {
        let term = results.term().lock();
        for hit in results.hits() {
            let snippet: Vec<char> = results.snippet(hit).chars().collect();
            let marked: String = results.marks(hit).iter().map(|&i| snippet[i]).collect();
            assert_eq!(term.text_between(hit.found.start, hit.found.end), marked);
        }
    }

    #[test]
    fn a_pane_searched_to_the_end_is_searched_again_after_a_reflow() {
        let lines: String = (0..20)
            .map(|i| format!("error-{i:02}{}\r\n", "x".repeat(26)))
            .collect();
        let t = target_sized(&lines, 40, 5);
        let term = t.term.clone();
        let mut search = PanesSearch::new(vec![t], regex(r"error-\d+"));
        finish(&mut search);
        hits_name_their_cells(&search.panes()[0]);
        let changes = search.changes();
        // Each line now wraps: the lines found are numbered anew.
        term.lock().resize(size(20, 5));
        search.step(Instant::now(), Duration::from_secs(1));
        assert!(search.is_done());
        assert_ne!(search.changes(), changes);
        assert_eq!(search.panes()[0].count(), 20, "not counted twice");
        assert_eq!(search.kept(), 20);
        hits_name_their_cells(&search.panes()[0]);
    }

    #[test]
    fn new_output_is_searched_at_most_every_little_while() {
        let t = target("tick1\r\n");
        let term = t.term.clone();
        let mut search = PanesSearch::new(vec![t], regex("tick"));
        finish(&mut search);
        assert_eq!(search.total(), 1);
        term.lock().advance(b"tick2\r\ntick3\r\n");
        // Too soon: the pane was just searched.
        search.recheck(Instant::now());
        assert!(search.is_done());
        assert_eq!(search.total(), 1);
        // Later, searched again, what was found listed meanwhile.
        let later = Instant::now() + REFRESH_EVERY;
        search.recheck(later);
        assert!(!search.is_done());
        assert_eq!(search.panes()[0].hits().len(), 1, "the old results");
        let changes = search.changes();
        while search.slice() {}
        assert_eq!(search.total(), 3);
        assert_eq!(search.kept(), 3);
        assert_ne!(search.changes(), changes);
        hits_name_their_cells(&search.panes()[0]);
        // No output since: not searched again.
        search.recheck(later + REFRESH_EVERY * 2);
        assert!(search.is_done());
    }

    #[test]
    fn a_screen_switch_searches_the_pane_again() {
        let t = target("error on the primary screen\r\n");
        let term = t.term.clone();
        let mut search = PanesSearch::new(vec![t], regex("error"));
        finish(&mut search);
        term.lock()
            .advance(b"\x1b[?1049hno match on the alternate screen");
        search.step(Instant::now(), Duration::from_secs(1));
        assert_eq!(search.total(), 0);
        term.lock().advance(b"\x1b[?1049l");
        search.step(Instant::now(), Duration::from_secs(1));
        assert_eq!(
            snippets(&search.panes()[0]),
            ["error on the primary screen"]
        );
    }

    #[test]
    fn redrawing_everything_does_not_search_a_pane_again() {
        let lines: String = (0..8000).map(|i| format!("line {i}\r\n")).collect();
        let busy = target_sized(&lines, 20, 5);
        let term = busy.term.clone();
        let quiet = target("line q");
        let mut search = PanesSearch::new(vec![busy, quiet], regex("line"));
        let mut slices = 0;
        while search.slice() {
            // A visible bell and a palette change between slices.
            term.lock().advance(b"\x1b[?5h\x1b[?5l\x1b]11;#102030\x07");
            slices += 1;
            assert!(slices < 1000, "the search does not end");
        }
        let rows = search.panes()[0].rows_scanned();
        assert!(rows < 8100, "searched once: {rows} rows");
        assert_eq!(search.panes()[0].count(), 8000);
        assert_eq!(search.panes()[1].count(), 1);
    }

    #[test]
    fn a_pane_reflowed_all_the_time_does_not_hold_up_the_others() {
        let lines: String = (0..8000).map(|i| format!("line {i}\r\n")).collect();
        let busy = target_sized(&lines, 20, 5);
        let term = busy.term.clone();
        let quiet = target("line q");
        let mut search = PanesSearch::new(vec![busy, quiet], regex("line"));
        for i in 0..20 {
            assert!(search.slice(), "the busy pane is never searched to the end");
            term.lock().resize(size(21 + i % 2, 5));
        }
        assert!(search.panes()[1].is_done());
        assert_eq!(search.panes()[1].count(), 1);
        assert!(search.panes()[0].rows_scanned() <= SLICE_ROWS as u64 + 5);
        assert!(!search.is_done());
    }

    #[test]
    fn a_pane_searched_again_comes_after_the_ones_left() {
        let lines: String = (0..3000).map(|i| format!("line {i}\r\n")).collect();
        let first = target_sized(&lines, 20, 5);
        let term = first.term.clone();
        let second = target_sized(&lines, 20, 5);
        let mut search = PanesSearch::new(vec![first, second], regex("line"));
        assert!(search.slice());
        term.lock().resize(size(30, 5));
        // The first pane starts again once the second was searched.
        while search.slice() && !search.panes()[1].is_done() {
            assert_eq!(search.panes()[0].rows_scanned(), 0);
        }
        assert!(search.panes()[1].is_done());
        finish(&mut search);
        assert_eq!(search.panes()[0].count(), 3000);
        assert_eq!(search.total(), 6000);
    }

    #[test]
    fn a_pane_locked_elsewhere_is_looked_at_later() {
        let t = target("needle\r\n");
        let term = t.term.clone();
        let mut search = PanesSearch::new(vec![t], regex("needle"));
        finish(&mut search);
        let mut locked = term.lock();
        locked.resize(size(30, 5));
        search.recheck(Instant::now());
        assert!(search.is_done(), "not waited for");
        drop(locked);
        search.recheck(Instant::now());
        assert!(!search.is_done());
        finish(&mut search);
        assert_eq!(search.total(), 1);
    }

    #[test]
    fn nothing_to_find_is_done_at_once() {
        let mut search = PanesSearch::new(vec![target("text")], None);
        assert!(search.is_done());
        assert!(!search.slice());
        assert_eq!(search.total(), 0);
        let mut search = PanesSearch::new(Vec::new(), regex("x"));
        assert!(search.is_done());
        assert!(!search.slice());
    }

    #[test]
    fn restarting_forgets_what_was_found() {
        let mut search = PanesSearch::new(vec![target("aaa bbb")], regex("a"));
        finish(&mut search);
        assert_eq!(search.total(), 3);
        search.restart(regex("b+"));
        assert!(!search.is_done());
        finish(&mut search);
        assert_eq!(search.total(), 1);
        assert_eq!(snippets(&search.panes()[0]), ["aaa bbb"]);
        assert_eq!(search.kept(), 1);
    }
}
