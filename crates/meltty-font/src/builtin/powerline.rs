//! Powerline separators, U+E0B0–U+E0BF (private use, as in Nerd Fonts):
//! arrows, half circles and corner triangles that span the full cell
//! height, so prompt and status line segments join without seams.

use swash::zeno::{Command, PathBuilder};

use super::Canvas;

/// Kappa for approximating a quarter ellipse with a cubic Bézier.
const KAPPA: f32 = 0.552_284_8;

/// Draws a powerline separator; false if `ch` is not one.
pub(super) fn draw(ch: char, c: &mut Canvas, t: u32) -> bool {
    let p = Shapes {
        w: c.width as f32,
        h: c.height as f32,
        t: t as f32,
    };
    match ch as u32 {
        // Right-pointing shapes; the left-pointing ones are their mirror
        // images, pixel for pixel.
        0xE0B0 => p.arrow(c, true),
        0xE0B1 => p.arrow(c, false),
        0xE0B2 => {
            p.arrow(c, true);
            c.mirror();
        }
        0xE0B3 => {
            p.arrow(c, false);
            c.mirror();
        }
        0xE0B4 => p.half_circle(c, true),
        0xE0B5 => p.half_circle(c, false),
        0xE0B6 => {
            p.half_circle(c, true);
            c.mirror();
        }
        0xE0B7 => {
            p.half_circle(c, false);
            c.mirror();
        }
        // Corner triangles ◣ ◢ ◤ ◥ and the diagonals between them.
        0xE0B8 => p.triangle(c, [(0.0, 0.0), (1.0, 1.0), (0.0, 1.0)]),
        0xE0B9 | 0xE0BF => p.diagonal(c, false),
        0xE0BA => p.triangle(c, [(1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]),
        0xE0BB | 0xE0BD => p.diagonal(c, true),
        0xE0BC => p.triangle(c, [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0)]),
        0xE0BE => p.triangle(c, [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)]),
        _ => return false,
    }
    true
}

struct Shapes {
    w: f32,
    h: f32,
    t: f32,
}

impl Shapes {
    /// A right-pointing arrow: solid triangle or thin chevron from the
    /// left corners to the middle of the right edge.
    fn arrow(&self, c: &mut Canvas, solid: bool) {
        let (w, h) = (self.w, self.h);
        let mut path: Vec<Command> = Vec::new();
        if solid {
            path.move_to((0.0, 0.0))
                .line_to((w, h / 2.0))
                .line_to((0.0, h))
                .close();
            c.fill(&path);
        } else {
            // Extend the ends past the cell so they are cut flush with its
            // top and bottom edges.
            let (dx, dy) = (w / h * 2.0 * self.t, self.t);
            path.move_to((-dx, -dy))
                .line_to((w, h / 2.0))
                .line_to((-dx, h + dy));
            c.stroke(&path, self.t);
        }
    }

    /// A half ellipse filling the cell height, bulging right.
    fn half_circle(&self, c: &mut Canvas, solid: bool) {
        let (w, h) = (self.w, self.h);
        let (rx, ry) = (if solid { w } else { w - self.t / 2.0 }, h / 2.0);
        let mut path: Vec<Command> = Vec::new();
        path.move_to((0.0, 0.0))
            .curve_to((KAPPA * rx, 0.0), (rx, ry - KAPPA * ry), (rx, ry))
            .curve_to((rx, ry + KAPPA * ry), (KAPPA * rx, h), (0.0, h));
        if solid {
            path.close();
            c.fill(&path);
        } else {
            c.stroke(&path, self.t);
        }
    }

    /// A triangle with corners at fractions of the cell.
    fn triangle(&self, c: &mut Canvas, corners: [(f32, f32); 3]) {
        let mut path: Vec<Command> = Vec::new();
        let [a, b, d] = corners.map(|(fx, fy)| (fx * self.w, fy * self.h));
        path.move_to(a).line_to(b).line_to(d).close();
        c.fill(&path);
    }

    /// A thin diagonal from corner to corner, extended past the cell.
    fn diagonal(&self, c: &mut Canvas, rising: bool) {
        let (w, h) = (self.w, self.h);
        let (y0, y1) = if rising { (h, 0.0) } else { (0.0, h) };
        let (dx, dy) = (w / 2.0, (y1 - y0) / 2.0);
        let mut path: Vec<Command> = Vec::new();
        path.move_to((-dx, y0 - dy)).line_to((w + dx, y1 + dy));
        c.stroke(&path, self.t);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{SIZES, metrics, picture};
    use super::super::{GlyphBitmap, draw};

    fn glyph(ch: char, w: u32, h: u32) -> GlyphBitmap {
        draw(ch, &metrics(w, h, (w / 8).max(1)), 1).unwrap()
    }

    #[test]
    fn solid_separators_span_the_full_cell_height() {
        for (w, h, _) in SIZES {
            for (ch, edge) in [
                ('\u{E0B0}', 0),
                ('\u{E0B2}', w - 1),
                ('\u{E0B4}', 0),
                ('\u{E0B6}', w - 1),
            ] {
                let b = glyph(ch, w, h);
                // The flat side is solid from top to bottom (the corner rows
                // are where the shape narrows to a point).
                for y in 0..h {
                    let min = if y < h / 8 || y >= h - h / 8 { 1 } else { 255 };
                    assert!(b.alpha(edge, y) >= min, "{ch:?} row {y}\n{}", picture(&b));
                }
                // The tip reaches the other side at mid height only.
                let tip = w - 1 - edge;
                assert!(b.alpha(tip, h / 2) > 0, "{ch:?}\n{}", picture(&b));
                assert_eq!(b.alpha(tip, 0), 0);
                assert_eq!(b.alpha(tip, h - 1), 0);
            }
        }
    }

    #[test]
    fn arrows_mirror_each_other() {
        for (w, h, _) in SIZES {
            for (right, left) in [('\u{E0B0}', '\u{E0B2}'), ('\u{E0B4}', '\u{E0B6}')] {
                let (r, l) = (glyph(right, w, h), glyph(left, w, h));
                for y in 0..h {
                    for x in 0..w {
                        let (a, b) = (r.alpha(x, y) as i32, l.alpha(w - 1 - x, y) as i32);
                        assert_eq!(a, b, "{right:?} ({x}, {y})");
                    }
                }
            }
        }
    }

    #[test]
    fn thin_separators_are_outlines() {
        let (w, h) = (16, 30);
        for ch in ['\u{E0B1}', '\u{E0B3}', '\u{E0B5}', '\u{E0B7}'] {
            let b = glyph(ch, w, h);
            let solid = b.data.iter().filter(|&&a| a > 128).count() as u32;
            assert!(solid > h && solid < w * h / 3, "{ch:?}\n{}", picture(&b));
        }
    }

    #[test]
    fn corner_triangles_fill_their_corner() {
        let (w, h) = (16, 30);
        for (ch, filled, empty) in [
            ('\u{E0B8}', (0, h - 1), (w - 1, 0)),
            ('\u{E0BA}', (w - 1, h - 1), (0, 0)),
            ('\u{E0BC}', (0, 0), (w - 1, h - 1)),
            ('\u{E0BE}', (w - 1, 0), (0, h - 1)),
        ] {
            let b = glyph(ch, w, h);
            assert_eq!(b.alpha(filled.0, filled.1), 255, "{ch:?}\n{}", picture(&b));
            assert_eq!(b.alpha(empty.0, empty.1), 0, "{ch:?}\n{}", picture(&b));
        }
    }
}
