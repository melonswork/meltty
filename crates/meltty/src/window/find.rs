//! The search bar in a window: opening it on the focused pane (with the
//! selected text or the last query), keys, typing and pastes, growing
//! the match by words, running the search a little every frame, and
//! closing it with the current match selected and copied
//! (`find.copy_on_find`). The bar itself is [`crate::find::FindBar`].

use std::time::Duration;

use meltty_config::Action;
use meltty_term::{Direction, Point, SelectionType};

use super::TermWindow;
use super::overlays::OverlayKey;
use crate::app::Shared;
use crate::clipboard::Selection;
use crate::find::{FindBar, FindKey};
use crate::input::keyboard::Keystroke;
use crate::paint::highlight::SearchMarks;
use crate::paint::overlay::{FindView, Overlay};
use crate::pane::PaneId;

/// Time spent searching per frame.
const SEARCH_BUDGET: Duration = Duration::from_millis(4);

/// Longest selection that becomes the query, in bytes.
const MAX_SELECTION_QUERY: usize = 256;

/// A search bar open on a pane.
#[derive(Debug)]
pub(super) struct Find {
    pane: PaneId,
    bar: FindBar,
}

impl TermWindow {
    /// Whether the focused pane's search bar takes the keys.
    pub(super) fn find_has_keyboard(&self) -> bool {
        let focused = self.mux.focused_pane();
        self.overlays
            .find
            .as_ref()
            .is_some_and(|f| f.pane == focused)
    }

    /// Open the search bar on the focused pane (`find`), or select its
    /// query if it is open. It starts with the selected text if that is
    /// one short line, else the last query.
    pub fn find(&mut self) {
        let pane = self.mux.focused_pane();
        if let Some(find) = &mut self.overlays.find
            && find.pane == pane
        {
            find.bar.select_query();
            self.window.request_redraw();
            return;
        }
        self.close_find(false);
        self.close_passwords();
        self.close_find_all();
        let Some(p) = self.panes.get(&pane) else {
            return;
        };
        let mut term = p.term().lock();
        let selected = term
            .selection_text()
            .filter(|t| !t.is_empty() && t.len() <= MAX_SELECTION_QUERY && !t.contains('\n'));
        let query = selected.unwrap_or_else(|| self.overlays.last_query.clone());
        // Searches go up from the bottom of the view.
        let grid = term.grid();
        let origin = Point::new(grid.viewport_top_line() + grid.rows() as u64, 0);
        term.clear_selection();
        drop(term);
        self.overlays.find = Some(Find {
            pane,
            bar: FindBar::new(&query, origin),
        });
        self.window.request_redraw();
    }

    /// Open the search bar on the focused pane with the last query,
    /// searching `direction` from `origin` first (copy mode's `/`, `?`).
    pub(super) fn find_from(&mut self, origin: Point, direction: Direction) {
        self.close_find(false);
        let pane = self.mux.focused_pane();
        let bar = FindBar::with_direction(&self.overlays.last_query, origin, direction);
        self.overlays.find = Some(Find { pane, bar });
        self.window.request_redraw();
    }

    /// Go to the next match up (`Backward`, `find_next`) or down
    /// (`Forward`, `find_previous`), opening the search bar if the
    /// focused pane has none.
    pub fn find_next(&mut self, direction: Direction) {
        if !self.find_has_keyboard() {
            self.find();
            return;
        }
        if let Some(find) = &mut self.overlays.find {
            find.bar.go(direction);
        }
        self.window.request_redraw();
    }

    /// Close the search bar; with `select`, select its current match (as
    /// grown). Returns the text selected (none when copy mode took the
    /// match, or without one).
    pub(super) fn close_find(&mut self, select: bool) -> Option<String> {
        let find = self.overlays.find.take()?;
        self.overlays.last_query = find.bar.query().to_owned();
        if let Some(p) = self.panes.get_mut(&find.pane) {
            p.render.highlights.search = None;
            p.render.overlay = None;
        }
        let mut selected = None;
        if select && let Some(m) = find.bar.shown_match() {
            let search = find.bar.search().map(|(regex, _)| regex);
            // Copy mode moves its cursor to the match instead.
            if !self.copy_mode_found(find.pane, m, search, find.bar.direction())
                && let Some(p) = self.panes.get(&find.pane)
            {
                let mut term = p.term().lock();
                term.select(SelectionType::Simple, m.start, m.end);
                selected = term.selection_text();
            }
        }
        self.window.request_redraw();
        selected
    }

