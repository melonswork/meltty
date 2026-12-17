//! The jump-to-session picker (`jump_to_session`): every pane of every
//! window in one list, like the command palette, to go to with Enter.
//!
//! Each pane is a [`Session`]: the program in its foreground with its
//! arguments (`nvim src/main.rs`, `ssh prod-db`, else the shell), its
//! directory and tab, whether something runs there and how the last
//! command ended (OSC 133), its progress (OSC 9;4), its bell and activity
//! marks, the host its shell reports when that is another machine (OSC 7)
//! and the git branch of its directory ([`git`]), and the last lines of
//! its screen for a preview.
//!
//! The panes come most recently focused first and the focused one last,
//! so that an empty query chooses the pane focused before it: the key,
//! then Enter, goes back and forth between two panes. Find in all panes
//! lists them in the same order, the focused one first
//! ([`by_recent_focus`]). A query is matched
//! fuzzily (the command palette's [`Matcher`]) against each field on its
//! own (the program and its arguments, the directory, the pane's title,
//! the tab's, the command, the host and the branch), the letters it
//! matched marked where they show; a query of several words also matches
//! word by word, each in the field that suits it best.
//!
//! This is the state without the window: keys go in, a [`SessionKey`]
//! comes out, and [`SessionPicker::view`] is what to draw. The window
//! builds the sessions; the arguments, directories and branches arrive
//! later from a thread ([`Details`]). The picker can also choose a pane
//! for something else than going there ([`PickerMode::Choose`]).

pub mod git;
pub mod layout;
pub mod probe;

use std::collections::VecDeque;
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use meltty_input::{Key, KeyEvent, KeyState, Modifiers, NamedKey};
use meltty_term::{Rgb, Terminal};

use crate::actions::Request;
use crate::command_palette::fuzzy::Matcher;
use crate::pane::PaneId;
use crate::settings::text_field::{ClipboardAccess, FieldKey, TextField};
use crate::tabs::Mark;

/// Lines of a pane's screen in the preview.
pub const PREVIEW_LINES: usize = 6;

/// Most characters kept of a preview line.
pub const PREVIEW_CHARS: usize = 200;

/// Most characters of a program and its arguments shown.
pub const MAX_PROCESS_CHARS: usize = 200;

/// Most words of a query matched one by one; a query of more words only
/// matches as a whole.
const MAX_WORDS: usize = 8;

/// Shown in the empty query field.
pub const PLACEHOLDER: &str = "Jump to a session…";

/// Shown instead of rows when nothing matches.
pub const NO_MATCHES: &str = "No matching sessions";

/// A pane as the picker lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// The pane.
    pub pane: PaneId,
    /// Its window, counting from 1 in the order the windows opened.
    pub window: usize,
    /// Its tab's title, as the tab bar shows it.
    pub tab: String,
    /// Its tab's place in the window, from 0.
    pub tab_index: usize,
    /// Its place in its tab, from 1, when another pane of the tab reads
    /// the same (see [`pane_numbers`]).
    pub number: Option<usize>,
    /// The name it was given (`rename_pane`), else the title its program
    /// set (OSC 0/2), if any.
    pub title: Option<String>,
    /// Its own colour (`pane_color` or the program's OSC 6).
    pub color: Option<Rgb>,
    /// The program in the foreground with its arguments, else the shell's
    /// name.
    pub process: String,
    /// The working directory, the home directory as `~`.
    pub cwd: Option<String>,
    /// The host the shell reports its directory on (OSC 7), when that is
    /// not this machine.
    pub host: Option<String>,
    /// The git branch of the working directory.
    pub branch: Option<String>,
    /// The command running, else the last one, when the shell reports
    /// command lines (OSC 133). It shows after the program when it says
    /// something else, on one line (control characters as spaces) and at
    /// most [`MAX_PROCESS_CHARS`] characters.
    pub command: Option<String>,
    /// A program other than the shell runs (or a command, by OSC 133).
    pub running: bool,
    /// How the last command ended, when it failed (OSC 133).
    pub failed: Option<i32>,
    /// The progress its program reports, in percent (OSC 9;4).
    pub progress: Option<u8>,
    /// The bell or new output while its tab was in the background.
    pub mark: Option<Mark>,
    /// The last lines with text on its screen, top to bottom.
    pub preview: Vec<String>,
    /// When it last had the focus (larger is later, 0 never).
    pub focused_at: u64,
}

