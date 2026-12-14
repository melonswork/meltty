//! Glyph bitmaps handed to the renderer, and the pixel operations used to
//! produce them.

/// Pixel format of a [`GlyphBitmap`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum BitmapKind {
    /// One byte of coverage per pixel (A8), tinted with the text colour.
    Mask,
    /// Four bytes per pixel, RGBA with premultiplied alpha, drawn as is
    /// (colour emoji).
    Color,
}

impl BitmapKind {
    /// Bytes per pixel.
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            BitmapKind::Mask => 1,
            BitmapKind::Color => 4,
        }
    }
}

/// A rasterized glyph, built-in symbol or decoration.
///
/// Placement is relative to the glyph's origin: the pen position on the
/// baseline (for built-in glyphs and decorations, the cell's left edge on
/// the baseline). The bitmap's top-left pixel goes to
/// `(origin.x + left, origin.y - top)` in a y-down coordinate system.
#[derive(Clone, PartialEq, Eq)]
pub struct GlyphBitmap {
    /// Pixel format of `data`.
    pub kind: BitmapKind,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Offset from the origin to the left edge, in pixels (right positive).
    pub left: i32,
    /// Offset from the baseline to the top edge, in pixels (up positive).
    pub top: i32,
    /// Rows top to bottom without padding: `width × height ×
    /// kind.bytes_per_pixel()` bytes.
    pub data: Vec<u8>,
}

impl std::fmt::Debug for GlyphBitmap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GlyphBitmap")
            .field("kind", &self.kind)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("left", &self.left)
            .field("top", &self.top)
            .finish_non_exhaustive()
    }
}

impl GlyphBitmap {
    /// A transparent bitmap.
    pub(crate) fn new(kind: BitmapKind, width: u32, height: u32, left: i32, top: i32) -> Self {
        let len = width as usize * height as usize * kind.bytes_per_pixel();
        GlyphBitmap {
            kind,
            width,
            height,
            left,
            top,
            data: vec![0; len],
        }
    }

    /// Whether the bitmap has no visible pixel.
    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0 || self.data.iter().all(|&b| b == 0)
    }

    /// Coverage (mask) or alpha (colour) of a pixel, 0 outside the bitmap.
    pub fn alpha(&self, x: u32, y: u32) -> u8 {
        if x >= self.width || y >= self.height {
            return 0;
        }
        let i = (y as usize * self.width as usize + x as usize) * self.kind.bytes_per_pixel();
        match self.kind {
            BitmapKind::Mask => self.data[i],
            BitmapKind::Color => self.data[i + 3],
        }
    }
}

/// Converts straight-alpha RGBA to premultiplied alpha in place.
pub(crate) fn premultiply(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a == 255 {
            continue;
        }
        for c in &mut px[..3] {
            *c = ((*c as u32 * a + 127) / 255) as u8;
        }
    }
}

/// Resamples a premultiplied RGBA image. Downscaling averages every source
/// pixel under a destination pixel (box filter, sharp and alias free);
/// upscaling interpolates bilinearly.
pub(crate) fn resize_rgba(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let mut out = vec![0u8; dw as usize * dh as usize * 4];
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 || src.len() < sw as usize * sh as usize * 4 {
        return out;
    }
    if (sw, sh) == (dw, dh) {
        let len = out.len();
        out.copy_from_slice(&src[..len]);
        return out;
    }
    let sx = sw as f32 / dw as f32;
    let sy = sh as f32 / dh as f32;
    let get =
        |x: u32, y: u32, c: usize| src[(y as usize * sw as usize + x as usize) * 4 + c] as f32;
    for dy in 0..dh {
        for dx in 0..dw {
            let mut acc = [0f32; 4];
            if sx >= 1.0 && sy >= 1.0 {
                // Area average with fractional edge weights.
                let (x0, x1) = (dx as f32 * sx, (dx + 1) as f32 * sx);
                let (y0, y1) = (dy as f32 * sy, (dy + 1) as f32 * sy);
                let mut total = 0.0;
                let mut y = y0.floor() as u32;
                while (y as f32) < y1 && y < sh {
                    let wy = (y1.min(y as f32 + 1.0) - y0.max(y as f32)).max(0.0);
                    let mut x = x0.floor() as u32;
                    while (x as f32) < x1 && x < sw {
                        let wx = (x1.min(x as f32 + 1.0) - x0.max(x as f32)).max(0.0);
                        let w = wx * wy;
                        for (c, a) in acc.iter_mut().enumerate() {
                            *a += get(x, y, c) * w;
                        }
                        total += w;
                        x += 1;
                    }
                    y += 1;
                }
                if total > 0.0 {
                    for a in &mut acc {
                        *a /= total;
                    }
                }
            } else {
                let fx = ((dx as f32 + 0.5) * sx - 0.5).clamp(0.0, (sw - 1) as f32);
                let fy = ((dy as f32 + 0.5) * sy - 0.5).clamp(0.0, (sh - 1) as f32);
                let (x0, y0) = (fx.floor() as u32, fy.floor() as u32);
                let (x1, y1) = ((x0 + 1).min(sw - 1), (y0 + 1).min(sh - 1));
                let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
                for (c, a) in acc.iter_mut().enumerate() {
                    let top = get(x0, y0, c) * (1.0 - tx) + get(x1, y0, c) * tx;
                    let bottom = get(x0, y1, c) * (1.0 - tx) + get(x1, y1, c) * tx;
                    *a = top * (1.0 - ty) + bottom * ty;
                }
            }
            let i = (dy as usize * dw as usize + dx as usize) * 4;
            for c in 0..4 {
                out[i + c] = acc[c].round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiply_scales_colour_by_alpha() {
        let mut px = [200, 100, 50, 128, 10, 20, 30, 255, 99, 99, 99, 0];
        premultiply(&mut px);
        assert_eq!(px, [100, 50, 25, 128, 10, 20, 30, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn downscale_averages() {
        // 2×2 → 1×1: average of opaque white and transparent.
        let src = [
            255, 255, 255, 255, 0, 0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 0,
        ];
        assert_eq!(resize_rgba(&src, 2, 2, 1, 1), [128, 128, 128, 128]);
        // Non-integer ratio keeps a solid image solid.
        let solid = vec![255u8; 7 * 5 * 4];
        assert!(resize_rgba(&solid, 7, 5, 3, 2).iter().all(|&b| b == 255));
    }

    #[test]
    fn upscale_interpolates() {
        let src = [0, 0, 0, 0, 255, 255, 255, 255];
        let out = resize_rgba(&src, 2, 1, 4, 1);
        let alphas: Vec<u8> = out.chunks(4).map(|p| p[3]).collect();
        assert!(alphas.windows(2).all(|w| w[0] <= w[1]), "{alphas:?}");
        assert_eq!(alphas[0], 0);
        assert_eq!(alphas[3], 255);
        assert_eq!(resize_rgba(&src, 2, 1, 0, 0), Vec::<u8>::new());
        assert_eq!(resize_rgba(&[], 0, 0, 2, 2), vec![0; 16]);
    }
}
