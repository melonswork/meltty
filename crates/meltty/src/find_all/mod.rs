//! Find in all panes (`find_in_all_panes`, like iTerm2's Find Globally):
//! one query searched in every pane of the current tab, or of every tab
//! of every window, the matches listed under their pane, newest first.
//!
//! This is its pure state: the query field, the toggles (scope, case,
//! regular expressions), the search ([`engine`]), the list and the keys.
//! The window draws it in the command palette's box and does what it
//! decides: scrolling a pane to the chosen match, going to it.
//!
//! - Typing searches again after a short pause ([`DEBOUNCE`]), toggles at
//!   once.
//! - Up and Down choose a match, Enter goes there, Escape closes.
//! - `alt+a`, `alt+c`, `alt+r` (or with Cmd on macOS, where Option types
//!   characters) toggle the scope, cycle the case and toggle regular
//!   expressions, as in the search bar.
//! - The query and the toggles are remembered while meltty runs.

pub mod engine;

use std::sync::Arc;
use std::time::{Duration, Instant};

use meltty_input::{Key, KeyEvent, KeyState, Modifiers, NamedKey};
use meltty_term::{Match, RegexSearch};
use parking_lot::Mutex;

pub use engine::{Hit, PaneResults, PanesSearch, Target};

use crate::command_palette::{FieldChip, PaletteView, RowView};
use crate::find::{self, CaseMode};
use crate::pane::PaneId;
use crate::settings::text_field::{ClipboardAccess, FieldKey, TextField};

/// How long typing pauses before the panes are searched again.
pub const DEBOUNCE: Duration = Duration::from_millis(80);

/// Width of the box in points, in windows wide enough.
pub const WIDTH_PT: f32 = 820.0;

/// Most rows shown at once.
pub const MAX_ROWS: usize = 16;

/// Longest query, in bytes.
const MAX_QUERY: usize = 1024;

/// Which panes are searched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scope {
    /// The panes of the window's current tab.
    #[default]
    Tab,
    /// Every pane of every tab of every window.
    All,
}

/// The query and the toggles, kept from one opening to the next.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choices {
    /// The query.
    pub query: String,
    /// Which panes.
    pub scope: Scope,
    /// How case is treated.
    pub case: CaseMode,
    /// Regular expressions, else literal text.
    pub regex: bool,
}

/// The choices of the last find in all panes, while meltty runs.
static LAST: Mutex<Option<Choices>> = Mutex::new(None);

impl Choices {
    /// The choices made last (the defaults the first time).
    pub fn last() -> Choices {
        LAST.lock().clone().unwrap_or_default()
    }

    /// Keep these for the next opening.
    pub fn remember(self) {
        *LAST.lock() = Some(self);
    }

    /// The last choices searching for `text` as it is (no regular
    /// expression), for the next opening.
    pub fn remember_text(text: String) {
        Choices {
            query: text,
            regex: false,
            ..Choices::last()
        }
        .remember();
    }
}

/// The query a paste of `text` makes: its first line that is not blank,
/// within [`MAX_QUERY`] bytes; `None` when every line is blank.
pub fn query_of(text: &str) -> Option<String> {
    let line = text.lines().find(|l| !l.trim().is_empty())?;
    let line = line.trim_end_matches('\r');
    let mut end = line.len().min(MAX_QUERY);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    Some(line[..end].to_owned())
}

/// A pane that may be searched.
#[derive(Debug, Clone)]
pub struct Candidate {
    /// The pane, its terminal and its label.
    pub target: Target,
    /// Whether it is in the current tab of the window searching.
    pub in_tab: bool,
    /// When it last got the focus, for the order of the list (see
    /// [`crate::sessions::by_recent_focus`]).
    pub focused_at: u64,
}

/// A match to go to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Its pane.
    pub pane: PaneId,
    /// Its cells.
    pub found: Match,
}

/// What a key did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FindAllKey {
    /// Something changed: draw again.
    Redraw,
    /// Nothing to do, but the key was used.
    Swallowed,
    /// Close, changing nothing.
    Close,
    /// Close and go to this match.
    Go(Found),
    /// Not a key it uses (a shortcut): for the keybindings.
    Bindings,
}

/// A line of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    /// The header of a pane, by index in the search.
    Header(usize),
    /// Hit `.1` of pane `.0`.
    Hit(usize, usize),
}

/// The toggles' labels, in their order in the field.
const SCOPE_TAB: &str = "This tab";
const SCOPE_ALL: &str = "All tabs";

