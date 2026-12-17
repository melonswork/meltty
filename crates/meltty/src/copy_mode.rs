//! Copy mode: selecting text with the keyboard, vi style (iTerm2's Copy
//! Mode).
//!
//! A cursor of its own moves over the screen and the scrollback:
//!
//! | Keys | Move |
//! | --- | --- |
//! | `h` `j` `k` `l`, arrows | a cell or a line |
//! | `w` `b` `e` | next word, back a word, end of word |
//! | `0` `^` `$` | line start, first non-blank, line end |
//! | `gg` `G` | first line, last line with text |
//! | `alt+left` `alt+right` | back a word, end of the word (macOS text) |
//! | `cmd+left` `cmd+right` | line start, line end (macOS text) |
//! | `cmd+up` `cmd+down` | first line, last line with text (macOS text) |
//! | `ctrl+u` `ctrl+d` | half a screen up, down |
//! | `H` `M` `L` | top, middle, bottom of the view |
//!
//! A count before a move repeats it (`3w`). `v`, `V` and `ctrl+v` start
//! (or end) a character, line or block selection from the cursor; `y`
//! copies it (the cursor's line without one) and leaves; `/` and `?`
//! search down and up with the search bar, `n` and `N` repeat the search;
//! `Escape` and `q` leave.
//!
//! [`CopyMode`] is pure: it reads the grid and says what a key did; the
//! window (`window/copy.rs`) moves the view, sets the selection and
//! copies.

use meltty_input::{Key, KeyEvent, KeyState, Modifiers, NamedKey};
use meltty_term::{CellFlags, Direction, Grid, Point, SelectionType};

/// Largest count before a move.
const MAX_COUNT: u32 = 10_000;

/// A selection kind of copy mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visual {
    /// Characters (`v`).
    Char,
    /// Whole lines (`V`).
    Line,
    /// A rectangle (`ctrl+v`).
    Block,
}

/// Copy mode's selection: from the left side of `start` to the right
/// side of `end`, both included. For a block, `start` is the top left
/// corner and `end` the bottom right one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopySelection {
    /// The selection type.
    pub ty: SelectionType,
    /// The first cell.
    pub start: Point,
    /// The last cell.
    pub end: Point,
}

/// What a key did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyKey {
    /// The cursor or the selection changed.
    Moved,
    /// Copy the selection and leave.
    Yank,
    /// Leave copy mode.
    Exit,
    /// Open the search bar to search down (`/`, `Forward`) or up (`?`).
    Search(Direction),
    /// Repeat the last search (`n`), or in the other direction (`N`).
    SearchAgain {
        /// `N`: the other way.
        reverse: bool,
    },
    /// Nothing to do, but the key belongs to copy mode.
    Swallowed,
    /// Not a copy mode key: try the keybindings.
    NotMine,
}

/// The state of copy mode. See the [module docs](self).
#[derive(Debug, Clone)]
pub struct CopyMode {
    cursor: Point,
    /// The selection kind and the end that stays put.
    visual: Option<(Visual, Point)>,
    /// The column `j` and `k` aim for; `usize::MAX` is the line end
    /// (after `$`).
    want_col: usize,
    /// A count being typed.
    count: Option<u32>,
    /// `g` was pressed: `gg` goes to the top.
    pending_g: bool,
}

impl CopyMode {
    /// Copy mode with its cursor at `cursor`.
    pub fn new(cursor: Point) -> CopyMode {
        CopyMode {
            cursor,
            visual: None,
            want_col: cursor.col,
            count: None,
            pending_g: false,
        }
    }

    /// The cursor.
    pub fn cursor(&self) -> Point {
        self.cursor
    }

    /// Move the cursor to `p` (a search match).
    pub fn set_cursor(&mut self, p: Point) {
        self.cursor = p;
        self.want_col = p.col;
    }

    /// The selection kind, if selecting.
    pub fn visual(&self) -> Option<Visual> {
        self.visual.map(|(kind, _)| kind)
    }

    /// The selection to show, if selecting.
    pub fn selection(&self) -> Option<CopySelection> {
        let (kind, anchor) = self.visual?;
        let (a, b) = (anchor.min(self.cursor), anchor.max(self.cursor));
        let (ty, start, end) = match kind {
            Visual::Char => (SelectionType::Simple, a, b),
            Visual::Line => (SelectionType::Lines, a, b),
            Visual::Block => (
                SelectionType::Block,
                Point::new(a.line, anchor.col.min(self.cursor.col)),
                Point::new(b.line, anchor.col.max(self.cursor.col)),
            ),
        };
        Some(CopySelection { ty, start, end })
    }

