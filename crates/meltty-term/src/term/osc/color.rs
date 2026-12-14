//! Colour OSCs: the 256-colour palette (OSC 4, 104).
//!
//! Colours are X11 specifications ([`Rgb::from_x11_spec`]); `?` queries
//! the current value, answered as `rgb:rrrr/gggg/bbbb`. Every change
//! damages the whole screen (cells refer to palette entries) and queues
//! one [`TermEvent::ColorsChanged`].

use super::parse_decimal;
use crate::color::Rgb;
use crate::event::{TermEvent, Terminator};
use crate::term::Terminal;

impl Terminal {
    /// OSC 4: `4 ; index ; spec [; index ; spec …]`. Malformed pairs are
    /// skipped.
    pub(super) fn osc_palette(&mut self, rest: &[u8], terminator: Terminator) {
        let Ok(text) = std::str::from_utf8(rest) else {
            return;
        };
        let mut changed = false;
        let mut parts = text.split(';');
        while let (Some(index), Some(spec)) = (parts.next(), parts.next()) {
            let Some(index) = parse_decimal(index.as_bytes()).and_then(|i| u8::try_from(i).ok())
            else {
                continue;
            };
            if spec == "?" {
                let rgb = self.palette.color(index);
                self.reply(format!(
                    "\x1b]4;{index};{}{}",
                    rgb.to_x11_spec(),
                    terminator.as_str()
                ));
            } else if let Some(rgb) = Rgb::from_x11_spec(spec) {
                changed |= replace(&mut self.palette.colors[usize::from(index)], rgb);
            }
        }
        if changed {
            self.colors_changed();
        }
    }

    /// OSC 104: reset the listed palette entries (all without a list) to
    /// the configured colours.
    pub(super) fn osc_reset_palette(&mut self, rest: &[u8]) {
        let mut changed = false;
        if rest.is_empty() {
            changed = self.palette.colors != self.config.palette.colors;
            self.palette.colors = self.config.palette.colors;
        } else {
            for index in rest.split(|&b| b == b';') {
                if let Some(i) = parse_decimal(index).and_then(|i| u8::try_from(i).ok()) {
                    let i = usize::from(i);
                    changed |= replace(&mut self.palette.colors[i], self.config.palette.colors[i]);
                }
            }
        }
        if changed {
            self.colors_changed();
        }
    }

    /// The palette changed: redraw everything and tell the owner.
    pub(crate) fn colors_changed(&mut self) {
        self.damage_epoch += 1;
        self.push_event(TermEvent::ColorsChanged);
    }
}

/// Store `new` in `slot`; `true` if that changed it.
fn replace<T: PartialEq>(slot: &mut T, new: T) -> bool {
    if *slot == new {
        false
    } else {
        *slot = new;
        true
    }
}
