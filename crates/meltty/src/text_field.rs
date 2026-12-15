//! A one-line text field for the boxes meltty draws itself (the command
//! palette's query): the text, the caret, the selection and the text an
//! input method is composing, edited with the keys the platform's own
//! fields use.
//!
//! - left and right move by grapheme, with Option (macOS) or Ctrl
//!   (Linux) by word, with Command (macOS) to the start or end; Home and
//!   End to the start or end; Shift selects;
//! - Backspace and Delete delete a grapheme, with Option or Ctrl a word,
//!   Command+Backspace (macOS) and Ctrl+U everything before the caret,
//!   Ctrl+W the word before it;
//! - Command+A (macOS) or Ctrl+A (Linux) select everything; Ctrl+A and
//!   Ctrl+E go to the start and end on macOS, as in its text fields.
//!
//! The field knows nothing about pixels or the clipboard: pastes and
//! input method text come in through [`TextField::insert`]. Control
//! characters never get in (line breaks become spaces) and the text is
//! capped, so a huge paste cannot grow it without bound.

use std::ops::Range;

use meltty_input::{Key, KeyEvent, KeyState, Modifiers, NamedKey};
use unicode_segmentation::UnicodeSegmentation;

/// What a key did to a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKey {
    /// The text changed.
    Edited,
    /// Only the caret or the selection moved (or nothing changed).
    Moved,
    /// Not a key for the field.
    NotMine,
}

/// Text being edited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextField {
    text: String,
    /// Longest text, in bytes.
    max: usize,
    /// Byte offset of the caret, on a grapheme boundary.
    cursor: usize,
    /// The other end of the selection, when there is one.
    anchor: Option<usize>,
    /// Text an input method is composing, shown at the caret.
    preedit: Option<String>,
}

impl TextField {
    /// An empty field that holds at most `max` bytes.
    pub fn new(max: usize) -> TextField {
        TextField {
            text: String::new(),
            max,
            cursor: 0,
            anchor: None,
            preedit: None,
        }
    }

    /// The text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The caret, as a byte offset into [`TextField::text`].
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// The selected bytes, if any.
    pub fn selection(&self) -> Option<Range<usize>> {
        let anchor = self.anchor.filter(|&a| a != self.cursor)?;
        Some(anchor.min(self.cursor)..anchor.max(self.cursor))
    }

    /// Text an input method is composing.
    pub fn preedit(&self) -> Option<&str> {
        self.preedit.as_deref()
    }

    /// Show (or with `None` stop showing) text being composed.
    pub fn set_preedit(&mut self, preedit: Option<&str>) {
        self.preedit = preedit
            .filter(|p| !p.is_empty())
            .map(|p| clean(p, self.max));
    }

    /// Replace the text; the caret goes to its end.
    pub fn set_text(&mut self, text: &str) {
        self.text = clean(text, self.max);
        self.cursor = self.text.len();
        self.anchor = None;
        self.preedit = None;
    }

