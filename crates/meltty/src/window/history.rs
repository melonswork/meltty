//! The paste history picker in a window (`paste_history`): a list in the
//! middle of the focused pane; `enter` pastes the chosen text there.

use meltty_input::KeyEvent;

use super::TermWindow;
use super::overlays::OverlayKey;
use crate::app::Shared;
use crate::paint::overlay::{ListView, Overlay};
use crate::pane::PaneId;
use crate::paste_history::{PickKey, Picker};

/// The picker, on a pane.
#[derive(Debug)]
pub(super) struct History {
    pane: PaneId,
    picker: Picker,
}

impl TermWindow {
    /// Whether the paste history picker of the focused pane takes the
    /// keys.
    pub(super) fn history_has_keyboard(&self) -> bool {
        let focused = self.mux.focused_pane();
        self.overlays
            .history
            .as_ref()
            .is_some_and(|h| h.pane == focused)
    }

    /// Show the paste history over the focused pane (`paste_history`), or
    /// close it. It replaces the search bar.
    pub fn paste_history(&mut self, shared: &Shared) {
        if self.history_has_keyboard() {
            self.close_history();
            return;
        }
        self.close_history();
        self.close_passwords();
        self.close_palette();
        self.close_find_all();
        self.close_find(false);
        self.overlays.history = Some(History {
            pane: self.mux.focused_pane(),
            picker: Picker::new(shared.clipboard.history()),
        });
        self.window.request_redraw();
    }

    /// Close the picker.
    pub(super) fn close_history(&mut self) {
        let Some(history) = self.overlays.history.take() else {
            return;
        };
        if let Some(p) = self.panes.get_mut(&history.pane) {
            p.render.overlay = None;
        }
        self.window.request_redraw();
    }

    /// A key while the picker has the keyboard.
    pub(super) fn history_key(&mut self, key: &KeyEvent, shared: &mut Shared) -> OverlayKey {
        let raw = self.mouse_mods() | key.mods;
        let Some(history) = &mut self.overlays.history else {
            return OverlayKey::Pass;
        };
        match history.picker.key(key, raw) {
            PickKey::Moved => self.window.request_redraw(),
            PickKey::Swallowed => {}
            PickKey::Close => self.close_history(),
            PickKey::Paste(text) => {
                self.close_history();
                shared.clipboard.record_paste(&text);
                self.paste_text(&text, shared);
            }
            PickKey::NotMine => {
                self.close_history();
                return OverlayKey::Pass;
            }
        }
        OverlayKey::Handled(None)
    }

    /// Before a frame: show the picker on its pane.
    pub(super) fn update_history(&mut self) {
        let Some(history) = &self.overlays.history else {
            return;
        };
        let view = ListView {
            title: "Paste history".into(),
            items: history.picker.previews().to_vec(),
            selected: history.picker.selected(),
            empty: "Nothing copied or pasted yet".into(),
            footer: String::new(),
        };
        match self.panes.get_mut(&history.pane) {
            Some(p) => p.render.overlay = Some(Overlay::List(view)),
            None => self.overlays.history = None,
        }
    }
}