    /// Handle a key over `grid` (whose viewport is the view). `raw` are
    /// the modifiers held.
    pub fn key(&mut self, key: &KeyEvent, raw: Modifiers, grid: &Grid) -> CopyKey {
        if key.state == KeyState::Release {
            return CopyKey::Swallowed;
        }
        let ctrl =
            raw.contains(Modifiers::CTRL) && !raw.intersects(Modifiers::SUPER | Modifiers::ALT);
        if ctrl {
            return match key.key {
                Key::Char('u') => self.motion(grid, Motion::HalfPageUp),
                Key::Char('d') => self.motion(grid, Motion::HalfPageDown),
                Key::Char('v') => self.toggle_visual(Visual::Block),
                Key::Char('c') | Key::Char('[') => CopyKey::Exit,
                _ => CopyKey::NotMine,
            };
        }
        if let Some(motion) = text_key(key.key, raw) {
            return self.motion(grid, motion);
        }
        if raw.intersects(Modifiers::SUPER | Modifiers::CTRL) {
            return CopyKey::NotMine;
        }
        let named = match key.key {
            Key::Named(NamedKey::Escape) => return CopyKey::Exit,
            Key::Named(NamedKey::ArrowLeft) => Some(Motion::Left),
            Key::Named(NamedKey::ArrowRight) => Some(Motion::Right),
            Key::Named(NamedKey::ArrowUp) => Some(Motion::Up),
            Key::Named(NamedKey::ArrowDown) => Some(Motion::Down),
            Key::Named(NamedKey::PageUp) => Some(Motion::HalfPageUp),
            Key::Named(NamedKey::PageDown) => Some(Motion::HalfPageDown),
            Key::Named(NamedKey::Home) => Some(Motion::LineStart),
            Key::Named(NamedKey::End) => Some(Motion::LineEnd),
            _ => None,
        };
        if let Some(motion) = named {
            return self.motion(grid, motion);
        }
        let Some(c) = key.text.as_deref().and_then(|t| {
            let mut chars = t.chars();
            chars.next().filter(|_| chars.next().is_none())
        }) else {
            return CopyKey::Swallowed;
        };
        if std::mem::take(&mut self.pending_g) && c == 'g' {
            return self.motion(grid, Motion::Top);
        }
        if let Some(digit) = c.to_digit(10)
            && (digit > 0 || self.count.is_some())
        {
            let count = self.count.unwrap_or(0).saturating_mul(10) + digit;
            self.count = Some(count.min(MAX_COUNT));
            return CopyKey::Swallowed;
        }
        let motion = match c {
            'h' => Motion::Left,
            'l' => Motion::Right,
            'j' => Motion::Down,
            'k' => Motion::Up,
            'w' => Motion::WordForward,
            'b' => Motion::WordBack,
            'e' => Motion::WordEnd,
            '0' => Motion::LineStart,
            '^' => Motion::FirstNonBlank,
            '$' => Motion::LineEnd,
            'G' => Motion::Bottom,
            'H' => Motion::ViewTop,
            'M' => Motion::ViewMiddle,
            'L' => Motion::ViewBottom,
            'g' => {
                self.pending_g = true;
                return CopyKey::Swallowed;
            }
            'v' => return self.toggle_visual(Visual::Char),
            'V' => return self.toggle_visual(Visual::Line),
            'y' => return CopyKey::Yank,
            'q' => return CopyKey::Exit,
            '/' => return CopyKey::Search(Direction::Forward),
            '?' => return CopyKey::Search(Direction::Backward),
            'n' => return CopyKey::SearchAgain { reverse: false },
            'N' => return CopyKey::SearchAgain { reverse: true },
            _ => {
                self.count = None;
                return CopyKey::Swallowed;
            }
        };
        self.motion(grid, motion)
    }

    fn toggle_visual(&mut self, kind: Visual) -> CopyKey {
        self.count = None;
        self.visual = match self.visual {
            Some((current, _)) if current == kind => None,
            Some((_, anchor)) => Some((kind, anchor)),
            None => Some((kind, self.cursor)),
        };
        CopyKey::Moved
    }

