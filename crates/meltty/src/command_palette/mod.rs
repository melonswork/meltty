//! The command palette (`command_palette`), like Zed's and VS Code's:
//! the actions and the window's tabs in a list a query filters, run with
//! Enter as if their keys were pressed. This is its state without the
//! window: keys go in, a [`PaletteKey`] comes out, and
//! [`CommandPalette::view`] is what to draw.
//!
//! The window builds the [`Entry`]s when the palette opens: each action's
//! title, the keys bound to it (as chips) and the tabs to go to. The
//! query is matched fuzzily ([`fuzzy`]) against each entry's title, then
//! its search keywords and its config name; the best matches come first,
//! their matched characters marked. With an empty query the recently run
//! commands come first, most recent on top, then the rest alphabetically.
//!
//! The query is a [`TextField`]; the list moves with up and down
//! (`ctrl+p`, `ctrl+n`), page up and down, home and end, and the mouse.
//! Nothing typed here ever reaches a pane.

use std::ops::Range;

use meltty_config::{Action, Keybindings, Platform};
use meltty_input::{Key, KeyCombo, KeyEvent, KeyState, Modifiers, NamedKey};
use meltty_mux::TabId;

use crate::tabs::title::{key_name, modifier_names};
use crate::text_field::{FieldKey, TextField};
use fuzzy::Matcher;

pub mod fuzzy;
pub mod layout;
pub mod recent;

/// Longest query, in bytes.
pub const MAX_QUERY: usize = 256;

/// Longest tab title in a "Go to Tab" entry, in characters.
const MAX_TAB_TITLE: usize = 200;

/// Shown in the empty query field.
pub const PLACEHOLDER: &str = "Run a command…";

/// Shown instead of rows when nothing matches.
pub const NO_MATCHES: &str = "No matching commands";

/// How much less a match in an entry's keywords scores than one in its
/// title, and one in its config name.
const KEYWORD_PENALTY: i32 = 20;
const NAME_PENALTY: i32 = 8;

/// What an entry does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Run a keybinding action, as its keys would.
    Action(Action),
    /// Go to a tab of the window.
    Tab(TabId),
}

/// A command in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// What it does.
    pub command: Command,
    /// Its title.
    pub title: String,
    /// The keys that run it, one chip each (`⇧`, `⌘`, `D`), or none.
    pub keys: Vec<String>,
    /// The title and the search keywords, for matching.
    search: String,
    /// The action's config name, also matched (empty for tabs).
    name: &'static str,
}

impl Entry {
    /// `action` under its title, run by `keys`.
    pub fn action(action: Action, keys: Vec<String>) -> Entry {
        let title = action.title().to_owned();
        let mut search = title.clone();
        for keyword in action.keywords() {
            search.push(' ');
            search.push_str(keyword);
        }
        Entry {
            name: action.name(),
            command: Command::Action(action),
            title,
            keys,
            search,
        }
    }

    /// Going to the tab `tab`, titled `title`, which `keys` go to.
    pub fn tab(tab: TabId, title: &str, keys: Vec<String>) -> Entry {
        let mut full = String::from("Go to Tab: ");
        full.extend(
            title
                .chars()
                .filter(|c| !c.is_control())
                .take(MAX_TAB_TITLE),
        );
        Entry {
            command: Command::Tab(tab),
            search: full.clone(),
            title: full,
            keys,
            name: "",
        }
    }

    /// The config name of the entry's action, if it runs one.
    pub fn name(&self) -> Option<&'static str> {
        (!self.name.is_empty()).then_some(self.name)
    }
}

/// The chips that show `combo` on `platform`: one per modifier, then
/// the key (`⇧` `⌘` `D` on macOS, `Ctrl` `Shift` `E` elsewhere).
pub fn key_chips(combo: &KeyCombo, platform: Platform) -> Vec<String> {
    modifier_names(combo.mods, platform)
        .map(str::to_owned)
        .chain([key_name(combo.key, platform)])
        .collect()
}

/// The combo bound to `action` that the palette shows: on macOS one
/// with Command if there is one (as menus show them), then the one with
/// the fewest modifiers. `None` when nothing is bound to it.
pub fn shown_shortcut(
    keybindings: &Keybindings,
    action: &Action,
    platform: Platform,
) -> Option<KeyCombo> {
    let mac = platform == Platform::MacOs;
    keybindings.combos_for(action).min_by_key(|c| {
        let command = c.mods.contains(Modifiers::SUPER);
        (mac && !command, c.mods.bits().count_ones())
    })
}

