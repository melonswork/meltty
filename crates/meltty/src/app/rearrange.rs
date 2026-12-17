//! Rearranging panes across windows with the session picker: swapping
//! the focused pane with one picked from every window's panes
//! (`swap_pane_with`), or moving it beside one (`move_pane_to`). Within
//! a window the mux does it; between windows each window gives up its
//! pane for the other's, or the picked pane's window makes room for the
//! moved one (see `window/move_pane.rs`; a window left without panes
//! closes), and the window the pane is in comes to the front with it
//! focused.

use winit::event_loop::ActiveEventLoop;
use winit::window::WindowId;

use super::App;
use crate::actions::Request;
use crate::pane::PaneId;
use crate::sessions::PickerMode;

/// The placeholder of the picker for `swap_pane_with`.
pub const SWAP_PROMPT: &str = "Swap with…";

/// The placeholder of the picker for `move_pane_to`.
pub const MOVE_PROMPT: &str = "Move beside…";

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

    /// Open the session picker in `window` for the pane to move its
    /// focused pane beside, or close it there.
    pub(super) fn pick_pane_to_move_to(&mut self, window: WindowId) {
        let mode = PickerMode::Choose {
            prompt: MOVE_PROMPT,
            then: Request::MovePaneBeside,
        };
        self.open_session_picker(window, mode);
    }

    /// The window that has `pane`.
    fn window_with(&self, pane: PaneId) -> Option<WindowId> {
        self.windows
            .iter()
            .find_map(|(id, w)| w.has_pane(pane).then_some(*id))
    }

    /// Move the focused pane of `window` beside `target`, in that window
    /// or another (a window it leaves without panes closes), and go to
    /// it there.
    pub(super) fn move_pane_beside(
        &mut self,
        event_loop: &ActiveEventLoop,
        window: WindowId,
        target: PaneId,
    ) {
        let focused = self.windows.get(&window).and_then(|w| w.focused_pane());
        if let Some(pane) = focused.map(crate::pane::Pane::id) {
            self.move_pane_beside_of(event_loop, window, pane, target);
        }
    }

    /// The pane of another window than `from` under `screen` (a place on
    /// the desktop), where a pane dropped goes beside.
    pub(super) fn pane_at_other_window(
        &self,
        from: WindowId,
        screen: (i32, i32),
    ) -> Option<PaneId> {
        self.windows
            .iter()
            .filter(|(id, _)| **id != from)
            .find_map(|(_, w)| w.pane_at_screen(screen, &self.shared))
    }

    /// Move `pane` of `window` beside `target`, as `move_pane_beside`.
    pub(super) fn move_pane_beside_of(
        &mut self,
        event_loop: &ActiveEventLoop,
        window: WindowId,
        pane: PaneId,
        target: PaneId,
    ) {
        let Some(there) = self.window_with(target).filter(|_| pane != target) else {
            log::debug!("move: {target} is gone");
            return;
        };
        let shared = &self.shared;
        if there == window {
            let moved = self
                .windows
                .get_mut(&window)
                .is_some_and(|w| w.move_pane_beside(pane, target, shared));
            if moved {
                self.focus_pane(pane);
            } else {
                log::info!("move: {pane} cannot go beside {target}");
            }
            return;
        }
        if !self
            .windows
            .get_mut(&there)
            .is_some_and(|w| w.reserve_beside(target, pane, shared))
        {
            log::info!("move: no room beside {target}");
            return;
        }
        let given = self
            .windows
            .get_mut(&window)
            .and_then(|w| w.give_pane(pane));
        let Some(destination) = self.windows.get_mut(&there) else {
            return;
        };
        let Some((moved, emptied)) = given else {
            destination.unreserve(pane);
            return;
        };
        destination.adopt_pane(moved, shared);
        log::info!("{pane} moved beside {target} in another window");
        if emptied {
            self.close_window(event_loop, window);
        }
        self.focus_pane(pane);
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
        let Some(there) = self.window_with(other) else {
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
