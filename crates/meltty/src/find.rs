//! The search bar of a pane: its text field, toggles and the search it
//! runs.
//!
//! - Typing (keys, an input method, a paste) edits the query, a
//!   [`TextField`] edited as the command palette's is: a caret moved by
//!   characters, words (Option on macOS, Control on Linux) and to the
//!   ends (Cmd+arrows, Home, End), Shift selecting, the platform's
//!   deletions, plus a shell's Ctrl+U and Ctrl+W. The search is literal
//!   and case-smart (case matters only if the query has an upper case
//!   letter). Alt+R toggles regular expressions, Alt+C cycles the case
//!   mode (smart, sensitive, insensitive); Cmd+Alt+R and Cmd+Alt+C do
//!   too, for macOS where Option types characters.
//! - Every change searches again from where the bar was opened (the
//!   bottom of the view) upwards, so the current match is the nearest
//!   one above. Enter takes it ([`FindKey::Chosen`]), and then goes to
//!   the next match up into the history; Up and `find_next` go there at
//!   once, Shift+Enter, Down and `find_previous` back down; all wrap.
//! - The bar counts the matches (from the newest, so the first match
//!   found is 1) and shows "3/17". New output is counted as it arrives,
//!   without counting the history again.
//! - Tab grows the current match to the end of the next word, Shift+Tab
//!   to the start of the word before it (iTerm2's mouseless copy):
//!   words as a double click selects them, across wrapped rows and line
//!   ends. The match shows grown; typing or going to another match
//!   starts from the match again.
//! - A match is chosen when Enter takes it, a key goes to it or Tab
//!   grows it, never as the query is typed nor by the search a bar
//!   opening with the last query runs: the window copies each match
//!   chosen ([`FindBar::take_chosen`], [`Copied`], `find.copy_on_find`).
//!   Closing the bar (Escape) copies nothing: it leaves the match chosen
//!   selected ([`FindBar::select_chosen`]), and without one nothing.
//!
//! Searching and counting are incremental ([`FindBar::step`] runs them
//! for a time budget per frame), so a huge scrollback never blocks
//! typing. The window (`window/find.rs`) routes keys here and paints the
//! bar (`paint/overlay.rs`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::clipboard::{Clipboard, Selection};
use crate::settings::text_field::{ClipboardAccess, FieldKey, TextField};
use meltty_config::FindConfig;
use meltty_input::{Key, KeyEvent, KeyState, Modifiers, NamedKey};
use meltty_term::search::MAX_CHUNK_ROWS;
use meltty_term::{
    CellFlags, Direction, Grid, Match, Point, RegexSearch, SearchError, SearchJob, SearchStep,
    SelectionType, Side, Terminal,
};

/// Longest query, in bytes.
pub const MAX_QUERY: usize = 1024;

/// Most matches counted; more show as "10000+".
pub const MAX_COUNT: usize = 10_000;

/// Rows scanned per search step (checked against the time budget
/// between steps).
const ROWS_PER_STEP: usize = 2_000;

/// How the search treats case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CaseMode {
    /// Case matters only if the query has an upper case letter.
    #[default]
    Smart,
    /// Case always matters.
    Sensitive,
    /// Case never matters.
    Insensitive,
}

impl CaseMode {
    /// The next mode for Alt+C.
    pub fn cycle(self) -> CaseMode {
        match self {
            CaseMode::Smart => CaseMode::Sensitive,
            CaseMode::Sensitive => CaseMode::Insensitive,
            CaseMode::Insensitive => CaseMode::Smart,
        }
    }
}

/// What a key did to the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindKey {
    /// The query or a toggle changed (searching again).
    Edited,
    /// Only the caret or the query's selection moved: draw again.
    Moved,
    /// Go to the next match (up).
    Next,
    /// Go to the previous match (down).
    Previous,
    /// Grow the current match by a word: its end to the right
    /// ([`Side::Right`], Tab), its start to the left (Shift+Tab).
    Grow(Side),
    /// Enter took the current match: it is chosen (to copy).
    Chosen,
    /// Close the bar.
    Close,
    /// Nothing to do, but the key belongs to the bar.
    Swallowed,
    /// Not a key for the bar: try the keybindings.
    NotMine,
}

/// Most rows of new output counted at once. More output than this
/// between two frames starts the count over (it goes on within the time
/// budget of the following frames).
const MAX_NEW_ROWS: u64 = ROWS_PER_STEP as u64;

/// The match count.
///
/// The count follows new output: lines that became history keep their
/// matches (history never changes until a reflow, which changes the
/// damage epoch), so only the lines that could have changed since the
/// last count, the screen then and the output since, are counted again.
#[derive(Debug, Clone, Default)]
struct Count {
    /// What the count is for: pattern serial, damage epoch, columns.
    key: Option<(u64, u64, usize)>,
    /// One past the newest line counted (the grid's end line then).
    end: u64,
    /// The first line that could still change when `end` was counted:
    /// the start of the logical line at the top of the screen.
    live: u64,
    /// Starts of the matches found so far, newest first.
    starts: Vec<Point>,
    /// The last line of the next chunk to count, while counting (lines
    /// are counted from the newest up).
    next: Option<u64>,
    /// Counting stopped at [`MAX_COUNT`].
    capped: bool,
    /// Text of the chunk being counted.
    text: String,
    /// `(byte offset, cell)` of each cell's text in `text`.
    cells: Vec<(usize, Point)>,
}

impl Count {
    /// Count from scratch, from the newest line up.
    fn restart(&mut self, key: (u64, u64, usize), grid: &Grid) {
        self.key = Some(key);
        self.starts.clear();
        self.capped = false;
        self.end = grid.end_line();
        self.live = live_start(grid);
        self.next = self.end.checked_sub(1);
    }

    /// The grid has new output since the count reached `self.end`:
    /// forget the matches of lines that left the history, and count the
    /// lines that could have changed again. Returns `false` if the
    /// count must start over instead.
    fn add_output(&mut self, grid: &Grid, search: &RegexSearch) -> bool {
        let end = grid.end_line();
        let first_line = grid.first_line();
        let from = self.live.max(first_line);
        if end < self.end || end - from > MAX_NEW_ROWS || self.next.is_some_and(|n| n >= from) {
            // Too much output, or still counting the old screen.
            return false;
        }
        // Newest first: the matches to count again lead, the ones that
        // left the history trail.
        let again = self.starts.partition_point(|p| p.line >= from);
        let mut older = self.starts.split_off(again);
        let kept = older.partition_point(|p| p.line >= first_line);
        if kept < older.len() {
            // Every uncounted line was older still: gone too.
            older.truncate(kept);
            self.next = None;
            self.capped = false;
        }
        if self.next.is_some_and(|n| n < first_line) {
            self.next = None;
        }
        self.starts.clear();
        let mut last = end - 1;
        loop {
            let first = self.count_chunk(grid, search, last, from);
            if first <= from {
                break;
            }
            last = first - 1;
        }
        self.starts.append(&mut older);
        if self.starts.len() > MAX_COUNT {
            self.starts.truncate(MAX_COUNT);
            self.capped = true;
            self.next = None;
        } else if self.capped && self.starts.len() < MAX_COUNT {
            // Fewer matches than the cap, but the older ones were never
            // counted.
            return false;
        }
        self.end = end;
        self.live = live_start(grid);
        true
    }