impl Session {
    /// A session for `pane` with nothing known yet, for tests and for the
    /// window to fill in.
    pub fn new(pane: PaneId) -> Session {
        Session {
            pane,
            window: 1,
            tab: String::new(),
            tab_index: 0,
            number: None,
            title: None,
            color: None,
            process: String::new(),
            cwd: None,
            host: None,
            branch: None,
            command: None,
            running: false,
            failed: None,
            progress: None,
            mark: None,
            preview: Vec::new(),
            focused_at: 0,
        }
    }
}

/// Where a pane is, as the session picker and find in all panes say it:
/// "Window 2 › Tab 1: " then `title` (the window's number only given
/// when there are several).
pub fn tab_label(window: Option<usize>, tab_index: usize, title: &str) -> String {
    let mut label = String::new();
    if let Some(n) = window {
        label.push_str(&format!("Window {n} › "));
    }
    label.push_str(&format!("Tab {}: {title}", tab_index + 1));
    label
}

/// The numbers that tell apart the panes of one tab that would read the
/// same: `keys` are what each pane of the tab reads as (its title and its
/// directory), in the tab's order; a pane whose key another pane shares
/// gets its place in the tab, from 1, the others `None`. Jump to session
/// and find in all panes show them alike ([`pane_label`]).
pub fn pane_numbers<K: PartialEq>(keys: &[K]) -> Vec<Option<usize>> {
    keys.iter()
        .enumerate()
        .map(|(i, key)| {
            let shared = keys.iter().enumerate().any(|(j, k)| j != i && k == key);
            shared.then_some(i + 1)
        })
        .collect()
}

/// "Pane 2", the pane numbered `number` in its tab ([`pane_numbers`]),
/// with `: title` when there is one.
pub fn pane_label(number: usize, title: Option<&str>) -> String {
    match title {
        Some(title) => format!("Pane {number}: {title}"),
        None => format!("Pane {number}"),
    }
}

/// What a thread found out about a pane after the picker opened.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Details {
    /// The program in its foreground with its arguments.
    pub process: Option<String>,
    /// Its working directory, `~` for the home directory, when the shell
    /// did not report one.
    pub cwd: Option<String>,
    /// The git branch of its directory.
    pub branch: Option<String>,
}

/// What the picker is for.
#[derive(Debug, Clone, Copy)]
pub enum PickerMode {
    /// Go to the chosen pane (`jump_to_session`).
    Jump,
    /// Choose a pane for something else (to swap with, to move to): the
    /// focused pane is not listed, `prompt` is the placeholder, and `then`
    /// is what the application is asked to do with the chosen pane. A
    /// feature opens it with `App::open_session_picker`, say with `then:
    /// Request::SwapPane` for a `SwapPane(PaneId)` request of its own.
    Choose {
        /// Shown in the empty query field ("Swap with…").
        prompt: &'static str,
        /// The request for the chosen pane.
        then: fn(PaneId) -> Request,
    },
}

impl PickerMode {
    /// What the application is asked to do with chosen `pane`: go there
    /// ([`Request::FocusPane`]), or what `then` makes of it.
    pub fn request(self, pane: PaneId) -> Request {
        match self {
            PickerMode::Jump => Request::FocusPane(pane),
            PickerMode::Choose { then, .. } => then(pane),
        }
    }
}

/// What the picker made of a key or a click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKey {
    /// Something changed: draw again.
    Redraw,
    /// Nothing to do, but the key belongs to the picker.
    Swallowed,
    /// Close the picker.
    Close,
    /// Close the picker: this pane was chosen.
    Pick(PaneId),
    /// Not a key the picker or its query uses (a combo, a function key):
    /// close it and try the keybindings.
    Bindings,
}

/// Where [`by_recent_focus`] puts the pane a list is opened from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Current {
    /// First: find in all panes searches it first.
    First,
    /// Last: jump to session goes elsewhere.
    Last,
}