/// Find in all panes.
#[derive(Debug)]
pub struct FindAll {
    candidates: Vec<Candidate>,
    query: TextField,
    scope: Scope,
    case: CaseMode,
    regex: bool,
    search: PanesSearch,
    /// The query is not a valid regular expression.
    invalid: bool,
    /// Changes with the pattern searched for.
    serial: u64,
    /// When the query was edited, if the panes are not searched for it
    /// yet.
    edited: Option<Instant>,
    lines: Vec<Line>,
    /// The header of each pane, by index in the search.
    headers: Vec<String>,
    /// What [`lines`](Self::lines) and the count were built from: the
    /// search's [`changes`](PanesSearch::changes) and whether it was
    /// done.
    built_for: Option<(u64, bool)>,
    /// The chosen line.
    selected: usize,
    /// The choice was made with the keys or the mouse (else the first
    /// match is chosen as results come in).
    chosen: bool,
    /// The first line shown.
    first: usize,
    /// How many rows are shown.
    shown: usize,
    /// The line under the pointer.
    hovered: Option<usize>,
    /// The match count, shown in the field.
    status: String,
    /// macOS key conventions.
    mac: bool,
}

impl FindAll {
    /// Find in all panes over `candidates`, starting from `choices`
    /// (their query selected, so typing replaces it).
    pub fn new(candidates: Vec<Candidate>, choices: Choices, mac: bool) -> FindAll {
        let mut find = FindAll {
            candidates,
            query: TextField::new(&choices.query),
            scope: choices.scope,
            case: choices.case,
            regex: choices.regex,
            search: PanesSearch::new(Vec::new(), None),
            invalid: false,
            serial: 0,
            edited: None,
            lines: Vec::new(),
            headers: Vec::new(),
            built_for: None,
            selected: 0,
            chosen: false,
            first: 0,
            shown: MAX_ROWS,
            hovered: None,
            status: String::new(),
            mac,
        };
        find.query.select_all();
        find.retarget();
        find
    }

    /// The query and the toggles, to remember.
    pub fn choices(&self) -> Choices {
        Choices {
            query: self.query.text().to_owned(),
            scope: self.scope,
            case: self.case,
            regex: self.regex,
        }
    }

    /// Which panes are searched.
    pub fn scope(&self) -> Scope {
        self.scope
    }

    /// The search, for what it found.
    pub fn search(&self) -> &PanesSearch {
        &self.search
    }

    /// The pattern searched for and its serial, to highlight it.
    pub fn pattern(&self) -> Option<(Arc<RegexSearch>, u64)> {
        self.search.regex().map(|r| (r.clone(), self.serial))
    }

    /// Whether the query is not a valid regular expression.
    pub fn is_invalid(&self) -> bool {
        self.invalid
    }

    /// Whether there is work left: a pause after typing, or panes still
    /// to search.
    pub fn is_busy(&self) -> bool {
        self.edited.is_some() || !self.search.is_done()
    }

    /// A number that changes whenever what was found does.
    pub fn changes(&self) -> u64 {
        self.search.changes()
    }

    /// Search the panes again for the scope chosen.
    fn retarget(&mut self) {
        let all = self.scope == Scope::All;
        let targets = self
            .candidates
            .iter()
            .filter(|c| all || c.in_tab)
            .map(|c| c.target.clone())
            .collect();
        self.search = PanesSearch::new(targets, None);
        self.compile();
    }

    /// Search again for the query.
    fn compile(&mut self) {
        self.edited = None;
        self.serial += 1;
        self.invalid = false;
        let query = self.query.text();
        let regex = if query.is_empty() {
            None
        } else {
            match find::compile(query, self.regex, self.case) {
                Ok(search) => Some(Arc::new(search)),
                Err(_) => {
                    self.invalid = true;
                    None
                }
            }
        };
        self.search.restart(regex);
        self.lines.clear();
        self.built_for = None;
        self.selected = 0;
        self.chosen = false;
        self.first = 0;
        self.hovered = None;
        self.refresh();
    }

    /// The query was edited: search again after a pause.
    fn edited(&mut self, now: Instant) {
        self.edited = Some(now);
        self.chosen = false;
    }

    /// Search for about `budget`, first for the query if typing paused
    /// long enough at `now`, and bring the list up to date. Returns
    /// whether there is more to do.
    pub fn step(&mut self, now: Instant, budget: Duration) -> bool {
        if self
            .edited
            .is_some_and(|at| now.saturating_duration_since(at) >= DEBOUNCE)
        {
            self.compile();
        }
        if self.edited.is_none() {
            self.search.step(now, budget);
        }
        self.refresh();
        self.is_busy()
    }

