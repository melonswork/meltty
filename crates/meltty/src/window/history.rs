//! The paste history picker in a window (`paste_history`): a list in the
//! middle of the focused pane; `enter` or a click pastes the chosen text
//! there, delete keys forget it, and the row under the texts clears them
//! all (as `clear_paste_history` does). Texts forgotten in one window are
//! gone from the pickers of the others too: they are told
//! ([`TermWindow::paste_history_forgotten`]), and one that was not yet
//! shows what is left before it pastes anything.

use meltty_config::Platform;
use meltty_input::KeyEvent;
use meltty_render::Rect;

use super::overlays::OverlayKey;
use super::{Remember, TermWindow};
use crate::app::Shared;
use crate::paint::overlay::{ListView, Overlay, list_box};
use crate::pane::PaneId;
use crate::paste_history::{PickKey, Picker};

/// The picker, on a pane.
#[derive(Debug)]
pub(super) struct History {
    /// The pane it is open on.
    pub(super) pane: PaneId,
    picker: Picker,
    /// The pane's tile in the last frame, where the list is.
    tile: Option<Rect>,
    /// The row a left button went down on.
    pressed: Option<usize>,
}

impl History {
    /// While drawing a frame: `pane` is at `tile`, which the list is in
    /// when the picker shows on it.
    pub(super) fn place(&mut self, pane: PaneId, tile: Rect) {
        if self.pane == pane {
            self.tile = Some(tile);
        }
    }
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
    /// close it. It replaces the search bar and quick select.
    pub fn paste_history(&mut self, shared: &Shared) {
        if self.history_has_keyboard() {
            self.close_history();
            return;
        }
        self.close_history();
        self.close_passwords();
        self.exit_quick_select();
        self.close_palette();
        self.close_sessions();
        self.close_find_all();
        self.close_find(false);
        self.overlays.history = Some(History {
            pane: self.mux.focused_pane(),
            picker: Picker::new(shared.clipboard.history()),
            tile: None,
            pressed: None,
        });
        self.window.request_redraw();
    }

    /// Forget every text of the paste history (`clear_paste_history`),
    /// in the picker too when it shows.
    pub fn clear_paste_history(&mut self, shared: &mut Shared) {
        shared.clear_paste_history();
        if let Some(history) = &mut self.overlays.history {
            history.picker = Picker::new(shared.clipboard.history());
            self.window.request_redraw();
        } else {
            self.show_notice("Paste history cleared".into());
        }
    }

    /// Texts were forgotten in the paste history, maybe in another
    /// window: the picker shows what is left.
    pub fn paste_history_forgotten(&mut self, shared: &Shared) {
        if let Some(history) = &mut self.overlays.history
            && history.picker.is_stale(shared.clipboard.history())
        {
            history.picker.refresh(shared.clipboard.history());
            self.window.request_redraw();
        }
    }

    /// Show what is left of the paste history if texts were forgotten
    /// since the picker copied it. Returns whether they were: the key or
    /// click that found out is for the list as it was, and is dropped.
    fn refresh_stale_history(&mut self, shared: &Shared) -> bool {
        let Some(history) = &mut self.overlays.history else {
            return false;
        };
        if !history.picker.is_stale(shared.clipboard.history()) {
            return false;
        }
        history.picker.refresh(shared.clipboard.history());
        history.pressed = None;
        self.window.request_redraw();
        true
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
        if self.refresh_stale_history(shared) {
            return OverlayKey::Handled(None);
        }
        let Some(history) = &mut self.overlays.history else {
            return OverlayKey::Pass;
        };
        let pick = history.picker.key(key, raw);
        if pick == PickKey::NotMine {
            self.close_history();
            return OverlayKey::Pass;
        }
        self.picked(pick, shared);
        OverlayKey::Handled(None)
    }

    /// Do what a key or a click in the picker asks for.
    fn picked(&mut self, pick: PickKey, shared: &mut Shared) {
        match pick {
            PickKey::Moved => self.window.request_redraw(),
            PickKey::Swallowed | PickKey::NotMine => {}
            PickKey::Close => self.close_history(),
            PickKey::Paste(text) => {
                self.close_history();
                self.paste_text(&text, shared, Remember::Yes);
            }
            PickKey::Delete(text) => {
                shared.forget_paste(&text);
                self.history_forgot(shared);
            }
            // Asked first, with the picker closed: nothing brings the
            // history back.
            PickKey::Clear => {
                self.close_history();
                if !self.ask_before_clearing_history(shared) {
                    self.clear_paste_history(shared);
                }
            }
        }
    }

    /// The picker forgot texts in the paste history: it shows the history
    /// as it is now (no longer stale).
    fn history_forgot(&mut self, shared: &Shared) {
        if let Some(history) = &mut self.overlays.history {
            history.picker.refresh(shared.clipboard.history());
        }
        self.window.request_redraw();
    }

    /// A mouse button over the window at `(x, y)` while the picker shows:
    /// a left click on a text pastes it, one on the row under them clears
    /// the history. Returns whether the picker took the button (it was
    /// over the list).
    pub(super) fn history_button(
        &mut self,
        left: bool,
        pressed: bool,
        (x, y): (f32, f32),
        shared: &mut Shared,
    ) -> bool {
        let m = *self.fonts.metrics();
        if self.refresh_stale_history(shared) {
            return true;
        }
        let Some(history) = &mut self.overlays.history else {
            return false;
        };
        let Some(tile) = history.tile else {
            return false;
        };
        let view = history_view(&history.picker);
        let cell = (m.cell_width as f32, m.cell_height as f32);
        let Some(list) = list_box(&view, tile, cell) else {
            return false;
        };
        if !list.contains(x, y) {
            // A release after a press on the list still belongs to it.
            return !pressed && history.pressed.take().is_some();
        }
        if !left {
            return true;
        }
        let row = list.row_at(x, y, view.items.len());
        if pressed {
            history.pressed = row;
            return true;
        }
        if let Some(row) = row.filter(|&r| history.pressed.take() == Some(r)) {
            let pick = history.picker.click(row);
            self.picked(pick, shared);
        }
        true
    }

    /// Before a frame: show the picker on its pane.
    pub(super) fn update_history(&mut self) {
        let Some(history) = &self.overlays.history else {
            return;
        };
        let view = history_view(&history.picker);
        match self.panes.get_mut(&history.pane) {
            Some(p) => p.render.overlay = Some(Overlay::List(view)),
            None => self.overlays.history = None,
        }
    }
}

/// The list `picker` shows, with the keys that forget a text.
fn history_view(picker: &Picker) -> ListView {
    let forget = match Platform::current() {
        Platform::MacOs => "cmd+backspace",
        _ => "shift+delete",
    };
    let footer = if picker.previews().is_empty() {
        String::new()
    } else {
        format!("enter pastes, {forget} forgets it")
    };
    ListView {
        title: "Paste history".into(),
        items: picker.previews().to_vec(),
        selected: picker.selected(),
        empty: "Nothing in the paste history".into(),
        footer,
        command: picker.command().map(str::to_owned),
    }
}
