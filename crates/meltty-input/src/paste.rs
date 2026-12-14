//! Pasted text → bytes for the PTY.
//!
//! [`encode_paste`] prepares clipboard text for the application.
//!
//! # Without bracketed paste
//!
//! The application cannot tell pasted text from typing, so line breaks are
//! sent as the Enter key sends them: CR LF and lone LF become CR, lone CR
//! stays (like xterm, kitty, Alacritty and Ghostty). Nothing else changes.
//! [`paste_danger`] tells whether the binary should ask for confirmation
//! first, because the text would run commands or inject control characters.
//!
//! # With bracketed paste (mode 2004)
//!
//! The text is wrapped in [`BRACKETED_PASTE_START`] and
//! [`BRACKETED_PASTE_END`]. Line breaks (LF, CR LF, CR) are passed through
//! unchanged, as kitty, Alacritty, WezTerm and Ghostty do: the application
//! asked for the text as it is. Everything that could end the paste early
//! or inject keys and control sequences is removed:
//!
//! - the markers `ESC [ 200 ~` and `ESC [ 201 ~` as a whole, and their
//!   8-bit forms `U+009B 200 ~` and `U+009B 201 ~`;
//! - every other C0 control character except TAB, LF and CR: NUL, BEL, BS,
//!   VT, FF, ESC, ^C and the rest of U+0000–U+001F (an ESC that starts some
//!   other sequence is removed alone, so `ESC [ 31 m` becomes `[31m`);
//! - DEL (U+007F);
//! - the C1 controls U+0080–U+009F, including the 8-bit CSI.
//!
//! The result never contains ESC or a C1 control, so it can neither end the
//! bracketed paste nor start an escape sequence, whatever the input.

use crate::write::is_control;

/// Sent before pasted text in bracketed paste mode.
pub const BRACKETED_PASTE_START: &[u8] = b"\x1b[200~";

/// Sent after pasted text in bracketed paste mode.
pub const BRACKETED_PASTE_END: &[u8] = b"\x1b[201~";

/// Why pasting a text without bracketed paste is risky.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PasteDanger {
    /// The text contains control characters other than TAB and line breaks
    /// (such as ESC or ^C), which the application interprets as keys or
    /// escape sequences.
    ControlCharacter,
    /// The text contains a line break, which a shell runs as a command.
    Newline,
}

/// Whether pasting `text` could do more than insert it: without bracketed
/// paste, control characters (reported first, as the worse problem) or a
/// line break. Bracketed pastes are never dangerous, as [`encode_paste`]
/// sanitises them.
pub fn paste_danger(text: &str, bracketed: bool) -> Option<PasteDanger> {
    if bracketed {
        return None;
    }
    let mut newline = false;
    for c in text.chars() {
        match c {
            '\r' | '\n' => newline = true,
            '\t' => {}
            c if is_control(c) => return Some(PasteDanger::ControlCharacter),
            _ => {}
        }
    }
    newline.then_some(PasteDanger::Newline)
}

/// Append `text` as pasted with bracketed paste on or off to `out`, as the
/// [module docs](self) describe. Returns whether anything was appended
/// (nothing for empty text).
///
/// Runs of plain text are copied in bulk, so large pastes cost little more
/// than a copy; `out` grows once up front by at most `text.len() + 12`
/// bytes. The binary should write large pastes to the PTY in chunks.
pub fn encode_paste(text: &str, bracketed: bool, out: &mut Vec<u8>) -> bool {
    if text.is_empty() {
        return false;
    }
    let extra = if bracketed {
        BRACKETED_PASTE_START.len() + BRACKETED_PASTE_END.len()
    } else {
        0
    };
    out.reserve(text.len() + extra);
    if bracketed {
        out.extend_from_slice(BRACKETED_PASTE_START);
        sanitise(text.as_bytes(), out);
        out.extend_from_slice(BRACKETED_PASTE_END);
    } else {
        normalise_newlines(text.as_bytes(), out);
    }
    true
}

/// Append `bytes` with CR LF and LF replaced by CR.
fn normalise_newlines(bytes: &[u8], out: &mut Vec<u8>) {
    let mut run = 0;
    let mut i = 0;
    while i < bytes.len() {
        let skip = match bytes[i] {
            b'\r' if bytes.get(i + 1) == Some(&b'\n') => 2,
            b'\n' => 1,
            _ => {
                i += 1;
                continue;
            }
        };
        out.extend_from_slice(&bytes[run..i]);
        out.push(b'\r');
        i += skip;
        run = i;
    }
    out.extend_from_slice(&bytes[run..]);
}