    /// Bring the lines, the headers and the count up to date with the
    /// search. A match chosen stays chosen while it is found; when its
    /// pane is searched again, the nearest one is.
    fn refresh(&mut self) {
        let key = (self.search.changes(), self.search.is_done());
        if self.built_for == Some(key) {
            return;
        }
        self.built_for = Some(key);
        let chosen = self.selected().filter(|_| self.chosen);
        let panes = self.search.panes();
        self.headers.resize_with(panes.len(), String::new);
        self.lines.clear();
        for (i, (pane, header)) in panes.iter().zip(&mut self.headers).enumerate() {
            if pane.count() == 0 {
                continue;
            }
            header.clear();
            header.push_str(pane.label());
            header.push_str("  ·  ");
            header.push_str(&count_text(pane.count(), pane.hits().len()));
            self.lines.push(Line::Header(i));
            self.lines
                .extend((0..pane.hits().len()).map(|hit| Line::Hit(i, hit)));
        }
        self.status = match (self.search.total(), self.search.is_done()) {
            (_, _) if self.query.text().is_empty() || self.invalid => String::new(),
            (n, true) => matches_text(n),
            (n, false) => format!("{}…", matches_text(n)),
        };
        self.hovered = self.hovered.filter(|&i| self.hit_at(i).is_some());
        let last = self.lines.len().saturating_sub(1);
        let selected = match &chosen {
            None => self.next_hit(0, true),
            Some(found) => self.line_of(found).or_else(|| {
                let near = self.selected.min(last);
                self.next_hit(near, true)
                    .or_else(|| self.next_hit(near, false))
            }),
        };
        let selected = selected.unwrap_or(0);
        if selected != self.selected || chosen.is_none() {
            self.selected = selected;
            self.keep_in_view();
        }
        // Fewer lines than before.
        self.first = self
            .first
            .min(self.lines.len().saturating_sub(self.shown.max(1)));
    }

    /// The line of `found`, if it is listed.
    fn line_of(&self, found: &Found) -> Option<usize> {
        (0..self.lines.len()).find(|&line| {
            self.hit_at(line)
                .is_some_and(|(pane, hit)| pane.pane() == found.pane && hit.found == found.found)
        })
    }

    /// The pane and match on line `line`, if it is a match.
    fn hit_at(&self, line: usize) -> Option<(&PaneResults, &Hit)> {
        match *self.lines.get(line)? {
            Line::Hit(pane, hit) => {
                let results = self.search.panes().get(pane)?;
                Some((results, results.hits().get(hit)?))
            }
            Line::Header(_) => None,
        }
    }

    /// The chosen match.
    pub fn selected(&self) -> Option<Found> {
        let (pane, hit) = self.hit_at(self.selected)?;
        Some(Found {
            pane: pane.pane(),
            found: hit.found,
        })
    }

    /// The first match at or after `line` (`down`), or at or before it.
    fn next_hit(&self, line: usize, down: bool) -> Option<usize> {
        let is_hit = |&i: &usize| matches!(self.lines[i], Line::Hit(..));
        if down {
            (line..self.lines.len()).find(is_hit)
        } else {
            (0..=line.min(self.lines.len().checked_sub(1)?))
                .rev()
                .find(is_hit)
        }
    }

