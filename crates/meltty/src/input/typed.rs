//! Typed input (a key, committed text, a paste, bytes from `send_text`,
//! a line start or end) encoded for one pane by its own terminal's
//! modes.
//!
//! While input is broadcast, every pane of the tab encodes it for
//! itself: Escape is `CSI 27 u` in a pane whose program turned the kitty
//! keyboard protocol on and ESC in the shell next to it, a paste is
//! bracketed only where the program asked for it, and `line_start` is
//! Ctrl-A for a shell and Home for vim on the alternate screen.

use meltty_input::{
    Key, KeyEvent, KeyState, KittyKeyboardFlags, NamedKey, encode_key, encode_paste, encode_text,
};
use meltty_term::{TermModes, Terminal};

/// An end of the line being typed (`line_start`, `line_end`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEdge {
    /// Its start.
    Start,
    /// Its end.
    End,
}

impl LineEdge {
    /// What readline, zle, fish and the other line editors of shells
    /// take for it: Ctrl-A, Ctrl-E.
    fn control(self) -> u8 {
        match self {
            LineEdge::Start => 0x01,
            LineEdge::End => 0x05,
        }
    }

    /// The key full-screen programs take for it: Home, End.
    fn key(self) -> NamedKey {
        match self {
            LineEdge::Start => NamedKey::Home,
            LineEdge::End => NamedKey::End,
        }
    }
}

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
    /// Go to an end of the line being typed: the shell's control key on
    /// the primary screen, Home or End on the alternate screen (vim,
    /// less, htop …), where Ctrl-A and Ctrl-E mean other things.
    Line(LineEdge),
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
            Typed::Line(edge) if term.is_alt_screen() => {
                // As the program's keyboard modes encode Home or End
                // (DECCKM, the kitty protocol), released again where the
                // program asked for releases.
                let modes = term.keyboard_modes();
                let mut key = KeyEvent {
                    key: Key::Named(edge.key()),
                    ..KeyEvent::default()
                };
                let pressed = encode_key(&key, &modes, out);
                if modes.kitty.contains(KittyKeyboardFlags::REPORT_EVENT_TYPES) {
                    key.state = KeyState::Release;
                    encode_key(&key, &modes, out);
                }
                pressed
            }
            Typed::Line(edge) => {
                out.push(edge.control());
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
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

    #[test]
    fn line_start_and_end_are_control_keys_at_the_shell() {
        let shell = term(b"");
        assert_eq!(encoded(Typed::Line(LineEdge::Start), &shell), b"\x01");
        assert_eq!(encoded(Typed::Line(LineEdge::End), &shell), b"\x05");
        // A program on the primary screen with application cursor keys
        // or the kitty protocol (fish 4) still takes Ctrl-A.
        let fish = term(b"\x1b[?1h\x1b[>1u");
        assert_eq!(encoded(Typed::Line(LineEdge::Start), &fish), b"\x01");
    }

    #[test]
    fn line_start_and_end_are_home_and_end_on_the_alternate_screen() {
        // less, htop: normal cursor keys.
        let less = term(b"\x1b[?1049h");
        assert_eq!(encoded(Typed::Line(LineEdge::Start), &less), b"\x1b[H");
        assert_eq!(encoded(Typed::Line(LineEdge::End), &less), b"\x1b[F");
        // vim: application cursor keys (DECCKM).
        let vim = term(b"\x1b[?1049h\x1b[?1h");
        assert_eq!(encoded(Typed::Line(LineEdge::Start), &vim), b"\x1bOH");
        assert_eq!(encoded(Typed::Line(LineEdge::End), &vim), b"\x1bOF");
        // nvim with the kitty protocol, disambiguate.
        let nvim = term(b"\x1b[?1049h\x1b[>1u");
        assert_eq!(encoded(Typed::Line(LineEdge::Start), &nvim), b"\x1b[H");
        // Reporting event types: a press and its release.
        let events = term(b"\x1b[?1049h\x1b[>3u");
        assert_eq!(
            encoded(Typed::Line(LineEdge::End), &events),
            b"\x1b[F\x1b[1;1:3F"
        );
        // Back on the primary screen it is the shell's key again.
        let mut back = term(b"\x1b[?1049h");
        back.advance(b"\x1b[?1049l");
        assert_eq!(encoded(Typed::Line(LineEdge::Start), &back), b"\x01");
    }
}