/// The chips of [`shown_shortcut`], none when nothing is bound.
pub fn shortcut_chips(
    keybindings: &Keybindings,
    action: &Action,
    platform: Platform,
) -> Vec<String> {
    shown_shortcut(keybindings, action, platform)
        .map(|combo| key_chips(&combo, platform))
        .unwrap_or_default()
}

/// What the window is like when the palette opens: enough to leave out
/// the commands that could do nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Situation {
    /// Panes in the active tab.
    pub panes: usize,
    /// Tabs in the window.
    pub tabs: usize,
    /// The active tab, counting from 0.
    pub active_tab: usize,
    /// A pane or tab closed recently can come back (`undo_close`).
    pub can_undo_close: bool,
    /// The focused pane has a selection to copy.
    pub has_selection: bool,
    /// The window's font size, points.
    pub font_size: f32,
    /// The configured font size, points.
    pub configured_font_size: f32,
    /// The smallest and largest font sizes there are, points.
    pub font_sizes: (f32, f32),
    /// macOS (Hide, Hide Others and secure keyboard entry exist there;
    /// the primary selection is the clipboard).
    pub mac: bool,
}

/// Whether `action` could do anything in `s`: false for moving between
/// panes or tabs when there is one, undo close with nothing closed, copy
/// with nothing selected, font sizes already reached, the palette itself
/// and what the platform does not have.
pub fn is_useful(action: &Action, s: &Situation) -> bool {
    use Action as A;
    let panes = s.panes > 1;
    let tabs = s.tabs > 1;
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    match action {
        A::FocusPaneLeft
        | A::FocusPaneRight
        | A::FocusPaneUp
        | A::FocusPaneDown
        | A::NextPane
        | A::PreviousPane
        | A::ResizePaneLeft
        | A::ResizePaneRight
        | A::ResizePaneUp
        | A::ResizePaneDown
        | A::ToggleZoom
        | A::EqualizePanes
        | A::ToggleBroadcastInput => panes,
        A::NextTab | A::PreviousTab => tabs,
        A::MoveTabLeft => tabs && s.active_tab > 0,
        A::MoveTabRight => tabs && s.active_tab + 1 < s.tabs,
        A::GotoTab(n) => tabs && usize::from(*n) != s.active_tab + 1,
        A::UndoClose => s.can_undo_close,
        A::Copy => s.has_selection,
        A::IncreaseFontSize => s.font_size < s.font_sizes.1 - 0.01,
        A::DecreaseFontSize => s.font_size > s.font_sizes.0 + 0.01,
        A::ResetFontSize => !near(s.font_size, s.configured_font_size),
        A::Hide | A::HideOthers | A::ToggleSecureInput => s.mac,
        A::PasteSelection => !s.mac,
        A::CommandPalette => false,
        _ => true,
    }
}

/// What the palette made of a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteKey {
    /// Something changed: draw again.
    Redraw,
    /// Nothing to do, but the key belongs to the palette.
    Swallowed,
    /// Close the palette.
    Close,
    /// Close the palette and run this.
    Run(Command),
    /// Not a palette key: a keybinding may use it, the pane must not get
    /// it.
    Bindings,
}

/// An entry the query matches.
#[derive(Debug, Clone)]
struct Match {
    entry: usize,
    score: i32,
    /// Its marked title characters, in [`CommandPalette::marks`].
    marks: Range<usize>,
}

/// A row as drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowView<'a> {
    /// The title.
    pub title: &'a str,
    /// The indexes of the title's characters the query matched.
    pub marks: &'a [usize],
    /// Key chips, at the right.
    pub keys: &'a [String],
}

/// The palette as drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteView<'a> {
    /// The query.
    pub query: &'a str,
    /// The caret, a byte offset into the query.
    pub cursor: usize,
    /// The selected part of the query.
    pub selection: Option<Range<usize>>,
    /// Text an input method is composing at the caret.
    pub preedit: Option<&'a str>,
    /// The rows shown.
    pub rows: Vec<RowView<'a>>,
    /// The chosen row, among those shown.
    pub selected: Option<usize>,
    /// The row under the pointer, among those shown.
    pub hovered: Option<usize>,
    /// Matches above the rows shown, and in all.
    pub first: usize,
    /// How many entries match.
    pub total: usize,
}

