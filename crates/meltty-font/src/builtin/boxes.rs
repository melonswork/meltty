//! Box drawing, U+2500–U+257F.
//!
//! Lines are pixel-aligned rectangles centred in the cell, so the same
//! line in neighbouring cells lands on the same pixels. Light lines are
//! the cell metrics' box thickness `t`, heavy lines `2t`, and double lines
//! two light lines with a light line's gap between them (the gap sits
//! where a light line would be). Arcs and diagonals are anti-aliased
//! strokes whose straight ends match the lines exactly.

use swash::zeno::{Command, PathBuilder};

use super::Canvas;

/// The weight of one arm of a box drawing character.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Weight {
    None,
    Light,
    Heavy,
    Double,
}

use Weight::{Double, Heavy, Light, None as No};

/// Arms of U+2500–U+257F as up, right, down, left: `.` none, `l` light,
/// `h` heavy, `d` double. Spaces mark characters drawn otherwise (dashes,
/// arcs, diagonals).
const ARMS: [&[u8; 4]; 0x80] = [
    b".l.l", b".h.h", b"l.l.", b"h.h.", b"    ", b"    ", b"    ", b"    ", // 2500
    b"    ", b"    ", b"    ", b"    ", b".ll.", b".hl.", b".lh.", b".hh.", // 2508
    b"..ll", b"..lh", b"..hl", b"..hh", b"ll..", b"lh..", b"hl..", b"hh..", // 2510
    b"l..l", b"l..h", b"h..l", b"h..h", b"lll.", b"lhl.", b"hll.", b"llh.", // 2518
    b"hlh.", b"hhl.", b"lhh.", b"hhh.", b"l.ll", b"l.lh", b"h.ll", b"l.hl", // 2520
    b"h.hl", b"h.lh", b"l.hh", b"h.hh", b".lll", b".llh", b".hll", b".hlh", // 2528
    b".lhl", b".lhh", b".hhl", b".hhh", b"ll.l", b"ll.h", b"lh.l", b"lh.h", // 2530
    b"hl.l", b"hl.h", b"hh.l", b"hh.h", b"llll", b"lllh", b"lhll", b"lhlh", // 2538
    b"hlll", b"llhl", b"hlhl", b"hllh", b"hhll", b"llhh", b"lhhl", b"hhlh", // 2540
    b"lhhh", b"hlhh", b"hhhl", b"hhhh", b"    ", b"    ", b"    ", b"    ", // 2548
    b".d.d", b"d.d.", b".dl.", b".ld.", b".dd.", b"..ld", b"..dl", b"..dd", // 2550
    b"ld..", b"dl..", b"dd..", b"l..d", b"d..l", b"d..d", b"ldl.", b"dld.", // 2558
    b"ddd.", b"l.ld", b"d.dl", b"d.dd", b".dld", b".ldl", b".ddd", b"ld.d", // 2560
    b"dl.l", b"dd.d", b"ldld", b"dldl", b"dddd", b"    ", b"    ", b"    ", // 2568
    b"    ", b"    ", b"    ", b"    ", b"...l", b"l...", b".l..", b"..l.", // 2570
    b"...h", b"h...", b".h..", b"..h.", b".h.l", b"l.h.", b".l.h", b"h.l.", // 2578
];

