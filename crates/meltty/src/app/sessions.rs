//! The application's side of the jump-to-session picker
//! (`jump_to_session`): it lists the panes of every window, in the order
//! the windows opened, in the window the key was pressed in, and looks up
//! the programs' arguments, the directories and the git branches on a
//! thread so that the picker opens at once, getting them as they are
//! found; going to the chosen pane brings its window to the front.

use std::sync::atomic::{AtomicU64, Ordering};

use winit::window::WindowId;

use super::{App, UserEvent};
use crate::pane::PaneId;
use crate::sessions::probe::probe;
use crate::sessions::{Details, PickerMode};

/// Tells lookups apart: a picker only takes the details of its own.
static NEXT_TICKET: AtomicU64 = AtomicU64::new(1);

impl App {
    /// Open the jump-to-session picker in `window` on the panes of every
    /// window, or close it there.
    pub(super) fn jump_to_session(&mut self, window: WindowId) {
        self.open_session_picker(window, PickerMode::Jump);
    }

    /// Open the session picker for `mode` in `window` on the panes of
    /// every window, or close it there. [`PickerMode::Choose`] lets
    /// another feature choose a pane ("Swap with…"): the chosen pane comes
    /// back as the request its `then` makes of it.
    pub(super) fn open_session_picker(&mut self, window: WindowId, mode: PickerMode) {
        let Some(target) = self.windows.get_mut(&window) else {
            return;
        };
        if target.sessions_open() {
            target.close_sessions();
            return;
        }
        let home = meltty_config::path::home_dir();
        let local = meltty_pty::host_name();
        let mut sessions = Vec::new();
        let mut probes = Vec::new();
        let mut count = 0;
        for id in &self.order {
            let Some(w) = self.windows.get_mut(id) else {
                continue;
            };
            count += 1;
            let (s, p) = w.list_sessions(count, home.as_deref(), local.as_deref());
            sessions.extend(s);
            probes.extend(p);
        }
        let ticket = NEXT_TICKET.fetch_add(1, Ordering::Relaxed);
        let Some(target) = self.windows.get_mut(&window) else {
            return;
        };
        if !target.open_sessions(sessions, count, ticket, mode, &self.shared) {
            return;
        }
        let proxy = self.shared.proxy.clone();
        let spawned = std::thread::Builder::new()
            .name("meltty-sessions".into())
            .spawn(move || {
                probe(&probes, home.as_deref(), |details| {
                    let _ = proxy.send_event(UserEvent::SessionDetails(window, ticket, details));
                });
            });
        if let Err(e) = spawned {
            log::error!("jump to session: cannot look up the programs: {e}");
        }
    }

    /// What a lookup found out, for the picker that waits for it.
    pub(super) fn session_details(
        &mut self,
        window: WindowId,
        ticket: u64,
        details: Vec<(PaneId, Details)>,
    ) {
        if let Some(w) = self
            .windows
            .get_mut(&window)
            .filter(|w| w.waits_for_sessions(ticket))
        {
            w.session_details(ticket, details);
        }
    }

    /// Go to `pane` in whichever window has it.
    pub(super) fn focus_pane(&mut self, pane: PaneId) {
        if !self.windows.values_mut().any(|w| w.focus_session(pane)) {
            log::debug!("jump to session: {pane} is gone");
        }
    }
}