/// Sort `panes` (given in window, tab and pane order, `key` saying which
/// pane each is and when it last got the focus) as jump to session and
/// find in all panes list them: most recently focused first, the pane
/// the list is opened from (`current`) where `at` puts it. Panes never
/// focused keep their order (the sort is stable).
pub fn by_recent_focus<T>(
    panes: &mut [T],
    current: Option<PaneId>,
    at: Current,
    key: impl Fn(&T) -> (PaneId, u64),
) {
    panes.sort_by_key(|t| {
        let (pane, focused_at) = key(t);
        let is_current = Some(pane) == current;
        let pushed = match at {
            Current::First => !is_current,
            Current::Last => is_current,
        };
        (pushed, std::cmp::Reverse(focused_at))
    });
}

/// A stamp for a pane getting the focus now: larger than every earlier
/// one (and than 0, never focused).
pub fn focus_stamp() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Shells, by the name of their executable.
const SHELLS: &[&str] = &[
    "sh", "bash", "zsh", "fish", "dash", "ash", "busybox", "ksh", "mksh", "oksh", "loksh", "pdksh",
    "yash", "posh", "csh", "tcsh", "nu", "elvish", "xonsh", "pwsh", "ion", "osh", "ysh", "rc",
    "es", "murex",
];

/// Whether `name`, the name of a process (`zsh`, `-bash` for a login
/// shell, `/bin/fish`), is a shell's. A pane's own process that is not a
/// shell (`meltty -e ssh host`, a `terminal.shell` that is another
/// program) is a program running for as long as the pane.
pub fn is_shell(name: &str) -> bool {
    let name = name.trim();
    let name = name.rsplit('/').next().unwrap_or(name);
    let name = name.strip_prefix('-').unwrap_or(name);
    SHELLS.contains(&name)
}

/// The last [`PREVIEW_LINES`] lines with text on `term`'s screen, top to
/// bottom, each cut to [`PREVIEW_CHARS`] characters.
pub fn preview_lines(term: &Terminal) -> Vec<String> {
    let mut rows = VecDeque::with_capacity(PREVIEW_LINES + 1);
    for (_, row) in term.grid().screen() {
        if row.is_blank() {
            continue;
        }
        rows.push_back(row);
        if rows.len() > PREVIEW_LINES {
            rows.pop_front();
        }
    }
    rows.into_iter()
        .map(|row| {
            let text: String = row.text().chars().filter(|c| !c.is_control()).collect();
            cut(&text, PREVIEW_CHARS)
        })
        .collect()
}

/// The program `args` run, for a list: the name of the executable
/// (`argv[0]` without its directory or a login shell's `-`) and the
/// arguments, those with blanks quoted, control characters dropped, at
/// most [`MAX_PROCESS_CHARS`] characters. `None` without arguments.
pub fn describe_args(args: &[String]) -> Option<String> {
    let (first, rest) = args.split_first()?;
    let name = first.rsplit('/').next().unwrap_or(first);
    let name = name.strip_prefix('-').unwrap_or(name);
    if name.trim().is_empty() {
        return None;
    }
    let mut out = String::new();
    let push = |text: &str, out: &mut String| {
        out.extend(text.chars().filter(|c| !c.is_control()));
    };
    push(name, &mut out);
    for arg in rest {
        if out.chars().count() >= MAX_PROCESS_CHARS {
            break;
        }
        out.push(' ');
        if arg.is_empty() || arg.contains(char::is_whitespace) {
            out.push('\'');
            push(arg, &mut out);
            out.push('\'');
        } else {
            push(arg, &mut out);
        }
    }
    Some(cut(&out, MAX_PROCESS_CHARS))
}

/// `path` with the home directory `home` as `~`.
pub fn tilde(path: &Path, home: Option<&Path>) -> String {
    if let Some(home) = home.filter(|h| h.components().count() > 1)
        && let Ok(rest) = path.strip_prefix(home)
    {
        return if rest.as_os_str().is_empty() {
            "~".to_owned()
        } else {
            format!("~/{}", rest.display())
        };
    }
    path.display().to_string()
}

/// The first `max` characters of `text`, with `…` when it is longer.
pub fn cut(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => {
            let mut out = text[..at].to_owned();
            out.pop();
            out.push('…');
            out
        }
        None => text.to_owned(),
    }
}