/// The palette's state.
#[derive(Debug, Clone)]
pub struct CommandPalette {
    entries: Vec<Entry>,
    /// Characters in each entry's title.
    title_chars: Vec<usize>,
    /// Each entry's title in lower case, for sorting.
    sort_keys: Vec<String>,
    /// How recently each entry ran: 0 most recently, `usize::MAX` not
    /// recently.
    recency: Vec<usize>,
    query: TextField,
    matcher: Matcher,
    /// The entries the query matches, best first.
    matches: Vec<Match>,
    /// The marked characters of all matches.
    marks: Vec<usize>,
    scratch: Vec<usize>,
    /// The chosen match.
    selected: usize,
    /// The first match shown.
    first: usize,
    /// How many rows are shown.
    shown: usize,
    /// The match under the pointer.
    hovered: Option<usize>,
    /// macOS key conventions in the query.
    mac: bool,
}

impl CommandPalette {
    /// A palette over `entries`, with the config names of the actions run
    /// recently in `recent` (most recent first). `mac` picks the macOS key
    /// conventions for the query.
    pub fn new(entries: Vec<Entry>, recent: &[String], mac: bool) -> CommandPalette {
        let title_chars = entries.iter().map(|e| e.title.chars().count()).collect();
        let sort_keys = entries.iter().map(|e| e.title.to_lowercase()).collect();
        let recency = entries
            .iter()
            .map(|e| {
                e.name()
                    .and_then(|name| recent.iter().position(|r| r == name))
                    .unwrap_or(usize::MAX)
            })
            .collect();
        let mut palette = CommandPalette {
            entries,
            title_chars,
            sort_keys,
            recency,
            query: TextField::new(MAX_QUERY),
            matcher: Matcher::new(),
            matches: Vec::new(),
            marks: Vec::new(),
            scratch: Vec::new(),
            selected: 0,
            first: 0,
            shown: layout::MAX_ROWS,
            hovered: None,
            mac,
        };
        palette.refilter();
        palette
    }

    /// The query.
    pub fn query(&self) -> &str {
        self.query.text()
    }

    /// How many entries match the query.
    pub fn len(&self) -> usize {
        self.matches.len()
    }

    /// Whether nothing matches.
    pub fn is_empty(&self) -> bool {
        self.matches.is_empty()
    }

    /// The matching entries, best first.
    pub fn matches(&self) -> impl Iterator<Item = &Entry> {
        self.matches.iter().map(|m| &self.entries[m.entry])
    }

    /// The chosen entry, if any matches.
    pub fn selected(&self) -> Option<&Entry> {
        let m = self.matches.get(self.selected)?;
        Some(&self.entries[m.entry])
    }

    /// Match the entries against the query again and choose the best.
    fn refilter(&mut self) {
        self.matcher.set_query(self.query.text());
        self.matches.clear();
        self.marks.clear();
        for i in 0..self.entries.len() {
            let start = self.marks.len();
            if let Some(score) = self.score(i) {
                self.matches.push(Match {
                    entry: i,
                    score,
                    marks: start..self.marks.len(),
                });
            }
        }
        let (keys, recency) = (&self.sort_keys, &self.recency);
        let alphabetical = |a: &Match, b: &Match| keys[a.entry].cmp(&keys[b.entry]);
        if self.matcher.is_empty() {
            self.matches.sort_by(|a, b| {
                recency[a.entry]
                    .cmp(&recency[b.entry])
                    .then_with(|| alphabetical(a, b))
            });
        } else {
            self.matches.sort_by(|a, b| {
                b.score
                    .cmp(&a.score)
                    .then_with(|| recency[a.entry].cmp(&recency[b.entry]))
                    .then_with(|| keys[a.entry].len().cmp(&keys[b.entry].len()))
                    .then_with(|| alphabetical(a, b))
            });
        }
        self.selected = 0;
        self.first = 0;
        self.hovered = None;
    }