    /// Count the matches of `search` in the chunk ending at line `last`
    /// the way the terminal searches it (soft wraps joined, at most
    /// `MAX_CHUNK_ROWS` rows, trailing blanks trimmed), not above line
    /// `floor`. Returns the chunk's first line.
    fn count_chunk(&mut self, grid: &Grid, search: &RegexSearch, last: u64, floor: u64) -> u64 {
        let first = chunk_start(grid, last, floor.max(grid.first_line()));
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
        let found = self.starts.len();
        for m in search.regex().find_iter(&self.text) {
            if m.is_empty() {
                continue;
            }
            let i = self.cells.partition_point(|&(o, _)| o <= m.start());
            if let Some(&(_, p)) = i.checked_sub(1).and_then(|i| self.cells.get(i)) {
                self.starts.push(p);
            }
        }
        // Newest first.
        self.starts[found..].reverse();
        first
    }
}

/// The first line of the chunk ending at line `last`: up the soft-wrapped
/// rows of its logical line, at most `MAX_CHUNK_ROWS` rows, not above
/// line `floor`.
fn chunk_start(grid: &Grid, last: u64, floor: u64) -> u64 {
    let wrapped = |l: u64| grid.line(l).is_some_and(|row| row.is_wrapped());
    let mut first = last;
    while first > floor && last - first + 1 < MAX_CHUNK_ROWS as u64 && wrapped(first - 1) {
        first -= 1;
    }
    first
}

/// The first line that can still change: the start of the logical line
/// at the top of the screen (rows above the screen are history).
fn live_start(grid: &Grid) -> u64 {
    chunk_start(grid, grid.screen_top_line(), grid.first_line())
}

/// The state of a search bar. See the [module docs](self).
#[derive(Debug, Clone, Default)]
pub struct FindBar {
    /// The query, its caret, selection and input method text.
    query: TextField,
    regex: bool,
    case: CaseMode,
    /// The compiled query; `None` when it is empty or invalid.
    search: Option<Arc<RegexSearch>>,
    /// The query does not compile.
    invalid: bool,
    /// Changes whenever the pattern does.
    serial: u64,
    /// Where searches start when there is no current match.
    origin: Point,
    /// Which way the first search and "next" go.
    direction: Direction,
    /// The match the bar is at.
    current: Option<Match>,
    /// The current match grown by words (Tab, Shift+Tab).
    grown: Option<Match>,
    /// A search for the current match, still running.
    job: Option<SearchJob>,
    /// The running search goes to a match the user asked for: it is
    /// chosen when found.
    choosing: bool,
    /// The match shown was chosen (taken with Enter, gone to, grown),
    /// not only found as the query was typed.
    chosen: bool,
    /// A match was chosen that [`take_chosen`](FindBar::take_chosen) has
    /// not handed out yet.
    fresh: bool,
    /// The damage epoch `job` started in.
    job_epoch: u64,
    count: Count,
    /// The query is edited with the macOS keys.
    mac: bool,
}

impl FindBar {
    /// A bar searching from `origin` upwards (the cell after the bottom
    /// of the view), with `query` selected.
    pub fn new(query: &str, origin: Point) -> FindBar {
        FindBar::with_direction(query, origin, Direction::Backward)
    }

    /// A bar whose searches go `direction` first: `Forward` (down) for
    /// copy mode's `/`.
    pub fn with_direction(query: &str, origin: Point, direction: Direction) -> FindBar {
        let mut bar = FindBar {
            origin,
            direction,
            mac: cfg!(target_os = "macos"),
            ..FindBar::default()
        };
        bar.set_query(query);
        bar.select_query();
        bar
    }

    /// Which way "next" goes.
    pub fn direction(&self) -> Direction {
        self.direction
    }

    /// The query.
    pub fn query(&self) -> &str {
        self.query.text()
    }

    /// The query's caret, as a byte offset.
    pub fn cursor(&self) -> usize {
        self.query.cursor()
    }

    /// The selected bytes of the query, if any.
    pub fn selection(&self) -> Option<std::ops::Range<usize>> {
        self.query.selection()
    }

    /// Text being composed with an input method.
    pub fn preedit(&self) -> Option<&str> {
        self.query.preedit()
    }

    /// Whether the whole query is selected (typing replaces it).
    pub fn is_selected(&self) -> bool {
        !self.query().is_empty() && self.selection() == Some(0..self.query().len())
    }

    /// Whether the query is a regular expression.
    pub fn is_regex(&self) -> bool {
        self.regex
    }

    /// The case mode.
    pub fn case(&self) -> CaseMode {
        self.case
    }

    /// Whether the query does not compile.
    pub fn is_invalid(&self) -> bool {
        self.invalid
    }

    /// The compiled query and its serial, to highlight its matches.
    pub fn search(&self) -> Option<(Arc<RegexSearch>, u64)> {
        self.search.clone().map(|s| (s, self.serial))
    }

    /// The match the bar is at.
    pub fn current(&self) -> Option<Match> {
        self.current
    }

    /// The current match as shown and selected when the bar closes:
    /// grown by words if Tab or Shift+Tab grew it.
    pub fn shown_match(&self) -> Option<Match> {
        self.grown.or(self.current)
    }

    /// Grow the shown match by a word of `term`: its end to the end of
    /// the next word (`Side::Right`), or its start to the start of the
    /// word before it, scrolling the new end into view. Returns whether
    /// it grew (not at the ends of the buffer, nor without a match).
    pub fn grow(&mut self, term: &mut Terminal, side: Side) -> bool {
        let Some(shown) = self.shown_match() else {
            return false;
        };
        let grown = match side {
            Side::Right => term
                .next_word_end(shown.end)
                .map(|end| Match { end, ..shown }),
            Side::Left => term
                .previous_word_start(shown.start)
                .map(|start| Match { start, ..shown }),
        };
        let Some(grown) = grown else {
            return false;
        };
        self.grown = Some(grown);
        self.chosen = true;
        self.fresh = true;
        term.reveal_line(match side {
            Side::Right => grown.end.line,
            Side::Left => grown.start.line,
        });
        true
    }

    /// Whether the match shown was chosen: taken with Enter, gone to
    /// with a key or grown, not only found as the query was typed.
    pub fn is_chosen(&self) -> bool {
        self.chosen && self.shown_match().is_some()
    }

    /// The match shown (as grown), if it was chosen since the last call:
    /// for the window to copy, once.
    pub fn take_chosen(&mut self) -> Option<Match> {
        if !std::mem::take(&mut self.fresh) || !self.chosen {
            return None;
        }
        self.shown_match()
    }

    /// End the search on `term`, the terminal it searched: select the
    /// match chosen (as grown) and return the text selected. Nothing
    /// without a match chosen.
    pub fn select_chosen(&self, term: &mut Terminal) -> Option<String> {
        if !self.chosen {
            return None;
        }
        let m = self.shown_match()?;
        term.select(SelectionType::Simple, m.start, m.end);
        term.selection_text()
    }

    /// Take the current match (Enter): choose it without moving, if
    /// there is one not chosen yet. Returns whether it did.
    fn take_current(&mut self) -> bool {
        if self.job.is_some() || self.current.is_none() || self.chosen {
            return false;
        }
        self.chosen = true;
        self.fresh = true;
        true
    }

    /// Select the query, so typing replaces it (`find` again).
    pub fn select_query(&mut self) {
        if !self.query().is_empty() {
            self.query.select_all();
        }
    }

