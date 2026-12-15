//! Typed input (a key, committed text, a paste, bytes from `send_text`)
//! encoded for one pane by its own terminal's modes.
//!
//! While input is broadcast, every pane of the tab encodes it for
//! itself: Escape is `CSI 27 u` in a pane whose program turned the kitty
//! keyboard protocol on and ESC in the shell next to it, and a paste is
//! bracketed only where the program asked for it.

use meltty_input::{KeyEvent, encode_key, encode_paste, encode_text};
use meltty_term::{TermModes, Terminal};

/// Input typed into the panes of a tab.
#[derive(Debug, Clone, Copy)]
pub enum Typed<'a> {
    /// A key no keybinding took.
    Key(&'a KeyEvent),
    /// Text an input method committed.
    Text(&'a str),
    /// Pasted text.
    Paste(&'a str),
    /// Bytes sent as they are (`send_text`).
    Bytes(&'a [u8]),
}

impl Typed<'_> {
    /// Append the bytes for a pane showing `term` to `out`. Returns
    /// whether there is anything to send.
    pub fn encode(self, term: &Terminal, out: &mut Vec<u8>) -> bool {
        match self {
            Typed::Key(key) => encode_key(key, &term.keyboard_modes(), out),
            Typed::Text(text) => encode_text(text, &term.keyboard_modes(), out),
            Typed::Paste(text) => {
                let bracketed = term.modes().contains(TermModes::BRACKETED_PASTE);
                encode_paste(text, bracketed, out)
            }
            Typed::Bytes(bytes) => {
                out.extend_from_slice(bytes);
                !bytes.is_empty()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use meltty_input::{Key, NamedKey};
    use meltty_term::{TermConfig, TermSize};

    use super::*;

    fn term(setup: &[u8]) -> Terminal {
        let mut term = Terminal::new(TermSize::new(20, 2), TermConfig::default());
        term.advance(setup);
        term
    }

    fn encoded(typed: Typed<'_>, term: &Terminal) -> Vec<u8> {
        let mut out = Vec::new();
        typed.encode(term, &mut out);
        out
    }

    #[test]
    fn each_pane_gets_its_own_encoding() {
        let shell = term(b"");
        // nvim: kitty keyboard protocol (disambiguate), bracketed paste.
        let editor = term(b"\x1b[>1u\x1b[?2004h");
        let escape = KeyEvent {
            key: Key::Named(NamedKey::Escape),
            ..KeyEvent::default()
        };
        assert_eq!(encoded(Typed::Key(&escape), &shell), b"\x1b");
        assert_eq!(encoded(Typed::Key(&escape), &editor), b"\x1b[27u");
        assert_eq!(encoded(Typed::Paste("ls"), &shell), b"ls");
        assert_eq!(
            encoded(Typed::Paste("ls"), &editor),
            b"\x1b[200~ls\x1b[201~"
        );
        assert_eq!(encoded(Typed::Text("ż"), &shell), "ż".as_bytes());
        assert_eq!(encoded(Typed::Bytes(b"\x1bb"), &editor), b"\x1bb");
        let mut out = Vec::new();
        assert!(!Typed::Bytes(b"").encode(&shell, &mut out));
    }
}
