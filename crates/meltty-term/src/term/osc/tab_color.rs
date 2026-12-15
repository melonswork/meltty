//! Tab colours (iTerm2, <https://iterm2.com/documentation-escape-codes.html>):
//!
//! - `OSC 6 ; 1 ; bg ; red|green|blue ; brightness ; N ST` sets one
//!   component (0–255) of the colour of the tab showing this terminal.
//!   The other components keep their values (black if there was no
//!   colour), as in iTerm2, so three sequences set a colour.
//! - `OSC 6 ; 1 ; bg ; * ; default ST` removes the colour.
//! - `OSC 1337 ; SetColors=tab=VALUE ST` sets it at once: `RGB` or
//!   `RRGGBB` hex, optionally after a colour space (`srgb:`, `rgb:`,
//!   `p3:`; P3 is taken as sRGB), `i:N` for palette entry `N`, or
//!   `default` to remove it.
//!
//! Every change queues [`TermEvent::TabColorChanged`]. The colour belongs
//! to the session, not the screen: a reset keeps it, like the working
//! directory. Xterm's own `OSC 6 ; c ; f` (colour modes of bold and
//! underline) is not supported and ignored.

use super::parse_decimal;
use crate::color::Rgb;
use crate::event::TermEvent;
use crate::term::Terminal;

impl Terminal {
    /// OSC 6.
    pub(super) fn osc_tab_color(&mut self, rest: &[u8]) {
        let mut parts = rest.split(|&b| b == b';');
        if parts.next() != Some(b"1") || parts.next() != Some(b"bg") {
            log::trace!("unhandled OSC 6");
            return;
        }
        let (component, rest) = (parts.next(), parts.next());
        let value = parts.next();
        let current = self.tab_color.unwrap_or_default();
        let color = match (component, rest, value, parts.next()) {
            (Some(b"*"), Some(b"default"), None, None) => None,
            (Some(component), Some(b"brightness"), Some(value), None) => {
                let Some(value) = parse_decimal(value) else {
                    return;
                };
                let value = value.min(255) as u8;
                Some(match component {
                    b"red" => Rgb {
                        r: value,
                        ..current
                    },
                    b"green" => Rgb {
                        g: value,
                        ..current
                    },
                    b"blue" => Rgb {
                        b: value,
                        ..current
                    },
                    _ => return,
                })
            }
            _ => return,
        };
        self.set_tab_color(color);
    }

    /// The value of OSC 1337 `SetColors=tab=VALUE`.
    pub(super) fn iterm_tab_color(&mut self, value: &[u8]) {
        if value == b"default" {
            self.set_tab_color(None);
        } else if let Some(color) = self.parse_iterm_color(value) {
            self.set_tab_color(Some(color));
        }
    }

    /// An iTerm2 colour value: `[cs:]RGB`, `[cs:]RRGGBB` or `i:N`.
    fn parse_iterm_color(&self, value: &[u8]) -> Option<Rgb> {
        let value = std::str::from_utf8(value).ok()?;
        let hex = match value.split_once(':') {
            Some(("i", index)) => {
                let index = parse_decimal(index.as_bytes())?;
                return Some(self.palette.color(u8::try_from(index).ok()?));
            }
            Some(("srgb" | "rgb" | "p3", hex)) => hex,
            Some(_) => return None,
            None => value,
        };
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let digit = |i: usize| u8::from_str_radix(&hex[i..=i], 16).ok();
        match hex.len() {
            3 => Some(Rgb::new(digit(0)? * 17, digit(1)? * 17, digit(2)? * 17)),
            6 => {
                let n = u32::from_str_radix(hex, 16).ok()?;
                Some(Rgb::from_hex(n))
            }
            _ => None,
        }
    }

    /// Change the tab colour, telling the owner if it changed.
    fn set_tab_color(&mut self, color: Option<Rgb>) {
        if color != self.tab_color {
            self.tab_color = color;
            self.push_event(TermEvent::TabColorChanged(color));
        }
    }

    /// The colour an application gave the tab showing this terminal
    /// (OSC 6, OSC 1337 `SetColors=tab=`), if any.
    pub fn tab_color(&self) -> Option<Rgb> {
        self.tab_color
    }
}
