//! Shelf packing for the glyph atlas.
//!
//! Glyphs of one font size have similar heights, which is the case shelf
//! packing is good at: rectangles go left to right into horizontal shelves,
//! each shelf as tall as the first rectangle that opened it (rounded up a
//! little so that slightly taller glyphs fit too). The atlas never frees
//! single glyphs, only everything at once, so there is no deallocation and
//! no fragmentation to manage.
//!
//! The packer can grow: a wider area gives every shelf more room on the
//! right, a taller one room for more shelves. Existing positions never move,
//! so the texture contents can be copied over as they are.

/// Shelf heights are rounded up to a multiple of this, so glyphs a pixel or
/// two taller than the one that opened a shelf still fit into it.
const SHELF_ROUNDING: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shelf {
    y: u32,
    height: u32,
    /// Width already used, from the left edge.
    used: u32,
}

/// Packs rectangles into a `width × height` area.
#[derive(Clone, Debug)]
pub(crate) struct ShelfPacker {
    width: u32,
    height: u32,
    shelves: Vec<Shelf>,
    /// Top of the unused area below the last shelf.
    next_y: u32,
    /// Area of all allocations, for statistics.
    used_area: u64,
}

impl ShelfPacker {
    pub(crate) fn new(width: u32, height: u32) -> ShelfPacker {
        ShelfPacker {
            width,
            height,
            shelves: Vec::new(),
            next_y: 0,
            used_area: 0,
        }
    }

    pub(crate) fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Fraction of the area covered by allocations.
    pub(crate) fn occupancy(&self) -> f64 {
        let area = u64::from(self.width) * u64::from(self.height);
        if area == 0 {
            0.0
        } else {
            self.used_area as f64 / area as f64
        }
    }

    /// Forgets every allocation; the size stays.
    pub(crate) fn clear(&mut self) {
        self.shelves.clear();
        self.next_y = 0;
        self.used_area = 0;
    }

    /// Enlarges the area. Existing allocations keep their positions.
    pub(crate) fn grow(&mut self, width: u32, height: u32) {
        debug_assert!(width >= self.width && height >= self.height);
        self.width = self.width.max(width);
        self.height = self.height.max(height);
    }

    /// Finds room for a `w × h` rectangle and returns its top-left corner,
    /// or `None` when it does not fit.
    pub(crate) fn allocate(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        if w == 0 || h == 0 || w > self.width || h > self.height {
            return None;
        }
        let can_open_shelf = self.height - self.next_y >= h;
        // Best fit among the existing shelves: the least wasted height. While
        // a new shelf could still be opened, shelves much taller than the
        // rectangle are not used, so that small glyphs do not waste tall
        // shelves; once the area is full of shelves anything that fits goes.
        let max_waste = if can_open_shelf {
            h / 4 + SHELF_ROUNDING
        } else {
            u32::MAX
        };
        let best = self
            .shelves
            .iter()
            .enumerate()
            .filter(|(_, s)| s.height >= h && s.height - h <= max_waste && self.width - s.used >= w)
            .min_by_key(|(_, s)| s.height)
            .map(|(i, _)| i);
        let pos = if let Some(i) = best {
            let shelf = &mut self.shelves[i];
            let x = shelf.used;
            shelf.used += w;
            (x, shelf.y)
        } else if can_open_shelf {
            let height = h
                .next_multiple_of(SHELF_ROUNDING)
                .min(self.height - self.next_y);
            let y = self.next_y;
            self.shelves.push(Shelf { y, height, used: w });
            self.next_y += height;
            (0, y)
        } else {
            return None;
        };
        self.used_area += u64::from(w) * u64::from(h);
        Some(pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that no two rectangles overlap and all lie inside the area.
    fn assert_disjoint(packer: &ShelfPacker, rects: &[(u32, u32, u32, u32)]) {
        let (aw, ah) = packer.size();
        for (i, a) in rects.iter().enumerate() {
            assert!(
                a.0 + a.2 <= aw && a.1 + a.3 <= ah,
                "{a:?} outside {aw}x{ah}"
            );
            for b in &rects[i + 1..] {
                let overlap =
                    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3;
                assert!(!overlap, "{a:?} overlaps {b:?}");
            }
        }
    }

    #[test]
    fn packs_left_to_right_then_opens_shelves() {
        let mut p = ShelfPacker::new(32, 32);
        assert_eq!(p.allocate(10, 8), Some((0, 0)));
        assert_eq!(p.allocate(10, 7), Some((10, 0)));
        assert_eq!(p.allocate(10, 8), Some((20, 0)));
        // No room left on the first shelf.
        assert_eq!(p.allocate(10, 8), Some((0, 8)));
    }

    #[test]
    fn rejects_empty_and_oversized_rectangles() {
        let mut p = ShelfPacker::new(16, 16);
        assert_eq!(p.allocate(0, 4), None);
        assert_eq!(p.allocate(4, 0), None);
        assert_eq!(p.allocate(17, 1), None);
        assert_eq!(p.allocate(1, 17), None);
        assert_eq!(p.allocate(16, 16), Some((0, 0)));
        assert_eq!(p.allocate(1, 1), None);
    }

    #[test]
    fn small_rectangles_do_not_waste_tall_shelves_while_space_remains() {
        let mut p = ShelfPacker::new(64, 64);
        assert_eq!(p.allocate(4, 40), Some((0, 0)));
        // A 4 px tall glyph opens its own shelf instead of using the 40 px one.
        assert_eq!(p.allocate(4, 4), Some((0, 40)));
        // A 20 px glyph still opens a shelf of its own (20 px are left)...
        assert_eq!(p.allocate(4, 20), Some((0, 44)));
        // ...but once no new shelf fits, the tall shelf takes anything.
        assert_eq!(p.allocate(4, 4), Some((4, 40)));
        // Best fit: the 20 px shelf wastes less than the 40 px one.
        assert_eq!(p.allocate(4, 10), Some((4, 44)));
        assert_eq!(p.allocate(4, 30), Some((4, 0)));
    }

    #[test]
    fn growing_keeps_positions_and_adds_room() {
        let mut p = ShelfPacker::new(16, 8);
        assert_eq!(p.allocate(16, 8), Some((0, 0)));
        assert_eq!(p.allocate(8, 8), None);
        p.grow(32, 8);
        // The existing shelf extends to the right.
        assert_eq!(p.allocate(8, 8), Some((16, 0)));
        assert_eq!(p.allocate(8, 8), Some((24, 0)));
        assert_eq!(p.allocate(8, 8), None);
        p.grow(32, 16);
        assert_eq!(p.allocate(8, 8), Some((0, 8)));
    }

    #[test]
    fn clear_forgets_allocations() {
        let mut p = ShelfPacker::new(8, 8);
        assert!(p.allocate(8, 8).is_some());
        p.clear();
        assert_eq!(p.occupancy(), 0.0);
        assert_eq!(p.allocate(8, 8), Some((0, 0)));
    }

    #[test]
    fn typical_glyph_mix_packs_densely_without_overlap() {
        let mut p = ShelfPacker::new(512, 512);
        let mut rects = Vec::new();
        // Deterministic pseudo-random glyph sizes around a 14x18 cell.
        let mut seed = 0x2545_f491_u32;
        loop {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let w = 6 + seed % 10;
            let h = 10 + (seed >> 8) % 10;
            match p.allocate(w, h) {
                Some((x, y)) => rects.push((x, y, w, h)),
                None => break,
            }
        }
        assert_disjoint(&p, &rects);
        assert!(p.occupancy() > 0.7, "occupancy {}", p.occupancy());
    }
}
