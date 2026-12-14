//! Geometry in physical pixels.
//!
//! All coordinates are physical (device) pixels with the origin at the
//! top-left corner of the render target and y pointing down. The renderer
//! knows nothing about logical pixels or scale factors: the caller multiplies
//! by the window's scale factor before building a scene.

/// An axis-aligned rectangle in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width; a rectangle with a width `<= 0` draws nothing.
    pub width: f32,
    /// Height; a rectangle with a height `<= 0` draws nothing.
    pub height: f32,
}

impl Rect {
    /// A rectangle from its top-left corner and size.
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    /// A rectangle from its left, top, right and bottom edges.
    pub fn from_edges(left: f32, top: f32, right: f32, bottom: f32) -> Rect {
        Rect::new(left, top, right - left, bottom - top)
    }

    /// The right edge.
    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    /// The bottom edge.
    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    /// Whether the rectangle covers no area (also true for NaN sizes).
    pub fn is_empty(&self) -> bool {
        !(self.width > 0.0 && self.height > 0.0)
    }

    /// The rectangle grown by `d` on every side (shrunk for negative `d`).
    #[must_use]
    pub fn inflate(&self, d: f32) -> Rect {
        Rect::new(
            self.x - d,
            self.y - d,
            self.width + 2.0 * d,
            self.height + 2.0 * d,
        )
    }

    /// The rectangle as `[x, y, width, height]`.
    pub fn to_array(&self) -> [f32; 4] {
        [self.x, self.y, self.width, self.height]
    }
}

/// An integer clip (scissor) rectangle in physical pixels.
///
/// Used to confine a layer, typically a pane, to its area. Parts outside the
/// render target are ignored, so a clip rectangle never has to be clamped by
/// the caller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ClipRect {
    /// Left edge.
    pub x: u32,
    /// Top edge.
    pub y: u32,
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

impl ClipRect {
    /// A clip rectangle from its top-left corner and size.
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> ClipRect {
        ClipRect {
            x,
            y,
            width,
            height,
        }
    }

    /// The smallest clip rectangle containing all pixels `rect` touches,
    /// clamped at zero.
    pub fn enclosing(rect: Rect) -> ClipRect {
        let left = rect.x.floor().max(0.0);
        let top = rect.y.floor().max(0.0);
        let right = rect.right().ceil().max(left);
        let bottom = rect.bottom().ceil().max(top);
        // `as` saturates for out-of-range floats and maps NaN to 0.
        let (left, top) = (left as u32, top as u32);
        ClipRect::new(
            left,
            top,
            (right as u32).saturating_sub(left),
            (bottom as u32).saturating_sub(top),
        )
    }

    /// The part of the rectangle inside a `width × height` target, or `None`
    /// if nothing of it is visible.
    pub fn clamp_to(&self, width: u32, height: u32) -> Option<ClipRect> {
        if self.x >= width || self.y >= height {
            return None;
        }
        let w = self.width.min(width - self.x);
        let h = self.height.min(height - self.y);
        (w > 0 && h > 0).then_some(ClipRect::new(self.x, self.y, w, h))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_edges() {
        let r = Rect::from_edges(1.0, 2.0, 11.0, 7.0);
        assert_eq!(r, Rect::new(1.0, 2.0, 10.0, 5.0));
        assert_eq!(r.right(), 11.0);
        assert_eq!(r.bottom(), 7.0);
        assert_eq!(r.inflate(1.0), Rect::new(0.0, 1.0, 12.0, 7.0));
    }

    #[test]
    fn rect_is_empty_for_degenerate_and_nan_sizes() {
        assert!(Rect::new(0.0, 0.0, 0.0, 5.0).is_empty());
        assert!(Rect::new(0.0, 0.0, 5.0, -1.0).is_empty());
        assert!(Rect::new(0.0, 0.0, f32::NAN, 5.0).is_empty());
        assert!(!Rect::new(0.0, 0.0, 0.5, 0.5).is_empty());
    }

    #[test]
    fn clip_clamps_to_target() {
        let c = ClipRect::new(90, 10, 50, 200);
        assert_eq!(c.clamp_to(100, 100), Some(ClipRect::new(90, 10, 10, 90)));
        assert_eq!(ClipRect::new(100, 0, 5, 5).clamp_to(100, 100), None);
        assert_eq!(ClipRect::new(0, 0, 0, 5).clamp_to(100, 100), None);
        assert_eq!(
            ClipRect::new(0, 0, u32::MAX, u32::MAX).clamp_to(8, 4),
            Some(ClipRect::new(0, 0, 8, 4))
        );
    }

    #[test]
    fn clip_enclosing_rounds_outwards_and_clamps_negative() {
        let c = ClipRect::enclosing(Rect::new(1.5, -3.0, 2.0, 5.2));
        assert_eq!(c, ClipRect::new(1, 0, 3, 3));
        assert_eq!(
            ClipRect::enclosing(Rect::new(f32::NAN, 0.0, 1.0, 1.0)),
            ClipRect::new(0, 0, 0, 1)
        );
    }
}