    /// Handle a key at `now`; `raw` are the modifiers held. Copying,
    /// cutting and pasting in the query use `clipboard`.
    pub fn key(
        &mut self,
        key: &KeyEvent,
        raw: Modifiers,
        now: Instant,
        clipboard: &mut dyn ClipboardAccess,
    ) -> FindAllKey {
        if key.state == KeyState::Release {
            return FindAllKey::Swallowed;
        }
        let raw = raw.bindable();
        let plain = raw - Modifiers::SHIFT;
        let ctrl = raw == Modifiers::CTRL;
        // As in the search bar: alt+letter toggles unless Option typed a
        // character with it; cmd+alt+letter always does.
        let toggle = raw.contains(Modifiers::ALT)
            && !raw.contains(Modifiers::CTRL)
            && (raw.contains(Modifiers::SUPER) || !find::option_typed(key));
        let last = self.lines.len().saturating_sub(1);
        let page = self.shown.max(1);
        let to_top = (self.mac && raw == Modifiers::SUPER) || ctrl;
        let at = self.selected;
        let (to, down) = match key.key {
            Key::Named(NamedKey::Escape) => return FindAllKey::Close,
            Key::Char('c' | 'g') if ctrl => return FindAllKey::Close,
            Key::Named(NamedKey::Enter) if plain.is_empty() => {
                return match self.selected() {
                    Some(found) => FindAllKey::Go(found),
                    None => FindAllKey::Swallowed,
                };
            }
            Key::Char('a') if toggle => {
                self.scope = match self.scope {
                    Scope::Tab => Scope::All,
                    Scope::All => Scope::Tab,
                };
                self.retarget();
                return FindAllKey::Redraw;
            }
            Key::Char('c') if toggle => {
                self.case = self.case.cycle();
                self.compile();
                return FindAllKey::Redraw;
            }
            Key::Char('r') if toggle => {
                self.regex = !self.regex;
                self.compile();
                return FindAllKey::Redraw;
            }
            Key::Named(NamedKey::ArrowUp) if plain.is_empty() => (at.saturating_sub(1), false),
            Key::Named(NamedKey::ArrowDown) if plain.is_empty() => ((at + 1).min(last), true),
            Key::Char('p') if ctrl => (at.saturating_sub(1), false),
            Key::Char('n') if ctrl => ((at + 1).min(last), true),
            Key::Named(NamedKey::PageUp) if plain.is_empty() => (at.saturating_sub(page), false),
            Key::Named(NamedKey::PageDown) if plain.is_empty() => ((at + page).min(last), true),
            Key::Named(NamedKey::ArrowUp | NamedKey::Home) if to_top => (0, true),
            Key::Named(NamedKey::ArrowDown | NamedKey::End) if to_top => (last, false),
            // Alt makes shortcuts on Linux, never text.
            _ if !self.mac && raw.contains(Modifiers::ALT) => return FindAllKey::Bindings,
            _ => {
                let mut held = key.clone();
                held.mods = raw;
                let before = self.query.text().len();
                return match self.query.key(&held, self.mac, clipboard) {
                    FieldKey::Edited => {
                        self.cap_query(before);
                        self.edited(now);
                        FindAllKey::Redraw
                    }
                    FieldKey::Moved => FindAllKey::Redraw,
                    FieldKey::Submit | FieldKey::Cancel => FindAllKey::Swallowed,
                    FieldKey::NotMine => FindAllKey::Bindings,
                };
            }
        };
        let to = self
            .next_hit(to, down)
            .or_else(|| self.next_hit(to, !down))
            .unwrap_or(at);
        self.choose(to);
        FindAllKey::Redraw
    }

    /// Keep the query within [`MAX_QUERY`] bytes (it had `before`).
    fn cap_query(&mut self, before: usize) {
        let text = self.query.text();
        if text.len() > MAX_QUERY && text.len() > before {
            let mut end = MAX_QUERY;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            let cut = text[..end].to_owned();
            self.query.set_text(&cut);
        }
    }

    /// Text an input method committed, or a paste (its first line): into
    /// the query at `now`. Returns whether it changed.
    pub fn insert(&mut self, text: &str, now: Instant) -> bool {
        let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        let before = (self.query.text().to_owned(), self.query.cursor());
        self.query.insert(line.trim_end_matches('\r'));
        self.cap_query(before.0.len());
        let changed = before != (self.query.text().to_owned(), self.query.cursor());
        if changed {
            self.edited(now);
        }
        changed
    }

    /// Search for `text` as it is (not as a regular expression) at
    /// `now`, instead of the query (`use_selection_for_find`).
    pub fn use_text(&mut self, text: &str, now: Instant) {
        self.query.set_text(text);
        self.cap_query(0);
        if self.regex {
            self.regex = false;
            self.compile();
        }
        self.edited(now);
    }

    /// Text an input method is composing (`None` when it stops).
    pub fn set_preedit(&mut self, preedit: Option<&str>) {
        self.query.set_preedit(preedit);
    }

    /// Toggle chip `chip` (in the order of [`labels`](Self::labels)), as
    /// its key would.
    pub fn toggle(&mut self, chip: usize) {
        match chip {
            0 => {
                self.scope = match self.scope {
                    Scope::Tab => Scope::All,
                    Scope::All => Scope::Tab,
                };
                self.retarget();
            }
            1 => {
                self.case = self.case.cycle();
                self.compile();
            }
            2 => {
                self.regex = !self.regex;
                self.compile();
            }
            _ => {}
        }
    }

    /// Choose line `line`, scrolling it into view.
    fn choose(&mut self, line: usize) {
        self.selected = line.min(self.lines.len().saturating_sub(1));
        self.chosen = true;
        self.keep_in_view();
    }

    /// Scroll the chosen line into view, with its pane's header when
    /// it is the pane's first match.
    fn keep_in_view(&mut self) {
        let shown = self.shown.max(1);
        let header_above =
            self.selected > 0 && matches!(self.lines.get(self.selected - 1), Some(Line::Header(_)));
        let top = self.selected - usize::from(header_above);
        if top < self.first {
            self.first = top;
        } else if self.selected >= self.first + shown {
            self.first = self.selected + 1 - shown;
        }
        self.first = self.first.min(self.lines.len().saturating_sub(shown));
    }

