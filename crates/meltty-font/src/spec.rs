//! The font configuration a [`FontSystem`](crate::FontSystem) is built from.

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

/// One of the four faces of a font family.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Style {
    /// Upright, normal weight.
    #[default]
    Regular,
    /// Upright, bold.
    Bold,
    /// Italic, normal weight.
    Italic,
    /// Italic and bold.
    BoldItalic,
}

impl Style {
    /// All styles, in index order.
    pub const ALL: [Style; 4] = [
        Style::Regular,
        Style::Bold,
        Style::Italic,
        Style::BoldItalic,
    ];

    /// The style for the given SGR bold/italic attributes.
    pub const fn new(bold: bool, italic: bool) -> Self {
        match (bold, italic) {
            (false, false) => Style::Regular,
            (true, false) => Style::Bold,
            (false, true) => Style::Italic,
            (true, true) => Style::BoldItalic,
        }
    }

    /// Whether this style is bold.
    pub const fn is_bold(self) -> bool {
        matches!(self, Style::Bold | Style::BoldItalic)
    }

    /// Whether this style is italic.
    pub const fn is_italic(self) -> bool {
        matches!(self, Style::Italic | Style::BoldItalic)
    }

    /// Dense index (0..4), handy for per-style lookup tables.
    pub const fn index(self) -> usize {
        self as usize
    }
}

impl fmt::Display for Style {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Style::Regular => "regular",
            Style::Bold => "bold",
            Style::Italic => "italic",
            Style::BoldItalic => "bold italic",
        })
    }
}

/// An OpenType feature setting, e.g. `-calt` (contextual alternates off),
/// `+ss01` (stylistic set 1 on) or `cv05=2` (character variant 5, option 2).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct FeatureSetting {
    /// The four-byte OpenType feature tag, padded with spaces.
    pub tag: [u8; 4],
    /// 0 disables the feature, 1 enables it, larger values select an
    /// alternate for features that take an argument.
    pub value: u16,
}

/// Error returned when a feature setting string cannot be parsed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid OpenType feature setting {input:?}: {reason}")]
pub struct FeatureParseError {
    /// The rejected input.
    pub input: String,
    /// Why it was rejected.
    pub reason: &'static str,
}

impl FeatureSetting {
    /// Creates a setting from a tag of 1–4 ASCII characters.
    pub fn new(tag: &str, value: u16) -> Result<Self, FeatureParseError> {
        let err = |reason| FeatureParseError {
            input: tag.to_owned(),
            reason,
        };
        if tag.is_empty() || tag.len() > 4 {
            return Err(err("the tag must be 1 to 4 characters"));
        }
        if !tag.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(err("the tag must be printable ASCII"));
        }
        let mut bytes = [b' '; 4];
        bytes[..tag.len()].copy_from_slice(tag.as_bytes());
        Ok(Self { tag: bytes, value })
    }

    /// Parses `+tag`, `-tag`, `tag`, `tag=N`, `tag:N`, `tag=on` or
    /// `tag=off` (the forms kitty, Ghostty and CSS accept).
    pub fn parse(input: &str) -> Result<Self, FeatureParseError> {
        let err = |reason| FeatureParseError {
            input: input.to_owned(),
            reason,
        };
        let s = input.trim();
        let (sign, rest) = match s.as_bytes().first() {
            Some(b'+') => (Some(1), &s[1..]),
            Some(b'-') => (Some(0), &s[1..]),
            _ => (None, s),
        };
        let (tag, value) = match rest.find(['=', ':']) {
            Some(i) => {
                if sign.is_some() {
                    return Err(err("use either a +/- prefix or a value, not both"));
                }
                let value = rest[i + 1..].trim();
                let value = match value.to_ascii_lowercase().as_str() {
                    "on" | "true" | "yes" => 1,
                    "off" | "false" | "no" => 0,
                    _ => value
                        .parse::<u16>()
                        .map_err(|_| err("the value must be a number, on or off"))?,
                };
                (rest[..i].trim(), value)
            }
            None => (rest.trim(), sign.unwrap_or(1)),
        };
        Self::new(tag, value).map_err(|e| err(e.reason))
    }

    /// The tag as a string with trailing padding removed.
    pub fn tag_str(&self) -> &str {
        // The constructor only accepts ASCII, so this cannot fail.
        std::str::from_utf8(&self.tag).unwrap_or("????").trim_end()
    }

    /// Whether this setting disables the feature.
    pub fn is_off(&self) -> bool {
        self.value == 0
    }
}

