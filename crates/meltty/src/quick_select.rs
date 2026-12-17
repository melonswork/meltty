//! Quick select: a hint of one or two letters on everything worth picking
//! in a pane's view (links, files, git hashes, UUIDs, IP addresses,
//! numbers and the user's patterns), typed to copy what it marks, or with
//! Shift to open or paste it, like kitty's hints and WezTerm's Quick
//! Select.
//!
//! [`Screen::read`] copies the view's text (under the terminal's lock),
//! [`Screen::hints`] finds the matches in it once (without the lock: it
//! looks for files) and [`QuickSelect`] then only follows the letters
//! typed. The links, files and hashes are found as a click and the
//! context menu find them ([`meltty_term::find_urls`],
//! [`smart::file_names`], [`is_commit_hash`]).

use std::collections::{BTreeMap, HashMap};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use meltty_input::{Key, KeyEvent, KeyState, Modifiers, NamedKey};
use meltty_term::{CellFlags, HyperlinkId, Point, Terminal};
use regex::Regex;

use crate::input::smart::{self, LineText};
use crate::links::{self, Target};
use crate::menu::context::is_commit_hash;
use crate::paint::hints::{HintLabel, HintsView};

/// Most matches of one kind (or one pattern) looked at, so a screen full
/// of numbers stays quick.
const MAX_CANDIDATES: usize = 4096;

/// Most file names looked up on disk, the nearest first.
const MAX_PATH_CHECKS: usize = 256;

/// Longest Quick Select waits for its file lookups, made on a thread of
/// their own: names on a hung network mount must not hang the window.
/// Those not looked up by then get no hint. (Tests, run in parallel on
/// a busy machine, wait longer.)
const PATH_LOOKUP_WAIT: Duration = Duration::from_millis(if cfg!(test) { 5000 } else { 200 });

/// Most bytes of OSC 8 link targets copied from the terminal, the
/// nearest links first.
const MAX_LINK_BYTES: usize = 1 << 20;

/// Most places shown, over all hints.
const MAX_SPOTS: usize = 4096;

/// What a match is, in the order they win where they overlap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// An OSC 8 hyperlink; its target is picked.
    Hyperlink,
    /// A match of one of `quick_select.patterns`.
    Pattern,
    /// A URL in the text.
    Url,
    /// A file or directory that exists.
    Path,
    /// A UUID.
    Uuid,
    /// An IPv6 address.
    Ipv6,
    /// An IPv4 address, with its port if one follows.
    Ipv4,
    /// A git commit hash.
    Hash,
    /// A number of 4 digits or more, with its decimals or the parts of a
    /// date or a time.
    Number,
}

/// Something to pick: what it is, where it shows and its letters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint {
    /// What typing the hint copies.
    pub text: String,
    /// What the first place found shows.
    pub kind: Kind,
    /// What typing it with Shift opens; `None`: Shift pastes `text`.
    pub opens: Option<Target>,
    /// Where the text shows: the first and last cell of each place, the
    /// last one before a wide character's spacer.
    pub spots: Vec<(Point, Point)>,
    /// The letters to type.
    pub label: String,
}

/// Where a scan looks for files, and what else it looks for.
pub struct ScanEnv<'a> {
    /// The pane's working directory, for relative file names.
    pub cwd: Option<&'a Path>,
    /// The home directory, for `~/`.
    pub home: Option<&'a Path>,
    /// Whether a `file:` URL's host is this machine.
    pub is_local: &'a dyn Fn(&str) -> bool,
    /// `quick_select.patterns`, compiled.
    pub patterns: &'a [Regex],
    /// `quick_select.alphabet`.
    pub alphabet: &'a str,
}

/// The text of a pane's view, read under the terminal's lock.
#[derive(Debug, Default)]
pub struct Screen {
    /// The rows in view, with the rows they wrap from and onto, without
    /// the blanks at their ends.
    line: LineText,
    /// The OSC 8 hyperlinks: the bytes of their text and their target in
    /// `targets`.
    hyperlinks: Vec<(Range<usize>, usize)>,
    /// The targets of the hyperlinks, each once.
    targets: Vec<String>,
    /// The first and last line in view.
    view: (u64, u64),
    /// The cell the nearest matches are nearest to: the cursor, or the
    /// bottom left of the view when it is scrolled back.
    anchor: Point,
}

