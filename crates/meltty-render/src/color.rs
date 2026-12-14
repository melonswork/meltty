//! Colours as the renderer consumes them.

use bytemuck::{Pod, Zeroable};

/// An 8-bit-per-channel colour, sRGB-encoded, with straight (not
/// premultiplied) alpha.
///
/// The renderer draws into a non-sRGB target and blends in gamma space, the
/// way native text rendering does, so the channel values are used exactly as
/// given: `Color::rgb(0x80, 0x80, 0x80)` ends up as `0x80` in the framebuffer.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
pub struct Color {
    /// Red, sRGB-encoded.
    pub r: u8,
    /// Green, sRGB-encoded.
    pub g: u8,
    /// Blue, sRGB-encoded.
    pub b: u8,
    /// Alpha (coverage/opacity), straight.
    pub a: u8,
}

impl Color {
    /// Fully transparent black.
    pub const TRANSPARENT: Color = Color::rgba(0, 0, 0, 0);
    /// Opaque black.
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    /// Opaque white.
    pub const WHITE: Color = Color::rgb(0xff, 0xff, 0xff);

    /// An opaque colour.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color { r, g, b, a: 0xff }
    }

    /// A colour with straight alpha.
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
        Color { r, g, b, a }
    }

    /// An opaque colour from `0xRRGGBB`; the top byte is ignored.
    pub const fn from_rgb_u32(rgb: u32) -> Color {
        Color::rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
    }

    /// The same colour with alpha replaced.
    #[must_use]
    pub const fn with_alpha(self, a: u8) -> Color {
        Color { a, ..self }
    }

    /// The same colour with its alpha multiplied by `opacity` (clamped to
    /// `0.0..=1.0`, NaN counts as 0).
    #[must_use]
    pub fn with_opacity(self, opacity: f32) -> Color {
        let opacity = if opacity.is_nan() {
            0.0
        } else {
            opacity.clamp(0.0, 1.0)
        };
        let a = (f32::from(self.a) * opacity).round() as u8;
        self.with_alpha(a)
    }

    /// Whether the colour is fully opaque.
    pub const fn is_opaque(self) -> bool {
        self.a == 0xff
    }

    /// Premultiplied channels as `[r, g, b, a]` in `0.0..=1.0`.
    pub fn to_premultiplied_f32(self) -> [f32; 4] {
        let a = f32::from(self.a) / 255.0;
        [
            f32::from(self.r) / 255.0 * a,
            f32::from(self.g) / 255.0 * a,
            f32::from(self.b) / 255.0 * a,
            a,
        ]
    }
}

impl From<[u8; 4]> for Color {
    fn from([r, g, b, a]: [u8; 4]) -> Color {
        Color { r, g, b, a }
    }
}

impl From<Color> for [u8; 4] {
    fn from(c: Color) -> [u8; 4] {
        [c.r, c.g, c.b, c.a]
    }
}

/// Converts premultiplied RGBA8 pixels to straight alpha in place.
///
/// Readback from the renderer yields premultiplied pixels (that is what the
/// blending produces); image formats such as PNG expect straight alpha.
/// Fully opaque and fully transparent pixels are left unchanged.
pub fn unpremultiply_rgba8(pixels: &mut [u8]) {
    for px in pixels.as_chunks_mut::<4>().0 {
        let a = u32::from(px[3]);
        if a == 0 || a == 255 {
            continue;
        }
        for c in &mut px[..3] {
            // Round to nearest; clamp because premultiplied data from blending
            // can carry channel values slightly above alpha.
            *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
        }
    }
}

/// Converts straight-alpha RGBA8 pixels to premultiplied alpha in place.
pub(crate) fn premultiply_rgba8(pixels: &mut [u8]) {
    for px in pixels.as_chunks_mut::<4>().0 {
        let a = u32::from(px[3]);
        if a == 255 {
            continue;
        }
        for c in &mut px[..3] {
            *c = ((u32::from(*c) * a + 127) / 255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiply_scales_channels_by_alpha() {
        let mut px = [255, 128, 0, 128, 10, 20, 30, 255, 200, 200, 200, 0];
        premultiply_rgba8(&mut px);
        assert_eq!(px, [128, 64, 0, 128, 10, 20, 30, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn from_rgb_u32_splits_channels() {
        assert_eq!(
            Color::from_rgb_u32(0x12_34_56),
            Color::rgb(0x12, 0x34, 0x56)
        );
        assert_eq!(
            Color::from_rgb_u32(0xff12_3456),
            Color::rgb(0x12, 0x34, 0x56)
        );
    }

    #[test]
    fn with_opacity_scales_and_clamps_alpha() {
        let c = Color::rgb(1, 2, 3);
        assert_eq!(c.with_opacity(0.5).a, 128);
        assert_eq!(c.with_opacity(2.0).a, 255);
        assert_eq!(c.with_opacity(-1.0).a, 0);
        assert_eq!(c.with_opacity(f32::NAN).a, 0);
        assert_eq!(c.with_alpha(10).with_opacity(0.5).a, 5);
    }

    #[test]
    fn premultiplied_f32_scales_rgb_by_alpha() {
        let [r, g, b, a] = Color::rgba(255, 0, 255, 51).to_premultiplied_f32();
        assert!((r - 0.2).abs() < 1e-6);
        assert_eq!(g, 0.0);
        assert!((b - 0.2).abs() < 1e-6);
        assert!((a - 0.2).abs() < 1e-6);
    }

    #[test]
    fn unpremultiply_restores_straight_alpha() {
        let mut px = [100, 50, 25, 128, 10, 20, 30, 255, 0, 0, 0, 0];
        unpremultiply_rgba8(&mut px);
        assert_eq!(px, [199, 100, 50, 128, 10, 20, 30, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn unpremultiply_clamps_out_of_range_channels() {
        let mut px = [200, 0, 0, 100];
        unpremultiply_rgba8(&mut px);
        assert_eq!(px, [255, 0, 0, 100]);
    }
}
