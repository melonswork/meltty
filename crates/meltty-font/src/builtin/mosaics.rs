//! Smooth mosaics of Symbols for Legacy Computing: the diagonal wedges
//! U+1FB3C–U+1FB67, which continue the sextant grid with slanted edges,
//! and the triangular blocks U+1FB68–U+1FB6F, U+1FB9A and U+1FB9B.
//!
//! Straight edges lie on the same rounded halves and thirds as the
//! sextants, so wedges, sextants and blocks join seamlessly; the slanted
//! edges are anti-aliased, and complementary wedges add up to a full cell.

use swash::zeno::{Command, PathBuilder};

use super::Canvas;
use super::blocks::split;

/// The corner of the cell a wedge fills.
#[derive(Clone, Copy, Debug)]
enum Corner {
    LowerLeft,
    LowerRight,
    UpperLeft,
    UpperRight,
}

use Corner::{LowerLeft as LL, LowerRight as LR, UpperLeft as UL, UpperRight as UR};

/// A point of the sextant grid: x in halves (0 left, 1 centre, 2 right),
/// y in thirds (0 upper, 1 upper middle, 2 lower middle, 3 lower).
type GridPoint = (u8, u8);

/// U+1FB3C–U+1FB67: the corner filled and the diagonal from P to Q that
/// bounds it, as the character names say ("LOWER LEFT BLOCK DIAGONAL LOWER
/// MIDDLE LEFT TO LOWER CENTRE"). U+1FB52 onwards are the complements of
/// the first 22.
const DIAGONALS: [(Corner, GridPoint, GridPoint); 44] = [
    (LL, (0, 2), (1, 3)), // 1FB3C
    (LL, (0, 2), (2, 3)), // 1FB3D
    (LL, (0, 1), (1, 3)), // 1FB3E
    (LL, (0, 1), (2, 3)), // 1FB3F
    (LL, (0, 0), (1, 3)), // 1FB40
    (LR, (0, 1), (1, 0)), // 1FB41
    (LR, (0, 1), (2, 0)), // 1FB42
    (LR, (0, 2), (1, 0)), // 1FB43
    (LR, (0, 2), (2, 0)), // 1FB44
    (LR, (0, 3), (1, 0)), // 1FB45
    (LR, (0, 2), (2, 1)), // 1FB46
    (LR, (1, 3), (2, 2)), // 1FB47
    (LR, (0, 3), (2, 2)), // 1FB48
    (LR, (1, 3), (2, 1)), // 1FB49
    (LR, (0, 3), (2, 1)), // 1FB4A
    (LR, (1, 3), (2, 0)), // 1FB4B
    (LL, (1, 0), (2, 1)), // 1FB4C
    (LL, (0, 0), (2, 1)), // 1FB4D
    (LL, (1, 0), (2, 2)), // 1FB4E
    (LL, (0, 0), (2, 2)), // 1FB4F
    (LL, (1, 0), (2, 3)), // 1FB50
    (LL, (0, 1), (2, 2)), // 1FB51
    (UR, (0, 2), (1, 3)), // 1FB52
    (UR, (0, 2), (2, 3)), // 1FB53
    (UR, (0, 1), (1, 3)), // 1FB54
    (UR, (0, 1), (2, 3)), // 1FB55
    (UR, (0, 0), (1, 3)), // 1FB56
    (UL, (0, 1), (1, 0)), // 1FB57
    (UL, (0, 1), (2, 0)), // 1FB58
    (UL, (0, 2), (1, 0)), // 1FB59
    (UL, (0, 2), (2, 0)), // 1FB5A
    (UL, (0, 3), (1, 0)), // 1FB5B
    (UL, (0, 2), (2, 1)), // 1FB5C
    (UL, (1, 3), (2, 2)), // 1FB5D
    (UL, (0, 3), (2, 2)), // 1FB5E
    (UL, (1, 3), (2, 1)), // 1FB5F
    (UL, (0, 3), (2, 1)), // 1FB60
    (UL, (1, 3), (2, 0)), // 1FB61
    (UR, (1, 0), (2, 1)), // 1FB62
    (UR, (0, 0), (2, 1)), // 1FB63
    (UR, (1, 0), (2, 2)), // 1FB64
    (UR, (0, 0), (2, 2)), // 1FB65
    (UR, (1, 0), (2, 3)), // 1FB66
    (UR, (0, 1), (2, 2)), // 1FB67
];

