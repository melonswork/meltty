//! Device control strings (`ESC P params intermediates final data ESC \`).
//!
//! The parser streams the data: [`dcs_hook`] starts a string,
//! [`dcs_put`] receives arbitrary chunks (possibly megabytes for sixel,
//! so never buffer without a cap), [`dcs_unhook`] ends it. Handled:
//!
//! - DECRQSS (`DCS $ q setting ST`): request a setting; answered with
//!   `DCS 1 $ r value setting ST`, or `DCS 0 $ r ST` for settings meltty
//!   does not report.
//! - XTGETTCAP (`DCS + q hexname;hexname… ST`): request terminfo
//!   capabilities; answered with one `DCS 1 + r hexname=hexvalue ST`
//!   (just `hexname` for booleans) per known name and `DCS 0 + r hexname
//!   ST` per unknown one, like kitty. A name that is not valid hex gets
//!   `DCS 0 + r ST`: received bytes are never echoed.
//! - Sixel images (`DCS P1 ; P2 ; P3 q data ST`): the data streams into
//!   the decoder in `graphics`, unbuffered.
//!
//! [`dcs_hook`]: Terminal::dcs_hook
//! [`dcs_put`]: Terminal::dcs_put
//! [`dcs_unhook`]: Terminal::dcs_unhook

use std::fmt::Write as _;

use meltty_vt::Params;

use super::Terminal;
use crate::cell::{CellFlags, UnderlineStyle};
use crate::color::{Color, Rgb};
use crate::cursor::CursorShape;

/// Longest DECRQSS request kept (`"p`, ` q`, …: a few bytes).
const MAX_DECRQSS: usize = 16;
/// Longest XTGETTCAP request kept (hex names separated by `;`).
const MAX_XTGETTCAP: usize = 4096;
/// Most names answered per XTGETTCAP request.
const MAX_XTGETTCAP_NAMES: usize = 64;

/// The DCS being received.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum DcsKind {
    /// None, or one that is ignored.
    #[default]
    Ignore,
    /// DECRQSS.
    Decrqss,
    /// XTGETTCAP.
    Xtgettcap,
    /// A sixel image.
    Sixel,
}

/// What the terminal reports through XTGETTCAP. String values are the
/// expanded bytes (escapes resolved, parameters as in terminfo), like
/// xterm; `None` marks a boolean capability. `Ms` (OSC 52) is only
/// reported while programs may set the clipboard.
const CAPABILITIES: &[(&str, Option<&str>)] = &[
    ("TN", Some("xterm-256color")),
    ("name", Some("xterm-256color")),
    ("Co", Some("256")),
    ("colors", Some("256")),
    ("RGB", None),
    ("Tc", None),
    ("setrgbf", Some("\x1b[38:2:%p1%d:%p2%d:%p3%dm")),
    ("setrgbb", Some("\x1b[48:2:%p1%d:%p2%d:%p3%dm")),
    ("Smulx", Some("\x1b[4:%p1%dm")),
    (
        "Setulc",
        Some("\x1b[58:2::%p1%{65536}%/%d:%p1%{256}%/%{255}%&%d:%p1%{255}%&%d%;m"),
    ),
    ("Sync", Some("\x1b[?2026%?%p1%{1}%-%tl%eh%;")),
    ("Ss", Some("\x1b[%p1%d q")),
    ("Se", Some("\x1b[2 q")),
    ("Ms", Some("\x1b]52;%p1%s;%p2%s\x07")),
];

impl Terminal {
    /// A DCS starts.
    pub(crate) fn dcs_hook(&mut self, params: &Params, intermediates: &[u8], action: u8) {
        self.dcs_buf.clear();
        self.dcs_overflow = false;
        self.dcs_kind = match (intermediates, action) {
            (b"$", b'q') => DcsKind::Decrqss,
            (b"+", b'q') => DcsKind::Xtgettcap,
            (b"", b'q') => {
                self.sixel_hook(params);
                DcsKind::Sixel
            }
            _ => {
                log::trace!(
                    "unhandled DCS {params:?} {:?} {:?}",
                    String::from_utf8_lossy(intermediates),
                    char::from(action)
                );
                DcsKind::Ignore
            }
        };
    }

