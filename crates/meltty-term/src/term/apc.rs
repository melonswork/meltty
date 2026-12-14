//! Application program commands (`ESC _ … ESC \`).
//!
//! Extension point for the kitty graphics protocol: payloads starting with
//! `G` are `G<control data>;<base64 payload>`
//! (<https://sw.kovidgoyal.net/kitty/graphics-protocol/>).

use super::Terminal;

impl Terminal {
    /// Handle an APC payload.
    pub(crate) fn apc(&mut self, payload: &[u8]) {
        log::trace!(
            "unhandled APC {:?}",
            String::from_utf8_lossy(&payload[..payload.len().min(64)])
        );
    }
}