    /// The best score of entry `i` (its title, its keywords, its name),
    /// with the title characters matched appended to `marks`: those of
    /// the title's own match if it has one, else those a match in the
    /// keywords has in the title.
    fn score(&mut self, i: usize) -> Option<i32> {
        let entry = &self.entries[i];
        let title_chars = self.title_chars[i];
        let mut best = self.matcher.score(&entry.title, &mut self.scratch);
        let title_matched = best.is_some();
        if title_matched {
            self.marks.extend_from_slice(&self.scratch);
        }
        if entry.search.len() > entry.title.len()
            && let Some(s) = self.matcher.score(&entry.search, &mut self.scratch)
            && best.is_none_or(|b| s - KEYWORD_PENALTY > b)
        {
            best = Some(s - KEYWORD_PENALTY);
            if !title_matched {
                // Words of the query found in the title, not single
                // letters that happen to be there.
                let positions = &self.scratch;
                let in_run = |i: usize| {
                    let p = positions[i];
                    let next = positions.get(i + 1) == Some(&(p + 1));
                    let prev = i > 0 && positions[i - 1] + 1 == p;
                    p < title_chars && (next || prev)
                };
                let marks = (0..positions.len())
                    .filter(|&i| in_run(i))
                    .map(|i| positions[i]);
                self.marks.extend(marks);
            }
        }
        if !entry.name.is_empty()
            && let Some(s) = self.matcher.score(entry.name, &mut self.scratch)
        {
            best = Some(best.map_or(s - NAME_PENALTY, |b| b.max(s - NAME_PENALTY)));
        }
        best
    }

    /// Handle a key; `raw` are the modifiers held.
    pub fn key(&mut self, key: &KeyEvent, raw: Modifiers) -> PaletteKey {
        if key.state == KeyState::Release {
            return PaletteKey::Swallowed;
        }
        let raw = raw.bindable();
        let plain = raw - Modifiers::SHIFT;
        let ctrl = raw == Modifiers::CTRL;
        let command = raw.intersects(Modifiers::CTRL | Modifiers::SUPER);
        let last = self.matches.len().saturating_sub(1);
        let page = self.shown.max(1);
        let to_top = (self.mac && raw == Modifiers::SUPER) || ctrl;
        let to = match key.key {
            Key::Named(NamedKey::Escape) => return PaletteKey::Close,
            Key::Char('c' | 'g') if ctrl => return PaletteKey::Close,
            Key::Named(NamedKey::Enter) if plain.is_empty() => {
                return match self.selected() {
                    Some(entry) => PaletteKey::Run(entry.command.clone()),
                    None => PaletteKey::Swallowed,
                };
            }
            Key::Named(NamedKey::ArrowUp) if plain.is_empty() => self.selected.saturating_sub(1),
            Key::Named(NamedKey::ArrowDown) if plain.is_empty() => (self.selected + 1).min(last),
            Key::Char('p') if ctrl => self.selected.saturating_sub(1),
            Key::Char('n') if ctrl => (self.selected + 1).min(last),
            Key::Named(NamedKey::PageUp) if plain.is_empty() => self.selected.saturating_sub(page),
            Key::Named(NamedKey::PageDown) if plain.is_empty() => (self.selected + page).min(last),
            Key::Named(NamedKey::Home) if raw.is_empty() => 0,
            Key::Named(NamedKey::End) if raw.is_empty() => last,
            Key::Named(NamedKey::ArrowUp | NamedKey::Home) if to_top => 0,
            Key::Named(NamedKey::ArrowDown | NamedKey::End) if to_top => last,
            _ => {
                return match self.query.key(key, raw, self.mac) {
                    FieldKey::Edited => {
                        self.refilter();
                        PaletteKey::Redraw
                    }
                    FieldKey::Moved => PaletteKey::Redraw,
                    FieldKey::NotMine if command => PaletteKey::Bindings,
                    FieldKey::NotMine => PaletteKey::Swallowed,
                };
            }
        };
        self.select(to);
        PaletteKey::Redraw
    }

    /// Text an input method committed, or a paste: into the query.
    /// Returns whether it changed.
    pub fn insert(&mut self, text: &str) -> bool {
        let changed = self.query.insert(text);
        if changed {
            self.refilter();
        }
        changed
    }