impl Screen {
    /// Copy the view of `term`: the visible rows and the rows they wrap
    /// from and onto ([`smart::MAX_ROWS`] at most each way).
    pub fn read(term: &Terminal) -> Screen {
        let grid = term.grid();
        let top = grid.viewport_top_line();
        let bottom = (top + grid.rows().max(1) as u64 - 1).min(grid.end_line().saturating_sub(1));
        let wrapped = |l: u64| grid.line(l).is_some_and(|row| row.is_wrapped());
        let mut first = top;
        while first > grid.first_line() && top - first < smart::MAX_ROWS && wrapped(first - 1) {
            first -= 1;
        }
        let mut last = bottom;
        while last + 1 < grid.end_line() && last - bottom < smart::MAX_ROWS && wrapped(last) {
            last += 1;
        }
        let mut line = LineText::default();
        line.fill_trimmed(grid, first, last);
        let anchor = if grid.display_offset() == 0 {
            let c = term.cursor();
            Point::new(grid.screen_top_line() + c.row as u64, c.col)
        } else {
            Point::new(bottom, 0)
        };
        // Runs of cells of one hyperlink, joined across wrapped rows.
        let mut runs: Vec<(HyperlinkId, Point, Point)> = Vec::new();
        let mut open = false;
        'rows: for l in first..=last {
            let Some(row) = grid.line(l) else {
                open = false;
                continue;
            };
            for (col, cell) in row.cells().iter().enumerate() {
                if cell
                    .flags
                    .intersects(CellFlags::WIDE_SPACER | CellFlags::LEADING_WIDE_SPACER)
                {
                    continue;
                }
                let here = Point::new(l, col);
                match (cell.hyperlink(), runs.last_mut()) {
                    (Some(id), Some((run, _, end))) if open && *run == id => *end = here,
                    (Some(id), _) => {
                        if runs.len() >= MAX_CANDIDATES {
                            break 'rows;
                        }
                        runs.push((id, here, here));
                        open = true;
                    }
                    (None, _) => open = false,
                }
            }
            open &= row.is_wrapped();
        }
        // Each target copied once, the nearest first, up to a budget: a
        // screen of long links stays small.
        runs.sort_by_key(|&(_, start, end)| distance(anchor, start, end));
        let mut by_id: HashMap<HyperlinkId, Option<usize>> = HashMap::new();
        let mut by_uri: HashMap<&str, usize> = HashMap::new();
        let mut targets: Vec<String> = Vec::new();
        let mut bytes = 0;
        let mut hyperlinks = Vec::new();
        for (id, start, end) in runs {
            let target = *by_id.entry(id).or_insert_with(|| {
                let uri = term.hyperlink(id)?.uri.as_str();
                if let Some(&i) = by_uri.get(uri) {
                    return Some(i);
                }
                if bytes + uri.len() > MAX_LINK_BYTES {
                    return None;
                }
                bytes += uri.len();
                by_uri.insert(uri, targets.len());
                targets.push(uri.to_owned());
                Some(targets.len() - 1)
            });
            if let (Some(target), Some(range)) = (target, line.byte_range(start, end)) {
                hyperlinks.push((range, target));
            }
        }
        Screen {
            line,
            hyperlinks,
            targets,
            view: (top, bottom),
            anchor,
        }
    }

    /// Whether some of the cells `first..=last` are in view, not only on
    /// rows wrapped onto it.
    fn in_view(&self, first: Point, last: Point) -> bool {
        let (top, bottom) = self.view;
        last.line >= top && first.line <= bottom
    }

    /// Everything to pick in the view, nearest the anchor first, with
    /// their letters; empty when there is nothing (or the alphabet has
    /// fewer than two letters).
    pub fn hints(&self, env: &ScanEnv<'_>) -> Vec<Hint> {
        let alphabet: Vec<char> = env.alphabet.chars().collect();
        if alphabet.len() < 2 {
            return Vec::new();
        }
        let text = self.line.text.as_str();
        let mut found = Found::default();
        for (range, target) in &self.hyperlinks {
            found.offer(range.clone(), Kind::Hyperlink, Some(*target), None);
        }
        for pattern in env.patterns {
            for caps in pattern.captures_iter(text).take(MAX_CANDIDATES) {
                let Some(m) = caps.get(1).or_else(|| caps.get(0)) else {
                    continue;
                };
                found.offer(m.range(), Kind::Pattern, None, None);
            }
        }
        for range in meltty_term::find_urls(text).take(MAX_CANDIDATES) {
            found.offer(range, Kind::Url, None, None);
        }
        // Looked up nearest first, so the files likely picked are found
        // on a screen full of names; without a `/` or a letter a name is
        // a number (`0.5`, `10.0.0.1`), not a file.
        let mut names: Vec<_> = smart::file_names(text)
            .filter(|r| {
                let name = &text[r.clone()];
                name.contains('/') || name.chars().any(char::is_alphabetic)
            })
            .filter(|r| !found.overlaps(r))
            .take(MAX_CANDIDATES)
            .filter_map(|r| {
                let (first, last) = self.line.cells_of(r.clone())?;
                self.in_view(first, last)
                    .then(|| (distance(self.anchor, first, last), r))
            })
            .collect();
        names.sort_by_key(|&(near, _)| near);
        names.truncate(MAX_PATH_CHECKS);
        let (cwd, home) = (
            env.cwd.map(Path::to_path_buf),
            env.home.map(Path::to_path_buf),
        );
        let targets = look_up(
            names
                .iter()
                .map(|(_, r)| text[r.clone()].to_owned())
                .collect(),
            PATH_LOOKUP_WAIT,
            move |name| links::path_target(name, cwd.as_deref(), home.as_deref()),
        );
        for ((_, range), target) in names.into_iter().zip(targets) {
            if let Some(target) = target {
                found.offer(range, Kind::Path, None, Some(target));
            }
        }
        // Each with what of a match of its pattern is one.
        type Check = fn(&str, Range<usize>) -> Option<Range<usize>>;
        let words: [(&Regex, Kind, Check); 5] = [
            (&UUID, Kind::Uuid, |_, r| Some(r)),
            (&IPV6, Kind::Ipv6, ipv6),
            (&IPV4, Kind::Ipv4, |t, r| is_ipv4(t, &r).then_some(r)),
            (&HEX_WORD, Kind::Hash, |t, r| {
                // Not a colour (`#ff00ff00`).
                let colour = neighbours(t, &r).0 == Some('#');
                (!colour && is_commit_hash(&t[r.clone()])).then_some(r)
            }),
            (&NUMBER, Kind::Number, number),
        ];
        for (regex, kind, check) in words {
            for m in regex.find_iter(text).take(MAX_CANDIDATES) {
                if let Some(range) = check(text, m.range()) {
                    found.offer(range, kind, None, None);
                }
            }
        }
        let mut hints = self.gather(found, alphabet.len() * alphabet.len(), env.is_local);
        let labels = labels(hints.len(), &alphabet);
        for (hint, label) in hints.iter_mut().zip(labels) {
            hint.label = label;
        }
        hints
    }

    /// The matches `found` kept as at most `most` hints, one per text,
    /// the nearest the anchor, nearest first, without letters yet. Only
    /// those are copied.
    fn gather(&self, found: Found, most: usize, is_local: &dyn Fn(&str) -> bool) -> Vec<Hint> {
        /// A hint before it is copied.
        struct Pick<'a> {
            text: &'a str,
            kind: Kind,
            opens: Option<Target>,
            spots: Vec<(Point, Point)>,
        }
        let text = self.line.text.as_str();
        let mut picks: Vec<Pick<'_>> = Vec::new();
        let mut by_text: HashMap<&str, usize> = HashMap::new();
        let mut spots = 0;
        for (start, c) in found.kept {
            let Some((first, last)) = self.line.cells_of(start..c.end) else {
                continue;
            };
            if !self.in_view(first, last) || spots >= MAX_SPOTS {
                continue;
            }
            spots += 1;
            let picked = match c.target.map(|i| self.targets.get(i)) {
                Some(Some(target)) => target.as_str(),
                Some(None) => continue,
                None => &text[start..c.end],
            };
            match by_text.get(picked) {
                Some(&i) => picks[i].spots.push((first, last)),
                None => {
                    by_text.insert(picked, picks.len());
                    picks.push(Pick {
                        text: picked,
                        kind: c.kind,
                        opens: c.opens,
                        spots: vec![(first, last)],
                    });
                }
            }
        }
        let anchor = self.anchor;
        // Stable: equally near hints keep the order of the screen.
        picks.sort_by_cached_key(|p| {
            p.spots
                .iter()
                .map(|&(first, last)| distance(anchor, first, last))
                .min()
        });
        picks.truncate(most);
        picks
            .into_iter()
            .map(|p| Hint {
                text: p.text.to_owned(),
                kind: p.kind,
                opens: match p.kind {
                    Kind::Hyperlink | Kind::Url => links::uri_target(p.text, is_local),
                    _ => p.opens,
                },
                spots: p.spots,
                label: String::new(),
            })
            .collect()
    }
}