/// How much less a match in a field scores than one in the program.
const TITLE_PENALTY: i32 = 4;
const CWD_PENALTY: i32 = 4;
const TAB_PENALTY: i32 = 6;
const COMMAND_PENALTY: i32 = 6;
const BRANCH_PENALTY: i32 = 8;
const HOST_PENALTY: i32 = 8;

/// Where the matched letters of a field are marked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// In the first line, from this character on.
    Line1(usize),
    /// In the second line, from this character on.
    Line2(usize),
    /// In the host's chip.
    Host,
    /// In the branch's chip.
    Branch,
    /// Nowhere: the field is not shown.
    Hidden,
}

/// `text` on one line: control characters (line breaks, tabs) as spaces,
/// surrounding blanks trimmed, at most [`MAX_PROCESS_CHARS`] characters.
fn one_line(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().chars().take(MAX_PROCESS_CHARS + 1) {
        out.push(if c.is_control() { ' ' } else { c });
    }
    cut(out.trim_end(), MAX_PROCESS_CHARS)
}

/// A session as listed: its lines and where its fields are in them.
#[derive(Debug, Clone)]
struct Listed {
    session: Session,
    /// The program, then the title and the command when they say
    /// something else.
    line1: String,
    /// The directory, the tab and the window.
    line2: String,
    /// Where the title and the command start in `line1`, if they show.
    title_at: Option<usize>,
    command_at: Option<usize>,
    /// Where the directory and the tab start in `line2`.
    cwd_at: Option<usize>,
    tab_at: usize,
}

impl Listed {
    fn new(mut session: Session, windows: usize) -> Listed {
        session.command = session
            .command
            .as_deref()
            .map(one_line)
            .filter(|c| !c.is_empty());
        let mut line1 = session.process.clone();
        let mut append = |text: &str| {
            if !line1.is_empty() {
                line1.push_str(" · ");
            }
            let at = line1.chars().count();
            line1.push_str(text);
            at
        };
        let process = session.process.trim();
        let title = session
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty() && *t != process);
        let title_at = title.map(&mut append);
        let command = session
            .command
            .as_deref()
            .filter(|&c| c != process && Some(c) != title);
        let command_at = command.map(&mut append);
        let mut line2 = String::new();
        let cwd_at = session.cwd.as_deref().map(|cwd| {
            line2.push_str(cwd);
            line2.push_str(" · ");
            0
        });
        // As find in all panes labels its panes.
        line2.push_str(&tab_label(
            (windows > 1).then_some(session.window),
            session.tab_index,
            "",
        ));
        let tab_at = line2.chars().count();
        line2.push_str(&session.tab);
        if let Some(number) = session.number {
            line2.push_str(" › ");
            line2.push_str(&pane_label(number, None));
        }
        Listed {
            session,
            line1,
            line2,
            title_at,
            command_at,
            cwd_at,
            tab_at,
        }
    }

    /// The fields matched, with their penalties and where they show.
    fn fields(&self) -> [(Option<&str>, i32, Target); 7] {
        let s = &self.session;
        [
            (Some(s.process.as_str()), 0, Target::Line1(0)),
            (
                s.title.as_deref(),
                TITLE_PENALTY,
                self.title_at.map_or(Target::Hidden, Target::Line1),
            ),
            (
                s.cwd.as_deref(),
                CWD_PENALTY,
                self.cwd_at.map_or(Target::Hidden, Target::Line2),
            ),
            (
                Some(s.tab.as_str()),
                TAB_PENALTY,
                Target::Line2(self.tab_at),
            ),
            (
                s.command.as_deref(),
                COMMAND_PENALTY,
                self.command_at.map_or(Target::Hidden, Target::Line1),
            ),
            (s.branch.as_deref(), BRANCH_PENALTY, Target::Branch),
            (s.host.as_deref(), HOST_PENALTY, Target::Host),
        ]
    }
}

/// A session the query matches.
#[derive(Debug, Clone)]
struct Match {
    /// Index into the listed sessions.
    session: usize,
    score: i32,
    /// The marked characters of the first line, the second, the host and
    /// the branch: ranges of `SessionPicker::marks`.
    marks: [Range<usize>; 4],
}