/// Draws a box drawing character; false if `ch` is not one.
pub(super) fn draw(ch: char, c: &mut Canvas, t: u32) -> bool {
    let code = ch as u32;
    let Some(arms) = code.checked_sub(0x2500).and_then(|i| ARMS.get(i as usize)) else {
        return false;
    };
    let g = Geometry::new(c.width, c.height, t);
    match code {
        // Dashed lines: count, heavy, vertical.
        0x2504 => g.dashes(c, 3, Light, false),
        0x2505 => g.dashes(c, 3, Heavy, false),
        0x2506 => g.dashes(c, 3, Light, true),
        0x2507 => g.dashes(c, 3, Heavy, true),
        0x2508 => g.dashes(c, 4, Light, false),
        0x2509 => g.dashes(c, 4, Heavy, false),
        0x250A => g.dashes(c, 4, Light, true),
        0x250B => g.dashes(c, 4, Heavy, true),
        0x254C => g.dashes(c, 2, Light, false),
        0x254D => g.dashes(c, 2, Heavy, false),
        0x254E => g.dashes(c, 2, Light, true),
        0x254F => g.dashes(c, 2, Heavy, true),
        // Arcs: down and right, down and left, up and left, up and right.
        0x256D => g.arc(c, false, false),
        0x256E => g.arc(c, true, false),
        0x256F => g.arc(c, true, true),
        0x2570 => g.arc(c, false, true),
        0x2571 => g.diagonal(c, true),
        0x2572 => g.diagonal(c, false),
        0x2573 => {
            g.diagonal(c, true);
            g.diagonal(c, false);
        }
        _ => {
            let w = arms.map(|b| match b {
                b'l' => Light,
                b'h' => Heavy,
                b'd' => Double,
                _ => No,
            });
            g.arms(c, w);
        }
    }
    true
}

/// Line positions in one cell.
struct Geometry {
    width: u32,
    height: u32,
    light: u32,
    heavy: u32,
}

/// Start and end of a line `s` thick centred in `len`.
fn centred(len: u32, s: u32) -> (u32, u32) {
    let start = len.saturating_sub(s) / 2;
    (start, start + s)
}

/// Edges of the two lines of a double line centred in `len`: first line
/// `p[0]..p[1]`, second `p[2]..p[3]`.
fn double(len: u32, t: u32) -> [u32; 4] {
    let start = len.saturating_sub(3 * t) / 2;
    [start, start + t, start + 2 * t, start + 3 * t]
}

impl Geometry {
    fn new(width: u32, height: u32, t: u32) -> Geometry {
        // Keep double lines inside tiny cells.
        let light = t.min(width / 3).min(height / 3).max(1);
        Geometry {
            width,
            height,
            light,
            heavy: (2 * light).min(width.max(1)).min(height.max(1)),
        }
    }

    fn thickness(&self, w: Weight) -> u32 {
        match w {
            No => 0,
            Light | Double => self.light,
            Heavy => self.heavy,
        }
    }

    /// Draws the arms of a line or junction.
    fn arms(&self, c: &mut Canvas, [up, right, down, left]: [Weight; 4]) {
        // Horizontal arms run along x, vertical arms along y; both use
        // the same rules with the axes swapped.
        self.axis(
            (self.width, self.height),
            [left, right, up, down],
            &mut |a0, a1, b0, b1| c.rect(a0, b0, a1, b1, 255),
        );
        self.axis(
            (self.height, self.width),
            [up, down, left, right],
            &mut |a0, a1, b0, b1| c.rect(b0, a0, b1, a1, 255),
        );
    }

