//! A one-line text field: the text, the caret, the selection and the
//! text an input method is composing, edited by keys, typing, pastes and
//! the mouse the way the platform's own fields are (Option/Control word
//! moves, Command line moves on macOS, Home and End, shift to select).
//!
//! The field knows nothing about pixels: the caller turns a click into a
//! byte offset ([`TextField::click`]) from the text's layout.

use std::ops::Range;

use meltty_input::{Key, KeyEvent, KeyState, Modifiers, NamedKey};
use unicode_segmentation::UnicodeSegmentation;

/// Longest text a field holds, in bytes: more is cut (pastes included).
pub const MAX_FIELD_LEN: usize = 4096;

/// Reading and writing the clipboard, for copy, cut and paste.
pub trait ClipboardAccess {
    /// The clipboard's text.
    fn get(&mut self) -> Option<String>;
    /// Put `text` on the clipboard.
    fn set(&mut self, text: &str);
}

/// A clipboard of its own, for tests and headless runs: the real one is
/// never touched.
#[derive(Debug, Default, Clone)]
pub struct MemoryClipboard(pub Option<String>);

impl ClipboardAccess for MemoryClipboard {
    fn get(&mut self) -> Option<String> {
        self.0.clone()
    }

    fn set(&mut self, text: &str) {
        self.0 = Some(text.to_owned());
    }
}

/// What a key did to a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKey {
    /// The text changed.
    Edited,
    /// Only the caret or the selection moved (or nothing changed).
    Moved,
    /// Enter: take the text.
    Submit,
    /// Escape: put the old text back.
    Cancel,
    /// Not a key for the field (Tab, arrows up and down, shortcuts).
    NotMine,
}

/// Text being edited.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextField {
    text: String,
    /// Byte offset of the caret, on a grapheme boundary.
    cursor: usize,
    /// The other end of the selection, when there is one.
    anchor: Option<usize>,
    /// Text an input method is composing, shown at the caret.
    preedit: Option<String>,
}

impl TextField {
    /// A field holding `text`, the caret at its end.
    pub fn new(text: &str) -> TextField {
        let mut field = TextField::default();
        field.set_text(text);
        field
    }

    /// The text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Replace the text; the caret goes to its end.
    pub fn set_text(&mut self, text: &str) {
        self.text = clean(text, MAX_FIELD_LEN);
        self.cursor = self.text.len();
        self.anchor = None;
        self.preedit = None;
    }