/// How far the cells `first..=last` are from `anchor`: rows, then
/// columns.
fn distance(anchor: Point, first: Point, last: Point) -> (u64, usize) {
    let rows = if anchor.line < first.line {
        first.line - anchor.line
    } else {
        anchor.line.saturating_sub(last.line)
    };
    (rows, first.col.abs_diff(anchor.col))
}

/// A match being considered.
#[derive(Debug)]
struct Candidate {
    end: usize,
    kind: Kind,
    /// A hyperlink's target, in [`Screen::targets`]: picked instead of
    /// the text.
    target: Option<usize>,
    /// The file a path names.
    opens: Option<Target>,
}

/// The matches kept so far, by their first byte: none overlap.
#[derive(Debug, Default)]
struct Found {
    kept: BTreeMap<usize, Candidate>,
}

impl Found {
    /// Whether `range` overlaps a match kept.
    fn overlaps(&self, range: &Range<usize>) -> bool {
        self.kept
            .range(..range.end)
            .next_back()
            .is_some_and(|(_, c)| c.end > range.start)
    }

    /// Keep the match at `range` unless it is empty or overlaps one kept
    /// (offered before it: of a kind that wins, or earlier on the screen).
    fn offer(
        &mut self,
        range: Range<usize>,
        kind: Kind,
        target: Option<usize>,
        opens: Option<Target>,
    ) {
        if range.is_empty() || self.overlaps(&range) {
            return;
        }
        let candidate = Candidate {
            end: range.end,
            kind,
            target,
            opens,
        };
        self.kept.insert(range.start, candidate);
    }
}

static UUID: LazyLock<Regex> = LazyLock::new(|| {
    // Invariant: a valid literal pattern (the tests compile it).
    Regex::new(r"\b[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}\b")
        .expect("UUID pattern")
});

/// Runs that may be IPv6 addresses; [`is_ipv6`] decides.
static IPV6: LazyLock<Regex> =
    // Invariant: a valid literal pattern (the tests compile it).
    LazyLock::new(|| Regex::new(r"[0-9A-Fa-f:.]*:[0-9A-Fa-f:.]*").expect("IPv6 pattern"));

/// Runs that may be IPv4 addresses, a `:port` after them included;
/// [`is_ipv4`] decides.
static IPV4: LazyLock<Regex> = LazyLock::new(|| {
    // Invariant: a valid literal pattern (the tests compile it).
    Regex::new(r"\b\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3}(?::\d{1,5})?\b").expect("IPv4 pattern")
});

/// Words of hex digits that may be commit hashes; [`is_commit_hash`]
/// decides.
static HEX_WORD: LazyLock<Regex> =
    // Invariant: a valid literal pattern (the tests compile it).
    LazyLock::new(|| Regex::new(r"\b[0-9A-Fa-f]{7,40}\b").expect("hash pattern"));

/// Numbers whole, with their decimals or the parts of a date or a time
/// (`3.14159`, `2026-12-17`, `12:34:56`); [`number`] decides.
static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    // Invariant: a valid literal pattern (the tests compile it).
    Regex::new(r"\b[0-9]+(?:[.:-][0-9]+)*\b").expect("number pattern")
});

/// Whether `range` of `text` is a number of its own with 4 digits or
/// more, not a part of a word or of something longer (`2026-12-17T10`).
fn number(text: &str, range: Range<usize>) -> Option<Range<usize>> {
    let (before, after) = neighbours(text, &range);
    let joined = |c: Option<char>| matches!(c, Some('.' | ':' | '-'));
    let goes_on = joined(after) && is_word(text[range.end + 1..].chars().next());
    let digits = text[range.clone()]
        .bytes()
        .filter(u8::is_ascii_digit)
        .count();
    let own = !is_word(before) && !is_word(after) && !goes_on;
    (own && digits >= 4).then_some(range)
}