    /// Move (a count's worth of times).
    fn motion(&mut self, grid: &Grid, motion: Motion) -> CopyKey {
        let count = self.count.take().unwrap_or(1).max(1);
        let last = last_line(grid);
        let p = self.cursor;
        let rows = grid.rows() as u64;
        let top = grid.viewport_top_line();
        let mut horizontal = true;
        let next = match motion {
            Motion::Left => Point::new(p.line, p.col.saturating_sub(count as usize)),
            Motion::Right => Point::new(
                p.line,
                p.col.saturating_add(count as usize).min(grid.cols() - 1),
            ),
            Motion::Up | Motion::Down | Motion::HalfPageUp | Motion::HalfPageDown => {
                horizontal = false;
                let step = match motion {
                    Motion::HalfPageUp | Motion::HalfPageDown => (rows / 2).max(1),
                    _ => 1,
                } * u64::from(count);
                let line = match motion {
                    Motion::Up | Motion::HalfPageUp => p.line.saturating_sub(step),
                    _ => p.line.saturating_add(step),
                }
                .clamp(grid.first_line(), last);
                Point::new(line, self.column(grid, line))
            }
            Motion::WordForward => (0..count).fold(p, |p, _| word_forward(grid, p)),
            Motion::WordBack => (0..count).fold(p, |p, _| word_back(grid, p)),
            Motion::WordEnd => (0..count).fold(p, |p, _| word_end(grid, p)),
            Motion::LineStart => Point::new(p.line, 0),
            Motion::FirstNonBlank => Point::new(p.line, first_non_blank(grid, p.line)),
            Motion::LineEnd => {
                self.cursor = Point::new(p.line, line_end(grid, p.line));
                self.want_col = usize::MAX;
                return CopyKey::Moved;
            }
            Motion::Top => Point::new(grid.first_line(), 0),
            Motion::Bottom => Point::new(last_text_line(grid), 0),
            Motion::ViewTop | Motion::ViewMiddle | Motion::ViewBottom => {
                let bottom = (top + rows - 1).min(last);
                let line = match motion {
                    Motion::ViewTop => (top + u64::from(count) - 1).min(bottom),
                    Motion::ViewMiddle => top + (bottom - top) / 2,
                    _ => bottom.saturating_sub(u64::from(count) - 1).max(top),
                };
                Point::new(line, first_non_blank(grid, line))
            }
        };
        self.cursor = next;
        if horizontal {
            self.want_col = next.col;
        }
        CopyKey::Moved
    }

    /// The column for a vertical move to `line`.
    fn column(&self, grid: &Grid, line: u64) -> usize {
        if self.want_col == usize::MAX {
            line_end(grid, line)
        } else {
            self.want_col.min(grid.cols() - 1)
        }
    }
}

/// The move of a key as in macOS text: Option+arrows by words (to the
/// start of the word, to its end), Command+arrows to the ends of the
/// line and of the text. With Shift too they are left to the
/// keybindings (`cmd+shift+up` jumps to a prompt).
fn text_key(key: Key, raw: Modifiers) -> Option<Motion> {
    let Key::Named(named) = key else {
        return None;
    };
    let held = raw.bindable();
    Some(match (held, named) {
        (Modifiers::ALT, NamedKey::ArrowLeft) => Motion::WordBack,
        (Modifiers::ALT, NamedKey::ArrowRight) => Motion::WordEnd,
        (Modifiers::SUPER, NamedKey::ArrowLeft) => Motion::LineStart,
        (Modifiers::SUPER, NamedKey::ArrowRight) => Motion::LineEnd,
        (Modifiers::SUPER, NamedKey::ArrowUp) => Motion::Top,
        (Modifiers::SUPER, NamedKey::ArrowDown) => Motion::Bottom,
        _ => return None,
    })
}

/// Cursor moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Motion {
    Left,
    Right,
    Up,
    Down,
    HalfPageUp,
    HalfPageDown,
    WordForward,
    WordBack,
    WordEnd,
    LineStart,
    FirstNonBlank,
    LineEnd,
    Top,
    Bottom,
    ViewTop,
    ViewMiddle,
    ViewBottom,
}

/// The last line of the buffer.
fn last_line(grid: &Grid) -> u64 {
    grid.end_line().saturating_sub(1).max(grid.first_line())
}

