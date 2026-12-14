//! Clipboard access (OSC 52): `OSC 52 ; Pc ; Pd ST`.
//!
//! `Pc` names the clipboards (`c` clipboard, `p` primary, `s` select;
//! xterm's cut buffers `0`–`7` and `q` are ignored, an empty `Pc` means
//! the clipboard). `Pd` is the base64 text to store, or `?` to read.
//! The terminal only turns these into events: whether an application
//! may read or write the clipboard is the owner's policy.

use crate::base64;
use crate::event::{ClipboardKind, ClipboardRequest, TermEvent, Terminator};
use crate::term::Terminal;

impl Terminal {
    /// OSC 52: store to or load from clipboards.
    pub(super) fn osc_clipboard(&mut self, rest: &[u8], terminator: Terminator) {
        let Some(split) = rest.iter().position(|&b| b == b';') else {
            return;
        };
        let (targets, data) = (&rest[..split], &rest[split + 1..]);
        let mut kinds: Vec<ClipboardKind> = Vec::with_capacity(3);
        for &b in targets {
            let kind = match b {
                b'c' => ClipboardKind::Clipboard,
                b'p' => ClipboardKind::Primary,
                b's' => ClipboardKind::Selection,
                _ => continue,
            };
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        if targets.is_empty() {
            kinds.push(ClipboardKind::Clipboard);
        }
        let Some(&first) = kinds.first() else {
            return;
        };
        if data == b"?" {
            self.push_event(TermEvent::ClipboardLoad(ClipboardRequest {
                clipboard: first,
                terminator,
            }));
            return;
        }
        let Some(bytes) = base64::decode(data) else {
            log::debug!("ignoring OSC 52 with invalid base64");
            return;
        };
        let text = match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
        };
        for kind in kinds {
            self.push_event(TermEvent::ClipboardStore {
                clipboard: kind,
                text: text.clone(),
            });
        }
    }
}