/// What `lookup` makes of each of `names`, in order, run on a thread of
/// its own and waited for at most `wait`: the names not looked up by
/// then (and all of them if no thread starts) are `None`.
fn look_up<T: Send + 'static>(
    names: Vec<String>,
    wait: Duration,
    lookup: impl Fn(&str) -> Option<T> + Send + 'static,
) -> Vec<Option<T>> {
    let n = names.len();
    let mut found = Vec::with_capacity(n);
    if n > 0 {
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("quick-select-files".into())
            .spawn(move || {
                for name in names {
                    // Stops once nobody waits any more.
                    if tx.send(lookup(&name)).is_err() {
                        return;
                    }
                }
            });
        if spawned.is_ok() {
            let deadline = Instant::now() + wait;
            while found.len() < n {
                let left = deadline.saturating_duration_since(Instant::now());
                match rx.recv_timeout(left) {
                    Ok(target) => found.push(target),
                    Err(_) => {
                        log::debug!("quick select: {} file names not looked up", n - found.len());
                        break;
                    }
                }
            }
        }
    }
    found.resize_with(n, || None);
    found
}

/// The character before `range` of `text` and the one after it.
fn neighbours(text: &str, range: &Range<usize>) -> (Option<char>, Option<char>) {
    (
        text[..range.start].chars().next_back(),
        text[range.end..].chars().next(),
    )
}

fn is_word(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric() || c == '_')
}

/// The IPv6 address `range` of `text` is (a sentence's full stop after
/// it dropped), if it is one of its own: two colons or more, a digit
/// (`a::b` and `abc::def` are code), no word around it.
fn ipv6(text: &str, range: Range<usize>) -> Option<Range<usize>> {
    let mut range = range;
    while text[range.clone()].ends_with('.') {
        range.end -= 1;
    }
    let s = &text[range.clone()];
    let (before, after) = neighbours(text, &range);
    let address = s.matches(':').count() >= 2
        && s.bytes().any(|b| b.is_ascii_digit())
        && !is_word(before)
        && !is_word(after)
        && s.parse::<Ipv6Addr>().is_ok();
    address.then_some(range)
}

/// Whether `range` of `text` is an IPv4 address (with a port) of its
/// own, not part of a longer dotted number (`1.2.3.4.5`).
fn is_ipv4(text: &str, range: &Range<usize>) -> bool {
    let (before, after) = neighbours(text, range);
    let dotted_on = after == Some('.')
        && text[range.end + 1..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit());
    let (address, port) = match text[range.clone()].split_once(':') {
        Some((address, port)) => (address, Some(port)),
        None => (&text[range.clone()], None),
    };
    before != Some('.')
        && !dotted_on
        && address.parse::<Ipv4Addr>().is_ok()
        && port.is_none_or(|p| p.parse::<u16>().is_ok())
}

/// The letters for `n` hints from `alphabet`, shortest first: single
/// letters while they last, then two letters starting with the last
/// letters of the alphabet, which then start no single-letter hint (so
/// no hint is the start of another). At most `alphabet.len()²`.
pub fn labels(n: usize, alphabet: &[char]) -> Vec<String> {
    let k = alphabet.len();
    if k < 2 {
        return Vec::new();
    }
    let n = n.min(k * k);
    if n <= k {
        return alphabet[..n].iter().map(char::to_string).collect();
    }
    // Each letter that starts two-letter hints gives k of them for the
    // one single letter it takes.
    let prefixes = (n - k).div_ceil(k - 1);
    let singles = k - prefixes;
    let mut out: Vec<String> = alphabet[..singles].iter().map(char::to_string).collect();
    'prefixes: for &first in &alphabet[singles..] {
        for &second in alphabet {
            if out.len() == n {
                break 'prefixes;
            }
            out.push([first, second].iter().collect());
        }
    }
    out
}

/// Quick select on a pane: the hints and the letters typed so far.
#[derive(Debug)]
pub struct QuickSelect {
    hints: Vec<Hint>,
    typed: String,
    /// Shift was held for one of the letters typed.
    shift: bool,
}

/// What a key did in quick select.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickKey {
    /// The letters typed changed: draw again.
    Typed,
    /// A hint's letters were typed: copy what it marks, or with `shift`
    /// open or paste it.
    Chosen {
        /// The hint, an index into [`QuickSelect::hints`].
        hint: usize,
        /// Shift was held for one of its letters.
        shift: bool,
    },
    /// Leave quick select.
    Exit,
    /// Taken, nothing to do (a release, a letter of no hint).
    Swallowed,
    /// A key combo: for the keybindings.
    NotMine,
}

impl QuickSelect {
    /// Quick select over `hints` (from [`Screen::hints`]).
    pub fn new(hints: Vec<Hint>) -> QuickSelect {
        QuickSelect {
            hints,
            typed: String::new(),
            shift: false,
        }
    }

    /// The hints.
    pub fn hints(&self) -> &[Hint] {
        &self.hints
    }

    /// The letters typed so far.
    pub fn typed(&self) -> &str {
        &self.typed
    }