/// The last line with text (the last line if none has any).
fn last_text_line(grid: &Grid) -> u64 {
    (grid.first_line()..grid.end_line())
        .rev()
        .find(|&l| grid.line(l).is_some_and(|row| !row.is_blank()))
        .unwrap_or_else(|| last_line(grid))
}

/// The first column of `line` that is not blank (0 if all are).
fn first_non_blank(grid: &Grid, line: u64) -> usize {
    grid.line(line)
        .and_then(|row| row.cells().iter().position(|c| !c.c.is_whitespace()))
        .unwrap_or(0)
}

/// The last column of `line` with text (0 if none).
fn line_end(grid: &Grid, line: u64) -> usize {
    grid.line(line)
        .map_or(0, |row| row.content_len().saturating_sub(1))
}

/// How a character behaves for word moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Blank,
    Word,
    Punct,
}

fn class(grid: &Grid, p: Point) -> Class {
    let c = grid
        .line(p.line)
        .and_then(|row| row.cells().get(p.col))
        .map_or(' ', |cell| cell.c);
    if c.is_whitespace() || c == '\0' {
        Class::Blank
    } else if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Punct
    }
}

fn is_spacer(grid: &Grid, p: Point) -> bool {
    grid.line(p.line)
        .and_then(|row| row.cells().get(p.col))
        .is_some_and(|c| c.flags.contains(CellFlags::WIDE_SPACER))
}

/// The cell after `p` (wide spacers skipped), and whether a hard line
/// break (not a soft wrap) was crossed.
fn next_cell(grid: &Grid, p: Point) -> Option<(Point, bool)> {
    let mut p = p;
    let mut broke = false;
    loop {
        if p.col + 1 < grid.cols() {
            p.col += 1;
        } else if p.line + 1 < grid.end_line() {
            broke |= !grid.line(p.line).is_some_and(|row| row.is_wrapped());
            p = Point::new(p.line + 1, 0);
        } else {
            return None;
        }
        if !is_spacer(grid, p) {
            return Some((p, broke));
        }
    }
}

/// The cell before `p` (wide spacers skipped), and whether a hard line
/// break was crossed.
fn prev_cell(grid: &Grid, p: Point) -> Option<(Point, bool)> {
    let mut p = p;
    let mut broke = false;
    loop {
        if p.col > 0 {
            p.col -= 1;
        } else if p.line > grid.first_line() {
            broke |= !grid.line(p.line - 1).is_some_and(|row| row.is_wrapped());
            p = Point::new(p.line - 1, grid.cols() - 1);
        } else {
            return None;
        }
        if !is_spacer(grid, p) {
            return Some((p, broke));
        }
    }
}

/// `w`: the start of the next word (a run of word characters or of
/// punctuation), across lines.
fn word_forward(grid: &Grid, p: Point) -> Point {
    let start = class(grid, p);
    let mut cur = p;
    let mut gap = false;
    while let Some((next, broke)) = next_cell(grid, cur) {
        cur = next;
        gap |= broke;
        match class(grid, cur) {
            Class::Blank => gap = true,
            c if gap || c != start => return cur,
            _ => {}
        }
    }
    p
}

/// `b`: the start of this word, or of the one before.
fn word_back(grid: &Grid, p: Point) -> Point {
    let mut cur = p;
    // Back to the last character of a word.
    loop {
        let Some((prev, _)) = prev_cell(grid, cur) else {
            return p;
        };
        cur = prev;
        if class(grid, cur) != Class::Blank {
            break;
        }
    }
    let kind = class(grid, cur);
    while let Some((prev, broke)) = prev_cell(grid, cur) {
        if broke || class(grid, prev) != kind {
            break;
        }
        cur = prev;
    }
    cur
}

/// `e`: the end of this word, or of the next.
fn word_end(grid: &Grid, p: Point) -> Point {
    let mut cur = p;
    loop {
        let Some((next, _)) = next_cell(grid, cur) else {
            return p;
        };
        cur = next;
        if class(grid, cur) != Class::Blank {
            break;
        }
    }
    let kind = class(grid, cur);
    while let Some((next, broke)) = next_cell(grid, cur) {
        if broke || class(grid, next) != kind {
            break;
        }
        cur = next;
    }
    cur
}

