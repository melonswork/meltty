//! Paste history: the texts copied and pasted most recently, and the
//! picker (`paste_history`) that pastes one of them again, forgets one
//! or clears them all.
//!
//! The history lives in memory only, shared by all windows, and holds at
//! most [`MAX_ENTRIES`] texts of at most [`MAX_ENTRY_BYTES`] each. A
//! picker is a copy of it: one open while texts are forgotten elsewhere
//! (in another window) knows it ([`Picker::is_stale`]) and shows what is
//! left ([`Picker::refresh`]) before it pastes anything.

use std::collections::VecDeque;
use std::sync::Arc;

use meltty_input::{Key, KeyEvent, KeyState, Modifiers, NamedKey};

/// Most texts kept.
pub const MAX_ENTRIES: usize = 20;

/// Longest text kept, in bytes; longer ones are not recorded.
pub const MAX_ENTRY_BYTES: usize = 1 << 20;

/// Most characters of a text looked at for its preview.
const PREVIEW_CHARS: usize = 200;

/// Rows a page key moves.
const PAGE: usize = 5;

/// The picker's row under the entries that clears the history.
pub const CLEAR_HISTORY: &str = "Clear History";

/// Recently copied and pasted texts, newest first.
#[derive(Debug, Default, Clone)]
pub struct PasteHistory {
    entries: VecDeque<Arc<str>>,
    /// How many times texts were forgotten.
    forgotten: u64,
}

impl PasteHistory {
    /// Remember `text` as the newest entry (moving it there if it is
    /// already in). Blank and very long texts are not kept.
    pub fn record(&mut self, text: &str) {
        if text.len() > MAX_ENTRY_BYTES || text.trim().is_empty() {
            return;
        }
        if let Some(i) = self.entries.iter().position(|e| **e == *text) {
            if let Some(entry) = self.entries.remove(i) {
                self.entries.push_front(entry);
            }
            return;
        }
        self.entries.push_front(Arc::from(text));
        self.entries.truncate(MAX_ENTRIES);
    }

    /// The entries, newest first.
    pub fn entries(&self) -> impl Iterator<Item = &Arc<str>> {
        self.entries.iter()
    }

    /// How many entries there are.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Forget `text`. Returns whether it was there.
    pub fn remove(&mut self, text: &str) -> bool {
        let Some(i) = self.entries.iter().position(|e| **e == *text) else {
            return false;
        };
        self.entries.remove(i);
        self.forgotten = self.forgotten.wrapping_add(1);
        true
    }

    /// Forget every text.
    pub fn clear(&mut self) {
        if !self.entries.is_empty() {
            self.entries.clear();
            self.forgotten = self.forgotten.wrapping_add(1);
        }
    }

    /// How many times texts were forgotten ([`PasteHistory::remove`],
    /// [`PasteHistory::clear`]): a picker made at another count may show
    /// some of them.
    pub fn forgotten(&self) -> u64 {
        self.forgotten
    }
}