impl FromStr for FeatureSetting {
    type Err = FeatureParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl fmt::Display for FeatureSetting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.value {
            0 => write!(f, "-{}", self.tag_str()),
            1 => write!(f, "+{}", self.tag_str()),
            v => write!(f, "{}={v}", self.tag_str()),
        }
    }
}

/// Everything the font subsystem needs from the user configuration.
///
/// Families are matched against font family names (the typographic family,
/// e.g. `"JetBrains Mono"`, not `"JetBrains Mono Bold"`), case-insensitively.
#[derive(Clone, Debug, PartialEq)]
pub struct FontSpec {
    /// Primary family. `None` picks the first installed family of the
    /// platform default list (JetBrains Mono … Menlo on macOS, JetBrains Mono,
    /// DejaVu Sans Mono, Noto Sans Mono … on Linux), then any monospace face.
    pub family: Option<String>,
    /// Family for bold text. `None` uses the bold face of `family`.
    pub bold_family: Option<String>,
    /// Family for italic text. `None` uses the italic face of `family`.
    pub italic_family: Option<String>,
    /// Family for bold italic text. `None` uses the bold italic face of
    /// `family`.
    pub bold_italic_family: Option<String>,
    /// Families tried, in order, for characters the primary family lacks,
    /// before the platform emoji/symbol/CJK families.
    pub fallback: Vec<String>,
    /// Size in points. Pixels are `size × scale` on macOS and
    /// `size × scale × 96/72` on Linux.
    pub size: f32,
    /// OpenType features for shaping. Ligatures (`liga`, `calt`) are on by
    /// default; `["-calt", "-liga"]` turns them off.
    pub features: Vec<FeatureSetting>,
    /// Line height as a factor of the font's natural line height.
    pub line_height: f32,
    /// Cell width as a factor of the font's advance width. Glyphs are
    /// centred in the wider or narrower cell.
    pub cell_width: f32,
    /// Stroke emboldening for heavier, macOS-style text. `0` is off and `1`
    /// is the standard amount; values scale linearly.
    pub thicken: f32,
    /// Draw box drawing, block elements, braille, legacy computing and
    /// powerline symbols procedurally at exact cell size instead of taking
    /// them from the font.
    pub builtin_glyphs: bool,
    /// Apply the font's hinting instructions when rasterizing outlines.
    pub hinting: bool,
    /// Extra directories searched for fonts, in addition to the system ones.
    pub font_dirs: Vec<PathBuf>,
}

impl FontSpec {
    /// The default size in points for this platform.
    pub const DEFAULT_SIZE: f32 = crate::platform::DEFAULT_SIZE_PT;

    /// The family override configured for a style, if any.
    pub fn family_for(&self, style: Style) -> Option<&str> {
        let specific = match style {
            Style::Regular => None,
            Style::Bold => self.bold_family.as_deref(),
            Style::Italic => self.italic_family.as_deref(),
            Style::BoldItalic => self.bold_italic_family.as_deref(),
        };
        specific.or(self.family.as_deref())
    }

    /// A copy with every numeric field clamped to a usable range (NaN is
    /// replaced by the default). Out-of-range values are logged.
    pub fn sanitized(&self) -> FontSpec {
        let mut spec = self.clone();
        spec.size = clamp_field("size", spec.size, 1.0, 512.0, Self::DEFAULT_SIZE);
        spec.line_height = clamp_field("line_height", spec.line_height, 0.5, 4.0, 1.0);
        spec.cell_width = clamp_field("cell_width", spec.cell_width, 0.5, 4.0, 1.0);
        spec.thicken = clamp_field("thicken", spec.thicken, 0.0, 8.0, 0.0);
        spec
    }
}