#[cfg(test)]
mod tests {
    use meltty_term::{TermConfig, TermSize, Terminal};

    use super::*;

    fn term(cols: u16, rows: u16, text: &str) -> Terminal {
        let size = TermSize {
            cols,
            rows,
            cell_width: 10,
            cell_height: 20,
        };
        let mut t = Terminal::new(size, TermConfig::default());
        t.advance(text.as_bytes());
        t
    }

    /// Press the keys of `keys` (characters as typed).
    fn type_keys(mode: &mut CopyMode, grid: &Grid, keys: &str) -> CopyKey {
        let mut last = CopyKey::Swallowed;
        for c in keys.chars() {
            let key = KeyEvent {
                key: Key::Char(c.to_ascii_lowercase()),
                text: Some(c.to_string()),
                ..KeyEvent::default()
            };
            let raw = if c.is_uppercase() {
                Modifiers::SHIFT
            } else {
                Modifiers::empty()
            };
            last = mode.key(&key, raw, grid);
        }
        last
    }

    fn ctrl(mode: &mut CopyMode, grid: &Grid, c: char) -> CopyKey {
        let key = KeyEvent {
            key: Key::Char(c),
            ..KeyEvent::default()
        };
        mode.key(&key, Modifiers::CTRL, grid)
    }

    /// The cursor as (screen row, column).
    fn at(t: &Terminal, mode: &CopyMode) -> (u64, usize) {
        let p = mode.cursor();
        (p.line - t.grid().screen_top_line(), p.col)
    }

    fn start(t: &Terminal, row: u64, col: usize) -> CopyMode {
        CopyMode::new(Point::new(t.grid().screen_top_line() + row, col))
    }

    #[test]
    fn hjkl_and_counts() {
        let t = term(20, 5, "one\r\ntwo\r\nthree\r\nfour");
        let g = t.grid();
        let mut m = start(&t, 0, 0);
        type_keys(&mut m, g, "l");
        assert_eq!(at(&t, &m), (0, 1));
        type_keys(&mut m, g, "jj");
        assert_eq!(at(&t, &m), (2, 1));
        type_keys(&mut m, g, "3l");
        assert_eq!(at(&t, &m), (2, 4));
        type_keys(&mut m, g, "k");
        assert_eq!(at(&t, &m), (1, 4), "past the text is fine");
        type_keys(&mut m, g, "10h");
        assert_eq!(at(&t, &m), (1, 0), "stops at the left edge");
        type_keys(&mut m, g, "99l");
        assert_eq!(at(&t, &m), (1, 19), "and the right one");
        type_keys(&mut m, g, "99j");
        assert_eq!(at(&t, &m), (4, 19), "and the last line");
        type_keys(&mut m, g, "99k");
        assert_eq!(at(&t, &m), (0, 19));
    }

    #[test]
    fn line_positions() {
        let t = term(20, 3, "   indented text  \r\nx");
        let g = t.grid();
        let mut m = start(&t, 0, 8);
        type_keys(&mut m, g, "0");
        assert_eq!(at(&t, &m), (0, 0));
        type_keys(&mut m, g, "^");
        assert_eq!(at(&t, &m), (0, 3));
        type_keys(&mut m, g, "$");
        assert_eq!(at(&t, &m), (0, 15));
        // After $, j goes to the end of the next line.
        type_keys(&mut m, g, "j");
        assert_eq!(at(&t, &m), (1, 0));
        type_keys(&mut m, g, "k");
        assert_eq!(at(&t, &m), (0, 15));
    }

    #[test]
    fn word_moves() {
        let t = term(30, 3, "foo.bar  baz_qux, x\r\nnext line");
        let g = t.grid();
        let mut m = start(&t, 0, 0);
        let mut stops = Vec::new();
        for _ in 0..7 {
            type_keys(&mut m, g, "w");
            stops.push(at(&t, &m));
        }
        // foo . bar baz_qux , x | next line
        assert_eq!(
            stops,
            [(0, 3), (0, 4), (0, 9), (0, 16), (0, 18), (1, 0), (1, 5)]
        );
        let mut back = Vec::new();
        for _ in 0..4 {
            type_keys(&mut m, g, "b");
            back.push(at(&t, &m));
        }
        assert_eq!(back, [(1, 0), (0, 18), (0, 16), (0, 9)]);
        let mut m = start(&t, 0, 0);
        let mut ends = Vec::new();
        for _ in 0..4 {
            type_keys(&mut m, g, "e");
            ends.push(at(&t, &m));
        }
        assert_eq!(ends, [(0, 2), (0, 3), (0, 6), (0, 15)]);
        // Counts.
        let mut m = start(&t, 0, 0);
        type_keys(&mut m, g, "3w");
        assert_eq!(at(&t, &m), (0, 9));
    }