    /// Handle a key. `raw` are the modifiers held, Option included on
    /// macOS even when it types characters. Copying and cutting a part
    /// of the query use `clipboard`; pasting is the window's (the first
    /// line of the clipboard, [`paste`](FindBar::paste)).
    pub fn key(
        &mut self,
        key: &KeyEvent,
        raw: Modifiers,
        clipboard: &mut dyn ClipboardAccess,
    ) -> FindKey {
        if key.state == KeyState::Release {
            return FindKey::Swallowed;
        }
        let raw = raw.bindable();
        let command = raw.intersects(Modifiers::CTRL | Modifiers::SUPER);
        let alt = raw.contains(Modifiers::ALT);
        let shift = raw.contains(Modifiers::SHIFT);
        // alt+r and alt+c toggle unless Option typed a character with the
        // key (Option+C is ć on Polish Pro); cmd+alt+r and cmd+alt+c
        // always do.
        let toggle = alt
            && !raw.contains(Modifiers::CTRL)
            && (raw.contains(Modifiers::SUPER) || !option_typed(key));
        match key.key {
            Key::Named(NamedKey::Escape) => return FindKey::Close,
            Key::Named(NamedKey::Enter) if !command && !alt => {
                self.query.deselect();
                return if shift {
                    FindKey::Previous
                } else if self.take_current() {
                    FindKey::Chosen
                } else {
                    FindKey::Next
                };
            }
            Key::Named(NamedKey::ArrowUp) if !command => {
                self.query.deselect();
                return FindKey::Next;
            }
            Key::Named(NamedKey::ArrowDown) if !command => {
                self.query.deselect();
                return FindKey::Previous;
            }
            // Ctrl+Tab and Ctrl+Shift+Tab go to the keybindings (the next
            // and previous pane).
            Key::Named(NamedKey::Tab) if !command && !alt => {
                return FindKey::Grow(if shift { Side::Left } else { Side::Right });
            }
            // On both platforms: Cmd (Super) deletes to the start, Alt and
            // Control a word, as readline's M-Backspace does on Linux.
            Key::Named(NamedKey::Backspace) if raw.contains(Modifiers::SUPER) => {
                return self.edit(TextField::delete_to_start);
            }
            Key::Named(NamedKey::Backspace) if command || alt => {
                return self.edit(TextField::delete_word_before);
            }
            Key::Char('r') if toggle => {
                self.regex = !self.regex;
                self.query.deselect();
                self.compile();
                return FindKey::Edited;
            }
            Key::Char('c') if toggle => {
                self.case = self.case.cycle();
                self.query.deselect();
                self.compile();
                return FindKey::Edited;
            }
            Key::Char('u') if raw == Modifiers::CTRL => {
                return self.edit(TextField::delete_to_start);
            }
            Key::Char('w') if raw == Modifiers::CTRL => {
                return self.edit(TextField::delete_word_before);
            }
            // The window pastes (the first line), and copies the terminal's
            // selection when the query has none.
            Key::Char('v') if command => return FindKey::NotMine,
            Key::Char('c' | 'x') if command && self.query.selection().is_none() => {
                return FindKey::NotMine;
            }
            _ => {}
        }
        // With every modifier held: Option moves by words even where it
        // composes characters.
        let mut held = key.clone();
        held.mods = raw;
        let before = self.query().to_owned();
        match self.query.key(&held, self.mac, clipboard) {
            FieldKey::Edited => {
                self.edited(&before);
                FindKey::Edited
            }
            FieldKey::Moved => FindKey::Moved,
            // Enter and Escape are the bar's, above.
            FieldKey::Submit | FieldKey::Cancel => FindKey::Swallowed,
            FieldKey::NotMine if command => FindKey::NotMine,
            FieldKey::NotMine => FindKey::Swallowed,
        }
    }

    /// Type `text` (keys, an input method's commit) at the caret,
    /// replacing the selection. Control characters go.
    pub fn insert(&mut self, text: &str) {
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        self.edit(|field| field.insert(&text));
    }

    /// Search for `text` instead of the query (`use_selection_for_find`):
    /// as it is, escaped while the bar takes regular expressions.
    pub fn use_text(&mut self, text: &str) {
        let query = if self.is_regex() {
            escape(text)
        } else {
            text.to_owned()
        };
        self.set_query(&query);
    }

    /// Paste `text`: its first line.
    pub fn paste(&mut self, text: &str) {
        let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        self.insert(line.trim_end_matches('\r'));
    }

    /// Set what an input method is composing.
    pub fn set_preedit(&mut self, preedit: Option<String>) {
        self.query.set_preedit(preedit.as_deref());
    }

    /// Change the query with `edit` and search again if it changed.
    fn edit(&mut self, edit: impl FnOnce(&mut TextField)) -> FindKey {
        let before = self.query().to_owned();
        edit(&mut self.query);
        self.edited(&before);
        FindKey::Edited
    }

    /// The query was `before` and was edited: cut it to [`MAX_QUERY`]
    /// and search again if it changed.
    fn edited(&mut self, before: &str) {
        let text = self.query.text();
        if text.len() > MAX_QUERY {
            let mut end = MAX_QUERY;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            let cut = text[..end].to_owned();
            self.query.set_text(&cut);
        }
        if self.query() != before || self.search.is_none() {
            self.compile();
        }
    }

    /// Replace the query, the caret at its end, and search again if it
    /// changed.
    fn set_query(&mut self, query: &str) {
        let before = self.query().to_owned();
        self.query.set_text(query);
        self.edited(&before);
    }

    /// Compile the query and search again from the origin.
    fn compile(&mut self) {
        self.serial += 1;
        self.count = Count::default();
        self.current = None;
        self.grown = None;
        self.job = None;
        self.choosing = false;
        self.chosen = false;
        self.fresh = false;
        self.invalid = false;
        self.search = None;
        if self.query().is_empty() {
            return;
        }
        match compile(self.query.text(), self.regex, self.case) {
            Ok(search) => {
                self.search = Some(Arc::new(search));
                self.job = Some(SearchJob::new(self.origin, self.direction));
            }
            Err(_) => self.invalid = true,
        }
    }

    /// Go to the next match up (`Backward`) or down (`Forward`) from the
    /// current one; it is chosen when found.
    pub fn go(&mut self, direction: Direction) {
        if self.search.is_none() {
            return;
        }
        let from = self.current.map_or(self.origin, |m| m.start);
        self.job = Some(SearchJob::new(from, direction));
        self.grown = None;
        self.choosing = true;
        self.chosen = false;
        self.fresh = false;
    }

    /// Whether [`step`](FindBar::step) has work left (a search or the
    /// count).
    pub fn is_busy(&self) -> bool {
        self.job.is_some() || self.count.next.is_some()
    }

    /// Run the search and the count on `term` for about `budget`. A new
    /// current match is scrolled into view. Returns whether the current
    /// match or the count changed.
    pub fn step(&mut self, term: &mut Terminal, budget: Duration) -> bool {
        let deadline = Instant::now() + budget;
        let Some(search) = self.search.clone() else {
            return false;
        };
        let epoch = term.damage_epoch();
        let mut changed = false;
        if let Some(job) = &mut self.job {
            if self.job_epoch != epoch {
                // Reflowed: lines were renumbered.
                *job = SearchJob::new(job.origin(), job.direction());
                self.job_epoch = epoch;
            }
            loop {
                match term.search_step(&search, job, ROWS_PER_STEP) {
                    SearchStep::Found(m) => {
                        self.current = Some(m);
                        self.grown = None;
                        self.job = None;
                        self.chosen = std::mem::take(&mut self.choosing);
                        self.fresh = self.chosen;
                        term.reveal_line(m.end.line);
                        term.reveal_line(m.start.line);
                        changed = true;
                        break;
                    }
                    SearchStep::NotFound => {
                        self.current = None;
                        self.grown = None;
                        self.job = None;
                        self.choosing = false;
                        self.chosen = false;
                        self.fresh = false;
                        changed = true;
                        break;
                    }
                    SearchStep::Pending if Instant::now() >= deadline => return changed,
                    SearchStep::Pending => {}
                }
            }
        }
        changed | self.count_step(term, &search, deadline)
    }

