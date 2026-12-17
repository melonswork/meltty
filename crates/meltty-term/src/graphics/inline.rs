//! Inline images: anonymous images placed at the cursor by sixel and
//! iTerm2's OSC 1337 files, kept in the same store as kitty's images.
//!
//! They scroll with the text like kitty placements and are drawn under
//! the text but above the cell backgrounds. Like in iTerm2, xterm, foot
//! and WezTerm, they are cut out of the cells where text is erased or
//! written, and a new image takes over the cells it covers from older
//! ones (unless it is transparent), so programs that redraw an image in
//! place (video players printing sixel frames) do not pile up images,
//! and those that erase one with spaces or `EL` see it go.

use std::ops::Range;

use super::placement::{CellSize, Holes, Placement, SrcRect};
use super::store::{Animation, AnimationState, Frame, Image, ImageData, MAX_PLACEMENTS, next_key};
use super::{Graphics, Screen};

/// Z-index of inline images: under the text, over the backgrounds.
pub(crate) const INLINE_Z: i32 = -1;

/// The absolute lines the inline images of a screen may cover, so text
/// written elsewhere (below images that scrolled up, the common case)
/// does not look at every placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InlineLines {
    /// No inline image.
    None,
    /// Not known: look at the placements.
    Unknown,
    /// Within `top..bottom` at the cell size `cell`.
    Within {
        top: i64,
        bottom: i64,
        cell: CellSize,
    },
}

impl InlineLines {
    /// Take in a placement of `rows` rows at `line`, at the cell size
    /// `cell`.
    pub fn add(&mut self, line: i64, rows: i64, cell: CellSize) {
        let (top, bottom) = (line, line.saturating_add(rows.max(1)));
        *self = match *self {
            InlineLines::None => InlineLines::Within { top, bottom, cell },
            InlineLines::Within {
                top: t,
                bottom: b,
                cell: c,
            } if c == cell => InlineLines::Within {
                top: t.min(top),
                bottom: b.max(bottom),
                cell,
            },
            _ => InlineLines::Unknown,
        };
    }

    /// Whether text on `lines` at the cell size `cell` cannot touch an
    /// inline image.
    fn misses(&self, lines: &Range<i64>, cell: CellSize) -> bool {
        match *self {
            InlineLines::None => true,
            InlineLines::Unknown => false,
            InlineLines::Within {
                top,
                bottom,
                cell: c,
            } => c == cell && (lines.end <= top || lines.start >= bottom),
        }
    }
}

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
            holes: None,
        };
        if image.opaque || place.owns_cells {
            let (cols, rows) = placement.size_in_cells(cell);
            let lines = place.line..place.line.saturating_add(i64::from(rows));
            let cols = place.col..place.col.saturating_add(i64::from(cols));
            self.cut_inline(screen, lines, cols, u32::MAX, cell);
        }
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
        let rows = placement.height_in_rows(cell);
        self.inline[screen as usize].add(place.line, rows, cell);
        img.placements.push(placement);
        let key = img.key;
        self.set_mut(screen).add(img);
        self.enforce_quota(Some(key));
        self.has_image(key).then_some(key)
    }

    /// Whether text erased or written may cut inline images
    /// ([`Graphics::cut_inline`]): cheap, for hot paths.
    #[inline]
    pub(crate) fn may_cut(&self) -> bool {
        self.inline != [InlineLines::None; 2]
    }

    /// Cut the cells `cols` of absolute lines `lines` out of the inline
    /// placements on `screen`: text was erased or written there, or a new
    /// image covers them. A placement left with no cell to draw in (in
    /// the first `screen_cols` columns) goes, and so does an image left
    /// without placements.
    pub(crate) fn cut_inline(
        &mut self,
        screen: Screen,
        lines: Range<i64>,
        cols: Range<i64>,
        screen_cols: u32,
        cell: CellSize,
    ) {
        if self.inline[screen as usize].misses(&lines, cell) {
            return;
        }
        let set = self.set_mut(screen);
        let (mut left, mut emptied) = (InlineLines::None, false);
        for img in set.images.iter_mut().filter(|img| img.inline) {
            img.placements.retain_mut(|p| {
                let gone = cut(p, &lines, &cols, screen_cols, cell);
                if !gone {
                    left.add(p.line, p.height_in_rows(cell), cell);
                }
                !gone
            });
            emptied |= img.placements.is_empty();
        }
        if emptied {
            set.images
                .retain(|img| !img.inline || !img.placements.is_empty());
            self.remove_orphans(screen);
        }
        self.inline[screen as usize] = left;
    }
}

/// Cut the cells `cols` of lines `lines` out of `p`. Returns whether
/// nothing is left of it in the first `screen_cols` columns.
fn cut(
    p: &mut Placement,
    lines: &Range<i64>,
    cols: &Range<i64>,
    screen_cols: u32,
    cell: CellSize,
) -> bool {
    let (w, h) = p.size_in_cells(cell);
    let (top, bottom) = (
        lines.start.max(p.line),
        lines.end.min(p.line.saturating_add(i64::from(h))),
    );
    let (left, right) = (
        cols.start.max(p.col),
        cols.end.min(p.col.saturating_add(i64::from(w))),
    );
    if top >= bottom || left >= right {
        return false;
    }
    let holes = match &mut p.holes {
        Some(holes) => holes,
        None => match Holes::new(w, h) {
            Some(holes) => p.holes.insert(Box::new(holes)),
            // Too big to cut into: it goes whole.
            None => return true,
        },
    };
    // Within the box: the differences fit in u32.
    holes.cut(
        (left - p.col) as u32..(right - p.col) as u32,
        (top - p.line) as u32..(bottom - p.line) as u32,
    );
    let visible = (i64::from(screen_cols) - p.col).clamp(0, i64::from(w));
    holes.covers(visible as u32)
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
