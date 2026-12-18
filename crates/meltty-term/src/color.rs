//! Colours: what a cell refers to ([`Color`]) and the palette that turns
//! references into RGB ([`Palette`]).

use std::fmt;

use crate::cell::{CellFlags, CellRef};

mod x11_names;

/// A 24-bit RGB colour.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rgb {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
}

impl Rgb {
    /// A colour from its components.
    pub const fn new(r: u8, g: u8, b: u8) -> Rgb {
        Rgb { r, g, b }
    }

    /// A colour from `0xRRGGBB`.
    pub const fn from_hex(hex: u32) -> Rgb {
        Rgb {
            r: (hex >> 16) as u8,
            g: (hex >> 8) as u8,
            b: hex as u8,
        }
    }

    /// Linear interpolation towards `other`: `t = 0` is `self`, `t = 1` is
    /// `other`.
    pub fn mix(self, other: Rgb, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        let lerp = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
        Rgb {
            r: lerp(self.r, other.r),
            g: lerp(self.g, other.g),
            b: lerp(self.b, other.b),
        }
    }
}

impl Rgb {
    /// Parse an X11 colour specification, as used by xterm's colour
    /// OSCs (`XParseColor`):
    ///
    /// - `rgb:R/G/B` with 1–4 hex digits per component, scaled to the
    ///   full range (`rgb:f/8/0` is `#ff8800`),
    /// - `#RGB`, `#RRGGBB`, `#RRRGGGBBB` and `#RRRRGGGGBBBB`, where the
    ///   digits are the most significant bits (`#f80` is `#f08000`),
    /// - `rgbi:R/G/B` with floating point intensities from 0 to 1,
    /// - a colour name from X11's `rgb.txt`, ignoring case and spaces
    ///   (`red`, `DarkSlateGray`, `light goldenrod`, `SteelBlue4`,
    ///   `gray50`), with X11's values (`gray` is `#bebebe`).
    pub fn from_x11_spec(spec: &str) -> Option<Rgb> {
        let spec = spec.trim();
        if let Some(hex) = spec.strip_prefix('#') {
            return parse_sharp(hex);
        }
        let Some((kind, rest)) = spec.split_once(':') else {
            return x11_names::lookup(spec);
        };
        let mut parts = rest.split('/');
        let (r, g, b) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() {
            return None;
        }
        match kind.to_ascii_lowercase().as_str() {
            "rgb" => Some(Rgb::new(scaled_hex(r)?, scaled_hex(g)?, scaled_hex(b)?)),
            "rgbi" => Some(Rgb::new(intensity(r)?, intensity(g)?, intensity(b)?)),
            _ => None,
        }
    }

    /// The colour as `rgb:rrrr/gggg/bbbb` with 16-bit components, the
    /// form xterm uses in colour query replies.
    pub fn to_x11_spec(self) -> String {
        let c = |v: u8| u16::from(v) * 0x101;
        format!("rgb:{:04x}/{:04x}/{:04x}", c(self.r), c(self.g), c(self.b))
    }
}

/// `R/G/B` component of 1–4 hex digits, scaled to 0–255 with rounding.
fn scaled_hex(digits: &str) -> Option<u8> {
    if digits.is_empty() || digits.len() > 4 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(digits, 16).ok()?;
    let max = (1u32 << (4 * digits.len())) - 1;
    u8::try_from((v * 255 + max / 2) / max).ok()
}

/// `#` form: equal-length hex groups whose digits are the high bits.
fn parse_sharp(hex: &str) -> Option<Rgb> {
    let n = hex.len() / 3;
    if !(1..=4).contains(&n) || hex.len() != n * 3 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let group = |i: usize| -> Option<u8> {
        let v = u32::from_str_radix(&hex[i * n..(i + 1) * n], 16).ok()?;
        // Left-align to 16 bits and keep the high byte.
        u8::try_from((v << (16 - 4 * n)) >> 8).ok()
    };
    Some(Rgb::new(group(0)?, group(1)?, group(2)?))
}

/// `rgbi:` component: a float from 0 to 1.
fn intensity(s: &str) -> Option<u8> {
    let v: f32 = s.parse().ok()?;
    (0.0..=1.0).contains(&v).then(|| (v * 255.0).round() as u8)
}

impl fmt::Debug for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

