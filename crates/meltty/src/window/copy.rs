//! Copy mode in a window: entering and leaving it, its keys, keeping its
//! cursor in view and its selection on the terminal, copying, and
//! searching with the search bar. The mode itself is
//! [`crate::copy_mode::CopyMode`].

use std::sync::Arc;

use meltty_config::Action;
use meltty_term::{Direction, Match, Point, RegexSearch, Scroll, SelectionType, Side, Terminal};

use super::TermWindow;
use super::find::opposite;
use super::overlays::OverlayKey;
use crate::app::Shared;
use crate::clipboard::Selection;
use crate::copy_mode::{CopyKey, CopyMode, Visual};
use crate::input::keyboard::Keystroke;
use crate::paint::overlay::CopyCursor;
use crate::pane::PaneId;

/// Copy mode on a pane.
#[derive(Debug)]
pub(super) struct Copy {
    /// The pane it is open on.
    pub(super) pane: PaneId,
    mode: CopyMode,
    /// The last search (from the search bar): `n` repeats it.
    search: Option<(Arc<RegexSearch>, Direction)>,
}

impl TermWindow {
    /// Whether copy mode on the focused pane takes the keys.
    pub(super) fn copy_has_keyboard(&self) -> bool {
        let focused = self.mux.focused_pane();
        self.overlays
            .copy
            .as_ref()
            .is_some_and(|c| c.pane == focused)
    }

    /// Enter copy mode on the focused pane (`copy_mode`), or leave it.
    /// The cursor starts at the terminal's cursor, or at the bottom of
    /// the view when it is scrolled back. It ends quick select.
    pub fn copy_mode(&mut self) {
        if self.copy_has_keyboard() {
            self.exit_copy_mode(false);
            return;
        }
        self.exit_copy_mode(false);
        self.close_passwords();
        self.exit_quick_select();
        let pane = self.mux.focused_pane();
        let Some(p) = self.panes.get(&pane) else {
            return;
        };
        let mut term = p.term().lock();
        let grid = term.grid();
        let cursor = if grid.display_offset() == 0 {
            let c = term.cursor();
            Point::new(grid.screen_top_line() + c.row as u64, c.col)
        } else {
            Point::new(grid.viewport_top_line() + grid.rows() as u64 - 1, 0)
        };
        term.clear_selection();
        drop(term);
        self.overlays.copy = Some(Copy {
            pane,
            mode: CopyMode::new(cursor),
            search: None,
        });
        self.window.request_redraw();
    }

    /// Leave copy mode; the selection stays only with `keep_selection`.
    pub(super) fn exit_copy_mode(&mut self, keep_selection: bool) {
        let Some(copy) = self.overlays.copy.take() else {
            return;
        };
        if let Some(p) = self.panes.get_mut(&copy.pane) {
            p.render.copy_cursor = None;
            if !keep_selection {
                p.term().lock().clear_selection();
            }
        }
        self.window.request_redraw();
    }

    /// A key in copy mode.
    pub(super) fn copy_key(&mut self, stroke: &Keystroke, shared: &mut Shared) -> OverlayKey {
        let key = &stroke.key;
        let raw = self.mouse_mods() | key.mods;
        let Some(copy) = &mut self.overlays.copy else {
            return OverlayKey::Pass;
        };
        let Some(p) = self.panes.get(&copy.pane) else {
            return OverlayKey::Pass;
        };
        let result = {
            let term = p.term().lock();
            copy.mode.key(key, raw, term.grid())
        };
        let cursor = copy.mode.cursor();
        match result {
            CopyKey::Moved => self.apply_copy_mode(),
            CopyKey::Yank => self.yank(shared),
            CopyKey::Exit => self.exit_copy_mode(false),
            CopyKey::Search(direction) => self.find_from(cursor, direction),
            CopyKey::SearchAgain { reverse } => self.search_again(reverse),
            CopyKey::Swallowed => {}
            CopyKey::NotMine => {
                let binding = shared.settings.config.keybindings.lookup(&stroke.bind);
                if binding.is_some_and(|b| matches!(b.action, Action::SendText(_))) {
                    return OverlayKey::Handled(None);
                }
                return OverlayKey::BindingsOnly;
            }
        }
        OverlayKey::Handled(None)
    }