    /// The caret, as a byte offset.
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
        self.preedit = preedit.filter(|p| !p.is_empty()).map(str::to_owned);
    }

    /// Select all the text.
    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.cursor = self.text.len();
    }

    /// Select nothing, the caret staying where it is.
    pub fn deselect(&mut self) {
        self.anchor = None;
    }

    /// Delete the selection, else the text before the caret (a shell's
    /// Ctrl+U).
    pub fn delete_to_start(&mut self) {
        self.preedit = None;
        if !self.delete_selection() {
            self.delete(0..self.cursor);
        }
    }

    /// Delete the selection, else the word before the caret and the
    /// spaces after it (a shell's Ctrl+W).
    pub fn delete_word_before(&mut self) {
        self.preedit = None;
        if !self.delete_selection() {
            let to = self.word_start_before(self.cursor);
            self.delete(to..self.cursor);
        }
    }

    /// Insert text where the caret is, replacing the selection. Line
    /// breaks and other control characters become spaces or go.
    pub fn insert(&mut self, text: &str) {
        self.preedit = None;
        self.delete_selection();
        let room = MAX_FIELD_LEN.saturating_sub(self.text.len());
        let text = clean(text, room);
        self.text.insert_str(self.cursor, &text);
        self.cursor += text.len();
    }

    /// A click at byte offset `at` (from the layout): moves the caret,
    /// with `extend` (shift) the selection; `count` 2 selects a word, 3
    /// everything.
    pub fn click(&mut self, at: usize, count: u32, extend: bool) {
        let at = self.boundary_at_or_before(at.min(self.text.len()));
        match count {
            2 => {
                let word = self.word_at(at);
                self.anchor = Some(word.start);
                self.cursor = word.end;
            }
            n if n >= 3 => self.select_all(),
            _ => self.move_to(at, extend),
        }
    }

    /// The pointer dragged to byte offset `at` with the button held.
    pub fn drag(&mut self, at: usize) {
        let at = self.boundary_at_or_before(at.min(self.text.len()));
        self.move_to(at, true);
    }

    /// Handle a key press. `mac` picks the macOS key conventions.
    pub fn key(
        &mut self,
        key: &KeyEvent,
        mac: bool,
        clipboard: &mut dyn ClipboardAccess,
    ) -> FieldKey {
        if key.state == KeyState::Release {
            return FieldKey::NotMine;
        }
        let mods = key.mods.bindable();
        let shift = mods.contains(Modifiers::SHIFT);
        let plain = mods - Modifiers::SHIFT;
        // The "command" modifier of shortcuts, and the word modifier.
        let (command, word) = if mac {
            (Modifiers::SUPER, Modifiers::ALT)
        } else {
            (Modifiers::CTRL, Modifiers::CTRL)
        };
        let before = (self.text.len(), self.cursor, self.anchor);
        match key.key {
            Key::Named(NamedKey::Enter) if plain.is_empty() => return FieldKey::Submit,
            Key::Named(NamedKey::Escape) if plain.is_empty() => return FieldKey::Cancel,
            Key::Named(NamedKey::Backspace) => {
                if self.delete_selection() {
                } else if mac && plain == Modifiers::SUPER {
                    self.text.replace_range(..self.cursor, "");
                    self.cursor = 0;
                } else if plain == word {
                    let to = self.word_start_before(self.cursor);
                    self.delete(to..self.cursor);
                } else if plain.is_empty() {
                    let to = self.prev_boundary(self.cursor);
                    self.delete(to..self.cursor);
                } else {
                    return FieldKey::NotMine;
                }
                return FieldKey::Edited;
            }
            Key::Named(NamedKey::Delete) => {
                if self.delete_selection() {
                } else if plain == word {
                    let to = self.word_end_after(self.cursor);
                    self.delete(self.cursor..to);
                } else if plain.is_empty() {
                    let to = self.next_boundary(self.cursor);
                    self.delete(self.cursor..to);
                } else {
                    return FieldKey::NotMine;
                }
                return FieldKey::Edited;
            }
            Key::Named(NamedKey::ArrowLeft) | Key::Named(NamedKey::ArrowRight) => {
                let left = key.key == Key::Named(NamedKey::ArrowLeft);
                let to = if mac && plain == Modifiers::SUPER {
                    if left { 0 } else { self.text.len() }
                } else if plain == word {
                    if left {
                        self.word_start_before(self.cursor)
                    } else {
                        self.word_end_after(self.cursor)
                    }
                } else if plain.is_empty() {
                    match self.selection().filter(|_| !shift) {
                        // Collapse the selection to its edge.
                        Some(sel) => {
                            if left {
                                sel.start
                            } else {
                                sel.end
                            }
                        }
                        None if left => self.prev_boundary(self.cursor),
                        None => self.next_boundary(self.cursor),
                    }
                } else {
                    return FieldKey::NotMine;
                };
                self.move_to(to, shift);
            }
            Key::Named(NamedKey::Home) if plain.is_empty() => self.move_to(0, shift),
            Key::Named(NamedKey::End) if plain.is_empty() => {
                self.move_to(self.text.len(), shift);
            }
            Key::Char(c) if plain == command => match c {
                'a' => self.select_all(),
                'c' | 'x' => {
                    let Some(sel) = self.selection() else {
                        return FieldKey::Moved;
                    };
                    clipboard.set(&self.text[sel]);
                    if c == 'x' {
                        self.delete_selection();
                        return FieldKey::Edited;
                    }
                }
                'v' => {
                    let Some(text) = clipboard.get() else {
                        return FieldKey::Moved;
                    };
                    self.insert(&text);
                    return FieldKey::Edited;
                }
                _ => return FieldKey::NotMine,
            },
            // Emacs-style line moves, as in every Cocoa text field.
            Key::Char(c @ ('a' | 'e')) if mac && plain == Modifiers::CTRL => {
                let to = if c == 'a' { 0 } else { self.text.len() };
                self.move_to(to, shift);
            }
            _ => {
                let typed = key
                    .text
                    .as_deref()
                    .filter(|t| !t.chars().any(char::is_control));
                // Option composes characters on macOS; Control and
                // Command make shortcuts.
                let shortcut = plain.intersects(Modifiers::CTRL | Modifiers::SUPER);
                match typed {
                    Some(text) if !text.is_empty() && !shortcut => {
                        self.insert(text);
                        return FieldKey::Edited;
                    }
                    _ => return FieldKey::NotMine,
                }
            }
        }
        if (self.text.len(), self.cursor, self.anchor) == before {
            FieldKey::Moved
        } else if self.text.len() != before.0 {
            FieldKey::Edited
        } else {
            FieldKey::Moved
        }
    }

    fn move_to(&mut self, to: usize, extend: bool) {
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = to;
    }

    fn delete(&mut self, range: Range<usize>) {
        self.text.replace_range(range.clone(), "");
        self.cursor = range.start;
        self.anchor = None;
    }

    /// Delete the selection; whether there was one.
    fn delete_selection(&mut self) -> bool {
        match self.selection() {
            Some(sel) => {
                self.delete(sel);
                true
            }
            None => {
                self.anchor = None;
                false
            }
        }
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
            .map_or(self.text.len(), |g| at + g.len())
    }

    fn boundary_at_or_before(&self, at: usize) -> usize {
        let mut last = 0;
        for (i, _) in self.text.grapheme_indices(true) {
            if i > at {
                break;
            }
            last = i;
        }
        if at >= self.text.len() {
            self.text.len()
        } else {
            last
        }
    }

    /// Where the word before `at` starts (skipping spaces before it).
    fn word_start_before(&self, at: usize) -> usize {
        self.text[..at]
            .split_word_bound_indices()
            .rev()
            .find(|(_, w)| is_word(w))
            .map_or(0, |(i, _)| i)
    }

    /// Where the word after `at` ends (skipping spaces before it).
    fn word_end_after(&self, at: usize) -> usize {
        self.text[at..]
            .split_word_bound_indices()
            .find(|(_, w)| is_word(w))
            .map_or(self.text.len(), |(i, w)| at + i + w.len())
    }

    /// The word (or run of other characters) at `at`.
    fn word_at(&self, at: usize) -> Range<usize> {
        self.text
            .split_word_bound_indices()
            .map(|(i, w)| i..i + w.len())
            .find(|r| r.contains(&at))
            .unwrap_or(at..at)
    }
}