    /// A key while the search bar has the keyboard.
    pub(super) fn find_key(&mut self, stroke: &Keystroke, shared: &mut Shared) -> OverlayKey {
        let key = &stroke.key;
        // With Option held even when it types characters on macOS (the
        // bar tells the two apart for its toggles).
        let raw = self.mouse_mods() | key.mods;
        let Some(find) = &mut self.overlays.find else {
            return OverlayKey::Pass;
        };
        let result = find.bar.key(key, raw);
        match result {
            FindKey::Edited | FindKey::Swallowed => {}
            FindKey::Next => find.bar.go(find.bar.direction()),
            FindKey::Previous => find.bar.go(opposite(find.bar.direction())),
            FindKey::Grow(side) => {
                let Some(p) = self.panes.get(&find.pane) else {
                    return OverlayKey::Handled(None);
                };
                if !find.bar.grow(&mut p.term().lock(), side) {
                    return OverlayKey::Handled(None);
                }
            }
            FindKey::Close => {
                // Copied once, as the search ends.
                if let Some(text) = self.close_find(true) {
                    copy_found(shared, &text);
                }
            }
            FindKey::NotMine => {
                // Text sent by a binding would go to the program.
                let binding = shared.settings.config.keybindings.lookup(&stroke.bind);
                if binding.is_some_and(|b| matches!(b.action, Action::SendText(_))) {
                    return OverlayKey::Handled(None);
                }
                return OverlayKey::BindingsOnly;
            }
        }
        if result != FindKey::Swallowed {
            self.window.request_redraw();
        }
        OverlayKey::Handled(None)
    }

    /// Input method text for the search bar.
    pub(super) fn find_ime(&mut self, commit: Option<&str>, preedit: Option<&str>) {
        let Some(find) = &mut self.overlays.find else {
            return;
        };
        match commit {
            Some(text) => {
                find.bar.set_preedit(None);
                find.bar.insert(text);
            }
            None => find.bar.set_preedit(preedit.map(str::to_owned)),
        }
        self.window.request_redraw();
    }

    /// A paste into the search bar.
    pub(super) fn find_paste(&mut self, text: &str) {
        if let Some(find) = &mut self.overlays.find {
            find.bar.paste(text);
            self.window.request_redraw();
        }
    }

    /// Before a frame: search on for a while and show the bar and its
    /// matches.
    pub(super) fn update_find(&mut self) {
        let keyboard = self.find_has_keyboard();
        let Some(find) = &mut self.overlays.find else {
            return;
        };
        let Some(p) = self.panes.get_mut(&find.pane) else {
            self.overlays.find = None;
            return;
        };
        let busy = {
            let mut term = p.term().lock();
            find.bar.step(&mut term, SEARCH_BUDGET);
            find.bar.is_busy()
        };
        p.render.highlights.search = find.bar.search().map(|(regex, serial)| SearchMarks {
            regex,
            serial,
            current: find.bar.shown_match(),
        });
        p.render.overlay = Some(Overlay::Find(FindView {
            query: find.bar.query().to_owned(),
            preedit: find.bar.preedit().map(str::to_owned),
            selected: find.bar.is_selected(),
            invalid: find.bar.is_invalid(),
            regex: find.bar.is_regex(),
            case: find.bar.case(),
            counter: find.bar.counter(),
            focused: keyboard,
        }));
        if busy {
            self.window.request_redraw();
        }
    }
}

/// The other way.
pub(super) fn opposite(direction: Direction) -> Direction {
    match direction {
        Direction::Forward => Direction::Backward,
        Direction::Backward => Direction::Forward,
    }
}

/// Copy `text`, the match a search ended on, to the clipboard (and the
/// paste history) and the primary selection, if `find.copy_on_find`.
pub(super) fn copy_found(shared: &mut Shared, text: &str) {
    if shared.settings.config.find.copy_on_find && !text.is_empty() {
        shared.clipboard.set_text(Selection::Clipboard, text);
        shared.clipboard.set_text(Selection::Primary, text);
    }
}
