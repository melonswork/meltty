//! Inline images: anonymous images placed at the cursor by sixel and
//! iTerm2's OSC 1337 files, kept in the same store as kitty's images.
//!
//! They scroll with the text like kitty placements and are drawn under
//! the text (so text later written over them stays readable) but above
//! the cell backgrounds. A new inline image replaces the older ones it
//! hides completely, so programs that redraw an image in place (video
//! players printing sixel frames) do not pile up images.

use super::placement::{CellSize, Placement, PxRect, SrcRect};
use super::store::{Animation, AnimationState, Frame, Image, ImageData, MAX_PLACEMENTS, next_key};
use super::{Graphics, Screen};

/// Z-index of inline images: under the text, over the backgrounds.
pub(crate) const INLINE_Z: i32 = -1;

/// An inline image to store.
#[derive(Debug, Clone)]
pub(crate) struct InlineImage {
    pub width: u32,
    pub height: u32,
    /// Fully composed RGBA frames, at least one. More than one animates.
    pub frames: Vec<Frame>,
    /// Loops an animation plays; 0 loops forever.
    pub loops: u32,
    /// No pixel of any frame is transparent.
    pub opaque: bool,
}

/// Where an inline image goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct InlinePlace {
    /// Absolute line and column of the top-left cell.
    pub line: i64,
    pub col: i64,
    /// Size of the image's box in cells; 0 = its own size in pixels.
    pub cols: u32,
    pub rows: u32,
    /// Size drawn in the box (anchored at its top-left corner), in cells,
    /// fractions allowed; `None` fills the box.
    pub extent: Option<(f32, f32)>,
    /// The image takes over the cells of its box (iTerm2): older inline
    /// images inside the box go even where it is transparent.
    pub owns_cells: bool,
}

impl Graphics {
    /// Store `image` on `screen` with one placement at `place`. Returns
    /// its key, or `None` if the screen has too many placements.
    pub(crate) fn add_inline(
        &mut self,
        screen: Screen,
        image: InlineImage,
        place: InlinePlace,
        cell: CellSize,
    ) -> Option<u64> {
        let placement = Placement {
            id: 0,
            serial: next_key(),
            line: place.line,
            col: place.col,
            x_off: 0,
            y_off: 0,
            src: SrcRect {
                x: 0.0,
                y: 0.0,
                w: image.width as f32,
                h: image.height as f32,
            },
            cols: place.cols,
            rows: place.rows,
            z: INLINE_Z,
            is_virtual: false,
            parent: None,
            extent: place.extent,
        };
        self.remove_covered(screen, &placement, image.opaque, place.owns_cells, cell);
        let total: usize = self
            .set(screen)
            .images
            .iter()
            .map(|img| img.placements.len())
            .sum();
        if total >= MAX_PLACEMENTS {
            log::debug!("graphics: too many placements, inline image dropped");
            return None;
        }
        let animated = image.frames.len() > 1;
        let mut img = Image::new(image.width, image.height, ImageData::Rgba(image.frames));
        img.inline = true;
        img.atime = self.tick();
        if animated {
            img.animation = Animation {
                state: AnimationState::Running,
                max_loops: image.loops,
                ..Animation::default()
            };
        }
        img.placements.push(placement);
        let key = img.key;
        self.set_mut(screen).images.push(img);
        self.enforce_quota(Some(key));
        self.has_image(key).then_some(key)
    }

    /// Remove the inline placements `new` hides: those whose pixels it
    /// covers if it is `opaque`, those whose cells it covers if it
    /// `owns_cells`.
    fn remove_covered(
        &mut self,
        screen: Screen,
        new: &Placement,
        opaque: bool,
        owns_cells: bool,
        cell: CellSize,
    ) {
        if !opaque && !owns_cells {
            return;
        }
        let rect = absolute_rect(new, cell);
        let boxed = cell_box(new, cell);
        let set = self.set_mut(screen);
        let mut emptied = false;
        for img in set.images.iter_mut().filter(|img| img.inline) {
            img.placements.retain(|p| {
                let hidden = (opaque && contains(rect, absolute_rect(p, cell)))
                    || (owns_cells && contains(boxed, cell_box(p, cell)));
                !hidden
            });
            emptied |= img.placements.is_empty();
        }
        if emptied {
            set.images
                .retain(|img| !img.inline || !img.placements.is_empty());
            self.remove_orphans(screen);
        }
    }
}

