//! Rearranging panes across windows with the session picker: swapping
//! the focused pane with one picked from every window's panes
//! (`swap_pane_with`). Within a window the mux does it; between windows
//! each window gives up its pane for the other's (see
//! `window/move_pane.rs`), and the picked pane's window comes to the
//! front with the moved pane focused.

use winit::window::WindowId;

use super::App;
use crate::actions::Request;
use crate::pane::PaneId;
use crate::sessions::PickerMode;

/// The placeholder of the picker for `swap_pane_with`.
pub const SWAP_PROMPT: &str = "Swap with…";

impl App {
    /// Open the session picker in `window` for the pane to swap its
    /// focused pane with, or close it there.
    pub(super) fn pick_pane_to_swap(&mut self, window: WindowId) {
        let mode = PickerMode::Choose {
            prompt: SWAP_PROMPT,
            then: Request::SwapPanes,
        };
        self.open_session_picker(window, mode);
    }

    /// Swap the focused pane of `window` with `other`, in that window or
    /// another, and go to it where it is now.
    pub(super) fn swap_panes(&mut self, window: WindowId, other: PaneId) {
        let focused = self.windows.get(&window).and_then(|w| w.focused_pane());
        let Some(pane) = focused.map(crate::pane::Pane::id) else {
            return;
        };
        if pane == other {
            return;
        }
        let Some(there) = self
            .windows
            .iter()
            .find_map(|(id, w)| w.has_pane(other).then_some(*id))
        else {
            log::debug!("swap: {other} is gone");
            return;
        };
        if there == window {
            if let Some(w) = self.windows.get_mut(&window) {
                w.swap_panes(pane, other);
            }
            self.focus_pane(pane);
            return;
        }
        let Some(lent) = self
            .windows
            .get_mut(&window)
            .and_then(|w| w.lend_pane(pane, other))
        else {
            return;
        };
        let shared = &self.shared;
        let given = match self.windows.get_mut(&there) {
            Some(target) => target.put_pane(other, lent, shared),
            None => Err(Box::new(lent)),
        };
        let Some(home) = self.windows.get_mut(&window) else {
            return;
        };
        match given {
            Ok(Some(given)) => {
                // Its id holds the place `pane` left.
                home.adopt_pane(given, shared);
                log::info!("{pane} and {other} swapped between windows");
                self.focus_pane(pane);
            }
            // Invariant: `there` has `other`. Put the pane back.
            Ok(None) | Err(_) => {
                log::warn!("swap: {other} is not where it was");
                if let Err(lent) = given
                    && home.put_pane(other, *lent, shared).is_err()
                {
                    log::warn!("swap: {pane} could not go back");
                }
            }
        }
    }
}