    /// Count on until `deadline`. Returns whether the count changed.
    fn count_step(&mut self, term: &Terminal, search: &RegexSearch, deadline: Instant) -> bool {
        let grid = term.grid();
        let key = (self.serial, term.damage_epoch(), grid.cols());
        let mut changed = false;
        if self.count.key != Some(key) {
            self.count.restart(key, grid);
            changed = true;
        } else if grid.end_line() != self.count.end {
            if !self.count.add_output(grid, search) {
                self.count.restart(key, grid);
            }
            changed = true;
        }
        while let Some(last) = self.count.next {
            changed = true;
            let first = self
                .count
                .count_chunk(grid, search, last, grid.first_line());
            self.count.next = (first > grid.first_line()).then(|| first - 1);
            if self.count.starts.len() > MAX_COUNT {
                self.count.starts.truncate(MAX_COUNT);
                self.count.capped = true;
                self.count.next = None;
            }
            if Instant::now() >= deadline {
                break;
            }
        }
        changed
    }

    /// The counter: "3/17", "?/17" when the current match is not among
    /// those counted, "3/…" while counting, "10000+" past [`MAX_COUNT`],
    /// "0/0" without matches, "…" while looking for the first one, and
    /// nothing for an empty query.
    pub fn counter(&self) -> String {
        if self.search.is_none() {
            return String::new();
        }
        if self.job.is_some() && self.current.is_none() {
            return "…".into();
        }
        let Some(current) = self.current else {
            return "0/0".into();
        };
        // Newest first: descending.
        let index = self
            .count
            .starts
            .binary_search_by(|p| current.start.cmp(p))
            .ok()
            .map_or_else(|| "?".to_owned(), |i| (i + 1).to_string());
        let total = if self.count.capped {
            format!("{MAX_COUNT}+")
        } else if self.count.next.is_some() || self.count.key.is_none() {
            "…".to_owned()
        } else {
            self.count.starts.len().to_string()
        };
        format!("{index}/{total}")
    }
}

/// Copy `text`, a match chosen in a search, to the clipboard (and so
/// the paste history) and the primary selection, if `config` says to
/// (`find.copy_on_find`). Returns whether it did.
pub fn copy_found(clipboard: &mut Clipboard, config: &FindConfig, text: &str) -> bool {
    if !config.copy_on_find || text.is_empty() {
        return false;
    }
    clipboard.set_text(Selection::Clipboard, text);
    clipboard.set_text(Selection::Primary, text);
    true
}

/// What a search bar copied: each match chosen in one search replaces
/// the one chosen before it in the paste history (when that was new
/// there), so a search leaves one entry however many matches it went
/// through or however many words Tab grew it by.
#[derive(Debug, Default)]
pub struct Copied {
    /// The text this search added to the paste history last.
    added: Option<String>,
}

impl Copied {
    /// Copy `text`, a match chosen, as [`copy_found`] does, taking back
    /// the entry the search added before. Returns whether it copied.
    pub fn copy(&mut self, clipboard: &mut Clipboard, config: &FindConfig, text: &str) -> bool {
        if !config.copy_on_find || text.is_empty() {
            return false;
        }
        if let Some(before) = self.added.take() {
            clipboard.forget_paste(&before);
        }
        let new = !clipboard.history().entries().any(|e| **e == *text);
        copy_found(clipboard, config, text);
        if new {
            self.added = Some(text.to_owned());
        }
        true
    }
}

/// The search for `query`: a regular expression with `regex`, else
/// literal text, treating case as `case` says.
pub fn compile(query: &str, regex: bool, case: CaseMode) -> Result<RegexSearch, SearchError> {
    let pattern = if regex {
        query.to_owned()
    } else {
        escape(query)
    };
    match case {
        CaseMode::Smart => RegexSearch::new(&pattern),
        CaseMode::Sensitive => RegexSearch::with_case(&pattern, true),
        CaseMode::Insensitive => RegexSearch::with_case(&pattern, false),
    }
}

/// Whether Option typed a character with `key`: on macOS, with Option not
/// acting as Alt, the converted key has no Alt and its text is not the
/// key's own character (`ć` for Option+C on Polish Pro).
pub fn option_typed(key: &KeyEvent) -> bool {
    let Key::Char(c) = key.key else {
        return false;
    };
    let mut own = [0; 4];
    !key.mods.contains(Modifiers::ALT)
        && key
            .text
            .as_deref()
            .is_some_and(|text| !text.eq_ignore_ascii_case(c.encode_utf8(&mut own)))
}