/// Append the valid UTF-8 `bytes` without paste markers and control
/// characters other than TAB, LF and CR.
fn sanitise(bytes: &[u8], out: &mut Vec<u8>) {
    let mut run = 0;
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        // The number of bytes to drop here, if any.
        let drop = match rest[0] {
            b'\t' | b'\n' | b'\r' => 0,
            0x1b => 1 + marker_len(&rest[1..], true),
            0x00..=0x1f | 0x7f => 1,
            // C1 controls are U+0080..=U+009F: 0xC2 0x80..=0x9F in UTF-8.
            0xc2 => match rest.get(1) {
                Some(0x9b) => 2 + marker_len(&rest[2..], false),
                Some(0x80..=0x9f) => 2,
                _ => 0,
            },
            _ => 0,
        };
        if drop == 0 {
            i += 1;
        } else {
            out.extend_from_slice(&bytes[run..i]);
            i += drop;
            run = i;
        }
    }
    out.extend_from_slice(&bytes[run..]);
}

/// If `rest` continues a paste marker, the number of its bytes to drop:
/// `[200~` / `[201~` after ESC (`after_esc`), `200~` / `201~` after the
/// 8-bit CSI. Otherwise 0.
fn marker_len(rest: &[u8], after_esc: bool) -> usize {
    let (prefix, rest) = match rest {
        [b'[', rest @ ..] if after_esc => (1, rest),
        rest if !after_esc => (0, rest),
        _ => return 0,
    };
    if matches!(rest, [b'2', b'0', b'0' | b'1', b'~', ..]) {
        prefix + 4
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(text: &str, bracketed: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let wrote = encode_paste(text, bracketed, &mut out);
        assert_eq!(wrote, !out.is_empty());
        out
    }

    fn wrapped(inner: &[u8]) -> Vec<u8> {
        [BRACKETED_PASTE_START, inner, BRACKETED_PASTE_END].concat()
    }

    #[test]
    fn unbracketed_newlines_become_carriage_returns() {
        let cases: &[(&str, &[u8])] = &[
            ("ls", b"ls"),
            ("a\nb", b"a\rb"),
            ("a\r\nb", b"a\rb"),
            ("a\rb", b"a\rb"),
            ("a\n\nb", b"a\r\rb"),
            ("a\r\r\nb", b"a\r\rb"),
            ("a\n\r", b"a\r\r"),
            ("\n", b"\r"),
            ("\r", b"\r"),
            ("a\r\n", b"a\r"),
            ("\r\n\r\n", b"\r\r"),
            ("tab\there", b"tab\there"),
        ];
        for (text, want) in cases {
            assert_eq!(enc(text, false), *want, "{text:?}");
        }
    }

    #[test]
    fn bracketed_keeps_line_breaks() {
        for text in ["a\nb", "a\r\nb", "a\rb", "\n\n", "x\r\n", "tab\there"] {
            assert_eq!(enc(text, true), wrapped(text.as_bytes()), "{text:?}");
        }
    }

    #[test]
    fn unbracketed_keeps_control_characters() {
        assert_eq!(enc("a\x1b[31mb\x03", false), b"a\x1b[31mb\x03");
        assert_eq!(enc("\x1b[201~", false), b"\x1b[201~");
        assert_eq!(enc("\u{9b}x", false), "\u{9b}x".as_bytes());
        assert_eq!(enc("\x00\x7f", false), b"\x00\x7f");
    }

    #[test]
    fn bracketed_strips_injection() {
        let cases: &[(&str, &[u8])] = &[
            ("\x1b[201~rm -rf ~\n", b"rm -rf ~\n"),
            ("a\x1b[200~b\x1b[201~c", b"abc"),
            ("\x1b[201~\x1b[201~", b""),
            ("\x1b[201", b"[201"),
            ("\x1b[202~", b"[202~"),
            ("\x1b[2001~", b"[2001~"),
            ("\x1b200~", b"200~"),
            ("\x1b[31mred", b"[31mred"),
            ("\x1b]52;c;aGk=\x07", b"]52;c;aGk="),
            ("a\x1b", b"a"),
            ("a\x1bb", b"ab"),
            ("\x1b\x1b[201~", b""),
            ("\x1b[20\x1b[201~1~", b"[201~"),
            ("a\x00\x07\x08\x0b\x0c\x7fb", b"ab"),
            ("\x03\x04\x1a\x1c", b""),
            ("\u{9b}201~x", b"x"),
            ("\u{9b}200~x", b"x"),
            ("\u{9b}201", b"201"),
            ("\u{9b}31mx", b"31mx"),
            ("\u{85}next\u{9f}", b"next"),
            ("\u{80}", b""),
            ("\u{9b}", b""),
            ("\u{a0}nbsp", "\u{a0}nbsp".as_bytes()),
            ("\u{c2}\u{c0}", "\u{c2}\u{c0}".as_bytes()),
            ("zażółć 世界 🎉", "zażółć 世界 🎉".as_bytes()),
            ("a\tb\r\nc", b"a\tb\r\nc"),
        ];
        for (text, want) in cases {
            assert_eq!(enc(text, true), wrapped(want), "{text:?}");
        }
    }

    #[test]
    fn empty_paste_sends_nothing() {
        assert_eq!(enc("", false), b"");
        assert_eq!(enc("", true), b"");
    }

    #[test]
    fn appends_to_existing_output() {
        let mut out = b"x".to_vec();
        assert!(encode_paste("a\nb", false, &mut out));
        assert_eq!(out, b"xa\rb");
        assert!(encode_paste("c", true, &mut out));
        assert_eq!(out, b"xa\rb\x1b[200~c\x1b[201~");
    }

    #[test]
    fn bracketed_output_is_always_safe() {
        // Every triple of interesting characters: the inner text is valid
        // UTF-8 without ESC or any control but TAB, LF and CR.
        let pieces = [
            "a", "\x1b", "[", "2", "0", "1", "~", "\r", "\n", "\t", "\0", "\x03", "\x7f", "\u{9b}",
            "\u{85}", "é", "世",
        ];
        let mut text = String::new();
        for a in pieces {
            for b in pieces {
                for c in pieces {
                    text.clear();
                    text.push_str(a);
                    text.push_str(b);
                    text.push_str(c);
                    let out = enc(&text, true);
                    assert!(out.starts_with(BRACKETED_PASTE_START));
                    assert!(out.ends_with(BRACKETED_PASTE_END));
                    let inner =
                        &out[BRACKETED_PASTE_START.len()..out.len() - BRACKETED_PASTE_END.len()];
                    let inner = std::str::from_utf8(inner).expect("valid UTF-8");
                    assert!(
                        !inner
                            .chars()
                            .any(|c| is_control(c) && !matches!(c, '\t' | '\n' | '\r')),
                        "{text:?} -> {inner:?}"
                    );
                    // Everything that is not a control character survives.
                    let kept = |s: &str| s.chars().filter(|&c| !is_control(c)).count();
                    assert!(kept(inner) <= kept(&text), "{text:?} -> {inner:?}");
                }
            }
        }
    }

    #[test]
    fn large_paste() {
        let text = "line of text\n".repeat(100_000);
        let out = enc(&text, true);
        assert_eq!(out, wrapped(text.as_bytes()));

        let out = enc(&text, false);
        assert_eq!(out.len(), text.len());
        assert!(!out.contains(&b'\n'));
    }

    #[test]
    fn dangers() {
        let cases = [
            ("ls", false, None),
            ("ls\n", false, Some(PasteDanger::Newline)),
            ("ls\r", false, Some(PasteDanger::Newline)),
            ("ls\r\n", false, Some(PasteDanger::Newline)),
            ("a\tb", false, None),
            ("\x1b[201~", false, Some(PasteDanger::ControlCharacter)),
            ("a\n\x03", false, Some(PasteDanger::ControlCharacter)),
            ("\x03\na", false, Some(PasteDanger::ControlCharacter)),
            ("\x7f", false, Some(PasteDanger::ControlCharacter)),
            ("\u{9b}", false, Some(PasteDanger::ControlCharacter)),
            ("zażółć", false, None),
            ("ls\n\x1b", true, None),
            ("", false, None),
            ("", true, None),
        ];
        for (text, bracketed, want) in cases {
            assert_eq!(paste_danger(text, bracketed), want, "{text:?}");
        }
    }
}
