//! Operating system commands (`ESC ] Ps ; Pt BEL` / `ESC ] Ps ; Pt ESC \`).
//!
//! The payload is the raw bytes between `ESC ]` and the terminator. It
//! starts with a decimal command number; [`Terminal::osc`] dispatches on
//! it and hands the rest (after the first `;`) to a handler. Handlers
//! must treat the payload as hostile: it is arbitrary bytes, possibly
//! invalid UTF-8, up to [`TermConfig::max_osc_bytes`] long.
//!
//! Replies to queries end with the same terminator as the query (BEL or
//! ST), like xterm.
//!
//! [`TermConfig::max_osc_bytes`]: crate::TermConfig::max_osc_bytes

mod clipboard;
mod color;
mod cwd;
mod hyperlink;
mod iterm;
mod kitty_notify;
mod notify;
mod pointer;
mod prompt;
mod tab_color;

pub(crate) use kitty_notify::PendingNotification;

use super::Terminal;
use crate::event::Terminator;

/// Longest window title or icon name kept, in bytes. Longer ones are cut
/// at a character boundary.
pub(crate) const MAX_TITLE_BYTES: usize = 4096;

/// What an OSC 0/1/2 sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TitleTarget {
    /// OSC 0: icon name and window title.
    Both,
    /// OSC 1: icon name.
    Icon,
    /// OSC 2: window title.
    Window,
}

impl Terminal {
    /// Handle an OSC payload.
    pub(crate) fn osc(&mut self, payload: &[u8], bell_terminated: bool) {
        let terminator = if bell_terminated {
            Terminator::Bel
        } else {
            Terminator::St
        };
        let (command, rest) = split_command(payload);
        match command {
            Some(0) => self.osc_title(TitleTarget::Both, rest),
            Some(1) => self.osc_title(TitleTarget::Icon, rest),
            Some(2) => self.osc_title(TitleTarget::Window, rest),
            Some(4) => self.osc_palette(rest, terminator),
            Some(6) => self.osc_tab_color(rest),
            Some(7) => self.osc_cwd(rest),
            Some(8) => self.osc_hyperlink(rest),
            Some(9) => self.osc_9(rest),
            Some(22) => self.osc_pointer_shape(rest, terminator),
            Some(52) => self.osc_clipboard(rest, terminator),
            Some(66) => self.text_size(rest),
            Some(99) => self.osc_99(rest, terminator),
            Some(133) => self.osc_semantic_prompt(rest),
            Some(777) => self.osc_777(rest),
            Some(1337) => self.osc_iterm(rest, terminator),
            Some(104) => self.osc_reset_palette(rest),
            Some(code @ 10..=19) => self.osc_dynamic_colors(code, rest, terminator),
            Some(code @ 110..=119) => self.osc_reset_dynamic_color(code),
            _ => log::trace!(
                "unhandled OSC {:?} ({terminator:?})",
                String::from_utf8_lossy(&payload[..payload.len().min(64)])
            ),
        }
    }

    /// OSC 0/1/2: set the icon name and/or window title. An empty text
    /// resets to the default.
    fn osc_title(&mut self, target: TitleTarget, text: &[u8]) {
        let text = sanitize_text(text, MAX_TITLE_BYTES);
        let text = (!text.is_empty()).then_some(text);
        if target != TitleTarget::Window {
            self.icon_name.clone_from(&text);
        }
        if target != TitleTarget::Icon {
            self.set_title(text);
        }
    }
}

/// Split `payload` into its command number and the rest after the first
/// `;`. The number is `None` if it is missing, not decimal or too large.
pub(crate) fn split_command(payload: &[u8]) -> (Option<u32>, &[u8]) {
    let (number, rest) = match payload.iter().position(|&b| b == b';') {
        Some(i) => (&payload[..i], &payload[i + 1..]),
        None => (payload, &[][..]),
    };
    (parse_decimal(number), rest)
}

/// A non-empty string of ASCII digits as a number (`None` on overflow).
pub(crate) fn parse_decimal(digits: &[u8]) -> Option<u32> {
    if digits.is_empty() || digits.len() > 9 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(
        digits
            .iter()
            .fold(0u32, |n, &d| n * 10 + u32::from(d - b'0')),
    )
}

/// Decode `bytes` as UTF-8 (invalid sequences become U+FFFD), drop
/// control characters and cut the result to at most `max` bytes at a
/// character boundary.
pub(crate) fn sanitize_text(bytes: &[u8], max: usize) -> String {
    let lossy = String::from_utf8_lossy(bytes);
    let mut out = String::with_capacity(lossy.len().min(max));
    for c in lossy.chars().filter(|c| !c.is_control()) {
        if out.len() + c.len_utf8() > max {
            break;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_command_number() {
        assert_eq!(split_command(b"0;title"), (Some(0), &b"title"[..]));
        assert_eq!(split_command(b"52;c;?"), (Some(52), &b"c;?"[..]));
        assert_eq!(split_command(b"104"), (Some(104), &b""[..]));
        assert_eq!(split_command(b";x"), (None, &b"x"[..]));
        assert_eq!(split_command(b"1a;x").0, None);
        assert_eq!(split_command(b"99999999999;x").0, None);
        assert_eq!(split_command(b"").0, None);
    }

    #[test]
    fn sanitize() {
        assert_eq!(sanitize_text(b"a\x07b\x1b\tc", 100), "abc");
        assert_eq!(sanitize_text(b"\xffok", 100), "\u{FFFD}ok");
        assert_eq!(sanitize_text("zażółć".as_bytes(), 4), "za\u{17C}");
        assert_eq!(sanitize_text("\u{9B}x".as_bytes(), 100), "x", "C1 dropped");
    }
}
