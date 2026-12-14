//! Device control strings (`ESC P params intermediates final data ESC \`).
//!
//! The parser streams the data: [`dcs_hook`] starts a string,
//! [`dcs_put`] receives arbitrary chunks (possibly megabytes for sixel,
//! so never buffer without a cap), [`dcs_unhook`] ends it. Handled:
//!
//! - DECRQSS (`DCS $ q setting ST`): request a setting; answered with
//!   `DCS 1 $ r value setting ST`, or `DCS 0 $ r ST` for settings meltty
//!   does not report.
//!
//! Sixel (`DCS … q`) is an extension point for the graphics phase.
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
/// The DCS being received.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum DcsKind {
    /// None, or one that is ignored.
    #[default]
    Ignore,
    /// DECRQSS.
    Decrqss,
}

impl Terminal {
    /// A DCS starts.
    pub(crate) fn dcs_hook(&mut self, params: &Params, intermediates: &[u8], action: u8) {
        self.dcs_buf.clear();
        self.dcs_overflow = false;
        self.dcs_kind = match (intermediates, action) {
            (b"$", b'q') => DcsKind::Decrqss,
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
        if !aborted {
            match kind {
                DcsKind::Ignore => {}
                DcsKind::Decrqss => {
                    let value = (!self.dcs_overflow).then(|| self.decrqss(&data)).flatten();
                    self.reply(match value {
                        Some(value) => format!("\x1bP1$r{value}\x1b\\"),
                        None => "\x1bP0$r\x1b\\".to_owned(),
                    });
                }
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
                let style = self.cursor_style;
                let n = match style.shape {
                    CursorShape::Block => 2,
                    CursorShape::Underline => 4,
                    CursorShape::Bar => 6,
                } - u8::from(style.blinking);
                format!("{n} q")
            }
            // Conformance level VT500, 7-bit controls.
            b"\"p" => "65;1\"p".to_owned(),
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