/// Whether `code` is drawn by [`draw`].
pub(super) fn covers(code: u32) -> bool {
    matches!(code, 0x1FB3C..=0x1FB6F | 0x1FB9A | 0x1FB9B)
}

/// Draws a smooth mosaic; false if `ch` is not one.
pub(super) fn draw(ch: char, c: &mut Canvas) -> bool {
    let (w, h) = (c.width, c.height);
    let code = ch as u32;
    let mut path: Vec<Command> = Vec::new();
    match code {
        0x1FB3C..=0x1FB67 => {
            let (corner, p, q) = DIAGONALS[(code - 0x1FB3C) as usize];
            let point =
                |(x, y): GridPoint| (split(w, x as u32, 2) as f32, split(h, y as u32, 3) as f32);
            let (wf, hf) = (w as f32, h as f32);
            let keep = match corner {
                LL => (0.0, hf),
                LR => (wf, hf),
                UL => (0.0, 0.0),
                UR => (wf, 0.0),
            };
            polygon(&mut path, &clip_cell(wf, hf, point(p), point(q), keep));
        }
        0x1FB68..=0x1FB6F | 0x1FB9A | 0x1FB9B => {
            // The triangles between the centre and the upper, right,
            // lower and left edges.
            let sides: [bool; 4] = match code {
                0x1FB68 => [true, true, true, false],
                0x1FB69 => [false, true, true, true],
                0x1FB6A => [true, false, true, true],
                0x1FB6B => [true, true, false, true],
                0x1FB6C => [false, false, false, true],
                0x1FB6D => [true, false, false, false],
                0x1FB6E => [false, true, false, false],
                0x1FB6F => [false, false, true, false],
                0x1FB9A => [true, false, true, false],
                _ => [false, true, false, true],
            };
            triangles(&mut path, w as f32, h as f32, sides);
        }
        _ => return false,
    }
    c.fill(&path);
    true
}

/// Appends a closed polygon.
fn polygon(path: &mut Vec<Command>, points: &[(f32, f32)]) {
    let Some((&first, rest)) = points.split_first() else {
        return;
    };
    path.move_to(first);
    for &p in rest {
        path.line_to(p);
    }
    path.close();
}

/// The part of the `w × h` cell on the same side of the line through `p`
/// and `q` as `keep`, as a polygon.
fn clip_cell(w: f32, h: f32, p: (f32, f32), q: (f32, f32), keep: (f32, f32)) -> Vec<(f32, f32)> {
    let side = |v: (f32, f32)| (q.0 - p.0) * (v.1 - p.1) - (q.1 - p.1) * (v.0 - p.0);
    let sign = side(keep).signum();
    let corners = [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)];
    let mut out = Vec::with_capacity(6);
    for i in 0..4 {
        let (a, b) = (corners[i], corners[(i + 1) % 4]);
        let (sa, sb) = (side(a) * sign, side(b) * sign);
        if sa >= 0.0 {
            out.push(a);
        }
        if (sa > 0.0 && sb < 0.0) || (sa < 0.0 && sb > 0.0) {
            let t = sa / (sa - sb);
            out.push((a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1)));
        }
    }
    out
}

