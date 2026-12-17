//! Modes that take the keyboard from a pane's program: find in all panes,
//! the command palette and the jump-to-session picker (over the whole
//! window, one at a time), quick select, the password manager, the paste
//! history picker, the search bar and copy mode, in that order (copy mode
//! searches with the search bar).
//!
//! [`Overlays`] holds their state; keys, input method text and pastes
//! reach them before the keybindings and the program, and every frame
//! brings what they show up to date.

use super::TermWindow;
use super::command_palette::Palette;
use super::copy::Copy;
use super::find::Find;
use super::find_all::FindAllOverlay;
use super::history::History;
use super::passwords::Passwords;
use super::quick_select::QuickSelectMode;
use super::sessions::Sessions;
use crate::app::Shared;
use crate::input::keyboard::Keystroke;
use crate::pane::PaneId;

/// The overlay state of a window.
#[derive(Debug, Default)]
pub(super) struct Overlays {
    /// The search bar, on one pane.
    pub find: Option<Find>,
    /// The query of the last search bar, offered when one opens again.
    pub last_query: String,
    /// Copy mode, on one pane.
    pub copy: Option<Copy>,
    /// Quick select, on one pane.
    pub quick_select: Option<QuickSelectMode>,
    /// The paste history picker, on one pane.
    pub history: Option<History>,
    /// The password manager, on one pane.
    pub passwords: Option<Passwords>,
    /// The command palette, over the window.
    pub palette: Option<Palette>,
    /// The jump-to-session picker, over the window.
    pub sessions: Option<Sessions>,
    /// Find in all panes, over the window.
    pub find_all: Option<FindAllOverlay>,
    /// A menu meltty draws (the context menu), over everything.
    pub menu: Option<super::context_menu::OpenMenu>,
}

/// What an overlay made of a key.
#[derive(Debug)]
pub(super) enum OverlayKey {
    /// No overlay has the keyboard: as usual.
    Pass,
    /// An overlay used the key.
    Handled(Option<crate::actions::Request>),
    /// An overlay has the keyboard but not this key: keybindings only,
    /// nothing reaches the program.
    BindingsOnly,
}

impl TermWindow {
    /// Offer a key to the overlay of the focused pane.
    pub(super) fn overlay_key(&mut self, stroke: &Keystroke, shared: &mut Shared) -> OverlayKey {
        if self.menu_has_keyboard() {
            return self.menu_key(stroke, shared);
        }
        if self.find_all_has_keyboard() {
            return self.find_all_key(stroke, shared);
        }
        if self.palette_has_keyboard() {
            return self.palette_key(stroke, shared);
        }
        if self.sessions_has_keyboard() {
            return self.sessions_key(stroke, shared);
        }
        if self.quick_select_has_keyboard() {
            return self.quick_select_key(stroke, shared);
        }
        if self.passwords_has_keyboard() {
            return self.passwords_key(stroke, shared);
        }
        if self.history_has_keyboard() {
            return self.history_key(&stroke.key, shared);
        }
        if self.find_has_keyboard() {
            return self.find_key(stroke, shared);
        }
        if self.copy_has_keyboard() {
            return self.copy_key(stroke, shared);
        }
        OverlayKey::Pass
    }

    /// Offer text an input method committed (`Some`) or is composing to
    /// the overlay of the focused pane. Returns whether it took it.
    pub(super) fn overlay_ime(
        &mut self,
        commit: Option<&str>,
        preedit: Option<&str>,
        shared: &mut Shared,
    ) -> bool {
        if self.menu_has_keyboard() {
            // A menu takes no text.
            return true;
        }
        if self.find_all_has_keyboard() {
            self.find_all_ime(commit, preedit);
            return true;
        }
        if self.palette_has_keyboard() {
            self.palette_ime(commit, preedit);
            return true;
        }
        if self.sessions_has_keyboard() {
            self.sessions_ime(commit, preedit);
            return true;
        }
        if self.quick_select_has_keyboard() {
            if let Some(text) = commit {
                self.quick_select_text(text, shared);
            }
            return true;
        }
        if self.passwords_has_keyboard() {
            if let Some(text) = commit {
                self.passwords_text(text);
            }
            return true;
        }
        if self.history_has_keyboard() {
            return true;
        }
        if self.find_has_keyboard() {
            self.find_ime(commit, preedit);
            return true;
        }
        // Copy mode has no text to type into.
        self.copy_has_keyboard()
    }

    /// Offer pasted text to the overlay of the focused pane. Returns
    /// whether it took it. A paste closes the paste history and leaves
    /// quick select and copy mode, and goes to the program.
    pub(super) fn overlay_paste(&mut self, text: &str) -> bool {
        self.close_menu();
        if self.quick_select_has_keyboard() {
            self.exit_quick_select();
        }
        if self.find_all_has_keyboard() {
            self.find_all_paste(text);
            return true;
        }
        if self.palette_has_keyboard() {
            self.palette_paste(text);
            return true;
        }
        if self.sessions_has_keyboard() {
            self.sessions_paste(text);
            return true;
        }
        if self.passwords_has_keyboard() {
            self.passwords_text(text);
            return true;
        }
        if self.history_has_keyboard() {
            self.close_history();
        }
        if self.find_has_keyboard() {
            self.find_paste(text);
            return true;
        }
        if self.copy_has_keyboard() {
            self.exit_copy_mode(false);
        }
        false
    }

    /// Close what is open on `pane` (the search bar, copy mode, quick
    /// select, the paste history, the password manager) and take down
    /// what overlays drew on it (find in all panes' matches too), before
    /// it leaves this window: they stay here, and what they drew would
    /// go along over it, frozen, keys going past it to the program.
    pub(super) fn close_overlays_on(&mut self, pane: PaneId) {
        let o = &self.overlays;
        let find = o.find.as_ref().is_some_and(|f| f.pane == pane);
        let copy = o.copy.as_ref().is_some_and(|c| c.pane == pane);
        let quick_select = o.quick_select.as_ref().is_some_and(|q| q.pane == pane);
        let history = o.history.as_ref().is_some_and(|h| h.pane == pane);
        let passwords = o.passwords.as_ref().is_some_and(|p| p.pane == pane);
        if find {
            self.close_find(false);
        }
        if copy {
            self.exit_copy_mode(true);
        }
        if quick_select {
            self.exit_quick_select();
        }
        if history {
            self.close_history();
        }
        if passwords {
            self.close_passwords();
        }
        if let Some(p) = self.panes.get_mut(&pane) {
            let render = &mut p.render;
            render.highlights.search = None;
            render.overlay = None;
            render.copy_cursor = None;
            render.quick_select = None;
        }
    }

    /// Bring the overlays up to date before a frame: run searches (and
    /// copy the search bar's match chosen) and tell the panes what to
    /// draw.
    pub(super) fn update_overlays(&mut self, shared: &mut Shared) {
        self.update_find_all();
        self.update_find(shared);
        self.update_copy();
        self.update_quick_select();
        self.update_history();
        self.update_passwords();
    }
}
