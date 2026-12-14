//! Select graphic rendition (`CSI … m`): the pen's colours and attributes.
//!
//! Extended colours are accepted in both forms:
//!
//! - ITU T.416 sub-parameters: `38:5:n`, `38:2::r:g:b` (with an empty or
//!   explicit colour space id) and the common `38:2:r:g:b`.
//! - xterm's semicolon form, which consumes the following parameters:
//!   `38;5;n`, `38;2;r;g;b`.
//!
//! The same applies to 48 (background) and 58 (underline colour). Styled
//! underlines use `4:0`–`4:5` (<https://sw.kovidgoyal.net/kitty/underlines/>).

use std::sync::Arc;

use meltty_vt::{Param, Params};

use super::{Pen, Terminal};
use crate::cell::{CellFlags, UnderlineStyle};
use crate::color::{Color, NamedColor, Rgb};

/// Which colour an extended colour sequence sets.
#[derive(Clone, Copy)]
enum Target {
    Fg,
    Bg,
    Underline,
}

impl Terminal {
    /// Apply an SGR sequence to the pen.
    pub(crate) fn sgr(&mut self, params: &Params) {
        if params.is_empty() {
            self.cursor.pen.reset();
            return;
        }
        let pen = &mut self.cursor.pen;
        let mut iter = params.iter();
        while let Some(param) = iter.next() {
            let Some(code) = param.first() else {
                // An omitted parameter is 0 (`CSI ; 1 m`).
                pen.reset();
                continue;
            };
            match code {
                0 => pen.reset(),
                1 => pen.flags.insert(CellFlags::BOLD),
                2 => pen.flags.insert(CellFlags::DIM),
                3 => pen.flags.insert(CellFlags::ITALIC),
                4 => pen.underline = underline_style(&param),
                5 | 6 => pen.flags.insert(CellFlags::BLINK),
                7 => pen.flags.insert(CellFlags::INVERSE),
                8 => pen.flags.insert(CellFlags::HIDDEN),
                9 => pen.flags.insert(CellFlags::STRIKETHROUGH),
                21 => pen.underline = UnderlineStyle::Double,
                22 => pen.flags.remove(CellFlags::BOLD | CellFlags::DIM),
                23 => pen.flags.remove(CellFlags::ITALIC),
                24 => pen.underline = UnderlineStyle::None,
                25 => pen.flags.remove(CellFlags::BLINK),
                27 => pen.flags.remove(CellFlags::INVERSE),
                28 => pen.flags.remove(CellFlags::HIDDEN),
                29 => pen.flags.remove(CellFlags::STRIKETHROUGH),
                30..=37 => pen.fg = named(code - 30),
                38 => {
                    if let Some(c) = extended_color(&param, &mut iter) {
                        pen.set_color(Target::Fg, c);
                    }
                }
                39 => pen.fg = Color::Default,
                40..=47 => pen.bg = named(code - 40),
                48 => {
                    if let Some(c) = extended_color(&param, &mut iter) {
                        pen.set_color(Target::Bg, c);
                    }
                }
                49 => pen.bg = Color::Default,
                53 => pen.flags.insert(CellFlags::OVERLINE),
                55 => pen.flags.remove(CellFlags::OVERLINE),
                58 => {
                    if let Some(c) = extended_color(&param, &mut iter) {
                        pen.set_color(Target::Underline, c);
                    }
                }
                59 => pen.set_underline_color(None),
                90..=97 => pen.fg = named(code - 90 + 8),
                100..=107 => pen.bg = named(code - 100 + 8),
                _ => log::trace!("unhandled SGR {param:?}"),
            }
        }
    }
}

impl Pen {
    /// SGR 0: default colours, no attributes, no underline colour. The
    /// hyperlink is not an SGR attribute and is kept.
    pub(crate) fn reset(&mut self) {
        self.fg = Color::Default;
        self.bg = Color::Default;
        self.flags = CellFlags::empty();
        self.underline = UnderlineStyle::None;
        self.set_underline_color(None);
    }

    fn set_color(&mut self, target: Target, color: Color) {
        match target {
            Target::Fg => self.fg = color,
            Target::Bg => self.bg = color,
            Target::Underline => self.set_underline_color(Some(color)),
        }
    }

    /// Set the underline colour in the shared extra, dropping the extra
    /// when it becomes empty.
    pub(crate) fn set_underline_color(&mut self, color: Option<Color>) {
        if self.extra.as_deref().and_then(|e| e.underline_color) == color {
            return;
        }
        let extra = self.extra.get_or_insert_with(Default::default);
        Arc::make_mut(extra).underline_color = color;
        if extra.is_empty() {
            self.extra = None;
        }
    }
}

fn named(index: u16) -> Color {
    // `index` is below 16 by construction of the SGR ranges.
    NamedColor::from_index(index as u8).map_or(Color::Default, Color::Named)
}

/// `4` and `4:n`.
fn underline_style(param: &Param<'_>) -> UnderlineStyle {
    if !param.has_subparams() {
        return UnderlineStyle::Single;
    }
    match param.get(1).unwrap_or(0) {
        0 => UnderlineStyle::None,
        1 => UnderlineStyle::Single,
        2 => UnderlineStyle::Double,
        3 => UnderlineStyle::Curly,
        4 => UnderlineStyle::Dotted,
        5 => UnderlineStyle::Dashed,
        // Unknown styles fall back to a plain underline, like kitty.
        _ => UnderlineStyle::Single,
    }
}

/// Parse the colour of `38`/`48`/`58` from its sub-parameters, or from the
/// following parameters in the semicolon form (consuming them). `None`
/// for malformed sequences.
fn extended_color<'a>(
    param: &Param<'a>,
    rest: &mut impl Iterator<Item = Param<'a>>,
) -> Option<Color> {
    if param.has_subparams() {
        return match param.get(1)? {
            5 => indexed(param.get(2)),
            2 => {
                // `38:2:cs:r:g:b` (T.416, colour space id possibly empty)
                // or `38:2:r:g:b` (common in the wild).
                let first = if param.len() >= 6 || param.get(2).is_none() {
                    3
                } else {
                    2
                };
                rgb(param.get(first), param.get(first + 1), param.get(first + 2))
            }
            _ => None,
        };
    }
    match rest.next()?.first()? {
        5 => indexed(rest.next()?.first()),
        2 => {
            let r = rest.next()?.first();
            let g = rest.next()?.first();
            let b = rest.next()?.first();
            rgb(r, g, b)
        }
        _ => None,
    }
}

fn indexed(index: Option<u16>) -> Option<Color> {
    u8::try_from(index?).ok().map(Color::Indexed)
}

/// Missing components are 0 (`38:2::255::0`); values above 255 make the
/// colour invalid.
fn rgb(r: Option<u16>, g: Option<u16>, b: Option<u16>) -> Option<Color> {
    let c = |v: Option<u16>| u8::try_from(v.unwrap_or(0)).ok();
    Some(Color::Rgb(Rgb::new(c(r)?, c(g)?, c(b)?)))
}
