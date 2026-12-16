//! Moving a pane out of its window into a window of its own
//! (`move_pane_to_new_window`, or dropping a dragged pane outside the
//! window). The pane keeps running: its program, scrollback, title,
//! name and colour go with it.
//!
//! The application opens the new window first, with the pane's id in its
//! layout ([`WindowSetup::for_pane`]), then takes the pane out of the old
//! window ([`TermWindow::take_pane`]) and gives it to the new one
//! ([`TermWindow::adopt_pane`]); a window that fails to open leaves the
//! pane where it was. Events of the pane find their window by asking
//! which one has it, so they follow it.
//!
//! [`WindowSetup::for_pane`]: crate::session::WindowSetup::for_pane

use meltty_mux::PaneClosed;

use super::TermWindow;
use crate::actions::Request;
use crate::app::Shared;
use crate::pane::{Pane, PaneId};

impl TermWindow {
    /// Whether `pane` can leave this window for one of its own: it is
    /// here and is not the window's only pane (that would only move the
    /// window).
    pub fn can_give_pane(&self, pane: PaneId) -> bool {
        self.panes.contains_key(&pane) && self.mux.tabs().iter().map(|t| t.len()).sum::<usize>() > 1
    }

    /// What `move_pane_to_new_window` asks of the application: to move
    /// the focused pane into a new window where new windows go. `None`
    /// when it is the window's only pane.
    pub(crate) fn move_focused_to_new_window(&self) -> Option<Request> {
        let pane = self.mux.focused_pane();
        if !self.can_give_pane(pane) {
            log::info!("{pane} is the window's only pane: it stays");
            return None;
        }
        Some(Request::MovePaneToNewWindow { pane, at: None })
    }

    /// Take `pane` out of this window, for another one: its tab closes
    /// with it if it was the tab's last pane. `None` (changing nothing)
    /// when [`TermWindow::can_give_pane`] says no.
    pub fn take_pane(&mut self, pane: PaneId) -> Option<Pane> {
        if !self.can_give_pane(pane) {
            return None;
        }
        match self.mux.close_pane(pane) {
            Ok(PaneClosed::Pane { .. } | PaneClosed::Tab { .. }) => {}
            Ok(PaneClosed::Window) | Err(_) => return None,
        }
        let taken = self.panes.remove(&pane);
        self.relayout();
        self.update_title();
        taken
    }

    /// Take in `pane`, moved from another window: this window was opened
    /// with its id in the layout. It gets this window's colours and is
    /// sized for it before the next frame.
    pub fn adopt_pane(&mut self, mut pane: Pane, shared: &Shared) {
        let id = pane.id();
        if !self.mux.contains(id) {
            log::warn!("{id}: not in the window it moved to");
            return;
        }
        // Cached glyph instances may come from other fonts.
        pane.render.snapshot.clear_caches();
        let scheme = self.color_scheme(shared);
        pane.update(&mut Vec::new(), |term| term.set_color_scheme(scheme));
        self.panes.insert(id, pane);
        log::info!("{id}: moved into a window of its own");
        self.relayout();
        self.update_title();
    }
}