    /// A key, with every modifier held in `raw` (Alt only when it acts as
    /// Alt).
    pub fn key(&mut self, key: &KeyEvent, raw: Modifiers) -> QuickKey {
        if key.state == KeyState::Release {
            return QuickKey::Swallowed;
        }
        let ctrl =
            raw.contains(Modifiers::CTRL) && !raw.intersects(Modifiers::SUPER | Modifiers::ALT);
        if ctrl {
            return match key.key {
                Key::Char('c' | 'g' | '[') => QuickKey::Exit,
                _ => QuickKey::NotMine,
            };
        }
        if raw.intersects(Modifiers::SUPER | Modifiers::CTRL | Modifiers::ALT) {
            return QuickKey::NotMine;
        }
        match key.key {
            Key::Named(NamedKey::Escape) => return QuickKey::Exit,
            Key::Named(NamedKey::Backspace) => {
                return if self.typed.pop().is_some() {
                    if self.typed.is_empty() {
                        self.shift = false;
                    }
                    QuickKey::Typed
                } else {
                    QuickKey::Swallowed
                };
            }
            _ => {}
        }
        let Some(letter) = letter(key) else {
            return QuickKey::Swallowed;
        };
        // Not an upper case letter: Caps Lock types those without Shift.
        self.letter(letter, raw.contains(Modifiers::SHIFT))
    }

    /// Text an input method committed: its letters as typed keys.
    pub fn text(&mut self, text: &str) -> QuickKey {
        let mut result = QuickKey::Swallowed;
        for c in text.chars().filter(char::is_ascii_alphabetic) {
            result = self.letter(c.to_ascii_lowercase(), c.is_ascii_uppercase());
            if matches!(result, QuickKey::Chosen { .. }) {
                break;
            }
        }
        result
    }

    /// The lowercase `letter` typed, with Shift if `shift`.
    fn letter(&mut self, letter: char, shift: bool) -> QuickKey {
        let depth = self.typed.len();
        let fits =
            |label: &str| label.starts_with(&self.typed) && label[depth..].starts_with(letter);
        if !self.hints.iter().any(|h| fits(&h.label)) {
            return QuickKey::Swallowed;
        }
        self.typed.push(letter);
        self.shift |= shift;
        match self.hints.iter().position(|h| h.label == self.typed) {
            Some(hint) => QuickKey::Chosen {
                hint,
                shift: self.shift,
            },
            None => QuickKey::Typed,
        }
    }

    /// What to draw: the places of the hints whose letters start with
    /// the ones typed, and their letters.
    pub fn view(&self) -> HintsView {
        let mut view = HintsView::default();
        for hint in self
            .hints
            .iter()
            .filter(|h| h.label.starts_with(&self.typed))
        {
            for &(first, last) in &hint.spots {
                view.labels.push(HintLabel {
                    first,
                    last,
                    label: hint.label.clone(),
                    typed: self.typed.len(),
                });
                for line in first.line..=last.line {
                    let start = if line == first.line { first.col } else { 0 };
                    let end = if line == last.line {
                        last.col + 1
                    } else {
                        usize::MAX
                    };
                    view.keep.push((line, start, end));
                }
            }
        }
        view.keep.sort_unstable();
        view
    }
}