    #[test]
    fn words_continue_across_soft_wraps_only() {
        // "abcdefghij" fills 10 columns and wraps into "klm".
        let t = term(10, 4, "abcdefghijklm next\r\nwrapped");
        let g = t.grid();
        let mut m = start(&t, 0, 0);
        type_keys(&mut m, g, "w");
        assert_eq!(at(&t, &m), (1, 4), "one word across the wrap");
        type_keys(&mut m, g, "e");
        assert_eq!(at(&t, &m), (1, 7));
        type_keys(&mut m, g, "b");
        assert_eq!(at(&t, &m), (1, 4));
        type_keys(&mut m, g, "b");
        assert_eq!(at(&t, &m), (0, 0));
    }

    #[test]
    fn wide_characters_are_one_stop() {
        let t = term(20, 2, "a 日本 b");
        let g = t.grid();
        let mut m = start(&t, 0, 0);
        type_keys(&mut m, g, "w");
        assert_eq!(at(&t, &m), (0, 2));
        type_keys(&mut m, g, "w");
        assert_eq!(at(&t, &m), (0, 7));
        type_keys(&mut m, g, "b");
        assert_eq!(at(&t, &m), (0, 2));
    }

    #[test]
    fn top_bottom_and_view_moves() {
        let mut text = String::new();
        for i in 0..30 {
            text.push_str(&format!("line {i}\r\n"));
        }
        text.push_str("last");
        let mut t = term(20, 10, &text);
        t.scroll_display(meltty_term::Scroll::Delta(5));
        let g = t.grid();
        let top = g.viewport_top_line();
        let mut m = CopyMode::new(Point::new(top + 3, 2));
        type_keys(&mut m, g, "H");
        assert_eq!(m.cursor(), Point::new(top, 0));
        type_keys(&mut m, g, "L");
        assert_eq!(m.cursor(), Point::new(top + 9, 0));
        type_keys(&mut m, g, "M");
        assert_eq!(m.cursor(), Point::new(top + 4, 0));
        type_keys(&mut m, g, "2H");
        assert_eq!(m.cursor(), Point::new(top + 1, 0));
        type_keys(&mut m, g, "gg");
        assert_eq!(m.cursor(), Point::new(g.first_line(), 0));
        type_keys(&mut m, g, "G");
        assert_eq!(at(&t, &m), (9, 0), "the last line with text");
        ctrl(&mut m, g, 'u');
        assert_eq!(at(&t, &m), (4, 0));
        ctrl(&mut m, g, 'u');
        ctrl(&mut m, g, 'd');
        assert_eq!(at(&t, &m), (4, 0));
        // A lone g waits; anything else cancels it.
        type_keys(&mut m, g, "gj");
        assert_eq!(at(&t, &m), (5, 0));
    }

    #[test]
    fn visual_selections() {
        let t = term(20, 4, "hello world\r\nsecond line");
        let g = t.grid();
        let top = g.screen_top_line();
        let mut m = start(&t, 0, 6);
        assert_eq!(m.selection(), None);
        type_keys(&mut m, g, "v");
        assert_eq!(m.visual(), Some(Visual::Char));
        type_keys(&mut m, g, "e");
        let s = m.selection().expect("selecting");
        assert_eq!(s.ty, SelectionType::Simple);
        assert_eq!((s.start, s.end), (Point::new(top, 6), Point::new(top, 10)));
        // Backwards: the anchor becomes the end.
        type_keys(&mut m, g, "bb");
        let s = m.selection().expect("selecting");
        assert_eq!((s.start, s.end), (Point::new(top, 0), Point::new(top, 6)));
        // Switch to lines, then to a block.
        type_keys(&mut m, g, "Vj");
        assert_eq!(m.selection().map(|s| s.ty), Some(SelectionType::Lines));
        assert_eq!(ctrl(&mut m, g, 'v'), CopyKey::Moved);
        let s = m.selection().expect("selecting");
        assert_eq!(s.ty, SelectionType::Block);
        assert_eq!(
            (s.start, s.end),
            (Point::new(top, 0), Point::new(top + 1, 6))
        );
        // The same key again stops selecting.
        ctrl(&mut m, g, 'v');
        assert_eq!(m.selection(), None);
    }