    /// Draws the two arms along one axis of length `len` (`across` wide):
    /// `start` (left/up) and `end` (right/down), joining the perpendicular
    /// arms `before` (up/left) and `after` (down/right). `fill` takes a
    /// rectangle as along-axis range then across-axis range.
    fn axis(
        &self,
        (len, across): (u32, u32),
        [start, end, before, after]: [Weight; 4],
        fill: &mut dyn FnMut(u32, u32, u32, u32),
    ) {
        let t = self.light;
        let mid = len / 2;
        // Where perpendicular lines cross this axis.
        let perp_double = before == Double || after == Double;
        let perp_through = before == Double && after == Double;
        let perp_single = [before, after]
            .into_iter()
            .filter(|&w| w != Double)
            .map(|w| self.thickness(w))
            .max()
            .unwrap_or(0);
        let pd = double(len, t);
        let ps = centred(len, perp_single);
        let own = centred(len, self.thickness(start).max(self.thickness(end)));

        // Where a single line of the start arm stops / the end arm starts.
        let single_stop = |other: Weight| -> (u32, u32) {
            if perp_double {
                if other != No {
                    (mid, mid)
                } else if perp_through {
                    // Stop at the near line of a passing double line.
                    (pd[1], pd[2])
                } else {
                    // Turn a corner at the far line.
                    (pd[3], pd[0])
                }
            } else if perp_single > 0 {
                (ps.1, ps.0)
            } else {
                (own.1, own.0)
            }
        };
        // Where one line of a double arm stops / starts; `side` is the
        // perpendicular arm on that line's side.
        let double_stop = |side: Weight| -> (u32, u32) {
            if perp_double {
                if side == Double {
                    (pd[1], pd[2])
                } else {
                    (pd[3], pd[0])
                }
            } else if perp_single > 0 {
                (ps.1, ps.0)
            } else {
                (mid, mid)
            }
        };

        for (is_start, arm, other) in [(true, start, end), (false, end, start)] {
            let range = |(stop, begin): (u32, u32)| {
                if is_start { (0, stop) } else { (begin, len) }
            };
            match arm {
                No => {}
                Double => {
                    let lines = double(across, t);
                    let (a0, a1) = range(double_stop(before));
                    fill(a0, a1, lines[0], lines[1]);
                    let (a0, a1) = range(double_stop(after));
                    fill(a0, a1, lines[2], lines[3]);
                }
                Light | Heavy => {
                    let (b0, b1) = centred(across, self.thickness(arm));
                    let (a0, a1) = range(single_stop(other));
                    fill(a0, a1, b0, b1);
                }
            }
        }
    }

    /// `n` dashes per cell, spaced so that runs of cells stay even.
    fn dashes(&self, c: &mut Canvas, n: u32, weight: Weight, vertical: bool) {
        let len = if vertical { self.height } else { self.width };
        let across = if vertical { self.width } else { self.height };
        let (b0, b1) = centred(across, self.thickness(weight));
        let slot = len as f32 / n as f32;
        let gap = (slot / 4.0).round().max(1.0).min(slot - 1.0).max(0.0);
        for i in 0..n {
            let a0 = (i as f32 * slot + gap / 2.0).round() as u32;
            let a1 = ((i + 1) as f32 * slot - gap / 2.0).round() as u32;
            if vertical {
                c.rect(b0, a0, b1, a1.max(a0 + 1), 255);
            } else {
                c.rect(a0, b0, a1.max(a0 + 1), b1, 255);
            }
        }
    }

    /// A light rounded corner joining the centre lines. `left`: the
    /// horizontal arm goes left (else right); `up`: the vertical arm goes
    /// up (else down).
    fn arc(&self, c: &mut Canvas, left: bool, up: bool) {
        let t = self.light as f32;
        let (w, h) = (self.width as f32, self.height as f32);
        // Centre lines of the light strokes, matching the straight lines.
        let x = centred(self.width, self.light).0 as f32 + t / 2.0;
        let y = centred(self.height, self.light).0 as f32 + t / 2.0;
        let (hx, vy) = (if left { -1.0 } else { 1.0 }, if up { -1.0 } else { 1.0 });
        let room_x = if left { x } else { w - x };
        let room_y = if up { y } else { h - y };
        // Leave a straight pixel at the cell edges so the ends are exact.
        let r = (room_x.min(room_y) - 1.0).max(t);
        // Quarter circle as a cubic Bézier.
        let k = 0.552_284_8 * r;
        let mut path: Vec<Command> = Vec::new();
        path.move_to((x, if up { -1.0 } else { h + 1.0 }))
            .line_to((x, y + vy * r))
            .curve_to(
                (x, y + vy * (r - k)),
                (x + hx * (r - k), y),
                (x + hx * r, y),
            )
            .line_to((if left { -1.0 } else { w + 1.0 }, y));
        c.stroke(&path, t);
    }