/// A row as drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionRow<'a> {
    /// The program, the pane's title and the command.
    pub line1: &'a str,
    /// The indexes of the characters of `line1` the query matched.
    pub line1_marks: &'a [usize],
    /// The directory, the tab and the window.
    pub line2: &'a str,
    /// The indexes of the characters of `line2` the query matched.
    pub line2_marks: &'a [usize],
    /// How many characters `line2` starts with are the directory (0:
    /// none), whose start goes first when the line is too long.
    pub cwd_chars: usize,
    /// The host, when it is another machine, and its matched characters.
    pub host: Option<(&'a str, &'a [usize])>,
    /// The git branch and its matched characters.
    pub branch: Option<(&'a str, &'a [usize])>,
    /// A program runs there.
    pub running: bool,
    /// The last command failed with this status.
    pub failed: Option<i32>,
    /// Its progress, percent.
    pub progress: Option<u8>,
    /// Its tab's mark.
    pub mark: Option<Mark>,
    /// Its own colour, shown as a stripe before it.
    pub color: Option<Rgb>,
    /// The focused pane.
    pub current: bool,
}

/// The picker as drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionsView<'a> {
    /// The query.
    pub query: &'a str,
    /// The caret, a byte offset into the query.
    pub cursor: usize,
    /// The selected part of the query.
    pub selection: Option<Range<usize>>,
    /// Text an input method is composing at the caret.
    pub preedit: Option<&'a str>,
    /// Shown in the empty query field.
    pub placeholder: &'static str,
    /// Shown instead of rows when nothing matches.
    pub no_matches: &'static str,
    /// The rows shown.
    pub rows: Vec<SessionRow<'a>>,
    /// The chosen row, among those shown.
    pub selected: Option<usize>,
    /// The row under the pointer, among those shown.
    pub hovered: Option<usize>,
    /// Rows above those shown.
    pub first: usize,
    /// Rows in all.
    pub total: usize,
    /// The last lines of the chosen pane's screen.
    pub preview: &'a [String],
}

/// The picker's state.
#[derive(Debug, Clone)]
pub struct SessionPicker {
    mode: PickerMode,
    /// The sessions, most recently focused first, the focused pane last.
    listed: Vec<Listed>,
    /// The focused pane.
    current: Option<PaneId>,
    /// Windows listed: the window shows in the rows when there are more.
    windows: usize,
    query: TextField,
    matcher: Matcher,
    words: Vec<Matcher>,
    matches: Vec<Match>,
    marks: Vec<usize>,
    scratch: Vec<usize>,
    best: Vec<usize>,
    /// Marks being gathered for the first line, the second, the host and
    /// the branch.
    gathered: [Vec<usize>; 4],
    selected: usize,
    first: usize,
    shown: usize,
    hovered: Option<usize>,
    mac: bool,
}

impl SessionPicker {
    /// A picker over `sessions` (any order) in `windows` windows, the
    /// focused pane `current`. `mac` picks the macOS key conventions for
    /// the query.
    pub fn new(
        mut sessions: Vec<Session>,
        current: Option<PaneId>,
        windows: usize,
        mode: PickerMode,
        mac: bool,
    ) -> SessionPicker {
        if matches!(mode, PickerMode::Choose { .. }) {
            sessions.retain(|s| Some(s.pane) != current);
        }
        // Most recently focused first, the focused pane last.
        by_recent_focus(&mut sessions, current, Current::Last, |s| {
            (s.pane, s.focused_at)
        });
        let listed = sessions
            .into_iter()
            .map(|s| Listed::new(s, windows))
            .collect();
        let mut picker = SessionPicker {
            mode,
            listed,
            current,
            windows,
            query: TextField::default(),
            matcher: Matcher::new(),
            words: Vec::new(),
            matches: Vec::new(),
            marks: Vec::new(),
            scratch: Vec::new(),
            best: Vec::new(),
            gathered: Default::default(),
            selected: 0,
            first: 0,
            shown: layout::MAX_ROWS,
            hovered: None,
            mac,
        };
        picker.refilter();
        picker
    }