/// Appends the triangles between the cell centre and the edges in
/// `sides` (upper, right, lower, left). Three triangles are drawn as one
/// polygon so their shared edges leave no anti-aliasing seam.
fn triangles(path: &mut Vec<Command>, w: f32, h: f32, sides: [bool; 4]) {
    let corners = [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)];
    let centre = (w / 2.0, h / 2.0);
    if sides.iter().filter(|&&s| s).count() >= 3 {
        let mut points = Vec::with_capacity(5);
        for (i, &filled) in sides.iter().enumerate() {
            points.push(corners[i]);
            if !filled {
                points.push(centre);
            }
        }
        polygon(path, &points);
    } else {
        for (i, &filled) in sides.iter().enumerate() {
            if filled {
                polygon(path, &[corners[i], corners[(i + 1) % 4], centre]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{SIZES, metrics, picture};
    use super::super::{GlyphBitmap, draw};

    fn glyph(code: u32, w: u32, h: u32) -> GlyphBitmap {
        let ch = char::from_u32(code).unwrap();
        draw(ch, &metrics(w, h, 1), 1).unwrap()
    }

    /// Asserts that two glyphs add up to a full cell, pixel by pixel.
    fn complementary(a: u32, b: u32, w: u32, h: u32) {
        let (ga, gb) = (glyph(a, w, h), glyph(b, w, h));
        for y in 0..h {
            for x in 0..w {
                let sum = ga.alpha(x, y) as i32 + gb.alpha(x, y) as i32;
                assert!(
                    (sum - 255).abs() <= 3,
                    "U+{a:X} + U+{b:X} at ({x}, {y}) of {w}x{h}: {sum}\n{}\n{}",
                    picture(&ga),
                    picture(&gb)
                );
            }
        }
    }

    #[test]
    fn complementary_wedges_fill_the_cell() {
        for (w, h, _) in SIZES {
            for i in 0..22 {
                complementary(0x1FB3C + i, 0x1FB52 + i, w, h);
            }
            for (a, b) in [
                (0x1FB68, 0x1FB6C),
                (0x1FB69, 0x1FB6D),
                (0x1FB6A, 0x1FB6E),
                (0x1FB6B, 0x1FB6F),
                (0x1FB9A, 0x1FB9B),
            ] {
                complementary(a, b, w, h);
            }
        }
    }

    #[test]
    fn wedges_fill_their_corner_and_meet_the_sextant_grid() {
        let (w, h) = (16, 30);
        let third = h / 3;
        // ◣-like: lower left filled, upper right empty.
        let b = glyph(0x1FB3F, w, h); // upper middle left to lower right
        assert_eq!(b.alpha(0, h - 1), 255, "\n{}", picture(&b));
        assert_eq!(b.alpha(w - 1, 0), 0);
        // The left edge is filled from the first third down, like a
        // sextant column.
        assert!(b.alpha(0, third + 1) > 128, "\n{}", picture(&b));
        assert_eq!(b.alpha(0, third - 2), 0, "\n{}", picture(&b));
        // Upper right corner wedges.
        let b = glyph(0x1FB65, w, h); // upper left to lower middle right
        assert_eq!(b.alpha(w - 1, 0), 255, "\n{}", picture(&b));
        assert_eq!(b.alpha(0, h - 1), 0);
        assert!(b.alpha(w - 1, 2 * third - 2) > 128, "\n{}", picture(&b));
        assert_eq!(b.alpha(w - 1, 2 * third + 1), 0, "\n{}", picture(&b));
    }

    #[test]
    fn triangles_point_at_the_centre() {
        let (w, h) = (16, 30);
        let left = glyph(0x1FB6C, w, h);
        assert_eq!(left.alpha(0, h / 2), 255, "\n{}", picture(&left));
        assert_eq!(left.alpha(w - 1, h / 2), 0);
        assert_eq!(left.alpha(w / 2 + 2, h / 2), 0);
        let upper = glyph(0x1FB6D, w, h);
        assert_eq!(upper.alpha(w / 2, 0), 255);
        assert_eq!(upper.alpha(w / 2, h - 1), 0);
        let hourglass = glyph(0x1FB9A, w, h);
        assert_eq!(hourglass.alpha(w / 2, 0), 255);
        assert_eq!(hourglass.alpha(w / 2, h - 1), 255);
        assert_eq!(hourglass.alpha(0, h / 2), 0);
    }
}
