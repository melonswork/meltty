//! Desktop notifications of a window's panes (OSC 9, 777, 99): showing
//! them as `terminal.notifications` and the notification's `when` allow,
//! and what clicks and closes do.

use meltty_term::{Notification, NotificationQuery, NotifyWhen};

use super::TermWindow;
use crate::app::Shared;
use crate::pane::PaneId;

/// Whether a notification that wants to show `when` shows, for a window
/// with keyboard focus or not that is occluded (hidden, minimized) or not.
fn shows(when: NotifyWhen, focused: bool, occluded: bool) -> bool {
    match when {
        NotifyWhen::Always => true,
        NotifyWhen::Unfocused => !focused,
        NotifyWhen::Invisible => !focused && occluded,
    }
}

impl TermWindow {
    /// The program in `pane` asks for a desktop notification.
    pub(super) fn notify(&mut self, pane: PaneId, notification: Notification, shared: &mut Shared) {
        if !shared.settings.config.terminal.notifications {
            log::debug!("{pane}: notifications are off (terminal.notifications)");
            return;
        }
        if !shows(notification.when, self.focused, self.occluded) {
            return;
        }
        if let Some(reply) = shared.notifier.show(pane, notification)
            && let Some(pane) = self.panes.get(&pane)
        {
            pane.write(reply);
        }
    }

    /// The program in `pane` asks which of its notifications still show.
    pub(super) fn notification_query(
        &mut self,
        pane: PaneId,
        query: &NotificationQuery,
        shared: &Shared,
    ) {
        if let Some(target) = self.panes.get(&pane) {
            target.write(query.response(&shared.notifier.live_ids(pane)));
        }
    }

    /// A notification of `pane` was clicked (`button: None`) or one of its
    /// buttons: focus the pane if it asked for that, and tell the program
    /// if it wants to know.
    pub fn notification_clicked(
        &mut self,
        pane: PaneId,
        notification: &Notification,
        button: Option<u32>,
    ) {
        if notification.focus_on_click && button.is_none() && self.panes.contains_key(&pane) {
            if self.mux.focus_pane(pane).is_ok() {
                self.relayout();
                self.sync_focus();
            }
            self.window.focus_window();
        }
        if let (Some(reply), Some(pane)) = (
            notification.activation_response(button),
            self.panes.get(&pane),
        ) {
            pane.write(reply);
        }
    }

    /// A notification of `pane` closed: tell the program if it wants to
    /// know.
    pub fn notification_closed(&mut self, pane: PaneId, notification: &Notification) {
        if let (Some(reply), Some(pane)) = (notification.close_response(), self.panes.get(&pane)) {
            pane.write(reply);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn when_decides_with_focus_and_visibility() {
        assert!(shows(NotifyWhen::Always, true, false));
        assert!(!shows(NotifyWhen::Unfocused, true, false));
        assert!(shows(NotifyWhen::Unfocused, false, false));
        assert!(!shows(NotifyWhen::Invisible, false, false));
        assert!(shows(NotifyWhen::Invisible, false, true));
        assert!(!shows(NotifyWhen::Invisible, true, true));
    }
}