    /// What the picker is for.
    pub fn mode(&self) -> PickerMode {
        self.mode
    }

    /// The query.
    pub fn query(&self) -> &str {
        self.query.text()
    }

    /// How many sessions match the query.
    pub fn len(&self) -> usize {
        self.matches.len()
    }

    /// Whether nothing matches.
    pub fn is_empty(&self) -> bool {
        self.matches.is_empty()
    }

    /// The matching sessions, in the order listed.
    pub fn matches(&self) -> impl Iterator<Item = &Session> {
        self.matches.iter().map(|m| &self.listed[m.session].session)
    }

    /// The chosen session, if any matches.
    pub fn selected(&self) -> Option<&Session> {
        let m = self.matches.get(self.selected)?;
        Some(&self.listed[m.session].session)
    }

    /// What a thread found out about `pane`: its program's arguments, its
    /// directory (when the shell reported none) and its branch. The
    /// chosen pane stays chosen.
    pub fn add_details(&mut self, pane: PaneId, details: Details) {
        let Some(listed) = self.listed.iter_mut().find(|l| l.session.pane == pane) else {
            return;
        };
        let mut session = listed.session.clone();
        if let Some(process) = details.process {
            session.process = process;
        }
        if session.cwd.is_none() {
            session.cwd = details.cwd;
        }
        if details.branch.is_some() {
            session.branch = details.branch;
        }
        if session == listed.session {
            return;
        }
        *listed = Listed::new(session, self.windows);
        let chosen = self.selected().map(|s| s.pane);
        self.refilter();
        if let Some(i) = chosen.and_then(|p| self.matches().position(|s| s.pane == p)) {
            self.select(i);
        }
    }

    /// Match the sessions against the query again and choose the best.
    fn refilter(&mut self) {
        let query = self.query.text();
        self.matcher.set_query(query);
        let words = query.split_whitespace().count();
        let several = (2..=MAX_WORDS).contains(&words);
        self.words
            .resize_with(if several { words } else { 0 }, Matcher::new);
        for (matcher, word) in self.words.iter_mut().zip(query.split_whitespace()) {
            matcher.set_query(word);
        }
        self.matches.clear();
        self.marks.clear();
        for i in 0..self.listed.len() {
            if let Some(score) = self.score(i) {
                let mut marks: [Range<usize>; 4] = Default::default();
                for (range, gathered) in marks.iter_mut().zip(&mut self.gathered) {
                    gathered.sort_unstable();
                    gathered.dedup();
                    let start = self.marks.len();
                    self.marks.extend_from_slice(gathered);
                    *range = start..self.marks.len();
                }
                self.matches.push(Match {
                    session: i,
                    score,
                    marks,
                });
            }
        }
        if !self.matcher.is_empty() {
            let listed = &self.listed;
            let current = self.current;
            // The focused pane stays last; the best first, the most
            // recently focused of equals.
            self.matches.sort_by(|a, b| {
                let last = |m: &Match| Some(listed[m.session].session.pane) == current;
                last(a)
                    .cmp(&last(b))
                    .then_with(|| b.score.cmp(&a.score))
                    .then_with(|| a.session.cmp(&b.session))
            });
        }
        self.first = 0;
        self.hovered = None;
        self.selected = 0;
        self.keep_in_view();
    }

    /// The score of session `i`, its marks left in `gathered`: the best
    /// field for the whole query, else (for a query of several words)
    /// the sum of each word's best field.
    fn score(&mut self, i: usize) -> Option<i32> {
        for g in &mut self.gathered {
            g.clear();
        }
        let listed = &self.listed[i];
        if let Some((score, target)) =
            best_field(&mut self.matcher, listed, &mut self.scratch, &mut self.best)
        {
            gather(&mut self.gathered, target, &self.best);
            return Some(score);
        }
        if self.words.is_empty() {
            return None;
        }
        let mut total = 0;
        for word in &mut self.words {
            let (score, target) = best_field(word, listed, &mut self.scratch, &mut self.best)?;
            gather(&mut self.gathered, target, &self.best);
            total += score;
        }
        Some(total)
    }

