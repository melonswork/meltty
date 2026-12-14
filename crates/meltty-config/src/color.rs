//! RGB colours as written in the config: `"#rrggbb"` or `"#rgb"`.

use std::fmt;
use std::str::FromStr;

use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};

/// An sRGB colour with 8 bits per channel.
///
/// Written in the config as `"#rrggbb"` or the short form `"#rgb"`
/// (`"#f80"` is `"#ff8800"`), case-insensitive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rgb {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
}

impl Rgb {
    /// A colour from its channels.
    pub const fn new(r: u8, g: u8, b: u8) -> Rgb {
        Rgb { r, g, b }
    }

    /// A colour from a `0xRRGGBB` integer (the top byte is ignored).
    pub const fn from_hex(hex: u32) -> Rgb {
        Rgb {
            r: (hex >> 16) as u8,
            g: (hex >> 8) as u8,
            b: hex as u8,
        }
    }

    /// The colour as a `0xRRGGBB` integer.
    pub const fn to_hex(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | self.b as u32
    }

    /// Channels scaled to `0.0..=1.0`, still sRGB-encoded (not linear).
    pub fn to_f32(self) -> [f32; 3] {
        [
            f32::from(self.r) / 255.0,
            f32::from(self.g) / 255.0,
            f32::from(self.b) / 255.0,
        ]
    }

    /// Linear interpolation towards `other` in sRGB space: `t = 0.0` is
    /// `self`, `t = 1.0` is `other`. `t` is clamped to `0.0..=1.0`.
    pub fn mix(self, other: Rgb, t: f32) -> Rgb {
        let t = if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) };
        let lerp = |a: u8, b: u8| {
            let v = f32::from(a) + (f32::from(b) - f32::from(a)) * t;
            v.round().clamp(0.0, 255.0) as u8
        };
        Rgb::new(
            lerp(self.r, other.r),
            lerp(self.g, other.g),
            lerp(self.b, other.b),
        )
    }

    /// WCAG 2 relative luminance, `0.0` (black) to `1.0` (white).
    pub fn relative_luminance(self) -> f64 {
        fn linear(c: u8) -> f64 {
            let c = f64::from(c) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * linear(self.r) + 0.7152 * linear(self.g) + 0.0722 * linear(self.b)
    }

    /// WCAG 2 contrast ratio between two colours, `1.0` to `21.0`.
    pub fn contrast_ratio(self, other: Rgb) -> f64 {
        let (a, b) = (self.relative_luminance(), other.relative_luminance());
        let (hi, lo) = if a >= b { (a, b) } else { (b, a) };
        (hi + 0.05) / (lo + 0.05)
    }
}

impl fmt::Display for Rgb {
    /// Formats as `#rrggbb` (lowercase).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

/// Error from parsing an [`Rgb`] colour.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid colour `{0}`, expected `#rrggbb` or `#rgb`")]
pub struct ParseColorError(pub String);

impl FromStr for Rgb {
    type Err = ParseColorError;

    fn from_str(s: &str) -> Result<Rgb, ParseColorError> {
        let err = || ParseColorError(s.to_owned());
        let hex = s.trim().strip_prefix('#').ok_or_else(err)?;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(err());
        }
        // All bytes are ASCII hex digits, so slicing by byte is safe and
        // each slice parses.
        let channel = |i: usize, len: usize| u8::from_str_radix(&hex[i..i + len], 16);
        match hex.len() {
            6 => Ok(Rgb::new(
                channel(0, 2).map_err(|_| err())?,
                channel(2, 2).map_err(|_| err())?,
                channel(4, 2).map_err(|_| err())?,
            )),
            3 => {
                let short = |i| channel(i, 1).map(|v| v * 17).map_err(|_| err());
                Ok(Rgb::new(short(0)?, short(1)?, short(2)?))
            }
            _ => Err(err()),
        }
    }
}

impl Serialize for Rgb {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Rgb, D::Error> {
        struct RgbVisitor;

        impl Visitor<'_> for RgbVisitor {
            type Value = Rgb;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a colour string such as \"#1e2030\" or \"#fff\"")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Rgb, E> {
                v.parse().map_err(E::custom)
            }
        }

        deserializer.deserialize_str(RgbVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(s: &str) -> Rgb {
        s.parse().unwrap()
    }

    #[test]
    fn parses_long_form() {
        assert_eq!(rgb("#1e2030"), Rgb::new(0x1e, 0x20, 0x30));
        assert_eq!(rgb("#FFFFFF"), Rgb::new(255, 255, 255));
        assert_eq!(rgb("  #000000 "), Rgb::new(0, 0, 0));
    }

    #[test]
    fn parses_short_form() {
        assert_eq!(rgb("#f80"), Rgb::new(0xff, 0x88, 0x00));
        assert_eq!(rgb("#ABC"), Rgb::new(0xaa, 0xbb, 0xcc));
    }

    #[test]
    fn rejects_malformed_colours() {
        for bad in [
            "",
            "#",
            "123456",
            "#12345",
            "#1234567",
            "#ggg",
            "#12 456",
            "#+12345",
            "red",
            "#ff00ffé",
        ] {
            assert!(bad.parse::<Rgb>().is_err(), "{bad:?} should not parse");
        }
    }

    #[test]
    fn displays_lowercase_long_form() {
        assert_eq!(Rgb::new(0xAB, 0x01, 0xFF).to_string(), "#ab01ff");
        assert_eq!(rgb(&rgb("#abc").to_string()), rgb("#abc"));
    }

    #[test]
    fn hex_round_trips() {
        let c = Rgb::from_hex(0x12_34_56);
        assert_eq!(c, Rgb::new(0x12, 0x34, 0x56));
        assert_eq!(c.to_hex(), 0x12_34_56);
    }

    #[test]
    fn mix_interpolates_and_clamps() {
        let black = Rgb::new(0, 0, 0);
        let white = Rgb::new(255, 255, 255);
        assert_eq!(black.mix(white, 0.0), black);
        assert_eq!(black.mix(white, 1.0), white);
        assert_eq!(black.mix(white, 0.5), Rgb::new(128, 128, 128));
        assert_eq!(black.mix(white, 7.0), white);
        assert_eq!(black.mix(white, f32::NAN), black);
    }

    #[test]
    fn contrast_ratio_matches_wcag_reference_values() {
        let black = Rgb::new(0, 0, 0);
        let white = Rgb::new(255, 255, 255);
        assert!((black.contrast_ratio(white) - 21.0).abs() < 1e-9);
        assert!((white.contrast_ratio(white) - 1.0).abs() < 1e-9);
        // #777777 on white is the classic 4.48:1 example.
        let grey = Rgb::from_hex(0x777777);
        assert!((grey.contrast_ratio(white) - 4.48).abs() < 0.01);
    }

    #[test]
    fn deserializes_from_strings_with_a_helpful_error() {
        use serde::de::value::{Error, StrDeserializer};
        let ok = Rgb::deserialize(StrDeserializer::<Error>::new("#fff"));
        assert_eq!(ok, Ok(Rgb::new(255, 255, 255)));
        let err = Rgb::deserialize(StrDeserializer::<Error>::new("blue")).unwrap_err();
        assert_eq!(
            err.to_string(),
            "invalid colour `blue`, expected `#rrggbb` or `#rgb`"
        );
    }
}