    /// Select all the text.
    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.cursor = self.text.len();
    }

    /// Type, paste or commit `text` where the caret is, replacing the
    /// selection. Returns whether the text changed.
    pub fn insert(&mut self, text: &str) -> bool {
        self.preedit = None;
        let deleted = self.delete_selection();
        let room = self.max.saturating_sub(self.text.len());
        let text = clean(text, room);
        self.text.insert_str(self.cursor, &text);
        self.cursor += text.len();
        deleted || !text.is_empty()
    }

    /// Handle a key. `raw` are the modifiers held (with Option even where
    /// it typed a character); `mac` picks the macOS conventions.
    pub fn key(&mut self, key: &KeyEvent, raw: Modifiers, mac: bool) -> FieldKey {
        if key.state == KeyState::Release {
            return FieldKey::NotMine;
        }
        let raw = raw.bindable();
        let shift = raw.contains(Modifiers::SHIFT);
        let plain = raw - Modifiers::SHIFT;
        let (word, command) = if mac {
            (Modifiers::ALT, Modifiers::SUPER)
        } else {
            (Modifiers::CTRL, Modifiers::CTRL)
        };
        let line = mac && plain == Modifiers::SUPER;
        let (text_len, cursor) = (self.text.len(), self.cursor);
        match key.key {
            Key::Named(NamedKey::Backspace) => {
                if self.delete_selection() {
                } else if line {
                    self.delete(0..cursor);
                } else if plain == word || plain == Modifiers::ALT {
                    self.delete(self.word_start_before(cursor)..cursor);
                } else if plain.is_empty() {
                    self.delete(self.prev_boundary(cursor)..cursor);
                } else {
                    return FieldKey::NotMine;
                }
            }
            Key::Named(NamedKey::Delete) => {
                if self.delete_selection() {
                } else if line {
                    self.delete(cursor..text_len);
                } else if plain == word || plain == Modifiers::ALT {
                    self.delete(cursor..self.word_end_after(cursor));
                } else if plain.is_empty() {
                    self.delete(cursor..self.next_boundary(cursor));
                } else {
                    return FieldKey::NotMine;
                }
            }
            Key::Named(arrow @ (NamedKey::ArrowLeft | NamedKey::ArrowRight)) => {
                let left = arrow == NamedKey::ArrowLeft;
                let to = if line {
                    if left { 0 } else { text_len }
                } else if plain == word {
                    if left {
                        self.word_start_before(cursor)
                    } else {
                        self.word_end_after(cursor)
                    }
                } else if plain.is_empty() {
                    match self.selection().filter(|_| !shift) {
                        // Collapse the selection to its edge.
                        Some(sel) if left => sel.start,
                        Some(sel) => sel.end,
                        None if left => self.prev_boundary(cursor),
                        None => self.next_boundary(cursor),
                    }
                } else {
                    return FieldKey::NotMine;
                };
                self.move_to(to, shift);
                return FieldKey::Moved;
            }
            Key::Named(NamedKey::Home) if plain.is_empty() => {
                self.move_to(0, shift);
                return FieldKey::Moved;
            }
            Key::Named(NamedKey::End) if plain.is_empty() => {
                self.move_to(text_len, shift);
                return FieldKey::Moved;
            }
            Key::Char('a') if plain == command => {
                self.select_all();
                return FieldKey::Moved;
            }
            Key::Char(c @ ('a' | 'e')) if mac && plain == Modifiers::CTRL => {
                self.move_to(if c == 'a' { 0 } else { text_len }, shift);
                return FieldKey::Moved;
            }
            Key::Char('u') if plain == Modifiers::CTRL => {
                if !self.delete_selection() {
                    self.delete(0..cursor);
                }
            }
            Key::Char('w') if plain == Modifiers::CTRL => {
                if !self.delete_selection() {
                    self.delete(self.word_start_before(cursor)..cursor);
                }
            }
            _ => {
                if raw.intersects(Modifiers::CTRL | Modifiers::SUPER) {
                    return FieldKey::NotMine;
                }
                return match key.text.as_deref() {
                    Some(text) if !text.is_empty() && !text.chars().any(char::is_control) => {
                        self.insert(text);
                        FieldKey::Edited
                    }
                    _ => FieldKey::NotMine,
                };
            }
        }
        self.preedit = None;
        if self.text.len() == text_len && self.cursor == cursor {
            FieldKey::Moved
        } else {
            FieldKey::Edited
        }
    }

    /// Move the caret to `to`; with `extend` the selection grows to it.
    fn move_to(&mut self, to: usize, extend: bool) {
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = to;
    }

    /// Delete the selection; returns whether there was one.
    fn delete_selection(&mut self) -> bool {
        let Some(sel) = self.selection() else {
            self.anchor = None;
            return false;
        };
        self.delete(sel);
        true
    }

    fn delete(&mut self, range: Range<usize>) {
        self.cursor = range.start;
        self.text.replace_range(range, "");
        self.anchor = None;
    }

    fn prev_boundary(&self, at: usize) -> usize {
        self.text[..at]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn next_boundary(&self, at: usize) -> usize {
        self.text[at..]
            .graphemes(true)
            .next()
            .map_or(at, |g| at + g.len())
    }

    /// The start of the word before `at` (blanks and punctuation before
    /// the caret skipped first).
    fn word_start_before(&self, at: usize) -> usize {
        let mut seen_word = false;
        let mut start = at;
        for (i, g) in self.text[..at].grapheme_indices(true).rev() {
            if is_word(g) {
                seen_word = true;
            } else if seen_word {
                break;
            }
            start = i;
        }
        start
    }

    /// The end of the word after `at`.
    fn word_end_after(&self, at: usize) -> usize {
        let mut seen_word = false;
        let mut end = at;
        for g in self.text[at..].graphemes(true) {
            if is_word(g) {
                seen_word = true;
            } else if seen_word {
                break;
            }
            end += g.len();
        }
        end
    }
}

