//! Watching panes for activity and silence (`watch_activity`,
//! `watch_silence`, see [`crate::watch`]): the window switches them,
//! tells a pane's watch when the pane prints, when it is looked at (the
//! focused pane of the focused window) and when time passed, and sends
//! the notification (when `terminal.notifications` is on).

use std::time::{Duration, Instant};

use meltty_term::Notification;

use super::TermWindow;
use super::shell::human;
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
        log::info!("{id}: watching for activity {}", on_off(on));
        self.window.request_redraw();
    }

    /// Watch the focused pane for silence, or stop (`watch_silence`).
    pub fn toggle_watch_silence(&mut self) {
        let id = self.mux.focused_pane();
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let on = !pane.chrome.watch.watches_silence();
        pane.chrome.watch.set_silence(on);
        log::info!("{id}: watching for silence {}", on_off(on));
        self.window.request_redraw();
    }

    /// Whether the focused pane is watched for activity (the menus'
    /// check mark).
    pub(crate) fn watching_activity(&self) -> bool {
        self.focused_pane()
            .is_some_and(|p| p.chrome.watch.watches_activity())
    }

    /// Whether the focused pane is watched for silence (the menus' check
    /// mark).
    pub(crate) fn watching_silence(&self) -> bool {
        self.focused_pane()
            .is_some_and(|p| p.chrome.watch.watches_silence())
    }

    /// `id` printed: its watch may see activity, and waits for silence
    /// from now (not after its redraw when it was resized: see
    /// [`crate::watch::REDRAW_TIME`]).
    pub(super) fn watch_output(&mut self, id: PaneId, shared: &mut Shared) {
        let now = Instant::now();
        let looked_at = self.focused && id == self.mux.focused_pane();
        let quiet = silence_time(shared);
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let reads = pane.io().reads();
        if let Some(alert) = pane.chrome.watch.output(now, reads, looked_at, quiet) {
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

    /// When the next pane's silence is due.
    pub(super) fn watch_deadline(&self) -> Option<Instant> {
        self.panes
            .values()
            .filter_map(|p| p.chrome.watch.deadline())
            .min()
    }

    /// Time passed to `now`: panes quiet long enough notify.
    pub(super) fn watch_timer(&mut self, now: Instant, shared: &mut Shared) {
        if self.watch_deadline().is_none_or(|due| now < due) {
            return;
        }
        let quiet = silence_time(shared);
        let mut alerts = Vec::new();
        for (id, pane) in &mut self.panes {
            let reads = pane.io().reads();
            if let Some(alert) = pane.chrome.watch.tick(now, reads, quiet) {
                alerts.push((*id, alert));
            }
        }
        for (id, alert) in alerts {
            self.send_alert(id, alert, shared);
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
            Alert::Silence(quiet) => (
                format!("Silence in {title}"),
                format!("No output for {}", human(quiet)),
            ),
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

/// How long a pane watched for silence must print nothing
/// (`terminal.silence_seconds`).
fn silence_time(shared: &Shared) -> Duration {
    Duration::from_secs(shared.settings.config.terminal.silence_seconds.into())
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}