    /// Show copy mode's selection on the terminal and keep its cursor in
    /// view.
    fn apply_copy_mode(&mut self) {
        let Some(copy) = &self.overlays.copy else {
            return;
        };
        let Some(p) = self.panes.get(&copy.pane) else {
            return;
        };
        let mut term = p.term().lock();
        match copy.mode.selection() {
            Some(s) => {
                term.start_selection(s.ty, s.start, Side::Left);
                term.update_selection(s.end, Side::Right);
            }
            None => term.clear_selection(),
        }
        follow(&mut term, copy.mode.cursor().line);
        drop(term);
        self.window.request_redraw();
    }

    /// Whether copy mode is on in `pane`, and then whether it has a
    /// selection (VISUAL).
    pub(super) fn copy_mode_of(&self, pane: PaneId) -> Option<bool> {
        let copy = self.overlays.copy.as_ref().filter(|c| c.pane == pane)?;
        Some(copy.mode.visual().is_some())
    }

    /// `copy` while copy mode on the focused pane has a selection: copy
    /// it as `y` does, leaving copy mode. Returns whether copy mode took
    /// it.
    pub fn copy_in_copy_mode(&mut self, shared: &mut Shared) -> bool {
        if self.copy_mode_of(self.mux.focused_pane()) != Some(true) {
            return false;
        }
        self.yank(shared);
        true
    }

    /// `y`: copy the selection (the cursor's line without one) and leave
    /// copy mode, keeping the selection.
    pub(super) fn yank(&mut self, shared: &mut Shared) {
        let Some(copy) = &self.overlays.copy else {
            return;
        };
        let Some(p) = self.panes.get(&copy.pane) else {
            return;
        };
        let text = {
            let mut term = p.term().lock();
            if copy.mode.visual().is_none() {
                let line = copy.mode.cursor();
                term.select(SelectionType::Lines, line, line);
            }
            term.selection_text()
        };
        if let Some(text) = text.filter(|t| !t.is_empty()) {
            shared.clipboard.set_text(Selection::Clipboard, &text);
            shared.clipboard.set_text(Selection::Primary, &text);
        }
        self.exit_copy_mode(true);
    }

    /// `n` / `N`: the next match of the last search from the cursor.
    fn search_again(&mut self, reverse: bool) {
        let Some(copy) = &mut self.overlays.copy else {
            return;
        };
        let Some((regex, direction)) = copy.search.clone() else {
            return;
        };
        let direction = if reverse {
            opposite(direction)
        } else {
            direction
        };
        let found = self.panes.get(&copy.pane).and_then(|p| {
            p.term()
                .lock()
                .search(&regex, copy.mode.cursor(), direction)
        });
        if let Some(m) = found {
            copy.mode.set_cursor(m.start);
            self.apply_copy_mode();
        }
    }

    /// The search bar closed on `pane` at match `m`: if copy mode is on
    /// there, move its cursor to the match and remember the search for
    /// `n`. Returns whether copy mode took the match.
    pub(super) fn copy_mode_found(
        &mut self,
        pane: PaneId,
        m: Match,
        search: Option<Arc<RegexSearch>>,
        direction: Direction,
    ) -> bool {
        let Some(copy) = &mut self.overlays.copy else {
            return false;
        };
        if copy.pane != pane {
            return false;
        }
        copy.mode.set_cursor(m.start);
        copy.search = search.map(|regex| (regex, direction));
        self.apply_copy_mode();
        true
    }

    /// Before a frame: tell the pane where copy mode's cursor is.
    pub(super) fn update_copy(&mut self) {
        let Some(copy) = &self.overlays.copy else {
            return;
        };
        let label = match copy.mode.visual() {
            None => "COPY",
            Some(Visual::Char) => "VISUAL",
            Some(Visual::Line) => "V-LINE",
            Some(Visual::Block) => "V-BLOCK",
        };
        let cursor = CopyCursor {
            point: copy.mode.cursor(),
            label,
        };
        match self.panes.get_mut(&copy.pane) {
            Some(p) => p.render.copy_cursor = Some(cursor),
            None => self.overlays.copy = None,
        }
    }
}

/// Scroll the view just enough to show `line`.
fn follow(term: &mut Terminal, line: u64) {
    let grid = term.grid();
    let top = grid.viewport_top_line();
    let bottom = top + grid.rows() as u64 - 1;
    let delta = if line < top {
        (top - line) as isize
    } else if line > bottom {
        -((line - bottom) as isize)
    } else {
        return;
    };
    term.scroll_display(Scroll::Delta(delta));
}