    /// Text an input method is composing (`None` when it stops).
    pub fn set_preedit(&mut self, preedit: Option<&str>) {
        self.query.set_preedit(preedit);
    }

    /// Choose match `i`, scrolling it into view.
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

    /// A click on shown row `row`: what it runs.
    pub fn click(&mut self, row: usize) -> Option<Command> {
        if row >= self.shown {
            return None;
        }
        let i = self.first + row;
        let m = self.matches.get(i)?;
        let command = self.entries[m.entry].command.clone();
        self.selected = i;
        Some(command)
    }

    /// What to draw.
    pub fn view(&self) -> PaletteView<'_> {
        let shown = self
            .shown
            .min(self.matches.len().saturating_sub(self.first));
        let rows = self.matches[self.first..self.first + shown]
            .iter()
            .map(|m| {
                let entry = &self.entries[m.entry];
                RowView {
                    title: &entry.title,
                    marks: &self.marks[m.marks.clone()],
                    keys: &entry.keys,
                }
            })
            .collect();
        let row_of = |i: usize| {
            (self.first..self.first + shown)
                .contains(&i)
                .then(|| i - self.first)
        };
        PaletteView {
            query: self.query.text(),
            cursor: self.query.cursor(),
            selection: self.query.selection(),
            preedit: self.query.preedit(),
            rows,
            selected: (!self.matches.is_empty())
                .then_some(self.selected)
                .and_then(row_of),
            hovered: self.hovered.and_then(row_of),
            first: self.first,
            total: self.matches.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Modifiers = Modifiers::empty();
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

    fn every_action() -> Vec<Entry> {
        Action::simple()
            .map(|a| Entry::action(a.clone(), Vec::new()))
            .collect()
    }

    fn titles(p: &CommandPalette) -> Vec<&str> {
        p.matches().map(|e| e.title.as_str()).collect()
    }

    fn typed(query: &str) -> CommandPalette {
        let mut p = CommandPalette::new(every_action(), &[], true);
        p.insert(query);
        p
    }

    #[test]
    fn queries_find_the_best_match_first() {
        assert_eq!(typed("spr").selected().unwrap().title, "Split Pane Right");
        assert_eq!(typed("nt").selected().unwrap().title, "New Tab");
        assert_eq!(
            typed("copy mode").selected().unwrap().title,
            "Toggle Copy Mode"
        );
        assert_eq!(typed("zoom").selected().unwrap().title, "Toggle Pane Zoom");
        assert_eq!(
            typed("pwd").selected().unwrap().title,
            "Open Password Manager"
        );
        assert!(typed("xyzzy").is_empty());
    }

    #[test]
    fn keywords_and_names_match_too() {
        let p = typed("vertical");
        assert_eq!(p.selected().unwrap().title, "Split Pane Right");
        assert_eq!(
            p.view().rows[0].marks,
            &[] as &[usize],
            "nothing in the title"
        );
        let p = typed("split_right");
        assert_eq!(p.selected().unwrap().title, "Split Pane Right");
        let p = typed("keychain");
        assert_eq!(titles(&p), ["Open Password Manager"]);
    }

    #[test]
    fn matched_title_characters_are_marked() {
        let p = typed("spr");
        let row = p.view().rows[0];
        assert_eq!(row.title, "Split Pane Right");
        assert_eq!(row.marks, [0, 1, 11]);
        // A keyword match marks only what it matched in the title.
        let p = typed("split vertical");
        let row = p.view().rows[0];
        assert_eq!(row.title, "Split Pane Right");
        assert_eq!(row.marks, [0, 1, 2, 3, 4, 5]);
        // Single letters a keyword match found in the title are not.
        let p = typed("tab");
        let row = p
            .view()
            .rows
            .iter()
            .find(|r| r.title == "Scroll to Top")
            .copied();
        assert_eq!(row.map(|r| r.marks), Some(&[] as &[usize]));
    }

    #[test]
    fn recent_commands_come_first_then_the_rest_alphabetically() {
        let recent = [
            "new_tab".to_owned(),
            "copy_mode".to_owned(),
            "gone".to_owned(),
        ];
        let p = CommandPalette::new(every_action(), &recent, true);
        let all = titles(&p);
        assert_eq!(
            all[..3],
            ["New Tab", "Toggle Copy Mode", "Clear Scrollback"]
        );
        let rest = &all[2..];
        let mut sorted = rest.to_vec();
        sorted.sort_by_key(|t| t.to_lowercase());
        assert_eq!(rest, sorted);
        assert_eq!(all.len(), Action::simple().count());
        // Among equal matches, the recent one first.
        let next = vec![
            Entry::action(Action::NextTab, vec![]),
            Entry::action(Action::NextPane, vec![]),
        ];
        let mut p = CommandPalette::new(next.clone(), &[], true);
        p.insert("next");
        assert_eq!(titles(&p), ["Next Tab", "Next Pane"], "shorter first");
        let mut p = CommandPalette::new(next, &["next_pane".to_owned()], true);
        p.insert("next");
        assert_eq!(titles(&p), ["Next Pane", "Next Tab"]);
    }

    #[test]
    fn keys_choose_and_enter_runs() {
        let mut p = CommandPalette::new(every_action(), &[], true);
        p.set_shown(5);
        assert_eq!(p.key(&named(NamedKey::ArrowUp), NONE), PaletteKey::Redraw);
        assert_eq!(p.view().selected, Some(0), "stops at the top");
        p.key(&named(NamedKey::ArrowDown), NONE);
        p.key(&char_key('n'), CTRL);
        assert_eq!(p.view().selected, Some(2));
        p.key(&char_key('p'), CTRL);
        assert_eq!(p.view().selected, Some(1));
        p.key(&named(NamedKey::PageDown), NONE);
        let view = p.view();
        assert_eq!((view.first, view.selected), (2, Some(4)), "scrolled");
        p.key(&named(NamedKey::End), NONE);
        let view = p.view();
        assert_eq!(view.first + view.selected.unwrap(), view.total - 1);
        assert_eq!(view.rows.len(), 5);
        p.key(&named(NamedKey::Home), NONE);
        assert_eq!((p.view().first, p.view().selected), (0, Some(0)));
        p.key(&named(NamedKey::ArrowDown), CMD);
        assert_eq!(p.view().first + p.view().selected.unwrap(), p.len() - 1);
        p.key(&named(NamedKey::ArrowUp), CMD);
        assert_eq!(p.view().selected, Some(0));
        let first = p.selected().unwrap().command.clone();
        assert_eq!(p.key(&named(NamedKey::Enter), NONE), PaletteKey::Run(first));
    }

    #[test]
    fn typing_filters_and_other_keys() {
        let mut p = CommandPalette::new(every_action(), &[], true);
        for c in "nt".chars() {
            assert_eq!(p.key(&char_key(c), NONE), PaletteKey::Redraw);
        }
        assert_eq!(p.query(), "nt");
        assert_eq!(p.selected().unwrap().title, "New Tab");
        assert_eq!(p.key(&named(NamedKey::Backspace), NONE), PaletteKey::Redraw);
        assert_eq!(p.query(), "n");
        assert_eq!(p.key(&named(NamedKey::Escape), NONE), PaletteKey::Close);
        assert_eq!(p.key(&char_key('g'), CTRL), PaletteKey::Close);
        assert_eq!(p.key(&char_key('t'), CMD), PaletteKey::Bindings);
        assert_eq!(p.key(&named(NamedKey::F(5)), NONE), PaletteKey::Swallowed);
        let mut release = char_key('x');
        release.state = KeyState::Release;
        assert_eq!(p.key(&release, NONE), PaletteKey::Swallowed);
        assert_eq!(p.query(), "n");
        p.insert("othing matches this");
        assert!(p.is_empty());
        assert_eq!(p.key(&named(NamedKey::Enter), NONE), PaletteKey::Swallowed);
        assert_eq!(p.key(&named(NamedKey::ArrowDown), NONE), PaletteKey::Redraw);
        assert_eq!(p.view().selected, None);
        assert_eq!(p.key(&named(NamedKey::Enter), CMD), PaletteKey::Bindings);
    }

    #[test]
    fn the_mouse_hovers_clicks_and_scrolls() {
        let mut p = CommandPalette::new(every_action(), &[], true);
        p.set_shown(4);
        assert!(p.hover(Some(2)));
        assert!(!p.hover(Some(2)));
        assert_eq!(p.view().hovered, Some(2));
        assert!(p.scroll(-3));
        assert_eq!(p.view().first, 3);
        assert_eq!(p.view().selected, None, "scrolled out of view");
        assert_eq!(p.view().hovered, None);
        assert!(p.scroll(10));
        assert_eq!(p.view().first, 0);
        assert!(!p.scroll(1));
        assert!(p.scroll(-1000));
        assert_eq!(p.view().first, p.len() - 4);
        let third = p.matches().nth(p.len() - 2).unwrap().command.clone();
        assert_eq!(p.click(2), Some(third));
        assert_eq!(p.click(4), None, "not shown");
        assert!(p.hover(None));
    }

    #[test]
    fn key_chips_per_platform() {
        let chips = |s: &str, platform| key_chips(&s.parse().unwrap(), platform);
        assert_eq!(chips("cmd+shift+d", Platform::MacOs), ["⇧", "⌘", "D"]);
        assert_eq!(
            chips("ctrl+alt+shift+z", Platform::MacOs),
            ["⌃", "⌥", "⇧", "Z"]
        );
        assert_eq!(chips("cmd+shift+enter", Platform::MacOs), ["⇧", "⌘", "↩"]);
        assert_eq!(
            chips("ctrl+shift+e", Platform::Linux),
            ["Ctrl", "Shift", "E"]
        );
        assert_eq!(chips("super+p", Platform::Linux), ["Super", "P"]);
        assert_eq!(chips("alt+left", Platform::Linux), ["Alt", "←"]);
        assert_eq!(chips("shift+pageup", Platform::Linux), ["Shift", "PgUp"]);
        assert_eq!(chips("f11", Platform::Linux), ["F11"]);
    }

    #[test]
    fn the_chips_show_the_key_the_platform_would() {
        let mac = Keybindings::defaults(Platform::MacOs);
        let linux = Keybindings::defaults(Platform::Linux);
        let chips = |k: &Keybindings, a: Action, p| shortcut_chips(k, &a, p);
        let mac_chips = |a| chips(&mac, a, Platform::MacOs);
        let linux_chips = |a| chips(&linux, a, Platform::Linux);
        // Command first on macOS (ctrl+minus is bound there too).
        assert_eq!(mac_chips(Action::DecreaseFontSize), ["⌘", "-"]);
        assert_eq!(mac_chips(Action::ToggleFullscreen), ["⌃", "⌘", "F"]);
        assert_eq!(mac_chips(Action::SplitRight), ["⌘", "D"]);
        assert_eq!(mac_chips(Action::CloseWindow), ["⌃", "⇧", "Q"]);
        assert_eq!(mac_chips(Action::CommandPalette), ["⌘", "P"]);
        // The fewest modifiers on Linux.
        assert_eq!(linux_chips(Action::NextPane), ["Ctrl", "Tab"]);
        assert_eq!(linux_chips(Action::SplitRight), ["Ctrl", "Shift", "E"]);
        assert_eq!(linux_chips(Action::CommandPalette), ["Super", "P"]);
        assert!(linux_chips(Action::Quit).is_empty(), "unbound");
        // The user's [keybindings] count.
        let mut custom = Keybindings::defaults(Platform::Linux);
        custom.unbind("super+p".parse().unwrap());
        custom.bind("ctrl+alt+shift+p".parse().unwrap(), Action::CommandPalette);
        assert_eq!(
            chips(&custom, Action::CommandPalette, Platform::Linux),
            ["Ctrl", "Alt", "Shift", "P"]
        );
        custom.unbind("ctrl+alt+shift+p".parse().unwrap());
        assert!(chips(&custom, Action::CommandPalette, Platform::Linux).is_empty());
    }

    #[test]
    fn running_an_entry_does_what_its_keys_do() {
        for platform in Platform::ALL {
            let keys = Keybindings::defaults(platform);
            for action in Action::simple() {
                let chips = shortcut_chips(&keys, action, platform);
                let entry = Entry::action(action.clone(), chips);
                let mut p = CommandPalette::new(vec![entry], &[], true);
                let run = p.key(&named(NamedKey::Enter), NONE);
                assert_eq!(run, PaletteKey::Run(Command::Action(action.clone())));
                // The keys it shows run the same action.
                if let Some(combo) = shown_shortcut(&keys, action, platform) {
                    let event = crate::script::key_event(combo);
                    let bound = keys.lookup(&event).map(|b| &b.action);
                    assert_eq!(bound, Some(action), "{platform}: {combo}");
                }
            }
        }
    }

    #[test]
    fn the_palettes_own_key_and_escape_close_it() {
        let mut p = CommandPalette::new(every_action(), &[], true);
        let mut cmd_p = char_key('p');
        cmd_p.text = None;
        // The window looks the key up: `command_palette` closes it.
        assert_eq!(p.key(&cmd_p, CMD), PaletteKey::Bindings);
        let keys = Keybindings::defaults(Platform::MacOs);
        let mut bound = cmd_p.clone();
        bound.mods = CMD;
        let action = keys.lookup(&bound).map(|b| &b.action);
        assert_eq!(action, Some(&Action::CommandPalette));
        assert_eq!(p.key(&named(NamedKey::Escape), NONE), PaletteKey::Close);
    }

    #[test]
    fn commands_that_could_do_nothing_are_left_out() {
        let alone = Situation {
            panes: 1,
            tabs: 1,
            active_tab: 0,
            can_undo_close: false,
            has_selection: false,
            font_size: 13.0,
            configured_font_size: 13.0,
            font_sizes: (4.0, 200.0),
            mac: true,
        };
        let useful = |a: Action, s: &Situation| is_useful(&a, s);
        for action in [
            Action::FocusPaneLeft,
            Action::NextPane,
            Action::ResizePaneDown,
            Action::ToggleZoom,
            Action::EqualizePanes,
            Action::ToggleBroadcastInput,
            Action::NextTab,
            Action::MoveTabLeft,
            Action::GotoTab(1),
            Action::UndoClose,
            Action::Copy,
            Action::ResetFontSize,
            Action::PasteSelection,
            Action::CommandPalette,
        ] {
            assert!(!useful(action.clone(), &alone), "{action}");
        }
        for action in [
            Action::SplitRight,
            Action::NewTab,
            Action::ClosePane,
            Action::IncreaseFontSize,
            Action::Hide,
            Action::ToggleSecureInput,
            Action::Find,
        ] {
            assert!(useful(action.clone(), &alone), "{action}");
        }
        // Two panes in the second of three tabs, zoomed in, a pane closed,
        // text selected.
        let busy = Situation {
            panes: 2,
            tabs: 3,
            active_tab: 1,
            can_undo_close: true,
            has_selection: true,
            font_size: 15.0,
            ..alone
        };
        for action in [
            Action::FocusPaneLeft,
            Action::ToggleZoom,
            Action::NextTab,
            Action::MoveTabLeft,
            Action::MoveTabRight,
            Action::GotoTab(3),
            Action::UndoClose,
            Action::Copy,
            Action::ResetFontSize,
        ] {
            assert!(useful(action.clone(), &busy), "{action}");
        }
        assert!(!useful(Action::GotoTab(2), &busy), "the active tab");
        let last = Situation {
            active_tab: 2,
            ..busy
        };
        assert!(!useful(Action::MoveTabRight, &last));
        let biggest = Situation {
            font_size: 200.0,
            ..busy
        };
        assert!(!useful(Action::IncreaseFontSize, &biggest));
        assert!(useful(Action::DecreaseFontSize, &biggest));
        let linux = Situation {
            mac: false,
            ..alone
        };
        assert!(!useful(Action::Hide, &linux));
        assert!(!useful(Action::ToggleSecureInput, &linux));
        assert!(useful(Action::PasteSelection, &linux));
    }

    #[test]
    fn tab_entries() {
        let tab = meltty_mux::Tab::new(1_u64).id();
        let mut entries = every_action();
        entries.push(Entry::tab(
            tab,
            "vim\x1b[31m main.rs",
            vec!["⌘".into(), "2".into()],
        ));
        let mut p = CommandPalette::new(entries, &[], true);
        p.insert("main");
        let entry = p.selected().unwrap();
        assert_eq!(entry.title, "Go to Tab: vim[31m main.rs");
        assert_eq!(entry.command, Command::Tab(tab));
        assert_eq!(entry.name(), None);
        assert_eq!(p.view().rows[0].keys, ["⌘", "2"]);
    }
}