/// `text` with regex metacharacters escaped, for a literal search.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use meltty_term::{TermConfig, TermSize};

    use super::*;
    use crate::settings::text_field::MemoryClipboard;

    fn press(key: Key, text: Option<&str>) -> KeyEvent {
        KeyEvent {
            key,
            text: text.map(str::to_owned),
            ..KeyEvent::default()
        }
    }

    fn typed(c: char) -> KeyEvent {
        press(Key::Char(c), Some(&c.to_string()))
    }

    fn named(key: NamedKey) -> KeyEvent {
        press(Key::Named(key), None)
    }

    const NONE: Modifiers = Modifiers::empty();

    #[test]
    fn typing_and_deleting() {
        let mut bar = FindBar::new("", Point::default());
        for c in "foo bar".chars() {
            assert_eq!(
                bar.key(&typed(c), NONE, &mut MemoryClipboard::default()),
                FindKey::Edited
            );
        }
        assert_eq!(bar.query(), "foo bar");
        bar.key(
            &named(NamedKey::Backspace),
            NONE,
            &mut MemoryClipboard::default(),
        );
        assert_eq!(bar.query(), "foo ba");
        bar.key(
            &named(NamedKey::Backspace),
            Modifiers::ALT,
            &mut MemoryClipboard::default(),
        );
        assert_eq!(bar.query(), "foo ");
        bar.key(&typed('x'), NONE, &mut MemoryClipboard::default());
        bar.key(
            &press(Key::Char('w'), None),
            Modifiers::CTRL,
            &mut MemoryClipboard::default(),
        );
        assert_eq!(bar.query(), "foo ");
        bar.key(&typed('x'), NONE, &mut MemoryClipboard::default());
        let caps_ctrl = Modifiers::CTRL | Modifiers::CAPS_LOCK;
        bar.key(
            &press(Key::Char('w'), None),
            caps_ctrl,
            &mut MemoryClipboard::default(),
        );
        assert_eq!(bar.query(), "foo ", "Caps Lock does not matter");
        bar.key(
            &press(Key::Char('u'), None),
            Modifiers::CTRL,
            &mut MemoryClipboard::default(),
        );
        assert_eq!(bar.query(), "");
        // Graphemes go whole.
        bar.insert("e\u{301}");
        bar.key(
            &named(NamedKey::Backspace),
            NONE,
            &mut MemoryClipboard::default(),
        );
        assert_eq!(bar.query(), "");
        // Control characters are not typed.
        bar.insert("a\x1bb\n");
        assert_eq!(bar.query(), "ab");
        bar.key(
            &named(NamedKey::Backspace),
            Modifiers::SUPER,
            &mut MemoryClipboard::default(),
        );
        assert_eq!(bar.query(), "", "cmd+backspace clears");
    }

    #[test]
    fn a_selected_query_is_replaced_by_typing() {
        let mut bar = FindBar::new("old", Point::default());
        assert!(bar.is_selected());
        bar.key(&typed('n'), NONE, &mut MemoryClipboard::default());
        assert_eq!(bar.query(), "n");
        assert!(!bar.is_selected());
        let mut bar = FindBar::new("old", Point::default());
        bar.key(
            &named(NamedKey::Backspace),
            NONE,
            &mut MemoryClipboard::default(),
        );
        assert_eq!(bar.query(), "", "backspace deletes the selection");
        let mut bar = FindBar::new("old", Point::default());
        assert_eq!(
            bar.key(
                &named(NamedKey::Enter),
                NONE,
                &mut MemoryClipboard::default()
            ),
            FindKey::Next
        );
        bar.key(&typed('s'), NONE, &mut MemoryClipboard::default());
        assert_eq!(bar.query(), "olds", "Enter keeps the query");
    }

    #[test]
    fn keys_for_moving_and_closing() {
        let mut bar = FindBar::new("x", Point::default());
        let enter = named(NamedKey::Enter);
        assert_eq!(
            bar.key(&enter, NONE, &mut MemoryClipboard::default()),
            FindKey::Next
        );
        assert_eq!(
            bar.key(&enter, Modifiers::SHIFT, &mut MemoryClipboard::default()),
            FindKey::Previous
        );
        assert_eq!(
            bar.key(
                &named(NamedKey::ArrowUp),
                NONE,
                &mut MemoryClipboard::default()
            ),
            FindKey::Next
        );
        assert_eq!(
            bar.key(
                &named(NamedKey::ArrowDown),
                NONE,
                &mut MemoryClipboard::default()
            ),
            FindKey::Previous
        );
        assert_eq!(
            bar.key(
                &named(NamedKey::Escape),
                NONE,
                &mut MemoryClipboard::default()
            ),
            FindKey::Close
        );
        let tab = named(NamedKey::Tab);
        assert_eq!(
            bar.key(&tab, NONE, &mut MemoryClipboard::default()),
            FindKey::Grow(Side::Right)
        );
        assert_eq!(
            bar.key(&tab, Modifiers::SHIFT, &mut MemoryClipboard::default()),
            FindKey::Grow(Side::Left)
        );
        assert_eq!(
            bar.key(&tab, Modifiers::CTRL, &mut MemoryClipboard::default()),
            FindKey::NotMine,
            "next pane"
        );
        // Shortcuts go to the keybindings.
        let v = press(Key::Char('v'), None);
        assert_eq!(
            bar.key(&v, Modifiers::SUPER, &mut MemoryClipboard::default()),
            FindKey::NotMine
        );
        assert_eq!(
            bar.key(
                &v,
                Modifiers::CTRL | Modifiers::SHIFT,
                &mut MemoryClipboard::default()
            ),
            FindKey::NotMine
        );
        // Releases are the bar's.
        let release = KeyEvent {
            state: KeyState::Release,
            ..typed('a')
        };
        assert_eq!(
            bar.key(&release, NONE, &mut MemoryClipboard::default()),
            FindKey::Swallowed
        );
        assert_eq!(bar.query(), "x");
    }

    #[test]
    fn toggles() {
        let mut bar = FindBar::new("a.c", Point::default());
        assert!(!bar.is_regex());
        assert_eq!(bar.case(), CaseMode::Smart);
        // Alt+R, where Alt is Alt (Linux, or Option acting as Alt).
        let alt_r = KeyEvent {
            mods: Modifiers::ALT,
            ..press(Key::Char('r'), Some("r"))
        };
        assert_eq!(
            bar.key(&alt_r, Modifiers::ALT, &mut MemoryClipboard::default()),
            FindKey::Edited
        );
        assert!(bar.is_regex());
        assert_eq!(bar.query(), "a.c", "no r typed");
        let alt_c = KeyEvent {
            mods: Modifiers::ALT,
            ..press(Key::Char('c'), Some("c"))
        };
        bar.key(&alt_c, Modifiers::ALT, &mut MemoryClipboard::default());
        assert_eq!(bar.case(), CaseMode::Sensitive);
        // Cmd+Alt+C, for Option typing characters on a Mac.
        let cmd_alt = Modifiers::SUPER | Modifiers::ALT;
        let cmd_alt_c = KeyEvent {
            mods: cmd_alt,
            ..press(Key::Char('c'), Some("c"))
        };
        assert_eq!(
            bar.key(&cmd_alt_c, cmd_alt, &mut MemoryClipboard::default()),
            FindKey::Edited
        );
        assert_eq!(bar.case(), CaseMode::Insensitive);
        bar.key(&cmd_alt_c, cmd_alt, &mut MemoryClipboard::default());
        assert_eq!(bar.case(), CaseMode::Smart);
        // Characters Option types are typed: ć (Option+C on Polish Pro),
        // ® (Option+R on a US Mac), ą.
        for (key, text) in [('c', "ć"), ('r', "®"), ('a', "ą")] {
            let option = press(Key::Char(key), Some(text));
            assert_eq!(
                bar.key(&option, Modifiers::ALT, &mut MemoryClipboard::default()),
                FindKey::Edited
            );
        }
        assert_eq!(bar.query(), "a.cć®ą");
        assert!(bar.is_regex());
        assert_eq!(bar.case(), CaseMode::Smart);
    }

    #[test]
    fn invalid_regexes_and_literal_escapes() {
        let mut bar = FindBar::new("(", Point::default());
        assert!(!bar.is_invalid(), "literal");
        assert!(bar.search().is_some());
        bar.key(
            &press(Key::Char('r'), None),
            Modifiers::ALT,
            &mut MemoryClipboard::default(),
        );
        assert!(bar.is_invalid());
        assert!(bar.search().is_none());
        assert_eq!(bar.counter(), "");
        assert_eq!(escape("a.b*(c)"), r"a\.b\*\(c\)");
        let long = "x".repeat(MAX_QUERY + 10);
        assert_eq!(
            FindBar::new(&long, Point::default()).query().len(),
            MAX_QUERY
        );
    }

    #[test]
    fn the_caret_moves_by_characters_words_and_to_the_ends() {
        let mut clipboard = MemoryClipboard::default();
        for mac in [true, false] {
            let (word, line) = if mac {
                (Modifiers::ALT, Modifiers::SUPER)
            } else {
                (Modifiers::CTRL, Modifiers::empty())
            };
            let line_key = if mac {
                named(NamedKey::ArrowLeft)
            } else {
                named(NamedKey::Home)
            };
            let mut bar = FindBar::new("", Point::default());
            bar.mac = mac;
            bar.insert("abc def");
            let left = named(NamedKey::ArrowLeft);
            assert_eq!(bar.key(&left, word, &mut clipboard), FindKey::Moved);
            assert_eq!(bar.cursor(), 4);
            bar.key(&left, NONE, &mut clipboard);
            assert_eq!(bar.cursor(), 3);
            bar.key(&typed('X'), NONE, &mut clipboard);
            assert_eq!(bar.query(), "abcX def", "typed at the caret");
            bar.key(&line_key, line, &mut clipboard);
            bar.key(&typed('Y'), NONE, &mut clipboard);
            assert_eq!(bar.query(), "YabcX def");
            // Shift selects, typing replaces the selection.
            bar.key(
                &named(NamedKey::ArrowRight),
                Modifiers::SHIFT,
                &mut clipboard,
            );
            let cmd_c = press(Key::Char('c'), None);
            let command = if mac {
                Modifiers::SUPER
            } else {
                Modifiers::CTRL
            };
            assert_eq!(bar.key(&cmd_c, command, &mut clipboard), FindKey::Moved);
            assert_eq!(
                clipboard.0.as_deref(),
                Some("a"),
                "copies the selected part"
            );
            bar.key(&typed('Z'), NONE, &mut clipboard);
            assert_eq!(bar.query(), "YZbcX def");
            // Nothing selected: copying is the window's (the terminal's
            // selection).
            assert_eq!(bar.key(&cmd_c, command, &mut clipboard), FindKey::NotMine);
            let cmd_v = press(Key::Char('v'), None);
            assert_eq!(bar.key(&cmd_v, command, &mut clipboard), FindKey::NotMine);
        }
    }

    #[test]
    fn a_selection_used_for_find_replaces_the_query() {
        let mut bar = FindBar::new("old", Point::default());
        bar.key(
            &press(Key::Char('x'), Some("x")),
            Modifiers::empty(),
            &mut MemoryClipboard::default(),
        );
        assert_eq!(bar.query(), "x", "typed over the selected query");
        bar.use_text("a.b");
        assert_eq!(bar.query(), "a.b", "replaced, not appended");
        assert!(!bar.is_selected());
        // Taking regular expressions, it still finds the text as it is.
        bar.key(
            &press(Key::Char('r'), None),
            Modifiers::ALT,
            &mut MemoryClipboard::default(),
        );
        bar.use_text("a.b(");
        assert_eq!(bar.query(), r"a\.b\(");
        assert!(!bar.is_invalid());
        bar.use_text(&"y".repeat(MAX_QUERY * 2));
        assert_eq!(bar.query().len(), MAX_QUERY);
    }

    #[test]
    fn pasting_takes_the_first_line() {
        let mut bar = FindBar::new("", Point::default());
        bar.paste("\n  \nfirst line\r\nsecond");
        assert_eq!(bar.query(), "first line");
    }

    fn term(rows: u16, text: &str) -> Terminal {
        let size = TermSize {
            cols: 20,
            rows,
            cell_width: 10,
            cell_height: 20,
        };
        let mut t = Terminal::new(size, TermConfig::default());
        t.advance(text.as_bytes());
        t
    }

    /// Run the bar until it is idle.
    fn settle(bar: &mut FindBar, t: &mut Terminal) {
        for _ in 0..1000 {
            bar.step(t, Duration::from_millis(50));
            if !bar.is_busy() {
                return;
            }
        }
        panic!("the search does not finish");
    }

    fn current_line(bar: &FindBar, t: &Terminal) -> Option<u64> {
        bar.current()
            .map(|m| m.start.line - t.grid().screen_top_line())
    }

    #[test]
    fn searches_up_from_the_view_and_counts() {
        // Five matches; the view shows all ten lines.
        let mut t = term(
            10,
            "x\r\nfoo 1\r\nfoo 2\r\nx\r\nfoo 3\r\nFOO 4\r\nx\r\nfoo 5",
        );
        let bottom = t.grid().viewport_top_line() + 10;
        let mut bar = FindBar::new("", Point::new(bottom, 0));
        bar.insert("foo");
        assert_eq!(bar.counter(), "…");
        settle(&mut bar, &mut t);
        assert_eq!(current_line(&bar, &t), Some(7), "the nearest one up");
        assert_eq!(bar.counter(), "1/5");
        bar.go(Direction::Backward);
        settle(&mut bar, &mut t);
        assert_eq!(current_line(&bar, &t), Some(5));
        assert_eq!(bar.counter(), "2/5");
        bar.go(Direction::Forward);
        settle(&mut bar, &mut t);
        assert_eq!(bar.counter(), "1/5");
        // Past the newest match it wraps to the oldest.
        bar.go(Direction::Forward);
        settle(&mut bar, &mut t);
        assert_eq!(current_line(&bar, &t), Some(1));
        assert_eq!(bar.counter(), "5/5");
        bar.go(Direction::Backward);
        settle(&mut bar, &mut t);
        assert_eq!(bar.counter(), "1/5", "and from the oldest to the newest");
        // Smart case: an upper case letter makes case matter.
        bar.set_query("FOO");
        settle(&mut bar, &mut t);
        assert_eq!(bar.counter(), "1/1");
        bar.key(
            &press(Key::Char('c'), None),
            Modifiers::ALT,
            &mut MemoryClipboard::default(),
        );
        bar.key(
            &press(Key::Char('c'), None),
            Modifiers::ALT,
            &mut MemoryClipboard::default(),
        );
        assert_eq!(bar.case(), CaseMode::Insensitive);
        settle(&mut bar, &mut t);
        assert_eq!(bar.counter(), "1/5");
        bar.set_query("nothing");
        settle(&mut bar, &mut t);
        assert_eq!(bar.counter(), "0/0");
        assert_eq!(bar.current(), None);
    }

    #[test]
    fn searching_down_first() {
        let mut t = term(10, "foo 1\r\nfoo 2\r\nfoo 3");
        let top = t.grid().screen_top_line();
        let mut bar = FindBar::with_direction("foo", Point::new(top + 1, 0), Direction::Forward);
        assert_eq!(bar.direction(), Direction::Forward);
        settle(&mut bar, &mut t);
        assert_eq!(current_line(&bar, &t), Some(2), "the next one down");
        assert_eq!(bar.counter(), "1/3");
    }

    #[test]
    fn regex_search_and_the_count_cap() {
        let mut t = term(4, "a1 b22 c333");
        let mut bar = FindBar::new("", Point::new(u64::MAX, 0));
        bar.key(
            &press(Key::Char('r'), None),
            Modifiers::ALT,
            &mut MemoryClipboard::default(),
        );
        bar.insert(r"\d+");
        settle(&mut bar, &mut t);
        let m = bar.current().expect("a match");
        assert_eq!(t.text_between(m.start, m.end), "333");
        assert_eq!(bar.counter(), "1/3");
        // More matches than counted: ten a line.
        let line = "z ".repeat(10);
        let mut t = term(4, &format!("{line}\r\n").repeat(MAX_COUNT / 10 + 1));
        let mut bar = FindBar::new("z", Point::new(u64::MAX, 0));
        settle(&mut bar, &mut t);
        assert_eq!(bar.counter(), format!("1/{MAX_COUNT}+"));
    }

    #[test]
    fn counts_like_the_terminal_searches() {
        // Wrapped lines are one text; wide characters; empty matches and
        // trailing blanks do not count.
        // 23 characters in 20 columns: the line wraps between "ab" and
        // " ab", and one "b a" spans the rows.
        let mut t = term(4, "ab ab ab ab ab ab ab ab\r\n日本ab   \r\n");
        let mut bar = FindBar::new("", Point::new(u64::MAX, 0));
        bar.key(
            &press(Key::Char('r'), None),
            Modifiers::ALT,
            &mut MemoryClipboard::default(),
        );
        bar.insert("b a|本a");
        settle(&mut bar, &mut t);
        assert_eq!(bar.counter(), "1/8");
        bar.set_query("x*");
        settle(&mut bar, &mut t);
        assert_eq!(bar.counter(), "0/0");
        bar.set_query(" +$");
        settle(&mut bar, &mut t);
        assert_eq!(bar.counter(), "0/0");
    }

    /// The total of the counter.
    fn total(bar: &FindBar) -> String {
        let counter = bar.counter();
        counter
            .split_once('/')
            .map_or(counter.clone(), |(_, t)| t.to_owned())
    }

    /// The total a count from scratch finds.
    fn fresh_total(query: &str, t: &mut Terminal) -> String {
        let mut bar = FindBar::new(query, Point::new(u64::MAX, 0));
        settle(&mut bar, t);
        total(&bar)
    }

    /// New output is counted on its own: lines that became history
    /// keep their matches, so a stream of output does not restart the
    /// count of the whole scrollback.
    #[test]
    fn new_output_does_not_count_everything_again() {
        let mut text = String::new();
        for i in 0..3000 {
            text.push_str(&format!("foo {i}\r\n"));
        }
        let mut t = term(5, &text);
        let mut bar = FindBar::new("foo", Point::new(u64::MAX, 0));
        settle(&mut bar, &mut t);
        assert_eq!(bar.counter(), "1/3000");
        for i in 0..20 {
            t.advance(format!("foo new {i}\r\nbar\r\n").as_bytes());
            // No time to count the history: only the new lines are.
            bar.step(&mut t, Duration::ZERO);
            assert!(!bar.is_busy(), "counted at once");
        }
        // The current match is still the one found first.
        assert_eq!(bar.counter(), "21/3020");
        assert_eq!(fresh_total("foo", &mut t), "3020");
        // The screen can change too: its lines are counted again.
        t.advance(b"\x1b[2J\x1b[Hfoo foo\r\n");
        bar.step(&mut t, Duration::ZERO);
        assert!(!bar.is_busy());
        assert_eq!(total(&bar), fresh_total("foo", &mut t));
    }

    /// Matches on lines that leave the history are no longer counted.
    #[test]
    fn the_count_forgets_lines_that_leave_the_history() {
        let size = TermSize {
            cols: 20,
            rows: 3,
            cell_width: 10,
            cell_height: 20,
        };
        let config = TermConfig {
            scrollback_lines: 10,
            ..TermConfig::default()
        };
        let mut t = Terminal::new(size, config);
        t.advance(b"foo 1\r\nfoo 2\r\nfoo 3\r\n");
        let mut bar = FindBar::new("foo", Point::new(u64::MAX, 0));
        settle(&mut bar, &mut t);
        assert_eq!(bar.counter(), "1/3");
        for i in 0..4 {
            t.advance(b"x\r\nx\r\nx\r\n");
            bar.step(&mut t, Duration::ZERO);
            assert!(!bar.is_busy());
            assert_eq!(total(&bar), fresh_total("foo", &mut t), "round {i}");
        }
        assert_eq!(total(&bar), "0");
    }

    /// The text of the shown match.
    fn shown(bar: &FindBar, t: &Terminal) -> String {
        let m = bar.shown_match().expect("a match");
        t.text_between(m.start, m.end)
    }

    #[test]
    fn tab_and_shift_tab_grow_the_match_by_words() {
        let mut t = term(4, "say: foobar baz qux");
        let mut bar = FindBar::new("bar", Point::new(u64::MAX, 0));
        settle(&mut bar, &mut t);
        assert_eq!(shown(&bar, &t), "bar");
        assert!(bar.grow(&mut t, Side::Right));
        assert_eq!(shown(&bar, &t), "bar baz", "past the blank, the next word");
        assert!(bar.grow(&mut t, Side::Left));
        assert_eq!(shown(&bar, &t), "foobar baz", "the rest of its word");
        assert!(bar.grow(&mut t, Side::Left));
        assert_eq!(
            shown(&bar, &t),
            "say: foobar baz",
            "the colon is a separator"
        );
        assert!(!bar.grow(&mut t, Side::Left), "the start of the buffer");
        assert_eq!(bar.counter(), "1/1", "the count is the match's");
        assert_eq!(
            bar.current().map(|m| t.text_between(m.start, m.end)),
            Some("bar".into())
        );
        // A new query starts from its match again.
        bar.set_query("baz");
        settle(&mut bar, &mut t);
        assert_eq!(shown(&bar, &t), "baz");
    }

    #[test]
    fn growing_crosses_wrapped_rows_and_line_ends() {
        // 20 columns: "alpha" wraps into "betagamma" on the next row.
        let mut t = term(5, "xxxxxxxxxxxxxxx alphabetagamma\r\nnext line");
        let mut bar = FindBar::new("alpha", Point::new(u64::MAX, 0));
        settle(&mut bar, &mut t);
        assert!(bar.grow(&mut t, Side::Right));
        assert_eq!(shown(&bar, &t), "alphabetagamma", "the word goes on");
        assert!(bar.grow(&mut t, Side::Right));
        assert_eq!(
            shown(&bar, &t),
            "alphabetagamma\nnext",
            "onto the next line"
        );
        assert!(bar.grow(&mut t, Side::Right));
        assert!(!bar.grow(&mut t, Side::Right), "the end of the text");
        assert_eq!(shown(&bar, &t), "alphabetagamma\nnext line");
        // Going to the next match drops what grew.
        bar.go(Direction::Backward);
        settle(&mut bar, &mut t);
        assert_eq!(shown(&bar, &t), "alpha");
    }

    /// Copy what the bar chose since the last frame, as the window does
    /// before each frame.
    fn frame(bar: &mut FindBar, t: &mut Terminal, copied: &mut Copied, clipboard: &mut Clipboard) {
        settle(bar, t);
        if let Some(m) = bar.take_chosen() {
            let text = t.text_between(m.start, m.end);
            copied.copy(clipboard, &FindConfig::default(), &text);
        }
    }

    fn history(clipboard: &Clipboard) -> Vec<String> {
        clipboard
            .history()
            .entries()
            .map(|e| e.to_string())
            .collect()
    }

    #[test]
    fn a_search_typed_then_closed_copies_and_selects_nothing() {
        let mut t = term(4, "alpha beta gamma");
        let mut clipboard = Clipboard::in_memory();
        clipboard.set_text(Selection::Clipboard, "12345");
        let mut copied = Copied::default();
        // The bar opens with the last query, already searched.
        let mut bar = FindBar::new("beta", Point::new(u64::MAX, 0));
        frame(&mut bar, &mut t, &mut copied, &mut clipboard);
        assert_eq!(shown(&bar, &t), "beta", "found and shown");
        assert!(!bar.is_chosen());
        assert_eq!(
            bar.key(
                &named(NamedKey::Escape),
                NONE,
                &mut MemoryClipboard::default()
            ),
            FindKey::Close
        );
        assert_eq!(bar.select_chosen(&mut t), None, "nothing selected");
        assert_eq!(t.selection_text(), None);
        // Typing finds matches without choosing them.
        bar.set_query("gam");
        frame(&mut bar, &mut t, &mut copied, &mut clipboard);
        assert_eq!(shown(&bar, &t), "gam");
        assert_eq!(bar.select_chosen(&mut t), None);
        assert_eq!(
            clipboard.text(Selection::Clipboard).as_deref(),
            Some("12345"),
            "the clipboard kept what it had"
        );
        assert_eq!(history(&clipboard), ["12345"]);
    }

    #[test]
    fn enter_takes_the_match_shown_then_goes_on_copying_each() {
        let mut t = term(6, "foo 1\r\nfoo 2\r\nfoo 3");
        let mut clipboard = Clipboard::in_memory();
        let mut copied = Copied::default();
        let mut bar = FindBar::new("", Point::new(u64::MAX, 0));
        bar.set_query(r"foo \d");
        bar.key(
            &KeyEvent {
                mods: Modifiers::ALT,
                ..press(Key::Char('r'), Some("r"))
            },
            Modifiers::ALT,
            &mut MemoryClipboard::default(),
        );
        frame(&mut bar, &mut t, &mut copied, &mut clipboard);
        assert_eq!(shown(&bar, &t), "foo 3", "the nearest");
        assert_eq!(clipboard.text(Selection::Clipboard), None, "not as typed");
        // Enter takes it where it is.
        assert_eq!(
            bar.key(
                &named(NamedKey::Enter),
                NONE,
                &mut MemoryClipboard::default()
            ),
            FindKey::Chosen
        );
        frame(&mut bar, &mut t, &mut copied, &mut clipboard);
        assert_eq!(shown(&bar, &t), "foo 3");
        assert_eq!(
            clipboard.text(Selection::Clipboard).as_deref(),
            Some("foo 3")
        );
        assert_eq!(clipboard.text(Selection::Primary).as_deref(), Some("foo 3"));
        // Again: the next one up.
        assert_eq!(
            bar.key(
                &named(NamedKey::Enter),
                NONE,
                &mut MemoryClipboard::default()
            ),
            FindKey::Next
        );
        bar.go(Direction::Backward);
        frame(&mut bar, &mut t, &mut copied, &mut clipboard);
        assert_eq!(shown(&bar, &t), "foo 2");
        assert_eq!(
            clipboard.text(Selection::Clipboard).as_deref(),
            Some("foo 2")
        );
        // Up goes on at once.
        assert_eq!(
            bar.key(
                &named(NamedKey::ArrowUp),
                NONE,
                &mut MemoryClipboard::default()
            ),
            FindKey::Next
        );
        bar.go(Direction::Backward);
        frame(&mut bar, &mut t, &mut copied, &mut clipboard);
        assert_eq!(
            clipboard.text(Selection::Clipboard).as_deref(),
            Some("foo 1")
        );
        assert_eq!(history(&clipboard), ["foo 1"], "one entry for the search");
        // Closing selects what was copied, and copies nothing more.
        assert_eq!(bar.select_chosen(&mut t).as_deref(), Some("foo 1"));
        assert_eq!(bar.take_chosen(), None);
        // Typing again: no longer chosen.
        bar.insert(" ");
        frame(&mut bar, &mut t, &mut copied, &mut clipboard);
        assert!(!bar.is_chosen());
    }

    #[test]
    fn tab_copies_the_grown_match_and_leaves_one_history_entry() {
        let mut t = term(4, "alpha beta gamma delta");
        let mut bar = FindBar::new("", Point::new(u64::MAX, 0));
        let mut clipboard = Clipboard::in_memory();
        clipboard.set_text(Selection::Clipboard, "older");
        let mut copied = Copied::default();
        // As the window does: a key, then a frame.
        for c in "gam".chars() {
            assert_eq!(
                bar.key(&typed(c), NONE, &mut MemoryClipboard::default()),
                FindKey::Edited
            );
            frame(&mut bar, &mut t, &mut copied, &mut clipboard);
        }
        // Tab twice: the rest of "gamma", then "delta".
        for want in ["gamma", "gamma delta"] {
            assert_eq!(
                bar.key(&named(NamedKey::Tab), NONE, &mut MemoryClipboard::default()),
                FindKey::Grow(Side::Right)
            );
            assert!(bar.grow(&mut t, Side::Right));
            frame(&mut bar, &mut t, &mut copied, &mut clipboard);
            assert_eq!(clipboard.text(Selection::Clipboard).as_deref(), Some(want));
        }
        assert_eq!(t.selection_text(), None, "nothing selected while searching");
        assert_eq!(
            bar.key(
                &named(NamedKey::Escape),
                NONE,
                &mut MemoryClipboard::default()
            ),
            FindKey::Close
        );
        assert_eq!(bar.select_chosen(&mut t).as_deref(), Some("gamma delta"));
        assert_eq!(t.selection_text().as_deref(), Some("gamma delta"));
        assert_eq!(
            history(&clipboard),
            ["gamma delta", "older"],
            "one entry, not one a key"
        );
        // A text that was in the history before stays there.
        let mut copied = Copied::default();
        let config = FindConfig::default();
        assert!(copied.copy(&mut clipboard, &config, "older"));
        assert!(copied.copy(&mut clipboard, &config, "new"));
        assert_eq!(history(&clipboard), ["new", "older", "gamma delta"]);
    }

    #[test]
    fn copy_on_find_off_or_no_match_copies_nothing() {
        let mut t = term(4, "alpha beta");
        let mut clipboard = Clipboard::in_memory();
        let off = FindConfig {
            copy_on_find: false,
        };
        let mut bar = FindBar::new("beta", Point::new(u64::MAX, 0));
        settle(&mut bar, &mut t);
        assert_eq!(
            bar.key(
                &named(NamedKey::Enter),
                NONE,
                &mut MemoryClipboard::default()
            ),
            FindKey::Chosen
        );
        let m = bar.take_chosen().expect("chosen");
        let text = t.text_between(m.start, m.end);
        assert!(!Copied::default().copy(&mut clipboard, &off, &text));
        assert!(!Copied::default().copy(&mut clipboard, &FindConfig::default(), ""));
        assert_eq!(
            bar.select_chosen(&mut t).as_deref(),
            Some("beta"),
            "still selected"
        );
        assert_eq!(clipboard.text(Selection::Clipboard), None);
        assert_eq!(clipboard.text(Selection::Primary), None);
        assert!(clipboard.history().is_empty());
        let mut bar = FindBar::new("nothing", Point::new(u64::MAX, 0));
        settle(&mut bar, &mut t);
        assert_eq!(
            bar.key(
                &named(NamedKey::Enter),
                NONE,
                &mut MemoryClipboard::default()
            ),
            FindKey::Next
        );
        bar.go(Direction::Backward);
        settle(&mut bar, &mut t);
        assert_eq!(bar.take_chosen(), None);
        assert_eq!(bar.select_chosen(&mut t), None);
    }

    #[test]
    fn growing_without_a_match_does_nothing() {
        let mut t = term(4, "hello");
        let mut bar = FindBar::new("nothing", Point::new(u64::MAX, 0));
        settle(&mut bar, &mut t);
        assert!(!bar.grow(&mut t, Side::Right));
        assert_eq!(bar.shown_match(), None);
    }

    #[test]
    fn a_new_match_out_of_view_is_scrolled_to() {
        let mut text = String::from("needle\r\n");
        for i in 0..50 {
            text.push_str(&format!("line {i}\r\n"));
        }
        let mut t = term(5, &text);
        let bottom = t.grid().viewport_top_line() + 5;
        let mut bar = FindBar::new("needle", Point::new(bottom, 0));
        settle(&mut bar, &mut t);
        let m = bar.current().expect("found");
        let top = t.grid().viewport_top_line();
        assert!((top..top + 5).contains(&m.start.line), "in view");
        assert!(t.grid().display_offset() > 0);
    }
}