    /// A chunk of DCS data.
    pub(crate) fn dcs_put(&mut self, data: &[u8]) {
        let cap = match self.dcs_kind {
            DcsKind::Ignore => return,
            DcsKind::Decrqss => MAX_DECRQSS,
            DcsKind::Xtgettcap => MAX_XTGETTCAP,
            DcsKind::Sixel => {
                self.sixel_put(data);
                return;
            }
        };
        if self.dcs_buf.len() + data.len() > cap {
            self.dcs_overflow = true;
            return;
        }
        self.dcs_buf.extend_from_slice(data);
    }

    /// The DCS ended (`aborted` if cancelled instead of terminated by ST).
    pub(crate) fn dcs_unhook(&mut self, aborted: bool) {
        let kind = std::mem::take(&mut self.dcs_kind);
        let data = std::mem::take(&mut self.dcs_buf);
        if kind == DcsKind::Sixel {
            // Shown as far as it got, even when aborted.
            self.sixel_unhook();
        } else if !aborted {
            match kind {
                DcsKind::Ignore | DcsKind::Sixel => {}
                DcsKind::Decrqss => {
                    let value = (!self.dcs_overflow).then(|| self.decrqss(&data)).flatten();
                    self.reply(match value {
                        Some(value) => format!("\x1bP1$r{value}\x1b\\"),
                        None => "\x1bP0$r\x1b\\".to_owned(),
                    });
                }
                // Too many names to answer: ignore the request.
                DcsKind::Xtgettcap if self.dcs_overflow => {}
                DcsKind::Xtgettcap => self.xtgettcap(&data),
            }
        }
        // Keep the (small, capped) buffer for the next request.
        self.dcs_buf = data;
        self.dcs_buf.clear();
    }

    /// The DECRQSS answer for `setting`, with the setting's final
    /// characters: `0;1;31m`.
    fn decrqss(&self, setting: &[u8]) -> Option<String> {
        Some(match setting {
            b"m" => format!("{}m", self.sgr_report()),
            b"r" => format!("{};{}r", self.scroll_top + 1, self.scroll_bottom + 1),
            b"s" => format!("{};{}s", self.margin_left + 1, self.margin_right + 1),
            b" q" => {
                let style = self.shown_cursor_style();
                let n = match style.shape {
                    CursorShape::Block => 2,
                    CursorShape::Underline => 4,
                    CursorShape::Bar => 6,
                } - u8::from(style.blinking);
                format!("{n} q")
            }
            // Conformance level VT220, as in the DA1 reply (the VT400
            // rectangle and column operations are not implemented),
            // 7-bit controls.
            b"\"p" => "62;1\"p".to_owned(),
            // No character protection.
            b"\"q" => "0\"q".to_owned(),
            b"t" => format!("{}t", self.rows()),
            _ => return None,
        })
    }

    /// The current graphic rendition as SGR parameters, starting with 0.
    fn sgr_report(&self) -> String {
        let pen = &self.cursor.pen;
        let mut out = String::from("0");
        for (flag, code) in [
            (CellFlags::BOLD, "1"),
            (CellFlags::DIM, "2"),
            (CellFlags::ITALIC, "3"),
            (CellFlags::BLINK, "5"),
            (CellFlags::INVERSE, "7"),
            (CellFlags::HIDDEN, "8"),
            (CellFlags::STRIKETHROUGH, "9"),
            (CellFlags::OVERLINE, "53"),
        ] {
            if pen.flags.contains(flag) {
                out.push(';');
                out.push_str(code);
            }
        }
        match pen.underline {
            UnderlineStyle::None => {}
            UnderlineStyle::Single => out.push_str(";4"),
            UnderlineStyle::Double => out.push_str(";4:2"),
            UnderlineStyle::Curly => out.push_str(";4:3"),
            UnderlineStyle::Dotted => out.push_str(";4:4"),
            UnderlineStyle::Dashed => out.push_str(";4:5"),
        }
        push_color(&mut out, pen.fg, 30, 90, "38");
        push_color(&mut out, pen.bg, 40, 100, "48");
        if let Some(color) = pen.extra.as_deref().and_then(|e| e.underline_color) {
            let _ = match color {
                Color::Default => Ok(()),
                Color::Named(n) => write!(out, ";58:5:{}", n as u8),
                Color::Indexed(i) => write!(out, ";58:5:{i}"),
                Color::Rgb(Rgb { r, g, b }) => write!(out, ";58:2::{r}:{g}:{b}"),
            };
        }
        out
    }