/// The 16 ANSI colours, as set by SGR 30–37, 40–47, 90–97 and 100–107.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
#[allow(missing_docs)]
pub enum NamedColor {
    Black = 0,
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
    White,
    BrightBlack,
    BrightRed,
    BrightGreen,
    BrightYellow,
    BrightBlue,
    BrightMagenta,
    BrightCyan,
    BrightWhite,
}

impl NamedColor {
    const ALL: [NamedColor; 16] = [
        NamedColor::Black,
        NamedColor::Red,
        NamedColor::Green,
        NamedColor::Yellow,
        NamedColor::Blue,
        NamedColor::Magenta,
        NamedColor::Cyan,
        NamedColor::White,
        NamedColor::BrightBlack,
        NamedColor::BrightRed,
        NamedColor::BrightGreen,
        NamedColor::BrightYellow,
        NamedColor::BrightBlue,
        NamedColor::BrightMagenta,
        NamedColor::BrightCyan,
        NamedColor::BrightWhite,
    ];

    /// Palette index (0–15).
    pub const fn index(self) -> u8 {
        self as u8
    }

    /// The colour with palette index `index`, if it is below 16.
    pub fn from_index(index: u8) -> Option<NamedColor> {
        NamedColor::ALL.get(usize::from(index)).copied()
    }
}

/// A cell's colour reference: resolved to RGB through a [`Palette`] at
/// render time, so palette changes recolour existing text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Color {
    /// The default foreground or background (SGR 39/49).
    #[default]
    Default,
    /// One of the 16 ANSI colours.
    Named(NamedColor),
    /// A 256-colour palette index (`38;5;n`).
    Indexed(u8),
    /// Direct colour (`38;2;r;g;b`).
    Rgb(Rgb),
}

/// The colours a terminal draws with: 256 indexed colours plus the
/// default foreground, background and cursor colours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    /// Indexed colours. 0–15 are the ANSI colours; 16–255 are usually the
    /// standard 6×6×6 cube and grey ramp ([`Palette::standard_color`]).
    pub colors: [Rgb; 256],
    /// Default foreground.
    pub foreground: Rgb,
    /// Default background.
    pub background: Rgb,
    /// Cursor colour; `None` draws the cursor in the foreground colour of
    /// the cell under it.
    pub cursor: Option<Rgb>,
    /// Colour of the text under a block cursor; `None` uses the background
    /// colour of the cell.
    pub cursor_text: Option<Rgb>,
    /// Background of selected text (OSC 17); `None` lets the painter
    /// choose (for example the cell colours swapped).
    pub selection_background: Option<Rgb>,
    /// Foreground of selected text (OSC 19); `None` keeps the text
    /// colour.
    pub selection_foreground: Option<Rgb>,
}

/// meltty's default 16 colours (dark theme).
const DEFAULT_BASE16: [u32; 16] = [
    0x181818, 0xac4242, 0x90a959, 0xf4bf75, 0x6a9fb5, 0xaa759f, 0x75b5aa, 0xd8d8d8, //
    0x6b6b6b, 0xc55555, 0xaac474, 0xfeca88, 0x82b8c8, 0xc28cb8, 0x93d3c3, 0xf8f8f8,
];
const DEFAULT_FOREGROUND: Rgb = Rgb::from_hex(0xd8d8d8);
const DEFAULT_BACKGROUND: Rgb = Rgb::from_hex(0x181818);

impl Palette {
    /// A palette from 16 base colours and default foreground/background;
    /// indices 16–255 get the standard xterm values.
    pub fn from_base16(base: [Rgb; 16], foreground: Rgb, background: Rgb) -> Palette {
        let mut colors = [Rgb::default(); 256];
        colors[..16].copy_from_slice(&base);
        for (i, slot) in colors.iter_mut().enumerate().skip(16) {
            *slot = Palette::standard_color(i as u8);
        }
        Palette {
            colors,
            foreground,
            background,
            cursor: None,
            cursor_text: None,
            selection_background: None,
            selection_foreground: None,
        }
    }