    /// Handle a key; `raw` are the modifiers held. Copying, cutting and
    /// pasting in the query use `clipboard`.
    pub fn key(
        &mut self,
        key: &KeyEvent,
        raw: Modifiers,
        clipboard: &mut dyn ClipboardAccess,
    ) -> SessionKey {
        if key.state == KeyState::Release {
            return SessionKey::Swallowed;
        }
        let raw = raw.bindable();
        let plain = raw - Modifiers::SHIFT;
        let ctrl = raw == Modifiers::CTRL;
        let last = self.matches.len().saturating_sub(1);
        let page = self.shown.max(1);
        let to_top = (self.mac && raw == Modifiers::SUPER) || ctrl;
        let at = self.selected;
        let to = match key.key {
            Key::Named(NamedKey::Escape) => return SessionKey::Close,
            Key::Char('c' | 'g') if ctrl => return SessionKey::Close,
            Key::Named(NamedKey::Enter) if plain.is_empty() => return self.pick(),
            Key::Named(NamedKey::ArrowUp) if plain.is_empty() => at.saturating_sub(1),
            Key::Named(NamedKey::ArrowDown) if plain.is_empty() => (at + 1).min(last),
            Key::Char('p') if ctrl => at.saturating_sub(1),
            Key::Char('n') if ctrl => (at + 1).min(last),
            Key::Named(NamedKey::PageUp) if plain.is_empty() => at.saturating_sub(page),
            Key::Named(NamedKey::PageDown) if plain.is_empty() => (at + page).min(last),
            Key::Named(NamedKey::Home) if raw.is_empty() => 0,
            Key::Named(NamedKey::End) if raw.is_empty() => last,
            Key::Named(NamedKey::ArrowUp | NamedKey::Home) if to_top => 0,
            Key::Named(NamedKey::ArrowDown | NamedKey::End) if to_top => last,
            // Alt makes shortcuts on Linux, never text.
            _ if !self.mac && raw.contains(Modifiers::ALT) => return SessionKey::Bindings,
            _ => {
                let mut held = key.clone();
                held.mods = raw;
                return match self.query.key(&held, self.mac, clipboard) {
                    FieldKey::Edited => {
                        self.refilter();
                        SessionKey::Redraw
                    }
                    FieldKey::Moved => SessionKey::Redraw,
                    FieldKey::Submit | FieldKey::Cancel => SessionKey::Swallowed,
                    FieldKey::NotMine => SessionKey::Bindings,
                };
            }
        };
        self.select(to);
        SessionKey::Redraw
    }

    /// Enter: the chosen pane.
    fn pick(&self) -> SessionKey {
        match self.selected() {
            Some(session) => SessionKey::Pick(session.pane),
            None => SessionKey::Swallowed,
        }
    }

    /// Text an input method committed, or a paste: into the query.
    /// Returns whether it changed.
    pub fn insert(&mut self, text: &str) -> bool {
        let before = (self.query.text().len(), self.query.cursor());
        let replaced = self.query.selection().is_some();
        self.query.insert(text);
        let changed = replaced || before != (self.query.text().len(), self.query.cursor());
        if changed {
            self.refilter();
        }
        changed
    }

    /// Text an input method is composing (`None` when it stops).
    pub fn set_preedit(&mut self, preedit: Option<&str>) {
        self.query.set_preedit(preedit);
    }

    /// Choose row `i`, scrolling it into view.
    fn select(&mut self, i: usize) {
        self.selected = i.min(self.matches.len().saturating_sub(1));
        self.keep_in_view();
    }

    fn keep_in_view(&mut self) {
        let shown = self.shown.max(1);
        if self.selected < self.first {
            self.first = self.selected;
        } else if self.selected >= self.first + shown {
            self.first = self.selected + 1 - shown;
        }
        self.first = self.first.min(self.matches.len().saturating_sub(shown));
    }

    /// How many rows the window shows (from its layout).
    pub fn set_shown(&mut self, rows: usize) {
        if rows != self.shown {
            self.shown = rows;
            self.keep_in_view();
        }
    }

