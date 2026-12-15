//! Modes that take the keyboard from a pane's program: the search bar
//! and copy mode (the search bar first: copy mode searches with it).
//!
//! [`Overlays`] holds their state; keys, input method text and pastes
//! reach them before the keybindings and the program, and every frame
//! brings what they show up to date.

use meltty_input::KeyEvent;

use super::TermWindow;
use super::copy::Copy;
use super::find::Find;
use crate::app::Shared;

/// The overlay state of a window.
#[derive(Debug, Default)]
pub(super) struct Overlays {
    /// The search bar, on one pane.
    pub find: Option<Find>,
    /// The query of the last search bar, offered when one opens again.
    pub last_query: String,
    /// Copy mode, on one pane.
    pub copy: Option<Copy>,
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
    /// Offer `key` to the overlay of the focused pane.
    pub(super) fn overlay_key(&mut self, key: &KeyEvent, shared: &mut Shared) -> OverlayKey {
        if self.find_has_keyboard() {
            return self.find_key(key, shared);
        }
        if self.copy_has_keyboard() {
            return self.copy_key(key, shared);
        }
        OverlayKey::Pass
    }

    /// Offer text an input method committed (`Some`) or is composing to
    /// the overlay of the focused pane. Returns whether it took it.
    pub(super) fn overlay_ime(&mut self, commit: Option<&str>, preedit: Option<&str>) -> bool {
        if self.find_has_keyboard() {
            self.find_ime(commit, preedit);
            return true;
        }
        // Copy mode has no text to type into.
        self.copy_has_keyboard()
    }

    /// Offer pasted text to the overlay of the focused pane. Returns
    /// whether it took it. A paste leaves copy mode and goes to the
    /// program.
    pub(super) fn overlay_paste(&mut self, text: &str) -> bool {
        if self.find_has_keyboard() {
            self.find_paste(text);
            return true;
        }
        if self.copy_has_keyboard() {
            self.exit_copy_mode(false);
        }
        false
    }

    /// Bring the overlays up to date before a frame: run searches and
    /// tell the panes what to draw.
    pub(super) fn update_overlays(&mut self) {
        self.update_find();
        self.update_copy();
    }
}