    /// The standard xterm value of indexed colour `index` for indices
    /// 16–255: a 6×6×6 colour cube (levels 0, 95, 135, 175, 215, 255)
    /// followed by a 24-step grey ramp (8, 18, …, 238). Indices below 16
    /// return the xterm default ANSI colours.
    pub fn standard_color(index: u8) -> Rgb {
        const XTERM16: [u32; 16] = [
            0x000000, 0xcd0000, 0x00cd00, 0xcdcd00, 0x0000ee, 0xcd00cd, 0x00cdcd, 0xe5e5e5,
            0x7f7f7f, 0xff0000, 0x00ff00, 0xffff00, 0x5c5cff, 0xff00ff, 0x00ffff, 0xffffff,
        ];
        match index {
            0..=15 => Rgb::from_hex(XTERM16[usize::from(index)]),
            16..=231 => {
                let i = index - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                Rgb::new(level(i / 36), level((i / 6) % 6), level(i % 6))
            }
            232..=255 => {
                let v = 8 + (index - 232) * 10;
                Rgb::new(v, v, v)
            }
        }
    }

    /// Indexed colour `index`.
    pub fn color(&self, index: u8) -> Rgb {
        self.colors[usize::from(index)]
    }

    /// Resolve `color` used as a foreground.
    pub fn fg(&self, color: Color) -> Rgb {
        self.resolve(color, self.foreground)
    }

    /// Resolve `color` used as a background.
    pub fn bg(&self, color: Color) -> Rgb {
        self.resolve(color, self.background)
    }

    /// Resolve `color`, with `default` for [`Color::Default`].
    pub fn resolve(&self, color: Color, default: Rgb) -> Rgb {
        match color {
            Color::Default => default,
            Color::Named(n) => self.colors[usize::from(n.index())],
            Color::Indexed(i) => self.colors[usize::from(i)],
            Color::Rgb(rgb) => rgb,
        }
    }

    /// The default foreground and background, swapped in reverse video
    /// mode (DECSCNM).
    pub fn defaults(&self, reverse_video: bool) -> (Rgb, Rgb) {
        if reverse_video {
            (self.background, self.foreground)
        } else {
            (self.foreground, self.background)
        }
    }

    /// The colours `cell` is drawn with.
    ///
    /// - Default colours come from [`defaults`](Palette::defaults), so
    ///   reverse video swaps them (explicit colours are kept, like xterm).
    /// - INVERSE swaps the cell's foreground and background.
    /// - DIM blends the foreground halfway towards the background.
    /// - HIDDEN draws the text and its decorations in the background
    ///   colour.
    /// - The underline colour (SGR 58) defaults to the text colour.
    pub fn cell_colors(&self, cell: CellRef<'_>, reverse_video: bool) -> CellColors {
        let (default_fg, default_bg) = self.defaults(reverse_video);
        let mut fg = self.resolve(cell.fg, default_fg);
        let mut bg = self.resolve(cell.bg, default_bg);
        let mut is_default_bg = cell.bg == Color::Default;
        if cell.flags.contains(CellFlags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
            is_default_bg = false;
        }
        if cell.flags.contains(CellFlags::DIM) {
            fg = fg.mix(bg, DIM_BLEND);
        }
        let mut underline = cell.underline_color().map_or(fg, |c| self.resolve(c, fg));
        if cell.flags.contains(CellFlags::HIDDEN) {
            fg = bg;
            underline = bg;
        }
        CellColors {
            fg,
            bg,
            is_default_bg,
            underline,
        }
    }
}

/// How far DIM text is blended towards its background (0 = not at all,
/// 1 = invisible).
const DIM_BLEND: f32 = 0.5;

/// The resolved colours of one cell (see [`Palette::cell_colors`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CellColors {
    /// Text colour (also strikethrough and overline).
    pub fg: Rgb,
    /// Background colour.
    pub bg: Rgb,
    /// `bg` is the terminal's default background: the painter can skip
    /// the cell's background (and apply window opacity instead).
    pub is_default_bg: bool,
    /// Underline colour.
    pub underline: Rgb,
}

