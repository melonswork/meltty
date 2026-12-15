//! The password manager in a window (`password_manager`): the accounts of
//! the password store in a list over the focused pane; `enter` types the
//! chosen password into that pane.
//!
//! The password goes to that one pane only (not to every pane while
//! broadcasting), as typed text in the program's keyboard mode, never
//! into the paste history or the log, from buffers wiped afterwards. While
//! the list is open secure keyboard entry is on (macOS).

use std::time::Instant;

use meltty_config::Action;
use meltty_term::Scroll;
use zeroize::Zeroizing;

use super::TermWindow;
use super::overlays::OverlayKey;
use crate::app::Shared;
use crate::input::keyboard::Keystroke;
use crate::input::typed::Typed;
use crate::paint::overlay::Overlay;
use crate::pane::PaneId;
use crate::passwords::picker::{PasswordPicker, PickerKey};

/// The password manager, on a pane.
#[derive(Debug)]
pub(super) struct Passwords {
    pane: PaneId,
    picker: PasswordPicker,
}

impl TermWindow {
    /// Whether the password manager of the focused pane takes the keys.
    pub(super) fn passwords_has_keyboard(&self) -> bool {
        let focused = self.mux.focused_pane();
        self.overlays
            .passwords
            .as_ref()
            .is_some_and(|p| p.pane == focused)
    }

    /// Whether the password manager is open: secure keyboard entry
    /// should be on.
    pub fn wants_secure_input(&self) -> bool {
        self.overlays.passwords.is_some()
    }

    /// Show the password manager over the focused pane
    /// (`password_manager`), or close it. It replaces the other lists
    /// and the search bar.
    pub fn password_manager(&mut self, shared: &mut Shared) {
        if self.passwords_has_keyboard() {
            self.close_passwords();
            return;
        }
        self.close_passwords();
        self.close_history();
        self.close_find(false);
        let picker = PasswordPicker::open(shared.password_store());
        self.overlays.passwords = Some(Passwords {
            pane: self.mux.focused_pane(),
            picker,
        });
        self.window.request_redraw();
    }

    /// Close the password manager.
    pub(super) fn close_passwords(&mut self) {
        let Some(passwords) = self.overlays.passwords.take() else {
            return;
        };
        if let Some(p) = self.panes.get_mut(&passwords.pane) {
            p.render.overlay = None;
        }
        self.window.request_redraw();
    }

    /// A key while the password manager has the keyboard.
    pub(super) fn passwords_key(&mut self, stroke: &Keystroke, shared: &mut Shared) -> OverlayKey {
        let key = &stroke.key;
        let raw = self.mouse_mods() | key.mods;
        let Some(passwords) = &mut self.overlays.passwords else {
            return OverlayKey::Pass;
        };
        match passwords.picker.key(key, raw, shared.password_store()) {
            PickerKey::Redraw => self.window.request_redraw(),
            PickerKey::Swallowed => {}
            PickerKey::Close => self.close_passwords(),
            PickerKey::Send { password, enter } => {
                let pane = passwords.pane;
                self.close_passwords();
                self.type_password(pane, &password, enter);
            }
            PickerKey::Bindings => {
                // Text sent by a binding would go to the program.
                let binding = shared.settings.config.keybindings.lookup(&stroke.bind);
                if binding.is_some_and(|b| matches!(b.action, Action::SendText(_))) {
                    return OverlayKey::Handled(None);
                }
                return OverlayKey::BindingsOnly;
            }
        }
        OverlayKey::Handled(None)
    }

    /// Text an input method committed, or a paste, for the password
    /// manager.
    pub(super) fn passwords_text(&mut self, text: &str) {
        if let Some(passwords) = &mut self.overlays.passwords {
            passwords.picker.insert(text);
            self.window.request_redraw();
        }
    }

    /// Type `password` (then Enter) into `pane` as typed text, scrolled to
    /// the bottom. Every copy is wiped: the one here when dropped, the one
    /// queued for the program by the PTY's writer once written.
    fn type_password(&mut self, pane: PaneId, password: &str, enter: bool) {
        let Some(p) = self.panes.get(&pane) else {
            return;
        };
        // Room for the longest encoding (kitty's keyboard protocol can
        // report text as keys), so the buffer never grows and leaves an
        // unwiped copy behind.
        let mut input = Zeroizing::new(Vec::with_capacity(password.len() * 16 + 16));
        let scrolled = {
            let mut term = p.term().lock();
            Typed::Text(password).encode(&term, &mut input);
            if enter {
                Typed::Bytes(b"\r").encode(&term, &mut input);
            }
            term.grid().display_offset() != 0 && term.scroll_display(Scroll::Bottom)
        };
        if !input.is_empty() {
            p.write(input.to_vec());
            self.blink.reset(Instant::now());
        }
        if scrolled {
            self.window.request_redraw();
        }
    }

    /// Before a frame: show the password manager on its pane.
    pub(super) fn update_passwords(&mut self) {
        let Some(passwords) = &self.overlays.passwords else {
            return;
        };
        let view = passwords.picker.view();
        match self.panes.get_mut(&passwords.pane) {
            Some(p) => p.render.overlay = Some(Overlay::List(view)),
            None => self.overlays.passwords = None,
        }
    }
}