    /// Lines in the list (headers and matches), for the layout.
    pub fn lines(&self) -> usize {
        self.lines.len()
    }

    /// How many rows the window shows.
    pub fn set_shown(&mut self, rows: usize) {
        if rows != self.shown {
            self.shown = rows;
            self.keep_in_view();
        }
    }

    /// Scroll the rows by `lines` (positive is up). Returns whether they
    /// moved.
    pub fn scroll(&mut self, lines: i32) -> bool {
        let max = self.lines.len().saturating_sub(self.shown.max(1));
        let first = if lines > 0 {
            self.first.saturating_sub(lines.unsigned_abs() as usize)
        } else {
            (self.first + lines.unsigned_abs() as usize).min(max)
        };
        let moved = first != self.first;
        self.first = first;
        moved
    }

    /// The pointer is over shown row `row`. Returns whether that changed
    /// what is drawn.
    pub fn hover(&mut self, row: Option<usize>) -> bool {
        let hovered = row
            .filter(|&r| r < self.shown)
            .map(|r| self.first + r)
            .filter(|&i| self.hit_at(i).is_some());
        let changed = hovered != self.hovered;
        self.hovered = hovered;
        changed
    }

    /// A click on shown row `row`: it is chosen and gone to. `None` for
    /// a header or no row.
    pub fn click(&mut self, row: usize) -> Option<FindAllKey> {
        if row >= self.shown {
            return None;
        }
        let line = self.first + row;
        self.hit_at(line)?;
        self.choose(line);
        self.selected().map(FindAllKey::Go)
    }

    /// The chips' labels, in order: scope, case, regex.
    pub fn labels(&self) -> [&'static str; 3] {
        self.chips().map(|c| c.label)
    }

    fn chips(&self) -> [FieldChip; 3] {
        let scope = match self.scope {
            Scope::Tab => SCOPE_TAB,
            Scope::All => SCOPE_ALL,
        };
        let case = match self.case {
            CaseMode::Smart | CaseMode::Sensitive => "Aa",
            CaseMode::Insensitive => "aa",
        };
        [
            FieldChip {
                label: scope,
                on: self.scope == Scope::All,
            },
            FieldChip {
                label: case,
                on: self.case != CaseMode::Smart,
            },
            FieldChip {
                label: ".*",
                on: self.regex,
            },
        ]
    }

    /// What to draw.
    pub fn view(&self) -> PaletteView<'_> {
        let shown = self.shown.min(self.lines.len().saturating_sub(self.first));
        let rows = self
            .lines
            .get(self.first..self.first + shown)
            .unwrap_or_default()
            .iter()
            .enumerate()
            .map(|(row, line)| match *line {
                Line::Header(pane) => RowView {
                    title: self.headers.get(pane).map_or("", String::as_str),
                    marks: &[],
                    keys: &[],
                    swatch: None,
                    color: None,
                    header: true,
                },
                Line::Hit(..) => {
                    let (title, marks) = self
                        .hit_at(self.first + row)
                        .map_or(("", &[][..]), |(results, hit)| {
                            (results.snippet(hit), results.marks(hit))
                        });
                    RowView {
                        title,
                        marks,
                        keys: &[],
                        swatch: None,
                        color: None,
                        header: false,
                    }
                }
            })
            .collect();
        let row_of = |i: usize| {
            (self.first..self.first + shown)
                .contains(&i)
                .then(|| i - self.first)
        };
        let placeholder = match self.scope {
            Scope::Tab => "Find in the panes of this tab",
            Scope::All => "Find in every pane of every tab",
        };
        let no_matches = if self.query.text().is_empty() {
            // Option+A types a character on macOS (unless it is Alt).
            if self.mac {
                "Type to search; ⌥⌘A: this tab or all tabs"
            } else {
                "Type to search; Alt+A: this tab or all tabs"
            }
        } else if self.invalid {
            "Not a valid regular expression"
        } else if self.is_busy() {
            "Searching…"
        } else {
            "No matches"
        };
        PaletteView {
            query: self.query.text(),
            cursor: self.query.cursor(),
            selection: self.query.selection(),
            preedit: self.query.preedit(),
            placeholder,
            no_matches,
            rows,
            selected: self.hit_at(self.selected).and(row_of(self.selected)),
            hovered: self.hovered.and_then(row_of),
            first: self.first,
            total: self.lines.len(),
            chips: self.chips().to_vec(),
            status: &self.status,
        }
    }
}