impl Default for Palette {
    fn default() -> Palette {
        Palette::from_base16(
            DEFAULT_BASE16.map(Rgb::from_hex),
            DEFAULT_FOREGROUND,
            DEFAULT_BACKGROUND,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell::{Cell, OwnedCell};

    #[test]
    fn color_is_four_bytes() {
        assert_eq!(std::mem::size_of::<Color>(), 4);
    }

    #[test]
    fn hex_roundtrip() {
        assert_eq!(Rgb::from_hex(0x123456), Rgb::new(0x12, 0x34, 0x56));
        assert_eq!(format!("{:?}", Rgb::new(1, 2, 255)), "#0102ff");
    }

    #[test]
    fn x11_rgb_specs() {
        let spec = |s: &str| Rgb::from_x11_spec(s);
        assert_eq!(spec("rgb:ff/80/00"), Some(Rgb::new(255, 128, 0)));
        assert_eq!(spec("rgb:f/8/0"), Some(Rgb::new(255, 136, 0)));
        assert_eq!(spec("rgb:fff/800/000"), Some(Rgb::new(255, 128, 0)));
        assert_eq!(spec("rgb:ffff/8000/0000"), Some(Rgb::new(255, 128, 0)));
        assert_eq!(spec("RGB:FF/80/00"), Some(Rgb::new(255, 128, 0)));
        assert_eq!(spec("rgb:1/22/333"), Some(Rgb::new(17, 34, 51)));
        assert_eq!(spec("rgb:ff/80"), None);
        assert_eq!(spec("rgb:ff/80/00/00"), None);
        assert_eq!(spec("rgb:fffff/0/0"), None);
        assert_eq!(spec("rgb:/0/0"), None);
        assert_eq!(spec("rgb:gg/0/0"), None);
        assert_eq!(spec("rgb:-1/0/0"), None);
        assert_eq!(spec("rgb:+1/0/0"), None);
    }

    #[test]
    fn x11_sharp_specs() {
        let spec = |s: &str| Rgb::from_x11_spec(s);
        assert_eq!(spec("#f80"), Some(Rgb::new(0xf0, 0x80, 0x00)));
        assert_eq!(spec("#ff8000"), Some(Rgb::new(255, 128, 0)));
        assert_eq!(spec("#fff888000"), Some(Rgb::new(255, 136, 0)));
        assert_eq!(spec("#ffff88880000"), Some(Rgb::new(255, 136, 0)));
        assert_eq!(spec("#ff800"), None);
        assert_eq!(spec("#"), None);
        assert_eq!(spec("#ggg"), None);
        assert_eq!(spec("#+f+f+f"), None);
    }

    #[test]
    fn x11_rgbi_and_garbage() {
        let spec = |s: &str| Rgb::from_x11_spec(s);
        assert_eq!(spec("rgbi:1/0.5/0"), Some(Rgb::new(255, 128, 0)));
        assert_eq!(spec("rgbi:2/0/0"), None);
        assert_eq!(spec("rgbi:nan/0/0"), None);
        assert_eq!(spec("notacolour"), None);
        assert_eq!(spec(""), None);
        assert_eq!(spec("cmyk:0/0/0"), None);
    }

    #[test]
    fn x11_colour_names() {
        let spec = |s: &str| Rgb::from_x11_spec(s);
        assert_eq!(spec("red"), Some(Rgb::new(255, 0, 0)));
        assert_eq!(spec(" Dark Slate Gray "), Some(Rgb::new(47, 79, 79)));
        assert_eq!(spec("gray50"), Some(Rgb::new(127, 127, 127)));
        assert_eq!(spec("red:"), None, "a name is not a colour space");
    }

    #[test]
    fn x11_reply_form() {
        assert_eq!(Rgb::new(255, 128, 0).to_x11_spec(), "rgb:ffff/8080/0000");
        for v in [0u8, 1, 127, 128, 254, 255] {
            let c = Rgb::new(v, v, v);
            assert_eq!(Rgb::from_x11_spec(&c.to_x11_spec()), Some(c));
        }
    }

    #[test]
    fn standard_cube_and_greys() {
        assert_eq!(Palette::standard_color(16), Rgb::new(0, 0, 0));
        assert_eq!(Palette::standard_color(21), Rgb::new(0, 0, 255));
        assert_eq!(Palette::standard_color(196), Rgb::new(255, 0, 0));
        assert_eq!(Palette::standard_color(231), Rgb::new(255, 255, 255));
        assert_eq!(Palette::standard_color(67), Rgb::new(95, 135, 175));
        assert_eq!(Palette::standard_color(232), Rgb::new(8, 8, 8));
        assert_eq!(Palette::standard_color(255), Rgb::new(238, 238, 238));
    }

    #[test]
    fn from_base16_derives_the_rest() {
        let base = [Rgb::new(1, 1, 1); 16];
        let p = Palette::from_base16(base, Rgb::new(2, 2, 2), Rgb::new(3, 3, 3));
        assert_eq!(p.color(15), Rgb::new(1, 1, 1));
        assert_eq!(p.color(16), Palette::standard_color(16));
        assert_eq!(p.color(255), Palette::standard_color(255));
    }

    #[test]
    fn resolve() {
        let p = Palette::default();
        assert_eq!(p.fg(Color::Default), p.foreground);
        assert_eq!(p.bg(Color::Default), p.background);
        assert_eq!(p.fg(Color::Named(NamedColor::Red)), p.color(1));
        assert_eq!(p.fg(Color::Indexed(200)), p.color(200));
        assert_eq!(p.bg(Color::Rgb(Rgb::new(9, 8, 7))), Rgb::new(9, 8, 7));
    }

    #[test]
    fn named_index_roundtrip() {
        for i in 0..16 {
            assert_eq!(NamedColor::from_index(i).map(NamedColor::index), Some(i));
        }
        assert_eq!(NamedColor::from_index(16), None);
    }

    fn cell(fg: Color, bg: Color, flags: CellFlags) -> OwnedCell {
        OwnedCell::from(Cell {
            c: 'x',
            fg,
            bg,
            flags,
            ..Cell::default()
        })
    }

    #[test]
    fn cell_colors_plain() {
        let p = Palette::default();
        let c = p.cell_colors(OwnedCell::default().as_cell_ref(), false);
        assert_eq!(
            (c.fg, c.bg, c.underline),
            (p.foreground, p.background, p.foreground)
        );
        assert!(c.is_default_bg);
        let red = Color::Named(NamedColor::Red);
        let c = p.cell_colors(
            cell(red, Color::Indexed(200), CellFlags::empty()).as_cell_ref(),
            false,
        );
        assert_eq!((c.fg, c.bg), (p.color(1), p.color(200)));
        assert!(!c.is_default_bg);
    }

    #[test]
    fn cell_colors_inverse_and_reverse_video() {
        let p = Palette::default();
        let c = p.cell_colors(
            cell(Color::Default, Color::Default, CellFlags::INVERSE).as_cell_ref(),
            false,
        );
        assert_eq!((c.fg, c.bg), (p.background, p.foreground));
        assert!(!c.is_default_bg);
        let c = p.cell_colors(OwnedCell::default().as_cell_ref(), true);
        assert_eq!((c.fg, c.bg), (p.background, p.foreground));
        assert!(c.is_default_bg, "the default background, reversed");
        let blue = Color::Rgb(Rgb::new(0, 0, 255));
        let c = p.cell_colors(
            cell(blue, Color::Default, CellFlags::empty()).as_cell_ref(),
            true,
        );
        assert_eq!(c.fg, Rgb::new(0, 0, 255), "explicit colours are kept");
        let c = p.cell_colors(
            cell(blue, Color::Default, CellFlags::INVERSE).as_cell_ref(),
            true,
        );
        assert_eq!((c.fg, c.bg), (p.foreground, Rgb::new(0, 0, 255)));
    }

    #[test]
    fn cell_colors_dim_and_hidden() {
        let p = Palette::default();
        let white = Color::Rgb(Rgb::new(200, 200, 200));
        let black = Color::Rgb(Rgb::new(0, 0, 0));
        let c = p.cell_colors(cell(white, black, CellFlags::DIM).as_cell_ref(), false);
        assert_eq!(c.fg, Rgb::new(100, 100, 100));
        let c = p.cell_colors(cell(white, black, CellFlags::HIDDEN).as_cell_ref(), false);
        assert_eq!((c.fg, c.underline), (c.bg, c.bg));
    }

    #[test]
    fn cell_colors_underline() {
        let p = Palette::default();
        let mut c = cell(Color::Indexed(3), Color::Default, CellFlags::empty());
        c.extra_mut().underline_color = Some(Color::Indexed(5));
        assert_eq!(p.cell_colors(c.as_cell_ref(), false).underline, p.color(5));
        c.extra_mut().underline_color = None;
        assert_eq!(p.cell_colors(c.as_cell_ref(), false).underline, p.color(3));
    }

    #[test]
    fn mix() {
        let a = Rgb::new(0, 0, 0);
        let b = Rgb::new(200, 100, 50);
        assert_eq!(a.mix(b, 0.0), a);
        assert_eq!(a.mix(b, 1.0), b);
        assert_eq!(a.mix(b, 0.5), Rgb::new(100, 50, 25));
    }
}
