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
        let _ = bell_terminated;
        if let Some(rest) = payload.strip_prefix(b"1337;") {
            self.osc_iterm(rest);
            return;
        }
        log::trace!(
            "unhandled OSC {:?}",
            String::from_utf8_lossy(&payload[..payload.len().min(64)])
        );
    }

    /// OSC 1337 (iTerm2): the inline image file transfer sequences.
    fn osc_iterm(&mut self, rest: &[u8]) {
        let (key, value) = match rest.iter().position(|&b| b == b'=') {
            Some(i) => (&rest[..i], Some(&rest[i + 1..])),
            None => (rest, None),
        };
        match (key, value) {
            (b"File", Some(v)) => self.iterm_file(v),
            (b"MultipartFile", Some(v)) => self.iterm_multipart_start(v),
            (b"FilePart", Some(v)) => self.iterm_file_part(v),
            (b"FileEnd", None) => self.iterm_file_end(),
            _ => log::trace!(
                "unhandled OSC 1337 {:?}",
                String::from_utf8_lossy(&key[..key.len().min(32)])
            ),
        }
    }
}