/// "1 match", "12 matches".
fn matches_text(n: usize) -> String {
    match n {
        1 => "1 match".to_owned(),
        n => format!("{n} matches"),
    }
}

/// A pane's count: all of them, or how many of them are listed.
fn count_text(count: usize, kept: usize) -> String {
    if kept < count {
        format!("{} ({kept} listed)", matches_text(count))
    } else {
        matches_text(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::text_field::MemoryClipboard;
    use meltty_term::{TermConfig, TermSize, Terminal};
    use parking_lot::FairMutex;

    const NONE: Modifiers = Modifiers::empty();

    fn candidate(label: &str, text: &str, in_tab: bool) -> Candidate {
        let size = TermSize {
            cols: 40,
            rows: 5,
            cell_width: 10,
            cell_height: 20,
        };
        let mut t = Terminal::new(size, TermConfig::default());
        t.advance(text.as_bytes());
        Candidate {
            target: Target {
                pane: PaneId::next(),
                term: Arc::new(FairMutex::new(t)),
                label: label.to_owned(),
            },
            in_tab,
            focused_at: 0,
        }
    }

    /// Two panes in this tab, one in another.
    fn three_panes() -> Vec<Candidate> {
        vec![
            candidate("left", "make test\r\nError: disk full\r\n", true),
            candidate("right", "error in line 3\r\nok\r\n", true),
            candidate("other tab", "ERROR again\r\n", false),
        ]
    }

    fn open(query: &str) -> FindAll {
        let choices = Choices {
            query: query.to_owned(),
            ..Choices::default()
        };
        FindAll::new(three_panes(), choices, false)
    }

    fn settle(f: &mut FindAll) {
        let later = Instant::now() + DEBOUNCE * 2;
        for _ in 0..1000 {
            if !f.step(later, Duration::from_millis(50)) {
                return;
            }
        }
        panic!("the search does not end");
    }

    fn press(f: &mut FindAll, key: Key, text: Option<&str>, mods: Modifiers) -> FindAllKey {
        let event = KeyEvent {
            key,
            text: text.map(str::to_owned),
            mods,
            ..KeyEvent::default()
        };
        f.key(
            &event,
            mods,
            Instant::now(),
            &mut MemoryClipboard::default(),
        )
    }

    fn named(f: &mut FindAll, key: NamedKey) -> FindAllKey {
        press(f, Key::Named(key), None, NONE)
    }

    /// The rows as drawn: headers in brackets.
    fn rows(f: &FindAll) -> Vec<String> {
        f.view()
            .rows
            .iter()
            .map(|r| {
                if r.header {
                    format!("[{}]", r.title)
                } else {
                    r.title.to_owned()
                }
            })
            .collect()
    }

    #[test]
    fn smart_case_in_this_tab() {
        let mut f = open("error");
        settle(&mut f);
        assert_eq!(
            rows(&f),
            [
                "[left  ·  1 match]",
                "Error: disk full",
                "[right  ·  1 match]",
                "error in line 3",
            ]
        );
        assert_eq!(f.view().status, "2 matches");
        assert_eq!(f.view().selected, Some(1), "the first match");
    }

    #[test]
    fn the_count_says_when_the_last_pane_had_no_match() {
        let panes = vec![
            candidate("first", "error here\r\n", true),
            candidate("last", "nothing\r\n", true),
        ];
        let choices = Choices {
            query: "error".into(),
            ..Choices::default()
        };
        let mut f = FindAll::new(panes, choices, false);
        // A slice a frame: the last one finds nothing.
        while f.step(Instant::now(), Duration::ZERO) {}
        assert!(f.search().is_done());
        assert_eq!(f.view().status, "1 match");
    }

    #[test]
    fn all_tabs_case_and_regex_toggles() {
        let mut f = open("error");
        let alt = Modifiers::ALT;
        assert_eq!(
            press(&mut f, Key::Char('a'), Some("a"), alt),
            FindAllKey::Redraw
        );
        assert_eq!(f.scope(), Scope::All);
        settle(&mut f);
        assert_eq!(f.search().total(), 3, "every tab");
        assert_eq!(
            f.view().chips[0],
            FieldChip {
                label: "All tabs",
                on: true
            }
        );
        // Sensitive, then insensitive.
        press(&mut f, Key::Char('c'), Some("c"), alt);
        settle(&mut f);
        assert_eq!(f.search().total(), 1, "only the lower case one");
        assert!(f.view().chips[1].on);
        press(&mut f, Key::Char('c'), Some("c"), alt);
        settle(&mut f);
        assert_eq!(f.search().total(), 3);
        assert_eq!(f.view().chips[1].label, "aa");
        // Regular expressions.
        let mut f = open("^(e|E)rr");
        settle(&mut f);
        assert_eq!(f.search().total(), 0, "literal text");
        press(&mut f, Key::Char('r'), Some("r"), alt);
        settle(&mut f);
        assert_eq!(f.search().total(), 2);
        assert!(f.view().chips[2].on);
    }

    #[test]
    fn option_typing_a_character_is_text_and_cmd_option_toggles() {
        let mut f = FindAll::new(three_panes(), Choices::default(), true);
        // Polish Pro: Option+A types ą; the key has no Alt, the
        // modifiers held do.
        let typed = KeyEvent {
            key: Key::Char('a'),
            text: Some("ą".into()),
            ..KeyEvent::default()
        };
        let mut clipboard = MemoryClipboard::default();
        let now = Instant::now();
        assert_eq!(
            f.key(&typed, Modifiers::ALT, now, &mut clipboard),
            FindAllKey::Redraw
        );
        assert_eq!(f.scope(), Scope::Tab);
        assert_eq!(f.view().query, "ą");
        let cmd_alt = Modifiers::SUPER | Modifiers::ALT;
        press(&mut f, Key::Char('a'), Some("a"), cmd_alt);
        assert_eq!(f.scope(), Scope::All);
    }

    #[test]
    fn the_empty_hint_names_a_scope_key_that_works_on_the_platform() {
        let mac = FindAll::new(three_panes(), Choices::default(), true);
        assert!(mac.view().no_matches.contains("⌥⌘A"));
        let linux = FindAll::new(three_panes(), Choices::default(), false);
        assert!(linux.view().no_matches.contains("Alt+A"));
    }

    #[test]
    fn an_invalid_regex_finds_nothing_and_says_so() {
        let choices = Choices {
            query: "(unclosed".to_owned(),
            regex: true,
            ..Choices::default()
        };
        let mut f = FindAll::new(three_panes(), choices, false);
        settle(&mut f);
        assert!(f.is_invalid());
        assert!(f.view().rows.is_empty());
        assert_eq!(f.view().no_matches, "Not a valid regular expression");
        assert_eq!(named(&mut f, NamedKey::Enter), FindAllKey::Swallowed);
    }

    #[test]
    fn typing_searches_again_after_a_pause() {
        let mut f = open("");
        settle(&mut f);
        assert!(f.view().rows.is_empty());
        let t0 = Instant::now();
        let event = KeyEvent {
            key: Key::Char('o'),
            text: Some("o".into()),
            ..KeyEvent::default()
        };
        f.key(&event, NONE, t0, &mut MemoryClipboard::default());
        assert!(f.is_busy());
        f.step(t0 + DEBOUNCE / 2, Duration::from_millis(50));
        assert!(f.view().rows.is_empty(), "not yet");
        f.step(t0 + DEBOUNCE, Duration::from_millis(50));
        settle(&mut f);
        assert!(!f.view().rows.is_empty());
    }

    #[test]
    fn up_down_choose_matches_enter_goes_escape_closes() {
        let mut f = open("e");
        settle(&mut f);
        let first = f.selected().unwrap();
        assert_eq!(f.selected, 1);
        named(&mut f, NamedKey::ArrowDown);
        let second = f.selected().unwrap();
        assert_ne!(first, second);
        // Past the second pane's header.
        while f
            .lines
            .get(f.selected + 1)
            .is_some_and(|l| matches!(l, Line::Hit(..)))
        {
            named(&mut f, NamedKey::ArrowDown);
        }
        let before = f.selected;
        named(&mut f, NamedKey::ArrowDown);
        assert_eq!(f.selected, before + 2, "headers are passed over");
        assert_eq!(
            named(&mut f, NamedKey::Enter),
            FindAllKey::Go(f.selected().unwrap())
        );
        assert_eq!(named(&mut f, NamedKey::Escape), FindAllKey::Close);
        // Shortcuts go to the keybindings.
        assert_eq!(
            press(
                &mut f,
                Key::Char('t'),
                Some("t"),
                Modifiers::CTRL | Modifiers::SHIFT
            ),
            FindAllKey::Bindings
        );
    }

    #[test]
    fn the_chosen_match_stays_as_results_come_in() {
        let mut f = open("e");
        f.step(Instant::now(), Duration::ZERO);
        named(&mut f, NamedKey::ArrowDown);
        let chosen = f.selected();
        settle(&mut f);
        assert_eq!(f.selected(), chosen);
    }

    #[test]
    fn a_chosen_match_stays_chosen_when_another_pane_is_searched_again() {
        let mut f = open("e");
        settle(&mut f);
        // A match of the second pane.
        while f.selected().map(|s| s.pane) == f.search().panes().first().map(|p| p.pane()) {
            named(&mut f, NamedKey::ArrowDown);
        }
        named(&mut f, NamedKey::ArrowDown);
        let chosen = f.selected().unwrap();
        let first = f.search().panes()[0].term().clone();
        first.lock().resize(TermSize {
            cols: 20,
            rows: 5,
            cell_width: 10,
            cell_height: 20,
        });
        settle(&mut f);
        assert_eq!(f.selected(), Some(chosen));
    }

    #[test]
    fn the_list_can_shrink_under_the_rows_shown() {
        let many: String = (0..100).map(|i| format!("hit {i}\r\n")).collect();
        let panes = vec![
            candidate("first", &many, true),
            candidate("second", "hit a\r\nhit b\r\n", true),
        ];
        let choices = Choices {
            query: "hit".into(),
            ..Choices::default()
        };
        let mut f = FindAll::new(panes, choices, false);
        f.set_shown(5);
        settle(&mut f);
        // The last match chosen, the list scrolled to the end.
        press(&mut f, Key::Named(NamedKey::End), None, Modifiers::CTRL);
        assert_eq!(f.view().rows.last().map(|r| r.title), Some("hit a"));
        let chosen = f.selected();
        // The first pane shows another screen, without matches.
        let first = f.search().panes()[0].term().clone();
        first.lock().advance(b"\x1b[?1049h");
        settle(&mut f);
        assert_eq!(f.lines(), 3);
        assert_eq!(rows(&f), ["[second  ·  2 matches]", "hit b", "hit a"]);
        assert_eq!(f.selected(), chosen, "still chosen");
        assert_eq!(f.view().selected, Some(2));
    }

    #[test]
    fn the_found_match_is_in_its_pane() {
        let mut f = open("disk");
        settle(&mut f);
        let found = f.selected().unwrap();
        let candidates = three_panes();
        assert_ne!(found.pane, candidates[0].target.pane, "panes are new");
        let pane = f
            .search()
            .panes()
            .iter()
            .find(|p| p.pane() == found.pane)
            .unwrap();
        let hit = &pane.hits()[0];
        assert_eq!(pane.snippet(hit), "Error: disk full");
        assert_eq!(pane.marks(hit), [7, 8, 9, 10]);
        assert_eq!(hit.found, found.found);
    }

    #[test]
    fn pastes_take_the_first_line_and_the_query_is_capped() {
        let mut f = open("old");
        assert!(f.insert("\n  disk\nfull", Instant::now()));
        assert_eq!(f.view().query, "  disk", "it replaced the selected query");
        f.insert(&"x".repeat(5000), Instant::now());
        assert!(f.view().query.len() <= MAX_QUERY);
    }

    #[test]
    fn counts_past_the_cap_show_in_the_header() {
        let many: String = (0..300).map(|i| format!("hit {i}\r\n")).collect();
        let mut f = FindAll::new(
            vec![candidate("busy", &many, true)],
            Choices {
                query: "hit".into(),
                ..Choices::default()
            },
            false,
        );
        settle(&mut f);
        assert_eq!(rows(&f)[0], "[busy  ·  300 matches (200 listed)]");
        assert_eq!(f.lines(), 1 + engine::MAX_PER_PANE);
    }

    #[test]
    fn choices_are_remembered() {
        let mut f = open("disk");
        press(&mut f, Key::Char('r'), Some("r"), Modifiers::ALT);
        f.choices().remember();
        let last = Choices::last();
        assert_eq!(last.query, "disk");
        assert!(last.regex);
        let f = FindAll::new(three_panes(), last.clone(), false);
        assert_eq!(f.view().selection, Some(0..4), "the query is selected");
        // Text to find (the context menu's selection) is searched as it
        // is, the other toggles kept.
        Choices::remember_text("a.b(".into());
        let text = Choices::last();
        assert_eq!(text.query, "a.b(");
        assert!(!text.regex);
        assert_eq!((text.scope, text.case), (last.scope, last.case));
    }

    #[test]
    fn a_query_from_text_is_its_first_line_within_the_cap() {
        assert_eq!(
            query_of("\n  \r\n  disk\r\nfull").as_deref(),
            Some("  disk")
        );
        assert_eq!(query_of(" \n\t\n"), None);
        assert_eq!(query_of(""), None);
        let long = "é".repeat(MAX_QUERY);
        let query = query_of(&long).expect("a query");
        assert!(query.len() <= MAX_QUERY && query.len() > MAX_QUERY - 2);
        assert!(query.chars().all(|c| c == 'é'));
    }
}