/// Whether a grapheme belongs to a word.
fn is_word(g: &str) -> bool {
    g.chars().next().is_some_and(char::is_alphanumeric)
}

/// `text` on one line within `max` bytes: line breaks and tabs become
/// spaces, other control characters go, and it is cut at a grapheme
/// boundary.
fn clean(text: &str, max: usize) -> String {
    let mut out = String::new();
    for g in text.graphemes(true) {
        let g = match g {
            "\r\n" | "\n" | "\r" | "\t" => " ",
            g if g.chars().any(char::is_control) => continue,
            g => g,
        };
        if out.len() + g.len() > max {
            break;
        }
        out.push_str(g);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Modifiers = Modifiers::empty();
    const SHIFT: Modifiers = Modifiers::SHIFT;
    const ALT: Modifiers = Modifiers::ALT;
    const CTRL: Modifiers = Modifiers::CTRL;
    const CMD: Modifiers = Modifiers::SUPER;

    fn named(key: NamedKey) -> KeyEvent {
        KeyEvent {
            key: Key::Named(key),
            ..KeyEvent::default()
        }
    }

    fn char_key(c: char) -> KeyEvent {
        KeyEvent {
            key: Key::Char(c),
            text: Some(c.to_string()),
            ..KeyEvent::default()
        }
    }

    fn field(text: &str) -> TextField {
        let mut f = TextField::new(64);
        f.set_text(text);
        f
    }

    #[test]
    fn typing_inserts_at_the_caret() {
        let mut f = TextField::new(64);
        for c in "spl".chars() {
            assert_eq!(f.key(&char_key(c), NONE, true), FieldKey::Edited);
        }
        assert_eq!(
            f.key(&named(NamedKey::ArrowLeft), NONE, true),
            FieldKey::Moved
        );
        f.key(&char_key('x'), NONE, true);
        assert_eq!(f.text(), "spxl");
        assert_eq!(f.cursor(), 3);
        assert_eq!(f.key(&char_key('t'), CMD, true), FieldKey::NotMine);
        assert_eq!(f.key(&char_key('t'), CTRL, false), FieldKey::NotMine);
    }

    #[test]
    fn arrows_move_by_grapheme_word_and_line() {
        let mut f = field("split pane é́");
        f.key(&named(NamedKey::ArrowLeft), NONE, true);
        assert_eq!(&f.text()[f.cursor()..], "é́", "one grapheme");
        f.key(&named(NamedKey::ArrowLeft), ALT, true);
        assert_eq!(&f.text()[f.cursor()..], "pane é́", "a word on macOS");
        f.key(&named(NamedKey::ArrowLeft), CTRL, false);
        assert_eq!(f.cursor(), 0, "a word on Linux");
        f.key(&named(NamedKey::ArrowRight), CMD, true);
        assert_eq!(f.cursor(), f.text().len(), "the end on macOS");
        f.key(&named(NamedKey::Home), NONE, false);
        assert_eq!(f.cursor(), 0);
        f.key(&named(NamedKey::End), NONE, false);
        assert_eq!(f.cursor(), f.text().len());
        f.key(&char_key('a'), CTRL, true);
        assert_eq!(f.cursor(), 0, "ctrl+a on macOS");
    }

    #[test]
    fn shift_selects_and_typing_replaces_the_selection() {
        let mut f = field("new tab");
        f.key(&named(NamedKey::ArrowLeft), ALT | SHIFT, true);
        assert_eq!(f.selection(), Some(4..7));
        f.key(&char_key('w'), NONE, true);
        assert_eq!(f.text(), "new w");
        f.key(&named(NamedKey::Home), SHIFT, false);
        assert_eq!(f.selection(), Some(0..5));
        f.key(&named(NamedKey::ArrowRight), NONE, false);
        assert_eq!((f.selection(), f.cursor()), (None, 5), "collapses");
        f.key(&char_key('a'), CMD, true);
        assert_eq!(f.selection(), Some(0..5));
        f.key(&named(NamedKey::Backspace), NONE, true);
        assert_eq!(f.text(), "");
        f.set_text("abc");
        f.key(&char_key('a'), CTRL, false);
        assert_eq!(f.selection(), Some(0..3), "ctrl+a on Linux");
    }

    #[test]
    fn backspace_and_delete_by_grapheme_word_and_line() {
        let mut f = field("toggle copy mode");
        f.key(&named(NamedKey::Backspace), NONE, true);
        assert_eq!(f.text(), "toggle copy mod");
        f.key(&named(NamedKey::Backspace), ALT, true);
        assert_eq!(f.text(), "toggle copy ");
        f.key(&named(NamedKey::Backspace), CTRL, false);
        assert_eq!(f.text(), "toggle ");
        f.key(&char_key('w'), CTRL, true);
        assert_eq!(f.text(), "");
        let mut f = field("toggle copy mode");
        f.key(&named(NamedKey::ArrowLeft), ALT, true);
        f.key(&named(NamedKey::Backspace), CMD, true);
        assert_eq!((f.text(), f.cursor()), ("mode", 0));
        f.key(&named(NamedKey::Delete), NONE, true);
        assert_eq!(f.text(), "ode");
        f.key(&named(NamedKey::Delete), ALT, true);
        assert_eq!(f.text(), "");
        let mut f = field("a b");
        f.key(&char_key('u'), CTRL, false);
        assert_eq!(f.text(), "");
        assert_eq!(
            f.key(&named(NamedKey::Backspace), NONE, true),
            FieldKey::Moved
        );
    }

    #[test]
    fn pastes_are_one_capped_line() {
        let mut f = TextField::new(8);
        assert!(f.insert("a\nb\tc\x1b[2J"));
        assert_eq!(f.text(), "a b c[2J");
        assert!(!f.insert("more"), "full");
        f.set_text("");
        f.insert("ééééé");
        assert_eq!(f.text(), "éééé", "cut at a character");
        f.set_preedit(Some("か"));
        assert_eq!(f.preedit(), Some("か"));
        f.insert("x");
        assert_eq!(f.preedit(), None, "a commit ends the composition");
        f.set_preedit(Some(""));
        assert_eq!(f.preedit(), None);
    }

    #[test]
    fn releases_and_unknown_keys_are_not_mine() {
        let mut f = field("x");
        let mut release = char_key('y');
        release.state = KeyState::Release;
        assert_eq!(f.key(&release, NONE, true), FieldKey::NotMine);
        assert_eq!(
            f.key(&named(NamedKey::ArrowUp), NONE, true),
            FieldKey::NotMine
        );
        assert_eq!(
            f.key(&named(NamedKey::Enter), NONE, true),
            FieldKey::NotMine
        );
        assert_eq!(f.text(), "x");
    }
}