/// The pixels a placement covers, with absolute lines as rows.
fn absolute_rect(p: &Placement, cell: CellSize) -> PxRect {
    p.dest(p.line as f64, p.col as f64, cell)
}

/// The cells of a placement's box, in pixels like [`absolute_rect`].
fn cell_box(p: &Placement, cell: CellSize) -> PxRect {
    let (cols, rows) = p.size_in_cells(cell);
    let (cw, ch) = (f64::from(cell.w), f64::from(cell.h));
    PxRect {
        left: p.col as f64 * cw,
        top: p.line as f64 * ch,
        right: (p.col as f64 + f64::from(cols)) * cw,
        bottom: (p.line as f64 + f64::from(rows)) * ch,
    }
}

/// Whether `outer` contains `inner` (up to rounding).
fn contains(outer: PxRect, inner: PxRect) -> bool {
    const EPS: f64 = 0.01;
    inner.left >= outer.left - EPS
        && inner.top >= outer.top - EPS
        && inner.right <= outer.right + EPS
        && inner.bottom <= outer.bottom + EPS
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: CellSize = CellSize { w: 10, h: 20 };

    fn image(w: u32, h: u32, opaque: bool) -> InlineImage {
        InlineImage {
            width: w,
            height: h,
            frames: vec![Frame::new(vec![0xff; (w * h * 4) as usize])],
            loops: 0,
            opaque,
        }
    }

    fn at(line: i64, col: i64) -> InlinePlace {
        InlinePlace {
            line,
            col,
            cols: 0,
            rows: 0,
            extent: None,
            owns_cells: false,
        }
    }

    #[test]
    fn an_opaque_image_replaces_the_ones_it_hides() {
        let mut g = Graphics::new(1 << 30);
        let small = g.add_inline(Screen::Primary, image(10, 20, true), at(1, 1), CELL);
        let other = g.add_inline(Screen::Primary, image(10, 20, true), at(9, 9), CELL);
        let big = g.add_inline(Screen::Primary, image(30, 60, true), at(0, 0), CELL);
        assert!(!g.has_image(small.unwrap()));
        assert!(g.has_image(other.unwrap()));
        assert!(g.has_image(big.unwrap()));
        // A transparent image hides nothing.
        let k = g.add_inline(Screen::Primary, image(30, 60, false), at(0, 0), CELL);
        assert!(g.has_image(big.unwrap()) && g.has_image(k.unwrap()));
    }

    #[test]
    fn cell_owners_replace_images_in_their_box() {
        let mut g = Graphics::new(1 << 30);
        let old = g.add_inline(Screen::Primary, image(5, 5, false), at(2, 2), CELL);
        let place = InlinePlace {
            cols: 3,
            rows: 3,
            extent: Some((0.5, 0.5)),
            owns_cells: true,
            ..at(1, 1)
        };
        g.add_inline(Screen::Primary, image(5, 5, false), place, CELL);
        assert!(!g.has_image(old.unwrap()));
    }

    #[test]
    fn animations_run() {
        let mut g = Graphics::new(1 << 30);
        let mut img = image(1, 1, true);
        img.frames.push(Frame {
            gap: 50,
            ..img.frames[0].clone()
        });
        img.loops = 3;
        let key = g.add_inline(Screen::Primary, img, at(0, 0), CELL).unwrap();
        let set = g.set(Screen::Primary);
        let stored = &set.images[set.by_key(key).unwrap()];
        assert!(stored.inline);
        assert_eq!(stored.animation.state, AnimationState::Running);
        assert_eq!(stored.animation.max_loops, 3);
    }

    #[test]
    fn too_big_for_the_quota_is_dropped() {
        let mut g = Graphics::new(100);
        assert!(
            g.add_inline(Screen::Primary, image(10, 10, true), at(0, 0), CELL)
                .is_none()
        );
        assert_eq!(g.stats().images, 0);
    }
}