    /// Scroll the rows by `lines` (positive is up), keeping the chosen
    /// row. Returns whether they moved.
    pub fn scroll(&mut self, lines: i32) -> bool {
        let max = self.matches.len().saturating_sub(self.shown.max(1));
        let first = if lines > 0 {
            self.first.saturating_sub(lines.unsigned_abs() as usize)
        } else {
            (self.first + lines.unsigned_abs() as usize).min(max)
        };
        let moved = first != self.first;
        self.first = first;
        moved
    }

    /// The pointer is over shown row `row` (`None`: over no row). Returns
    /// whether that changed what is drawn.
    pub fn hover(&mut self, row: Option<usize>) -> bool {
        let hovered = row
            .filter(|&r| r < self.shown)
            .map(|r| self.first + r)
            .filter(|&i| i < self.matches.len());
        let changed = hovered != self.hovered;
        self.hovered = hovered;
        changed
    }

    /// A click on shown row `row`: it is chosen and picked. `None` for no
    /// row.
    pub fn click(&mut self, row: usize) -> Option<SessionKey> {
        if row >= self.shown {
            return None;
        }
        let i = self.first + row;
        if i >= self.matches.len() {
            return None;
        }
        self.selected = i;
        Some(self.pick())
    }

    /// What to draw.
    pub fn view(&self) -> SessionsView<'_> {
        let shown = self
            .shown
            .min(self.matches.len().saturating_sub(self.first));
        let rows = self.matches[self.first..self.first + shown]
            .iter()
            .map(|m| {
                let listed = &self.listed[m.session];
                let s = &listed.session;
                let marks = |i: usize| &self.marks[m.marks[i].clone()];
                SessionRow {
                    line1: &listed.line1,
                    line1_marks: marks(0),
                    line2: &listed.line2,
                    line2_marks: marks(1),
                    cwd_chars: s.cwd.as_deref().map_or(0, |c| c.chars().count()),
                    host: s.host.as_deref().map(|h| (h, marks(2))),
                    branch: s.branch.as_deref().map(|b| (b, marks(3))),
                    running: s.running,
                    failed: s.failed,
                    progress: s.progress,
                    mark: s.mark,
                    color: s.color,
                    current: Some(s.pane) == self.current,
                }
            })
            .collect();
        let row_of = |i: usize| {
            (self.first..self.first + shown)
                .contains(&i)
                .then(|| i - self.first)
        };
        let placeholder = match self.mode {
            PickerMode::Jump => PLACEHOLDER,
            PickerMode::Choose { prompt, .. } => prompt,
        };
        SessionsView {
            query: self.query.text(),
            cursor: self.query.cursor(),
            selection: self.query.selection(),
            preedit: self.query.preedit(),
            placeholder,
            no_matches: NO_MATCHES,
            rows,
            selected: self.selected().and(row_of(self.selected)),
            hovered: self.hovered.and_then(row_of),
            first: self.first,
            total: self.matches.len(),
            preview: self.selected().map_or(&[], |s| s.preview.as_slice()),
        }
    }
}

/// The best field of `listed` for `matcher`'s query: its score less the
/// field's penalty and where it shows, its matched characters (from the
/// start of the field) in `best`.
fn best_field(
    matcher: &mut Matcher,
    listed: &Listed,
    scratch: &mut Vec<usize>,
    best: &mut Vec<usize>,
) -> Option<(i32, Target)> {
    let mut found: Option<(i32, Target)> = None;
    for (text, penalty, target) in listed.fields() {
        let Some(text) = text.filter(|t| !t.is_empty()) else {
            continue;
        };
        let Some(score) = matcher.score(text, scratch) else {
            continue;
        };
        let score = score - penalty;
        if found.is_none_or(|(best_score, _)| score > best_score) {
            found = Some((score, target));
            std::mem::swap(best, scratch);
        }
    }
    found
}

/// Add the characters `positions` of a field shown at `target` to the
/// marks being gathered.
fn gather(gathered: &mut [Vec<usize>; 4], target: Target, positions: &[usize]) {
    let (i, offset) = match target {
        Target::Line1(at) => (0, at),
        Target::Line2(at) => (1, at),
        Target::Host => (2, 0),
        Target::Branch => (3, 0),
        Target::Hidden => return,
    };
    gathered[i].extend(positions.iter().map(|p| p + offset));
}

#[cfg(test)]
mod tests;