/// The ASCII letter a key types, in lower case. Layouts that type other
/// letters there use the US layout's letter of the key.
fn letter(key: &KeyEvent) -> Option<char> {
    let typed = key.text.as_deref().and_then(|t| {
        let mut chars = t.chars();
        chars.next().filter(|_| chars.next().is_none())
    });
    typed
        .filter(char::is_ascii_alphabetic)
        .or(key.base_layout.filter(char::is_ascii_alphabetic))
        .map(|c| c.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use meltty_term::{TermConfig, TermSize};

    use super::*;

    const ALPHABET: &str = "asdfghjklqwertyuiopzxcvbnm";

    fn term(cols: u16, rows: u16, bytes: &[u8]) -> Terminal {
        let mut t = Terminal::new(TermSize::new(cols, rows), TermConfig::default());
        t.advance(bytes);
        t
    }

    fn scan_with(t: &Terminal, cwd: Option<&Path>, patterns: &[Regex]) -> Vec<Hint> {
        let local = |_: &str| true;
        let env = ScanEnv {
            cwd,
            home: None,
            is_local: &local,
            patterns,
            alphabet: ALPHABET,
        };
        Screen::read(t).hints(&env)
    }

    fn scan(t: &Terminal) -> Vec<Hint> {
        scan_with(t, None, &[])
    }

    fn texts(hints: &[Hint]) -> Vec<&str> {
        hints.iter().map(|h| h.text.as_str()).collect()
    }

    fn kinds(hints: &[Hint]) -> Vec<(&str, Kind)> {
        hints.iter().map(|h| (h.text.as_str(), h.kind)).collect()
    }

    fn press(text: &str) -> KeyEvent {
        let c = text.chars().next().unwrap();
        KeyEvent {
            key: Key::Char(c.to_ascii_lowercase()),
            text: Some(text.to_owned()),
            mods: if c.is_ascii_uppercase() {
                Modifiers::SHIFT
            } else {
                Modifiers::empty()
            },
            ..KeyEvent::default()
        }
    }

    fn named(key: NamedKey) -> KeyEvent {
        KeyEvent {
            key: Key::Named(key),
            ..KeyEvent::default()
        }
    }

    #[test]
    fn the_patterns_compile() {
        for regex in [&UUID, &IPV6, &IPV4, &HEX_WORD, &NUMBER] {
            assert!(!regex.as_str().is_empty());
        }
    }

    #[test]
    fn finds_every_kind_on_a_screen() {
        let t = term(
            80,
            8,
            concat!(
                "see https://example.com/a_(b). now\r\n",
                "commit cb1e517 and 1234567 or 12 or 2026\r\n",
                "id 123e4567-e89b-12d3-a456-426614174000\r\n",
                "ping 10.0.0.1, 1.2.3.4.5 and fe80::1 or ::1.\r\n",
                "std::vector at 12:34:56, a::b abc::def #ff00ff00\r\n",
                "pi 3.14159 on 2026-12-17 via 10.0.0.2:22 not 2025-01-02T10\r\n",
            )
            .as_bytes(),
        );
        let hints = scan(&t);
        let mut found = kinds(&hints);
        found.sort();
        let mut want = vec![
            ("https://example.com/a_(b)", Kind::Url),
            ("cb1e517", Kind::Hash),
            ("1234567", Kind::Number),
            ("2026", Kind::Number),
            ("123e4567-e89b-12d3-a456-426614174000", Kind::Uuid),
            ("10.0.0.1", Kind::Ipv4),
            ("fe80::1", Kind::Ipv6),
            ("::1", Kind::Ipv6),
            // Numbers go whole, a port with its address.
            ("1.2.3.4.5", Kind::Number),
            ("12:34:56", Kind::Number),
            ("3.14159", Kind::Number),
            ("2026-12-17", Kind::Number),
            ("10.0.0.2:22", Kind::Ipv4),
        ];
        want.sort();
        assert_eq!(found, want);
    }

    #[test]
    fn existing_files_relative_to_the_directory_with_a_line() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/main.rs"), "x").unwrap();
        let t = term(
            60,
            3,
            b"error at src/main.rs:12:5 and src/gone.rs:3 in ./src\r\n",
        );
        let hints = scan_with(&t, Some(dir.path()), &[]);
        assert_eq!(texts(&hints), ["src/main.rs:12:5", "./src"]);
        let opens = hints.iter().find(|h| h.text == "src/main.rs:12:5").unwrap();
        assert_eq!(
            opens.opens,
            Some(Target::Open(dir.path().join("src/main.rs")))
        );
        // Without the directory, relative names are nothing.
        assert!(scan(&t).is_empty());
    }

    #[test]
    fn file_lookups_wait_only_so_long() {
        let names = ["a", "b", "slow", "c"].map(str::to_owned).to_vec();
        let found = look_up(names, Duration::from_millis(50), |name| {
            if name == "slow" {
                std::thread::sleep(Duration::from_secs(2));
            }
            Some(name.to_owned())
        });
        let want = [Some("a"), Some("b"), None, None];
        assert_eq!(found.iter().map(Option::as_deref).collect::<Vec<_>>(), want);
        assert!(look_up(Vec::new(), Duration::ZERO, |_| Some(())).is_empty());
    }

    #[test]
    fn files_near_the_cursor_are_looked_up_first() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), "x").unwrap();
        // Dotted numbers are not looked up at all; names that are not
        // there use up the lookups, the farthest ones go without.
        let mut bytes = String::new();
        for row in 0..30 {
            for i in 0..10 {
                bytes.push_str(&format!("{row}.{i} x{row}_{i}.rs "));
            }
            bytes.push_str("\r\n");
        }
        bytes.push_str("see Cargo.toml");
        let t = term(200, 31, bytes.as_bytes());
        let hints = scan_with(&t, Some(dir.path()), &[]);
        assert_eq!(kinds(&hints), [("Cargo.toml", Kind::Path)]);
    }

    #[test]
    fn a_wrapped_url_is_one_match() {
        let t = term(10, 4, b"go https://ab.cd/efgh ok");
        let hints = scan(&t);
        assert_eq!(texts(&hints), ["https://ab.cd/efgh"]);
        assert_eq!(
            hints[0].spots,
            [(Point::new(0, 3), Point::new(2, 0))],
            "from row 0 onto row 2"
        );
    }

    #[test]
    fn a_match_wrapped_from_above_the_view_counts() {
        // Four rows, three on the screen: the URL starts in the
        // scrollback.
        let t = term(
            10,
            3,
            b"\r\n\r\n\r\n\r\ngo https://ab.cd/efghijklmnopqrstuvwxyz",
        );
        let screen = Screen::read(&t);
        let local = |_: &str| true;
        let env = ScanEnv {
            cwd: None,
            home: None,
            is_local: &local,
            patterns: &[],
            alphabet: ALPHABET,
        };
        let hints = screen.hints(&env);
        assert_eq!(texts(&hints), ["https://ab.cd/efghijklmnopqrstuvwxyz"]);
        assert!(hints[0].spots[0].0.line < t.grid().viewport_top_line());
    }

    #[test]
    fn osc8_links_pick_their_target() {
        let t = term(
            60,
            3,
            b"a \x1b]8;;https://real.example/x\x1b\\click here\x1b]8;;\x1b\\ b https://plain.example\r\n",
        );
        let hints = scan(&t);
        assert_eq!(
            kinds(&hints),
            [
                ("https://real.example/x", Kind::Hyperlink),
                ("https://plain.example", Kind::Url),
            ]
        );
        let link = &hints[0];
        assert_eq!(link.spots, [(Point::new(0, 2), Point::new(0, 11))]);
        assert_eq!(
            link.opens,
            Some(Target::Url("https://real.example/x".to_owned()))
        );
    }

    #[test]
    fn a_link_over_a_url_wins_and_overlaps_go_by_kind() {
        let t = term(
            70,
            3,
            b"\x1b]8;;https://a.example\x1b\\https://b.example/1234\x1b]8;;\x1b\\ cb1e5171234\r\n",
        );
        assert_eq!(
            kinds(&scan(&t)),
            [
                ("https://a.example", Kind::Hyperlink),
                ("cb1e5171234", Kind::Hash),
            ]
        );
    }

    #[test]
    fn many_long_links_copy_their_targets_once_up_to_a_budget() {
        // 600 links of 4000 bytes, each shown twice.
        let mut bytes = Vec::new();
        for i in 0..600 {
            let uri = format!("https://e.example/{i:04}/{}", "u".repeat(4000));
            for _ in 0..2 {
                bytes.extend_from_slice(format!("\x1b]8;;{uri}\x1b\\x\x1b]8;;\x1b\\ ").as_bytes());
            }
        }
        let t = term(250, 10, &bytes);
        let screen = Screen::read(&t);
        assert_eq!(screen.hyperlinks.len() / 2, screen.targets.len());
        let copied: usize = screen.targets.iter().map(String::len).sum();
        assert!(copied <= MAX_LINK_BYTES, "{copied} bytes");
        assert!(screen.targets.len() > 200, "{}", screen.targets.len());
        let local = |_: &str| true;
        let env = ScanEnv {
            cwd: None,
            home: None,
            is_local: &local,
            patterns: &[],
            alphabet: ALPHABET,
        };
        let hints = screen.hints(&env);
        assert_eq!(hints.len(), screen.targets.len());
        assert!(
            hints[0].text.starts_with("https://e.example/0599/"),
            "nearest first"
        );
        assert_eq!(hints[0].spots.len(), 2);
        assert!(hints.iter().all(|h| h.kind == Kind::Hyperlink));
    }

    #[test]
    fn pattern_matches_leave_out_the_blanks_at_the_ends_of_rows() {
        let patterns = [Regex::new(r"\d+\s+\d+").unwrap()];
        let t = term(30, 4, b"zz 11\r\n22\r\n");
        let hints = scan_with(&t, None, &patterns);
        assert_eq!(kinds(&hints), [("11\n22", Kind::Pattern)]);
        assert_eq!(hints[0].spots, [(Point::new(0, 3), Point::new(1, 1))]);
    }

    #[test]
    fn user_patterns_come_first_and_pick_their_group() {
        let patterns = [
            Regex::new(r"[A-Z]+-\d+").unwrap(),
            Regex::new(r"sha256:([0-9a-f]{8})").unwrap(),
        ];
        let t = term(
            70,
            3,
            b"see https://jira/browse/MEL-1234 and sha256:deadbeef here\r\n",
        );
        let hints = scan_with(&t, None, &patterns);
        let found = kinds(&hints);
        assert!(found.contains(&("MEL-1234", Kind::Pattern)), "{found:?}");
        assert!(found.contains(&("deadbeef", Kind::Pattern)), "{found:?}");
        assert!(
            !found.iter().any(|(_, k)| *k == Kind::Url),
            "the URL lost its middle: {found:?}"
        );
    }

    #[test]
    fn empty_pattern_matches_are_ignored() {
        let patterns = [Regex::new(r"x*").unwrap()];
        let t = term(20, 2, b"abc 12345\r\n");
        assert_eq!(texts(&scan_with(&t, None, &patterns)), ["12345"]);
    }

    #[test]
    fn the_same_text_gets_one_hint() {
        let t = term(40, 4, b"1234 5678\r\n1234\r\n");
        let hints = scan(&t);
        assert_eq!(texts(&hints), ["1234", "5678"]);
        assert_eq!(hints[0].spots.len(), 2);
        assert_eq!(hints[0].label, "a");
    }

    #[test]
    fn nearest_the_cursor_first() {
        // The cursor ends on row 3; the nearest rows get the first letters.
        let t = term(40, 6, b"1111\r\n2222\r\n3333 4444\r\n");
        let hints = scan(&t);
        assert_eq!(texts(&hints), ["3333", "4444", "2222", "1111"]);
        let labels: Vec<&str> = hints.iter().map(|h| h.label.as_str()).collect();
        assert_eq!(labels, ["a", "s", "d", "f"]);
    }

    #[test]
    fn scrolled_back_the_bottom_of_the_view_is_nearest() {
        let mut t = term(20, 3, b"1111\r\n2222\r\n3333\r\n4444\r\n5555\r\n6666");
        t.scroll_display(meltty_term::Scroll::Delta(2));
        let hints = scan(&t);
        assert_eq!(texts(&hints), ["4444", "3333", "2222"]);
    }

    #[test]
    fn nothing_to_pick_is_empty() {
        let t = term(20, 3, b"just words here\r\n");
        assert!(scan(&t).is_empty());
        assert!(scan(&term(20, 3, b"")).is_empty());
    }

    #[test]
    fn labels_are_unique_prefix_free_and_short_first() {
        let alphabet: Vec<char> = ALPHABET.chars().collect();
        for n in [0, 1, 5, 26, 27, 30, 51, 52, 100, 675, 676, 700] {
            let labels = labels(n, &alphabet);
            assert_eq!(labels.len(), n.min(676), "{n}");
            let unique: HashSet<&String> = labels.iter().collect();
            assert_eq!(unique.len(), labels.len(), "{n}: unique");
            for a in &labels {
                for b in &labels {
                    assert!(a == b || !b.starts_with(a.as_str()), "{n}: {a} starts {b}");
                }
            }
            let lengths: Vec<usize> = labels.iter().map(String::len).collect();
            assert!(lengths.is_sorted(), "{n}: shortest first");
        }
        assert_eq!(labels(3, &alphabet), ["a", "s", "d"]);
        let thirty = labels(30, &alphabet);
        assert_eq!(thirty[24], "n", "25 single letters");
        assert_eq!(&thirty[25..], ["ma", "ms", "md", "mf", "mg"]);
        assert_eq!(labels(4, &['a', 'b']), ["aa", "ab", "ba", "bb"]);
        assert_eq!(labels(3, &['a', 'b']), ["a", "ba", "bb"]);
        assert!(labels(3, &['a']).is_empty());
    }

    #[test]
    fn more_matches_than_labels_keep_the_nearest() {
        let mut text = String::new();
        for i in 0..40 {
            text.push_str(&format!("{} ", 1000 + i));
        }
        let t = term(250, 2, text.as_bytes());
        let local = |_: &str| true;
        let env = ScanEnv {
            cwd: None,
            home: None,
            is_local: &local,
            patterns: &[],
            alphabet: "asd",
        };
        let hints = Screen::read(&t).hints(&env);
        assert_eq!(hints.len(), 9, "3 letters make 9 hints");
        assert_eq!(hints[0].text, "1039", "the cursor is after the last");
    }

    fn select(t: &Terminal) -> QuickSelect {
        QuickSelect::new(scan(t))
    }

    #[test]
    fn typing_a_label_chooses_its_hint() {
        let t = term(40, 3, b"1111 2222 3333\r\n");
        let mut qs = select(&t);
        let s = qs.hints().iter().position(|h| h.label == "s").unwrap();
        assert_eq!(
            qs.key(&press("s"), Modifiers::empty()),
            QuickKey::Chosen {
                hint: s,
                shift: false
            }
        );
    }

    #[test]
    fn shift_opens_or_pastes() {
        let t = term(40, 3, b"1111 2222\r\n");
        let mut qs = select(&t);
        assert_eq!(
            qs.key(&press("A"), Modifiers::SHIFT),
            QuickKey::Chosen {
                hint: 0,
                shift: true
            }
        );
    }

    #[test]
    fn two_letter_labels_take_two_keys_and_backspace_takes_one_back() {
        let mut text = String::new();
        for i in 0..30 {
            text.push_str(&format!("{} ", 1000 + i));
        }
        let t = term(200, 2, text.as_bytes());
        let mut qs = select(&t);
        let none = Modifiers::empty();
        assert_eq!(qs.key(&press("m"), none), QuickKey::Typed);
        assert_eq!(qs.typed(), "m");
        let view = qs.view();
        assert_eq!(view.labels.len(), 5, "only the m hints are left");
        assert!(view.labels.iter().all(|l| l.typed == 1));
        assert_eq!(qs.key(&named(NamedKey::Backspace), none), QuickKey::Typed);
        assert_eq!(qs.typed(), "");
        assert_eq!(qs.view().labels.len(), 30);
        assert_eq!(
            qs.key(&named(NamedKey::Backspace), none),
            QuickKey::Swallowed
        );
        qs.key(&press("m"), none);
        let ms = qs.hints().iter().position(|h| h.label == "ms").unwrap();
        // Shift on either letter counts.
        assert_eq!(
            qs.key(&press("S"), Modifiers::SHIFT),
            QuickKey::Chosen {
                hint: ms,
                shift: true
            }
        );
    }

    #[test]
    fn escape_leaves_and_unknown_keys_are_swallowed() {
        let t = term(40, 3, b"1111 2222\r\n");
        let mut qs = select(&t);
        let none = Modifiers::empty();
        assert_eq!(qs.key(&press("z"), none), QuickKey::Swallowed, "no hint");
        assert_eq!(qs.key(&press("1"), none), QuickKey::Swallowed);
        assert_eq!(qs.key(&named(NamedKey::Enter), none), QuickKey::Swallowed);
        assert_eq!(qs.typed(), "");
        assert_eq!(qs.key(&named(NamedKey::Escape), none), QuickKey::Exit);
        let ctrl_c = KeyEvent {
            key: Key::Char('c'),
            ..KeyEvent::default()
        };
        assert_eq!(qs.key(&ctrl_c, Modifiers::CTRL), QuickKey::Exit);
        assert_eq!(qs.key(&press("v"), Modifiers::SUPER), QuickKey::NotMine);
        assert_eq!(qs.key(&press("a"), Modifiers::ALT), QuickKey::NotMine);
        let mut release = press("a");
        release.state = KeyState::Release;
        assert_eq!(qs.key(&release, none), QuickKey::Swallowed);
    }

    #[test]
    fn other_layouts_type_the_us_letter_of_the_key() {
        let t = term(40, 3, b"1111 2222\r\n");
        let mut qs = select(&t);
        let cyrillic = KeyEvent {
            key: Key::Char('ф'),
            text: Some("ф".to_owned()),
            base_layout: Some('a'),
            ..KeyEvent::default()
        };
        assert_eq!(
            qs.key(&cyrillic, Modifiers::empty()),
            QuickKey::Chosen {
                hint: 0,
                shift: false
            }
        );
    }

    #[test]
    fn input_method_text_types_letters() {
        let t = term(40, 3, b"1111 2222\r\n");
        let mut qs = select(&t);
        assert_eq!(
            qs.text("S"),
            QuickKey::Chosen {
                hint: 1,
                shift: true
            }
        );
    }

    #[test]
    fn the_view_keeps_the_matches_of_the_hints_left() {
        let t = term(10, 4, b"go https://ab.cd/efgh ok");
        let qs = select(&t);
        let view = qs.view();
        assert_eq!(
            view.keep,
            [(0, 3, usize::MAX), (1, 0, usize::MAX), (2, 0, 1)]
        );
        assert_eq!(view.labels.len(), 1);
        assert_eq!(view.labels[0].first, Point::new(0, 3));
        assert_eq!(view.labels[0].label, "a");
    }

    #[test]
    fn hostile_screens_stay_bounded() {
        // A screen of digits and colons: every detector at its limit.
        let line = "1:2:3:4:5:6:7:8 ".repeat(30);
        let mut bytes = Vec::new();
        for _ in 0..100 {
            bytes.extend_from_slice(line.as_bytes());
        }
        let t = term(500, 100, &bytes);
        let hints = scan(&t);
        assert!(hints.len() <= 676);
        let spots: usize = hints.iter().map(|h| h.spots.len()).sum();
        assert!(spots <= MAX_SPOTS);
    }
}