    #[test]
    fn macos_text_keys_move_by_words_and_to_the_ends() {
        let t = term(30, 4, "one two three four\r\nlast line");
        let g = t.grid();
        let top = g.screen_top_line();
        let arrow = |k: NamedKey| KeyEvent {
            key: Key::Named(k),
            ..KeyEvent::default()
        };
        let (left, right) = (arrow(NamedKey::ArrowLeft), arrow(NamedKey::ArrowRight));
        let (up, down) = (arrow(NamedKey::ArrowUp), arrow(NamedKey::ArrowDown));
        // After "four": Option+Left goes back a word at a time.
        let mut m = start(&t, 0, 18);
        let mut stops = Vec::new();
        for _ in 0..3 {
            assert_eq!(m.key(&left, Modifiers::ALT, g), CopyKey::Moved);
            stops.push(at(&t, &m));
        }
        assert_eq!(stops, [(0, 14), (0, 8), (0, 4)]);
        // Option+Right to the end of the word, as in macOS text.
        m.key(&right, Modifiers::ALT, g);
        assert_eq!(at(&t, &m), (0, 6));
        m.key(&right, Modifiers::ALT, g);
        assert_eq!(at(&t, &m), (0, 12));
        // Command+Left and Right: the ends of the line.
        assert_eq!(m.key(&left, Modifiers::SUPER, g), CopyKey::Moved);
        assert_eq!(at(&t, &m), (0, 0));
        m.key(&right, Modifiers::SUPER, g);
        assert_eq!(at(&t, &m), (0, 17));
        // Command+Up and Down: the ends of the text.
        m.key(&down, Modifiers::SUPER, g);
        assert_eq!(at(&t, &m), (1, 0));
        m.key(&up, Modifiers::SUPER, g);
        assert_eq!(m.cursor(), Point::new(g.first_line(), 0));
        // Lock states do not matter; plain arrows still move a cell.
        m.key(&right, Modifiers::SUPER | Modifiers::CAPS_LOCK, g);
        assert_eq!(m.cursor(), Point::new(top, 17));
        m.key(&left, Modifiers::empty(), g);
        assert_eq!(m.cursor(), Point::new(top, 16));
        // Other combos with arrows are the keybindings'.
        let ctrl_cmd = Modifiers::SUPER | Modifiers::CTRL;
        assert_eq!(m.key(&left, ctrl_cmd, g), CopyKey::NotMine);
        let cmd_shift = Modifiers::SUPER | Modifiers::SHIFT;
        assert_eq!(m.key(&up, cmd_shift, g), CopyKey::NotMine);
    }

    #[test]
    fn keys_that_leave_copy_search_or_belong_elsewhere() {
        let t = term(20, 2, "x");
        let g = t.grid();
        let mut m = start(&t, 0, 0);
        assert_eq!(type_keys(&mut m, g, "y"), CopyKey::Yank);
        assert_eq!(type_keys(&mut m, g, "q"), CopyKey::Exit);
        let esc = KeyEvent {
            key: Key::Named(NamedKey::Escape),
            ..KeyEvent::default()
        };
        assert_eq!(m.key(&esc, Modifiers::empty(), g), CopyKey::Exit);
        assert_eq!(
            type_keys(&mut m, g, "/"),
            CopyKey::Search(Direction::Forward)
        );
        assert_eq!(
            type_keys(&mut m, g, "?"),
            CopyKey::Search(Direction::Backward)
        );
        assert_eq!(
            type_keys(&mut m, g, "N"),
            CopyKey::SearchAgain { reverse: true }
        );
        assert_eq!(type_keys(&mut m, g, "z"), CopyKey::Swallowed);
        let cmd_c = KeyEvent {
            key: Key::Char('c'),
            ..KeyEvent::default()
        };
        assert_eq!(m.key(&cmd_c, Modifiers::SUPER, g), CopyKey::NotMine);
        assert_eq!(ctrl(&mut m, g, 'c'), CopyKey::Exit);
    }
}