    /// A light diagonal from corner to corner, extended past the cell so
    /// diagonals in neighbouring cells meet.
    fn diagonal(&self, c: &mut Canvas, rising: bool) {
        let (w, h) = (self.width as f32, self.height as f32);
        let (y0, y1) = if rising { (h, 0.0) } else { (0.0, h) };
        let (dx, dy) = (w / 2.0, (y1 - y0) / 2.0);
        let mut path: Vec<Command> = Vec::new();
        path.move_to((-dx, y0 - dy)).line_to((w + dx, y1 + dy));
        // Diagonals look thinner than straight lines of the same width.
        c.stroke(&path, self.light as f32 * 1.2);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{SIZES, metrics, picture};
    use super::super::{GlyphBitmap, draw};

    fn glyph(ch: char, w: u32, h: u32, t: u32) -> GlyphBitmap {
        draw(ch, &metrics(w, h, t), 1).unwrap()
    }

    fn solid(b: &GlyphBitmap, x: u32, y: u32) -> bool {
        b.alpha(x, y) == 255
    }

    /// Rows (or columns) where a straight line crosses the left (top) edge.
    fn edge_hits(b: &GlyphBitmap, vertical: bool, at_end: bool) -> Vec<u32> {
        if vertical {
            let y = if at_end { b.height - 1 } else { 0 };
            (0..b.width).filter(|&x| solid(b, x, y)).collect()
        } else {
            let x = if at_end { b.width - 1 } else { 0 };
            (0..b.height).filter(|&y| solid(b, x, y)).collect()
        }
    }

    #[test]
    fn lines_span_the_cell_and_meet_their_neighbours() {
        for (w, h, t) in SIZES {
            // A horizontal line leaves the right edge on the rows it enters
            // the left edge of the next cell, and the same for verticals.
            let line = glyph('─', w, h, t);
            assert_eq!(
                edge_hits(&line, false, false),
                edge_hits(&line, false, true)
            );
            let rows = edge_hits(&line, false, false);
            assert_eq!(rows.len() as u32, t.min(w / 3).min(h / 3).max(1));
            for x in 0..w {
                assert!(
                    rows.iter().all(|&y| solid(&line, x, y)),
                    "gap\n{}",
                    picture(&line)
                );
            }
            let cross = glyph('┼', w, h, t);
            for ch in ['├', '┤', '┌', '┐', '└', '┘', '┬', '┴', '╴', '╶'] {
                let b = glyph(ch, w, h, t);
                for at_end in [false, true] {
                    let hits = edge_hits(&b, false, at_end);
                    assert!(hits.is_empty() || hits == rows, "{ch:?}\n{}", picture(&b));
                }
            }
            // ┼ connects in all four directions at the shared positions.
            let cols = edge_hits(&glyph('│', w, h, t), true, false);
            assert_eq!(
                edge_hits(&cross, false, false),
                rows,
                "\n{}",
                picture(&cross)
            );
            assert_eq!(edge_hits(&cross, false, true), rows);
            assert_eq!(edge_hits(&cross, true, false), cols);
            assert_eq!(edge_hits(&cross, true, true), cols);
            // A light cross is the union of its lines: no blobs.
            let ink = cross.data.iter().filter(|&&a| a == 255).count() as u32;
            assert_eq!(
                ink,
                w * rows.len() as u32 + h * cols.len() as u32 - (rows.len() * cols.len()) as u32
            );
        }
    }

    #[test]
    fn heavy_and_double_lines_meet_their_neighbours() {
        for (w, h, t) in SIZES[1..].iter().copied() {
            let heavy = edge_hits(&glyph('━', w, h, t), false, false);
            assert_eq!(heavy.len() as u32, 2 * t);
            for ch in ['┏', '┓', '┣', '┫', '╋', '┿', '┯', '╺', '╸'] {
                let b = glyph(ch, w, h, t);
                for at_end in [false, true] {
                    let hits = edge_hits(&b, false, at_end);
                    assert!(hits.is_empty() || hits == heavy, "{ch:?}\n{}", picture(&b));
                }
            }
            let double = edge_hits(&glyph('═', w, h, t), false, false);
            assert_eq!(double.len() as u32, 2 * t);
            let vdouble = edge_hits(&glyph('║', w, h, t), true, false);
            for ch in ['╔', '╗', '╠', '╣', '╦', '╩', '╬', '╒', '╪', '╤'] {
                let b = glyph(ch, w, h, t);
                for at_end in [false, true] {
                    let hits = edge_hits(&b, false, at_end);
                    assert!(hits.is_empty() || hits == double, "{ch:?}\n{}", picture(&b));
                }
            }
            for ch in ['╔', '╗', '╠', '╣', '╦', '╩', '╬', '╓', '╫', '╥'] {
                let b = glyph(ch, w, h, t);
                for at_end in [false, true] {
                    let hits = edge_hits(&b, true, at_end);
                    assert!(
                        hits.is_empty() || hits == vdouble,
                        "{ch:?}\n{}",
                        picture(&b)
                    );
                }
            }
        }
    }

    #[test]
    fn double_corners_are_closed_and_crossings_open() {
        let (w, h, t) = (16, 30, 2);
        let [x0, _, x2, x3] = super::double(w, t);
        let [y0, _, y2, y3] = super::double(h, t);
        // ╔: both corners are closed, the gap between the lines is empty.
        let b = glyph('╔', w, h, t);
        assert!(solid(&b, x0, y0) && solid(&b, x2, y2), "\n{}", picture(&b));
        assert!(!solid(&b, x0 - 1, y0) && !solid(&b, x0, y0 - 1));
        assert!(!solid(&b, x0 + t, y0 + t));
        // ╬: the lines break where they cross, leaving the centre empty.
        let b = glyph('╬', w, h, t);
        assert!(
            !solid(&b, (x0 + x3) / 2, (y0 + y3) / 2),
            "\n{}",
            picture(&b)
        );
        assert!(!solid(&b, x0, (y0 + y3) / 2) && !solid(&b, (x0 + x3) / 2, y0));
        // ╤: the single down arm stops at the lower double line.
        let b = glyph('╤', w, h, t);
        let x = super::centred(w, t).0;
        assert!(
            !solid(&b, x, y0 + t) && solid(&b, x, y2),
            "\n{}",
            picture(&b)
        );
    }

    #[test]
    fn dashes_arcs_and_diagonals_have_ink_in_the_right_places() {
        for (w, h, t) in SIZES {
            for (ch, n) in [('┄', 3u32), ('┈', 4), ('╌', 2)] {
                if w < 2 * n {
                    continue;
                }
                let b = glyph(ch, w, h, t);
                let y = super::centred(h, t).0;
                let runs = (0..w)
                    .filter(|&x| solid(&b, x, y) && (x == 0 || !solid(&b, x - 1, y)))
                    .count();
                assert_eq!(runs as u32, n, "{ch:?}\n{}", picture(&b));
            }
            // ╭ meets a horizontal line on the right and a vertical one below.
            let arc = glyph('╭', w, h, t);
            let line = glyph('─', w, h, t);
            let rows = edge_hits(&line, false, true);
            assert_eq!(edge_hits(&arc, false, true), rows, "\n{}", picture(&arc));
            assert!(edge_hits(&arc, false, false).is_empty());
            let cols = edge_hits(&glyph('│', w, h, t), true, true);
            assert_eq!(edge_hits(&arc, true, true), cols, "\n{}", picture(&arc));
            // ╱ touches the bottom-left and top-right corners.
            let d = glyph('╱', w, h, t);
            assert!(
                d.alpha(0, h - 1) > 0 && d.alpha(w - 1, 0) > 0,
                "\n{}",
                picture(&d)
            );
            assert!(d.alpha(0, 0) == 0 && d.alpha(w - 1, h - 1) == 0);
        }
    }
}