fn clamp_field(name: &str, value: f32, min: f32, max: f32, default: f32) -> f32 {
    if !value.is_finite() {
        log::warn!("font: {name} = {value} is not a number, using {default}");
        return default;
    }
    let clamped = value.clamp(min, max);
    if clamped != value {
        log::warn!("font: {name} = {value} is out of range, using {clamped}");
    }
    clamped
}

impl Default for FontSpec {
    fn default() -> Self {
        Self {
            family: None,
            bold_family: None,
            italic_family: None,
            bold_italic_family: None,
            fallback: Vec::new(),
            size: Self::DEFAULT_SIZE,
            features: Vec::new(),
            line_height: 1.0,
            cell_width: 1.0,
            thicken: 0.0,
            builtin_glyphs: true,
            hinting: false,
            font_dirs: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> FeatureSetting {
        FeatureSetting::parse(s).unwrap()
    }

    #[test]
    fn feature_plus_minus_and_bare() {
        assert_eq!(parse("-calt"), FeatureSetting::new("calt", 0).unwrap());
        assert_eq!(parse("+liga"), FeatureSetting::new("liga", 1).unwrap());
        assert_eq!(parse("ss01"), FeatureSetting::new("ss01", 1).unwrap());
        assert_eq!(parse("  -liga "), FeatureSetting::new("liga", 0).unwrap());
    }

    #[test]
    fn feature_with_values() {
        assert_eq!(parse("cv01=2").value, 2);
        assert_eq!(parse("cv01:3").value, 3);
        assert_eq!(parse("calt=off").value, 0);
        assert_eq!(parse("calt=on").value, 1);
        assert_eq!(parse("zero = 1").value, 1);
    }

    #[test]
    fn feature_short_tags_are_padded() {
        let f = parse("cv1");
        assert_eq!(&f.tag, b"cv1 ");
        assert_eq!(f.tag_str(), "cv1");
    }

    #[test]
    fn feature_rejects_garbage() {
        for bad in [
            "", "-", "toolong", "+calt=1", "calt=x", "ca lt", "caltö", "=1",
        ] {
            assert!(FeatureSetting::parse(bad).is_err(), "{bad:?} should fail");
        }
    }

    #[test]
    fn feature_display_round_trips() {
        for s in ["-calt", "+liga", "cv01=2"] {
            assert_eq!(parse(s).to_string(), s);
            assert_eq!(parse(&parse(s).to_string()), parse(s));
        }
    }

    #[test]
    fn style_flags() {
        for style in Style::ALL {
            assert_eq!(Style::new(style.is_bold(), style.is_italic()), style);
            assert_eq!(Style::ALL[style.index()], style);
        }
    }

    #[test]
    fn family_for_falls_back_to_primary() {
        let spec = FontSpec {
            family: Some("A".into()),
            italic_family: Some("B".into()),
            ..FontSpec::default()
        };
        assert_eq!(spec.family_for(Style::Regular), Some("A"));
        assert_eq!(spec.family_for(Style::Bold), Some("A"));
        assert_eq!(spec.family_for(Style::Italic), Some("B"));
        assert_eq!(spec.family_for(Style::BoldItalic), Some("A"));
        assert_eq!(FontSpec::default().family_for(Style::Bold), None);
    }

    #[test]
    fn sanitize_clamps_and_replaces_nan() {
        let spec = FontSpec {
            size: f32::NAN,
            line_height: 100.0,
            cell_width: 0.1,
            thicken: -1.0,
            ..FontSpec::default()
        }
        .sanitized();
        assert_eq!(spec.size, FontSpec::DEFAULT_SIZE);
        assert_eq!(spec.line_height, 4.0);
        assert_eq!(spec.cell_width, 0.5);
        assert_eq!(spec.thicken, 0.0);
    }
}