fn is_word(segment: &str) -> bool {
    segment.chars().any(char::is_alphanumeric)
}

/// `text` without control characters (line breaks and tabs become
/// spaces), cut to at most `max` bytes on a character boundary.
fn clean(text: &str, max: usize) -> String {
    let mut out = String::with_capacity(text.len().min(max));
    for c in text.chars() {
        let c = match c {
            '\n' | '\r' | '\t' => ' ',
            c if c.is_control() => continue,
            c => c,
        };
        if out.len() + c.len_utf8() > max {
            break;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(combo: &str) -> KeyEvent {
        let combo: meltty_input::KeyCombo = combo.parse().unwrap();
        let text = match combo.key {
            Key::Char(c) if !combo.mods.intersects(Modifiers::CTRL | Modifiers::SUPER) => {
                Some(c.to_string())
            }
            _ => None,
        };
        KeyEvent {
            key: combo.key,
            mods: combo.mods,
            text,
            ..KeyEvent::default()
        }
    }

    fn press(field: &mut TextField, mac: bool, combos: &[&str]) -> FieldKey {
        let mut clipboard = MemoryClipboard::default();
        let mut last = FieldKey::Moved;
        for c in combos {
            last = field.key(&key(c), mac, &mut clipboard);
        }
        last
    }

    #[test]
    fn typing_and_backspace() {
        let mut f = TextField::new("");
        assert_eq!(press(&mut f, true, &["h", "i"]), FieldKey::Edited);
        assert_eq!(f.text(), "hi");
        assert_eq!(press(&mut f, true, &["backspace"]), FieldKey::Edited);
        assert_eq!(f.text(), "h");
        assert_eq!(f.cursor(), 1);
        // Shortcuts do not type.
        assert_eq!(press(&mut f, true, &["cmd+k"]), FieldKey::NotMine);
        assert_eq!(press(&mut f, false, &["ctrl+k"]), FieldKey::NotMine);
        assert_eq!(f.text(), "h");
    }

    #[test]
    fn caret_moves_by_grapheme_word_and_line() {
        let mut f = TextField::new("ab cd é👍🏽");
        let len = f.text().len();
        press(&mut f, true, &["left"]);
        assert_eq!(f.cursor(), len - "👍🏽".len(), "one grapheme");
        press(&mut f, true, &["alt+left"]);
        assert_eq!(f.cursor(), 6, "start of the word é");
        press(&mut f, true, &["alt+left", "alt+left"]);
        assert_eq!(f.cursor(), 0);
        press(&mut f, true, &["alt+right"]);
        assert_eq!(f.cursor(), 2);
        press(&mut f, true, &["cmd+right"]);
        assert_eq!(f.cursor(), len);
        press(&mut f, true, &["cmd+left"]);
        assert_eq!(f.cursor(), 0);
        press(&mut f, true, &["end"]);
        assert_eq!(f.cursor(), len);
        press(&mut f, true, &["ctrl+a"]);
        assert_eq!(f.cursor(), 0, "emacs line start on macOS");
        // Linux: Control moves by words.
        let mut f = TextField::new("ab cd");
        press(&mut f, false, &["ctrl+left"]);
        assert_eq!(f.cursor(), 3);
        press(&mut f, false, &["home"]);
        assert_eq!(f.cursor(), 0);
    }

    #[test]
    fn shift_selects_and_typing_replaces_the_selection() {
        let mut f = TextField::new("hello world");
        press(&mut f, true, &["shift+alt+left"]);
        assert_eq!(f.selection(), Some(6..11));
        press(&mut f, true, &["m", "e"]);
        assert_eq!(f.text(), "hello me");
        assert_eq!(f.selection(), None);
        press(&mut f, true, &["shift+left", "shift+left", "left"]);
        assert_eq!(f.cursor(), 6, "left collapses to the selection's start");
        press(&mut f, false, &["ctrl+a"]);
        assert_eq!(f.selection(), Some(0..8), "select all on Linux");
        press(&mut f, false, &["backspace"]);
        assert_eq!(f.text(), "");
    }

    #[test]
    fn word_and_line_deletion() {
        let mut f = TextField::new("one two three");
        press(&mut f, true, &["alt+backspace"]);
        assert_eq!(f.text(), "one two ");
        press(&mut f, true, &["home", "alt+delete"]);
        assert_eq!(f.text(), " two ");
        press(&mut f, true, &["end", "cmd+backspace"]);
        assert_eq!(f.text(), "");
        let mut f = TextField::new("abc");
        press(&mut f, false, &["home", "delete"]);
        assert_eq!(f.text(), "bc");
        press(&mut f, false, &["ctrl+delete"]);
        assert_eq!(f.text(), "");
    }

    #[test]
    fn shell_deletions_before_the_caret() {
        let mut f = TextField::new("one two three");
        press(&mut f, true, &["alt+left"]);
        f.delete_word_before();
        assert_eq!(f.text(), "one three");
        assert_eq!(f.cursor(), 4);
        f.delete_to_start();
        assert_eq!(f.text(), "three");
        assert_eq!(f.cursor(), 0);
        // A selection goes first, alone.
        let mut f = TextField::new("one two");
        press(&mut f, true, &["shift+left"]);
        f.delete_word_before();
        assert_eq!(f.text(), "one tw");
        f.select_all();
        f.deselect();
        assert_eq!((f.selection(), f.cursor()), (None, 6));
    }

    #[test]
    fn copy_cut_and_paste_use_the_given_clipboard() {
        let mut clipboard = MemoryClipboard::default();
        let mut f = TextField::new("Menlo");
        f.select_all();
        assert_eq!(f.key(&key("cmd+c"), true, &mut clipboard), FieldKey::Moved);
        assert_eq!(clipboard.0.as_deref(), Some("Menlo"));
        assert_eq!(f.key(&key("cmd+x"), true, &mut clipboard), FieldKey::Edited);
        assert_eq!(f.text(), "");
        clipboard.0 = Some("Fira\nCode".into());
        assert_eq!(
            f.key(&key("ctrl+v"), false, &mut clipboard),
            FieldKey::Edited
        );
        assert_eq!(f.text(), "Fira Code", "line breaks become spaces");
        // Nothing selected: copy does nothing.
        clipboard.0 = None;
        f.key(&key("ctrl+c"), false, &mut clipboard);
        assert_eq!(clipboard.0, None);
    }

    #[test]
    fn enter_escape_and_other_keys() {
        let mut f = TextField::new("x");
        assert_eq!(press(&mut f, true, &["enter"]), FieldKey::Submit);
        assert_eq!(press(&mut f, true, &["escape"]), FieldKey::Cancel);
        assert_eq!(press(&mut f, true, &["tab"]), FieldKey::NotMine);
        assert_eq!(press(&mut f, true, &["up"]), FieldKey::NotMine);
        let mut release = key("a");
        release.state = KeyState::Release;
        let mut clipboard = MemoryClipboard::default();
        assert_eq!(f.key(&release, true, &mut clipboard), FieldKey::NotMine);
        assert_eq!(f.text(), "x");
    }

    #[test]
    fn clicks_place_the_caret_and_select_words() {
        let mut f = TextField::new("font family");
        f.click(3, 1, false);
        assert_eq!(f.cursor(), 3);
        f.click(8, 1, true);
        assert_eq!(f.selection(), Some(3..8));
        f.click(7, 2, false);
        assert_eq!(f.selection(), Some(5..11));
        f.click(0, 3, false);
        assert_eq!(f.selection(), Some(0..11));
        f.click(2, 1, false);
        f.drag(99);
        assert_eq!(f.selection(), Some(2..11), "clamped to the text");
        // Inside a character: its start.
        let mut f = TextField::new("é");
        f.click(1, 1, false);
        assert_eq!(f.cursor(), 0);
    }

    #[test]
    fn input_method_text() {
        let mut f = TextField::new("a");
        f.set_preedit(Some("に"));
        assert_eq!(f.preedit(), Some("に"));
        f.insert("日本");
        assert_eq!(f.preedit(), None);
        assert_eq!(f.text(), "a日本");
        f.set_preedit(Some(""));
        assert_eq!(f.preedit(), None);
    }

    #[test]
    fn text_is_capped_and_cleaned() {
        let mut f = TextField::new(&"x".repeat(MAX_FIELD_LEN + 10));
        assert_eq!(f.text().len(), MAX_FIELD_LEN);
        f.insert("more");
        assert_eq!(f.text().len(), MAX_FIELD_LEN);
        let f = TextField::new("a\u{7}b\tc");
        assert_eq!(f.text(), "ab c");
        // A multi-byte character that does not fit is left out whole.
        assert_eq!(clean("aé", 2), "a");
    }
}
