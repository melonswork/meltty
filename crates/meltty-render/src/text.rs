//! How glyph coverage masks are turned into opacity.
//!
//! The renderer blends in gamma space, like native text rendering: a pixel
//! half covered by a glyph gets the average of the *encoded* text and
//! background values. That makes dark text on a light background look like
//! native macOS text, but light text on a dark background looks thinner
//! than it should (linear-light blending would make it brighter), and
//! rasterizers without stem darkening look lighter than Core Text overall.
//!
//! Two adjustments, both applied to the coverage `a` of mask glyphs and
//! both keeping `a = 0` and `a = 1` unchanged, compensate (the same idea as
//! kitty's `text_composition_strategy` and DirectWrite's enhanced contrast):
//!
//! - **gamma** brightens edges of light text: `a' = mix(a, a^(1/gamma), L)`
//!   where `L` is the luminance of the text colour, so white text gets the
//!   full correction and black text none;
//! - **contrast** thickens all text: `a' = a·(1 + k) / (1 + a·k)`.

/// Text weight adjustments for coverage masks. See the [module
/// docs](self).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextRendering {
    /// Edge brightening for light text. `1.0` turns it off; `2.2`
    /// approximates linear-light blending for white text. Clamped to
    /// `0.25..=4.0`.
    pub gamma: f32,
    /// Thickening of all text. `0.0` turns it off. Clamped to `-0.5..=4.0`
    /// (negative values thin text).
    pub contrast: f32,
}

impl TextRendering {
    /// No adjustment: coverage is used as it is.
    pub const PLAIN: TextRendering = TextRendering {
        gamma: 1.0,
        contrast: 0.0,
    };

    /// The same settings with out-of-range values clamped (NaN counts as
    /// "off").
    #[must_use]
    pub fn sanitized(self) -> TextRendering {
        let clamp = |v: f32, off: f32, min: f32, max: f32| {
            if v.is_nan() { off } else { v.clamp(min, max) }
        };
        TextRendering {
            gamma: clamp(self.gamma, 1.0, 0.25, 4.0),
            contrast: clamp(self.contrast, 0.0, -0.5, 4.0),
        }
    }

    /// The adjusted coverage, as the glyph shader computes it.
    /// `luminance` is the text colour's luma, `0.2126 r + 0.7152 g +
    /// 0.0722 b` of its encoded channels in `0.0..=1.0`.
    pub fn apply(&self, coverage: f32, luminance: f32) -> f32 {
        let TextRendering { gamma, contrast } = self.sanitized();
        if coverage <= 0.0 {
            return 0.0;
        }
        let corrected = coverage + (coverage.powf(1.0 / gamma) - coverage) * luminance;
        (corrected * (1.0 + contrast) / (1.0 + corrected * contrast)).clamp(0.0, 1.0)
    }
}

impl Default for TextRendering {
    /// Light text about as heavy as with linear blending, all text a
    /// little heavier, to come close to native macOS text from a plain
    /// rasterizer.
    fn default() -> TextRendering {
        TextRendering {
            gamma: 1.6,
            contrast: 0.3,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_is_the_identity() {
        for c in [0.0, 0.1, 0.5, 0.9, 1.0] {
            for l in [0.0, 0.5, 1.0] {
                assert!((TextRendering::PLAIN.apply(c, l) - c).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn endpoints_are_preserved() {
        let t = TextRendering {
            gamma: 2.2,
            contrast: 1.0,
        };
        for l in [0.0, 0.5, 1.0] {
            assert_eq!(t.apply(0.0, l), 0.0);
            assert!((t.apply(1.0, l) - 1.0).abs() < 1e-6);
        }
    }

    #[test]
    fn gamma_brightens_light_text_only() {
        let t = TextRendering {
            gamma: 2.0,
            contrast: 0.0,
        };
        assert!((t.apply(0.25, 1.0) - 0.5).abs() < 1e-6);
        assert!((t.apply(0.25, 0.0) - 0.25).abs() < 1e-6);
        assert!((t.apply(0.25, 0.5) - 0.375).abs() < 1e-6);
    }

    #[test]
    fn contrast_thickens_monotonically() {
        let t = TextRendering {
            gamma: 1.0,
            contrast: 1.0,
        };
        assert!((t.apply(0.5, 0.0) - 2.0 / 3.0).abs() < 1e-6);
        let samples: Vec<f32> = (0..=10).map(|i| t.apply(i as f32 / 10.0, 0.3)).collect();
        assert!(samples.windows(2).all(|w| w[0] < w[1]), "{samples:?}");
    }

    #[test]
    fn out_of_range_settings_are_clamped() {
        let t = TextRendering {
            gamma: f32::NAN,
            contrast: -10.0,
        }
        .sanitized();
        assert_eq!(
            t,
            TextRendering {
                gamma: 1.0,
                contrast: -0.5
            }
        );
        let t = TextRendering {
            gamma: 0.0,
            contrast: f32::INFINITY,
        }
        .sanitized();
        assert_eq!(
            t,
            TextRendering {
                gamma: 0.25,
                contrast: 4.0
            }
        );
    }
}
