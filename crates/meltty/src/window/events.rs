//! Terminal events beyond the window basics (title, modes, pointer):
//! clipboard access and desktop notifications.

use meltty_term::TermEvent;

use super::TermWindow;
use crate::app::Shared;
use crate::pane::PaneId;

impl TermWindow {
    /// A terminal event of `pane` that `on_term_events` leaves to others.
    pub(super) fn on_other_event(&mut self, pane: PaneId, event: TermEvent, shared: &mut Shared) {
        match event {
            TermEvent::ClipboardStore { clipboard, text } => {
                self.clipboard_store(clipboard, &text, shared);
            }
            TermEvent::ClipboardLoad(request) => self.clipboard_load(pane, request, shared),
            TermEvent::Notification(notification) => self.notify(pane, notification, shared),
            TermEvent::CloseNotification(id) => shared.notifier.close(pane, &id),
            TermEvent::NotificationQuery(query) => self.notification_query(pane, &query, shared),
            TermEvent::CommandFinished { .. } => self.command_finished(pane, shared),
            _ => {}
        }
    }
}
