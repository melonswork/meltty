//! Operating system commands (`ESC ] … BEL` / `ESC ] … ESC \`).
//!
//! Extension point for titles (OSC 0/1/2), colours (OSC 4/10/11/12/104…),
//! cwd (OSC 7), hyperlinks (OSC 8), notifications (OSC 9/99/777),
//! progress (OSC 9;4), clipboard (OSC 52), prompt marks (OSC 133), iTerm2
//! (OSC 1337) and kitty text sizing (OSC 66). The payload is the raw bytes
//! between `ESC ]` and the terminator; handlers split it on `;`. Replies
//! should end with BEL when `bell_terminated`, else with ST.

use super::Terminal;

impl Terminal {
    /// Handle an OSC payload.
    pub(crate) fn osc(&mut self, payload: &[u8], bell_terminated: bool) {
        if let Some(rest) = payload.strip_prefix(b"66;") {
            self.text_size(rest);
            return;
        }
        let _ = bell_terminated;
        log::trace!(
            "unhandled OSC {:?}",
            String::from_utf8_lossy(&payload[..payload.len().min(64)])
        );
    }
}
