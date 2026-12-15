//! Colour OSCs: the 256-colour palette (OSC 4, 104) and xterm's dynamic
//! colours (OSC 10–19, 110–119): default foreground (10), background
//! (11), cursor (12), selection background (17) and foreground (19). The
//! pointer and Tektronix colours (13–16, 18) are not supported.
//!
//! Colours are X11 specifications, names included
//! ([`Rgb::from_x11_spec`]); `?` queries the current value, answered as
//! `rgb:rrrr/gggg/bbbb`. Every change damages the whole screen (cells
//! refer to palette entries) and queues one [`TermEvent::ColorsChanged`].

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

    /// OSC 10–19: `Ps ; spec [; spec …]` sets or queries dynamic colour
    /// `Ps`, then `Ps + 1` and so on, like xterm.
    pub(super) fn osc_dynamic_colors(&mut self, first: u32, rest: &[u8], terminator: Terminator) {
        let Ok(text) = std::str::from_utf8(rest) else {
            return;
        };
        let mut changed = false;
        for (code, spec) in (first..20).zip(text.split(';')) {
            let Some(color) = DynamicColor::from_code(code) else {
                continue;
            };
            if spec == "?" {
                let rgb = self.dynamic_color(color);
                self.reply(format!(
                    "\x1b]{code};{}{}",
                    rgb.to_x11_spec(),
                    terminator.as_str()
                ));
            } else if let Some(rgb) = Rgb::from_x11_spec(spec) {
                changed |= self.set_dynamic_color(color, Some(rgb));
            }
        }
        if changed {
            self.colors_changed();
        }
    }

    /// OSC 110–119: reset dynamic colour `code - 100` to the configured
    /// value.
    pub(super) fn osc_reset_dynamic_color(&mut self, code: u32) {
        let Some(color) = DynamicColor::from_code(code - 100) else {
            return;
        };
        let config = &self.config.palette;
        let value = match color {
            DynamicColor::Foreground => Some(config.foreground),
            DynamicColor::Background => Some(config.background),
            DynamicColor::Cursor => config.cursor,
            DynamicColor::SelectionBackground => config.selection_background,
            DynamicColor::SelectionForeground => config.selection_foreground,
        };
        if self.set_dynamic_color(color, value) {
            self.colors_changed();
        }
    }

    /// The current value of a dynamic colour; unset optional colours
    /// report what they fall back to.
    fn dynamic_color(&self, color: DynamicColor) -> Rgb {
        let p = &self.palette;
        match color {
            DynamicColor::Foreground => p.foreground,
            DynamicColor::Background => p.background,
            DynamicColor::Cursor => p.cursor.unwrap_or(p.foreground),
            DynamicColor::SelectionBackground => p.selection_background.unwrap_or(p.foreground),
            DynamicColor::SelectionForeground => p.selection_foreground.unwrap_or(p.background),
        }
    }

    /// Set a dynamic colour; `None` unsets an optional one (the default
    /// colours are never `None`). Returns `true` if it changed.
    fn set_dynamic_color(&mut self, color: DynamicColor, value: Option<Rgb>) -> bool {
        let p = &mut self.palette;
        match color {
            DynamicColor::Foreground => value.is_some_and(|v| replace(&mut p.foreground, v)),
            DynamicColor::Background => value.is_some_and(|v| replace(&mut p.background, v)),
            DynamicColor::Cursor => replace(&mut p.cursor, value),
            DynamicColor::SelectionBackground => replace(&mut p.selection_background, value),
            DynamicColor::SelectionForeground => replace(&mut p.selection_foreground, value),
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

/// The xterm dynamic colours meltty supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DynamicColor {
    Foreground,
    Background,
    Cursor,
    SelectionBackground,
    SelectionForeground,
}

impl DynamicColor {
    fn from_code(code: u32) -> Option<DynamicColor> {
        Some(match code {
            10 => DynamicColor::Foreground,
            11 => DynamicColor::Background,
            12 => DynamicColor::Cursor,
            17 => DynamicColor::SelectionBackground,
            19 => DynamicColor::SelectionForeground,
            _ => return None,
        })
    }
}