    /// Answer XTGETTCAP for the hex-encoded, `;`-separated `names`.
    ///
    /// The reply never contains the received bytes: names are echoed
    /// re-encoded from what they decoded to, and a name that is not valid
    /// hex is answered without one (`DCS 0 + r ST`). Anything else would
    /// let printed text type into the shell (control characters such as
    /// CR reach the DCS data).
    fn xtgettcap(&mut self, names: &[u8]) {
        let osc52 = self.config.osc52_copy;
        let mut reply = String::new();
        for hex_name in names.split(|&b| b == b';').take(MAX_XTGETTCAP_NAMES) {
            let Some(name) = std::str::from_utf8(hex_name).ok().and_then(hex_decode) else {
                reply.push_str("\x1bP0+r\x1b\\");
                continue;
            };
            let found = CAPABILITIES
                .iter()
                .filter(|(cap, _)| osc52 || *cap != "Ms")
                .find(|(cap, _)| cap.as_bytes() == name.as_slice());
            // Only hex digits, in upper case.
            let hex_name = hex_encode(&name);
            match found {
                Some((_, Some(value))) => {
                    let value = hex_encode(value.as_bytes());
                    let _ = write!(reply, "\x1bP1+r{hex_name}={value}\x1b\\");
                }
                Some((_, None)) => {
                    let _ = write!(reply, "\x1bP1+r{hex_name}\x1b\\");
                }
                None => {
                    let _ = write!(reply, "\x1bP0+r{hex_name}\x1b\\");
                }
            }
        }
        if !reply.is_empty() {
            self.reply(reply);
        }
    }
}

/// Append the SGR parameters for colour `color`: `base + n` for the 8
/// standard colours, `bright + n` for the bright ones, `ext;5;n` or
/// `ext;2;r;g;b` otherwise.
fn push_color(out: &mut String, color: Color, base: u8, bright: u8, ext: &str) {
    let _ = match color {
        Color::Default => Ok(()),
        Color::Named(n) if (n as u8) < 8 => write!(out, ";{}", base + n as u8),
        Color::Named(n) => write!(out, ";{}", bright + n as u8 - 8),
        Color::Indexed(i) => write!(out, ";{ext};5;{i}"),
        Color::Rgb(Rgb { r, g, b }) => write!(out, ";{ext};2;{r};{g};{b}"),
    };
}

/// Decode a hex string (either case). `None` if malformed.
fn hex_decode(hex: &str) -> Option<Vec<u8>> {
    if hex.is_empty() || !hex.len().is_multiple_of(2) {
        return None;
    }
    hex.as_bytes()
        .chunks(2)
        .map(|pair| {
            let digit = |b: u8| char::from(b).to_digit(16);
            Some((digit(pair[0])? * 16 + digit(pair[1])?) as u8)
        })
        .collect()
}

/// Encode `bytes` as upper case hex.
fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(out, "{b:02X}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex() {
        assert_eq!(hex_decode("544e").as_deref(), Some(&b"TN"[..]));
        assert_eq!(hex_decode("544E").as_deref(), Some(&b"TN"[..]));
        assert_eq!(hex_decode("544"), None);
        assert_eq!(hex_decode("zz"), None);
        assert_eq!(hex_decode(""), None);
        assert_eq!(hex_encode(b"TN"), "544E");
    }
}
