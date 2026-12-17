//! Watching panes for activity (`watch_activity`, see [`crate::watch`]):
//! the window switches it, tells a pane's watch when the pane prints and
//! when it is looked at (the focused pane of the focused window), and
//! sends the notification (when `terminal.notifications` is on).

use std::time::Instant;

use meltty_term::Notification;

use super::TermWindow;
use crate::app::Shared;
use crate::pane::PaneId;
use crate::watch::Alert;

impl TermWindow {
    /// Watch the focused pane for activity, or stop (`watch_activity`).
    pub fn toggle_watch_activity(&mut self) {
        let id = self.mux.focused_pane();
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let on = !pane.chrome.watch.watches_activity();
        pane.chrome.watch.set_activity(on);
        log::info!(
            "{id}: watching for activity {}",
            if on { "on" } else { "off" }
        );
        self.window.request_redraw();
    }

    /// Whether the focused pane is watched for activity (the menus'
    /// check mark).
    pub(crate) fn watching_activity(&self) -> bool {
        self.focused_pane()
            .is_some_and(|p| p.chrome.watch.watches_activity())
    }

    /// `id` printed: its watch may see activity (not its redraw after it
    /// was resized: see [`crate::watch::REDRAW_TIME`]).
    pub(super) fn watch_output(&mut self, id: PaneId, shared: &mut Shared) {
        let looked_at = self.focused && id == self.mux.focused_pane();
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        if let Some(alert) = pane.chrome.watch.output(Instant::now(), looked_at) {
            self.window.request_redraw();
            self.send_alert(id, alert, shared);
        }
    }

    /// `id` is looked at: what its watch saw has been seen.
    pub(super) fn watch_looked_at(&mut self, id: PaneId) {
        if let Some(pane) = self.panes.get_mut(&id)
            && pane.chrome.watch.looked_at()
        {
            self.window.request_redraw();
        }
    }

    /// The notification about what watching `id` noticed.
    fn send_alert(&mut self, id: PaneId, alert: Alert, shared: &mut Shared) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let title = self.pane_bar_title(pane);
        let (title, body) = match alert {
            Alert::Activity => (format!("Activity in {title}"), "New output".to_owned()),
        };
        log::info!("{id}: {title}");
        if !shared.settings.config.terminal.notifications {
            return;
        }
        if let Some(notification) = Notification::plain(title, body) {
            shared.notifier.show(id, notification);
        }
    }
}