/// A text on one line, for a list: surrounding blanks trimmed, line
/// breaks shown as `↵`, tabs as spaces, other control characters
/// dropped, and only its start for long texts.
pub fn preview(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().chars().take(PREVIEW_CHARS) {
        match c {
            '\n' => out.push('↵'),
            '\r' => {}
            '\t' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// What a key (or a click) did in the picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickKey {
    /// The selection moved.
    Moved,
    /// Paste this text (and close).
    Paste(Arc<str>),
    /// This text is gone from the picker: forget it in the history too.
    Delete(Arc<str>),
    /// The picker is empty now: clear the history too.
    Clear,
    /// Close without pasting.
    Close,
    /// Nothing to do, but the key belongs to the picker.
    Swallowed,
    /// Not a picker key: close and try the keybindings.
    NotMine,
}

/// The paste history picker: a copy of the history when it opened and
/// the row chosen, an entry or, under them, [`CLEAR_HISTORY`].
///
/// Delete, shift+Delete, ctrl+Delete, cmd+Backspace and ctrl+d forget
/// the chosen entry; Enter on [`CLEAR_HISTORY`] forgets them all.
#[derive(Debug, Clone)]
pub struct Picker {
    entries: Vec<Arc<str>>,
    previews: Vec<String>,
    /// An entry, or `entries.len()` for [`CLEAR_HISTORY`].
    selected: usize,
    /// The history's [`PasteHistory::forgotten`] when it was copied.
    forgotten: u64,
}

impl Picker {
    /// A picker over `history`, at its newest entry.
    pub fn new(history: &PasteHistory) -> Picker {
        let entries: Vec<_> = history.entries().cloned().collect();
        let previews = entries.iter().map(|e| preview(e)).collect();
        Picker {
            entries,
            previews,
            selected: 0,
            forgotten: history.forgotten(),
        }
    }

    /// Whether texts were forgotten in `history` since the picker copied
    /// it (in another window): it may show some of them.
    pub fn is_stale(&self, history: &PasteHistory) -> bool {
        self.forgotten != history.forgotten()
    }

    /// Copy `history` again, the chosen entry still chosen when it is
    /// there, else the row it was on (or the last).
    pub fn refresh(&mut self, history: &PasteHistory) {
        let chosen = self.entries.get(self.selected).cloned();
        let row = self.selected;
        *self = Picker::new(history);
        let found = chosen.and_then(|c| self.entries.iter().position(|e| *e == c));
        self.selected = match found {
            Some(i) => i,
            None if self.entries.is_empty() => 0,
            // An entry, or the row that clears them.
            None => row.min(self.entries.len()),
        };
    }

    /// One line per entry, newest first.
    pub fn previews(&self) -> &[String] {
        &self.previews
    }

    /// The row under the entries ([`CLEAR_HISTORY`]), when there are
    /// entries.
    pub fn command(&self) -> Option<&'static str> {
        (!self.entries.is_empty()).then_some(CLEAR_HISTORY)
    }

    /// The chosen row: an entry, or `previews().len()` for
    /// [`Picker::command`].
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// The row clicked: `row` is an entry, or `previews().len()` for
    /// [`Picker::command`]. Pastes the entry or clears the history.
    pub fn click(&mut self, row: usize) -> PickKey {
        if row > self.entries.len() {
            return PickKey::Swallowed;
        }
        self.selected = row;
        self.choose()
    }

    /// Enter: paste the chosen entry, or clear the history.
    fn choose(&mut self) -> PickKey {
        if self.entries.is_empty() {
            return PickKey::Close;
        }
        match self.entries.get(self.selected) {
            Some(text) => PickKey::Paste(text.clone()),
            None => {
                self.entries.clear();
                self.previews.clear();
                self.selected = 0;
                PickKey::Clear
            }
        }
    }

    /// Forget the chosen entry (not [`CLEAR_HISTORY`]); the row below
    /// it is chosen then.
    fn delete(&mut self) -> PickKey {
        if self.selected >= self.entries.len() {
            return PickKey::Swallowed;
        }
        let text = self.entries.remove(self.selected);
        self.previews.remove(self.selected);
        if self.entries.is_empty() {
            self.selected = 0;
        }
        PickKey::Delete(text)
    }

    /// Handle a key; `raw` are the modifiers held.
    pub fn key(&mut self, key: &KeyEvent, raw: Modifiers) -> PickKey {
        if key.state == KeyState::Release {
            return PickKey::Swallowed;
        }
        // The entries and the row that clears them.
        let last = self.entries.len();
        let ctrl = raw.contains(Modifiers::CTRL);
        let selected = match key.key {
            Key::Named(NamedKey::Escape) => return PickKey::Close,
            Key::Char('c' | 'g') if ctrl => return PickKey::Close,
            Key::Named(NamedKey::Enter) => return self.choose(),
            Key::Named(NamedKey::Delete) if !raw.intersects(Modifiers::ALT | Modifiers::SUPER) => {
                return self.delete();
            }
            Key::Named(NamedKey::Backspace) if raw == Modifiers::SUPER => return self.delete(),
            Key::Char('d') if raw == Modifiers::CTRL => return self.delete(),
            Key::Named(NamedKey::ArrowUp) => self.selected.saturating_sub(1),
            Key::Char('p') if ctrl => self.selected.saturating_sub(1),
            Key::Named(NamedKey::ArrowDown) => (self.selected + 1).min(last),
            Key::Char('n') if ctrl => (self.selected + 1).min(last),
            Key::Named(NamedKey::PageUp) => self.selected.saturating_sub(PAGE),
            Key::Named(NamedKey::PageDown) => (self.selected + PAGE).min(last),
            Key::Named(NamedKey::Home) => 0,
            Key::Named(NamedKey::End) => last,
            _ if raw.intersects(Modifiers::SUPER | Modifiers::CTRL) => return PickKey::NotMine,
            _ => return PickKey::Swallowed,
        };
        self.selected = selected;
        PickKey::Moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn texts(history: &PasteHistory) -> Vec<&str> {
        history.entries().map(|e| &**e).collect()
    }

    #[test]
    fn newest_first_without_duplicates() {
        let mut h = PasteHistory::default();
        h.record("one");
        h.record("two");
        h.record("three");
        h.record("one");
        assert_eq!(texts(&h), ["one", "three", "two"]);
    }

    #[test]
    fn blank_and_huge_texts_are_not_kept() {
        let mut h = PasteHistory::default();
        h.record("");
        h.record(" \n\t");
        h.record(&"x".repeat(MAX_ENTRY_BYTES + 1));
        assert!(h.is_empty());
        h.record(&"x".repeat(MAX_ENTRY_BYTES));
        assert_eq!(h.len(), 1);
    }

    #[test]
    fn only_the_last_twenty_are_kept() {
        let mut h = PasteHistory::default();
        for i in 0..30 {
            h.record(&format!("text {i}"));
        }
        assert_eq!(h.len(), MAX_ENTRIES);
        assert_eq!(h.entries().next().map(|e| &**e), Some("text 29"));
        assert_eq!(h.entries().last().map(|e| &**e), Some("text 10"));
    }

    #[test]
    fn previews_are_one_short_line() {
        assert_eq!(preview("  ls -la\r\ncd /tmp\n"), "ls -la↵cd /tmp");
        assert_eq!(preview("a\tb\x1b[31mc\x07"), "a b[31mc");
        assert_eq!(preview(&"y".repeat(5000)).len(), PREVIEW_CHARS);
    }

    #[test]
    fn arrows_choose_and_enter_pastes() {
        let mut h = PasteHistory::default();
        for t in ["old", "middle", "new"] {
            h.record(t);
        }
        let mut p = Picker::new(&h);
        assert_eq!(p.previews(), ["new", "middle", "old"]);
        let none = Modifiers::empty();
        assert_eq!(p.key(&named(NamedKey::ArrowUp), none), PickKey::Moved);
        assert_eq!(p.selected(), 0, "stops at the top");
        for _ in 0..4 {
            p.key(&named(NamedKey::ArrowDown), none);
        }
        assert_eq!(p.selected(), 3, "and at Clear History, under them");
        p.key(&char_key('p'), Modifiers::CTRL);
        p.key(&char_key('p'), Modifiers::CTRL);
        assert_eq!(p.selected(), 1);
        assert_eq!(
            p.key(&named(NamedKey::Enter), none),
            PickKey::Paste(Arc::from("middle"))
        );
        p.key(&named(NamedKey::Home), none);
        assert_eq!(p.selected(), 0);
        p.key(&named(NamedKey::End), none);
        assert_eq!(p.selected(), 3);
    }

    #[test]
    fn entries_can_be_forgotten_one_by_one_or_all() {
        let mut h = PasteHistory::default();
        for t in ["a", "b", "c"] {
            h.record(t);
        }
        assert!(h.remove("b"));
        assert!(!h.remove("b"), "gone");
        assert_eq!(texts(&h), ["c", "a"]);
        h.clear();
        assert!(h.is_empty());
    }

    #[test]
    fn delete_keys_forget_the_chosen_entry() {
        let mut h = PasteHistory::default();
        for t in ["e", "d", "c", "b", "a"] {
            h.record(t);
        }
        let mut p = Picker::new(&h);
        let none = Modifiers::empty();
        p.key(&named(NamedKey::ArrowDown), none);
        let delete = named(NamedKey::Delete);
        let backspace = named(NamedKey::Backspace);
        assert_eq!(p.key(&delete, none), PickKey::Delete(Arc::from("b")));
        assert_eq!(p.previews(), ["a", "c", "d", "e"]);
        assert_eq!(p.selected(), 1, "the next one is chosen");
        // shift+Delete and ctrl+Delete (Linux), cmd+Backspace (macOS),
        // ctrl+d (as in the password manager).
        assert_eq!(
            p.key(&delete, Modifiers::SHIFT),
            PickKey::Delete(Arc::from("c"))
        );
        assert_eq!(
            p.key(&delete, Modifiers::CTRL),
            PickKey::Delete(Arc::from("d"))
        );
        assert_eq!(
            p.key(&backspace, Modifiers::SUPER),
            PickKey::Delete(Arc::from("e"))
        );
        assert_eq!(p.previews(), ["a"]);
        assert_eq!(p.selected(), 1, "on Clear History");
        assert_eq!(p.key(&delete, none), PickKey::Swallowed, "not the command");
        p.key(&named(NamedKey::Home), none);
        assert_eq!(
            p.key(&char_key('d'), Modifiers::CTRL),
            PickKey::Delete(Arc::from("a"))
        );
        assert!(p.previews().is_empty());
        assert_eq!((p.selected(), p.command()), (0, None));
        // Plain Backspace does nothing: no undo.
        let mut p = Picker::new(&h);
        assert_eq!(p.key(&backspace, none), PickKey::Swallowed);
        assert_eq!(p.previews().len(), 5);
    }

    #[test]
    fn clear_history_is_the_row_under_the_entries() {
        let mut h = PasteHistory::default();
        h.record("one");
        h.record("two");
        let mut p = Picker::new(&h);
        let none = Modifiers::empty();
        assert_eq!(p.command(), Some(CLEAR_HISTORY));
        p.key(&named(NamedKey::End), none);
        assert_eq!(p.selected(), 2, "the row after the entries");
        p.key(&named(NamedKey::ArrowDown), none);
        assert_eq!(p.selected(), 2, "the last row");
        assert_eq!(p.key(&named(NamedKey::Enter), none), PickKey::Clear);
        assert!(p.previews().is_empty());
        assert_eq!(p.command(), None, "nothing to clear");
        assert_eq!(p.key(&named(NamedKey::Enter), none), PickKey::Close);
        // Clicks.
        let mut p = Picker::new(&h);
        assert_eq!(p.click(1), PickKey::Paste(Arc::from("one")));
        assert_eq!(p.click(3), PickKey::Swallowed, "past the end");
        assert_eq!(p.click(2), PickKey::Clear);
        assert_eq!(p.click(0), PickKey::Close, "empty");
    }

    #[test]
    fn a_picker_knows_when_texts_were_forgotten_elsewhere() {
        let mut h = PasteHistory::default();
        for t in ["d", "c", "secret", "a"] {
            h.record(t);
        }
        let mut p = Picker::new(&h);
        let none = Modifiers::empty();
        p.key(&named(NamedKey::ArrowDown), none);
        p.key(&named(NamedKey::ArrowDown), none);
        assert_eq!(p.previews(), ["a", "secret", "c", "d"]);
        // New texts are no reason to copy it again.
        h.record("e");
        assert!(!p.is_stale(&h));
        // Forgetting is.
        assert!(h.remove("secret"));
        assert!(p.is_stale(&h));
        p.refresh(&h);
        assert!(!p.is_stale(&h));
        assert_eq!(p.previews(), ["e", "a", "c", "d"]);
        assert_eq!(p.selected(), 2, "c, still chosen");
        // The chosen one gone: the row it was on.
        h.remove("c");
        p.refresh(&h);
        assert_eq!((p.previews().len(), p.selected()), (3, 2));
        // Clear History stays chosen; all gone, nothing is.
        p.key(&named(NamedKey::End), none);
        h.remove("e");
        p.refresh(&h);
        assert_eq!(p.selected(), 2, "Clear History");
        h.clear();
        assert!(p.is_stale(&h));
        p.refresh(&h);
        assert_eq!(
            (p.previews().len(), p.selected(), p.command()),
            (0, 0, None)
        );
        // Nothing to forget, nothing forgotten.
        h.clear();
        assert!(!h.remove("x"));
        assert!(!p.is_stale(&h));
    }

    #[test]
    fn other_keys() {
        let mut p = Picker::new(&PasteHistory::default());
        let none = Modifiers::empty();
        assert_eq!(
            p.key(&named(NamedKey::Enter), none),
            PickKey::Close,
            "empty"
        );
        assert_eq!(p.key(&named(NamedKey::ArrowDown), none), PickKey::Moved);
        assert_eq!(p.selected(), 0);
        assert_eq!(p.key(&named(NamedKey::Escape), none), PickKey::Close);
        assert_eq!(p.key(&char_key('c'), Modifiers::CTRL), PickKey::Close);
        assert_eq!(p.key(&char_key('x'), none), PickKey::Swallowed);
        assert_eq!(p.key(&char_key('t'), Modifiers::SUPER), PickKey::NotMine);
    }
}
