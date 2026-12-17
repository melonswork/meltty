//! Terminal graphics: an image store shared by the image protocols, the
//! kitty graphics protocol on top of it, and the inline images sixel and
//! iTerm2's OSC 1337 files place at the cursor.
//!
//! Images are decoded to RGBA (or kept as palette indices) when they
//! arrive (image files after the parser paused for them, see
//! [`Terminal::advance_until_image`](crate::Terminal::advance_until_image))
//! and charged to a per-terminal memory quota
//! ([`TermConfig::image_memory_limit`](crate::TermConfig::image_memory_limit));
//! when the quota is exceeded, images without visible placements go
//! first, least recently used first. Image data still being received
//! (chunked kitty transmissions, iTerm2 multipart files, the sixel
//! canvas) is charged too, and evicts images to make room as it grows;
//! decoders ask for room for the pixels before decoding them. So the
//! quota bounds the memory images take, not only the images stored.
//! Like kitty, the primary and alternate screens have separate images.
//!
//! Placements are anchored to absolute grid lines, so they scroll with
//! the text into the scrollback and are dropped with it. The renderer
//! gets them with [`Terminal::image_draws`](crate::Terminal::image_draws)
//! and the pixels with
//! [`Terminal::image_pixels`](crate::Terminal::image_pixels).
//!
//! See <https://sw.kovidgoyal.net/kitty/graphics-protocol/>.

mod animation;
mod base64;
mod command;
mod decode;
mod deferred;
mod delete;
mod file;
mod inline;
pub(crate) mod iterm;
pub(crate) mod kitty;
mod placeholder;
mod placement;
mod put;
mod shm;
pub(crate) mod sixel;
mod store;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use crate::row::Row;
use placeholder::Run;
use store::{Image, ImageSet, MAX_IMAGES};

pub(crate) use deferred::Done;
pub use deferred::{DecodedImage, ImageDecode, ImageRoom};
pub use placeholder::PLACEHOLDER;

pub(crate) use decode::IndexedPalette;
use inline::InlineLines;
pub(crate) use inline::{InlineImage, InlinePlace};
pub(crate) use kitty::Context;
use placement::Holes;
pub(crate) use placement::{CellSize, ScrollEvent};
pub(crate) use store::Frame;

/// Largest width or height of an image, in pixels (as in kitty).
pub const MAX_DIMENSION: u32 = 10_000;

/// Placements with a z-index below this are drawn under the cell
/// backgrounds (kitty: below -1,073,741,824).
pub const BELOW_BACKGROUND_Z: i32 = i32::MIN / 2;

/// Z-index of images shown by Unicode placeholders: below the text, so
/// the cursor is drawn over them (like kitty).
const PLACEHOLDER_Z: i32 = -1;

/// Most transmitted bytes accepted for one image (kitty's limit; the
/// memory limit can lower it).
const MAX_DATA_SIZE: usize = 400_000_000;

/// A rectangle in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ImageRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// One image placement, or part of one, to draw: an inline image that text
/// was erased or written over is drawn around those cells, in parts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImageDraw {
    /// The image ([`Terminal::image_pixels`](crate::Terminal::image_pixels)).
    /// Keys are unique in the process, so they can key a texture cache
    /// shared by several terminals.
    pub image: u64,
    /// The part of the image to draw, in image pixels (within the image).
    pub src: ImageRect,
    /// Where to draw it, in pixels relative to the top-left corner of the
    /// cell grid (the first visible row). Clipped to the visible rows (and
    /// `src` with it); may extend past the last column.
    pub dst: ImageRect,
    /// Stacking order: negative below the text, below
    /// [`BELOW_BACKGROUND_Z`] also below cell backgrounds.
    pub z: i32,
}

/// The pixels of an image, as currently shown.
#[derive(Debug, Clone)]
pub struct ImagePixels {
    pub width: u32,
    pub height: u32,
    /// Straight (not premultiplied) RGBA, `width × height × 4` bytes.
    pub rgba: Arc<Vec<u8>>,
    /// Changes whenever the pixels change (animation frames, edits, a new
    /// palette for indexed colour images): re-upload when it does.
    pub version: u64,
}

/// What the image store holds (both screens).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImageStats {
    /// Stored images.
    pub images: usize,
    /// Their placements (virtual ones included).
    pub placements: usize,
    /// Memory charged to the quota, in bytes: the images and the image
    /// data still being received.
    pub bytes: usize,
}

/// An error answered to the client: `CODE:message`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GraphicsError {
    /// POSIX-style error name (`ENOENT`, `EINVAL`, …).
    pub code: &'static str,
    pub msg: String,
}

impl GraphicsError {
    pub fn new(code: &'static str, msg: impl Into<String>) -> GraphicsError {
        GraphicsError {
            code,
            msg: msg.into(),
        }
    }

    /// The memory quota cannot make room for an image's pixels.
    pub fn no_room() -> GraphicsError {
        GraphicsError::new("ENOSPC", "Image larger than the image memory left")
    }
}

/// Which screen's images a command works on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Screen {
    Primary = 0,
    Alternate = 1,
}

/// The visible part of a screen, for drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct View {
    pub screen: Screen,
    /// Absolute line of the first visible row.
    pub top: i64,
    pub rows: usize,
    pub cell: CellSize,
}

/// The graphics state of a terminal.
#[derive(Debug, Clone)]
pub(crate) struct Graphics {
    /// Images of the primary and alternate screens.
    screens: [ImageSet; 2],
    /// Memory limit in bytes; 0 turns graphics off.
    limit: usize,
    /// Logical clock for least-recently-used eviction.
    clock: u64,
    /// Bytes image data being received may still grow by without looking
    /// at the quota again: what was free the last time, less what was
    /// taken since. Storing images sets it to 0.
    room: usize,
    /// A chunked transmission in progress.
    loading: Option<kitty::Loading>,
    /// A transmission the last command finished, to decode.
    decoding: Option<kitty::Job>,
    /// Decoded payload of the command being handled (reused).
    payload: Vec<u8>,
    /// What was drawn last, to tell visible placements from others.
    last_view: Option<View>,
    /// Placeholder runs of the frame being listed (reused).
    runs: Vec<Run>,
    /// Top-left placeholder cell (viewport row, column) of each virtual
    /// placement shown, by (image key, placement serial) (reused).
    shown_virtual: HashMap<(u64, u64), (i64, i64)>,
    /// The virtual placements placeholders can show, as (image index,
    /// placement index) by (image id, placement id), with placement id 0
    /// for an image's first one (reused).
    virtuals: HashMap<(u32, u32), (usize, usize)>,
    /// Where relative placements are, worked out once per frame (reused).
    resolver: Resolver,
    /// The sixel image being received.
    sixel: Option<Box<sixel::Decoder>>,
    /// Sixel modes and the shared colour registers.
    sixel_settings: sixel::Settings,
    /// Work the sixel data so far has paid for and images have not
    /// spent ([`sixel::Decoder::credit`]).
    sixel_credit: u64,
    /// Where the inline images of each screen may be.
    inline: [InlineLines; 2],
    /// The iTerm2 multipart file being received.
    upload: Option<Box<iterm::Upload>>,
}

impl Graphics {
    /// Graphics with a memory limit of `limit` bytes (0 = off).
    pub fn new(limit: usize) -> Graphics {
        Graphics {
            screens: Default::default(),
            limit,
            clock: 0,
            room: 0,
            loading: None,
            decoding: None,
            payload: Vec::new(),
            last_view: None,
            runs: Vec::new(),
            shown_virtual: HashMap::new(),
            virtuals: HashMap::new(),
            resolver: Resolver::default(),
            sixel: None,
            sixel_settings: sixel::Settings::default(),
            sixel_credit: sixel::MAX_CREDIT,
            inline: [InlineLines::None; 2],
            upload: None,
        }
    }

    /// Whether image protocols are enabled.
    pub fn enabled(&self) -> bool {
        self.limit > 0
    }

    /// Change the memory limit, evicting images if needed (0 frees
    /// everything).
    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
        if limit == 0 {
            *self = Graphics::new(0);
        } else {
            self.enforce_quota(None);
        }
    }

    /// Full reset (RIS): the grids are new, so every placement on them is
    /// gone, and with them the images without virtual placements.
    pub fn hard_reset(&mut self) {
        self.loading = None;
        self.decoding = None;
        self.last_view = None;
        self.sixel = None;
        self.sixel_settings = sixel::Settings::default();
        self.upload = None;
        self.inline = [InlineLines::None; 2];
        for set in &mut self.screens {
            for img in &mut set.images {
                img.placements.retain(|p| p.is_virtual);
            }
            set.images.retain(|img| !img.placements.is_empty());
        }
    }

    fn set(&self, screen: Screen) -> &ImageSet {
        &self.screens[screen as usize]
    }

    fn set_mut(&mut self, screen: Screen) -> &mut ImageSet {
        &mut self.screens[screen as usize]
    }

    /// Advance the logical clock.
    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    /// Memory held by image data still being received.
    fn receiving(&self) -> usize {
        self.loading.as_ref().map_or(0, kitty::Loading::held)
            + self.upload.as_ref().map_or(0, |upload| upload.held())
            + self.sixel.as_ref().map_or(0, |decoder| decoder.held())
    }

    /// Memory charged for all images and the image data being received.
    fn used(&self) -> usize {
        self.screens.iter().map(ImageSet::cost).sum::<usize>() + self.receiving()
    }

    /// Make room within the limit for `n` more bytes of image data being
    /// received, besides `held` bytes of it kept outside `self` for the
    /// moment: evict images if needed, in the quota's order (`keep`
    /// last). `false`, evicting nothing, if they do not fit even without
    /// any image.
    pub(crate) fn make_room(&mut self, n: usize, held: usize, keep: Option<u64>) -> bool {
        if n <= self.room {
            self.room -= n;
            return true;
        }
        let kept = self
            .screens
            .iter()
            .flat_map(|set| &set.images)
            .find(|img| Some(img.key) == keep)
            .map_or(0, Image::cost);
        let wanted = held.saturating_add(n);
        if self.receiving().saturating_add(kept).saturating_add(wanted) > self.limit {
            return false;
        }
        self.evict(keep, wanted);
        self.room = self
            .limit
            .saturating_sub(self.used().saturating_add(wanted));
        true
    }

    /// Largest number of bytes a transmission may carry.
    fn max_data(&self) -> usize {
        self.limit.min(MAX_DATA_SIZE)
    }

    // ----- sixel -------------------------------------------------------------------

    /// A sixel image starts, with background mode `p2`. Its canvas is
    /// charged to the quota as it grows.
    pub fn sixel_start(&mut self, p2: u16) {
        if let Some(decoder) = self.sixel.take() {
            self.sixel_credit = decoder.credit();
        }
        if !self.enabled() {
            return;
        }
        let max_bytes = self
            .limit
            .min(sixel::MAX_SIZE as usize * sixel::MAX_SIZE as usize * 4);
        let decoder =
            sixel::Decoder::new(p2, &self.sixel_settings, max_bytes).with_credit(self.sixel_credit);
        self.sixel = Some(Box::new(decoder));
    }

    /// More data of the sixel image being received, if any.
    pub fn sixel_feed(&mut self, data: &[u8]) {
        if let Some(mut decoder) = self.sixel.take() {
            decoder.feed(data, &mut |held, more| self.make_room(more, held, None));
            self.sixel = Some(decoder);
        }
    }

    /// The sixel image being received ends: its pixels, unless nothing
    /// was drawn. The shared palette keeps its colour changes.
    pub fn sixel_finish(&mut self) -> Option<sixel::Image> {
        let mut decoder = self.sixel.take()?;
        let image = decoder.finish(&mut |held, more| self.make_room(more, held, None));
        self.sixel_credit = decoder.credit();
        if !self.sixel_settings.private_registers {
            self.sixel_settings.shared = decoder.palette().clone();
        }
        image
    }

    /// Sixel modes and colour registers.
    pub fn sixel_settings(&self) -> &sixel::Settings {
        &self.sixel_settings
    }

    pub fn sixel_settings_mut(&mut self) -> &mut sixel::Settings {
        &mut self.sixel_settings
    }

    /// Whether the screen has any placements that scrolling moves.
    pub fn has_placements(&self, screen: Screen) -> bool {
        self.set(screen)
            .images
            .iter()
            .any(|img| img.placements.iter().any(|p| !p.is_virtual))
    }

    /// Move placements with a scroll of the screen's text.
    pub fn scroll(&mut self, screen: Screen, ev: &ScrollEvent, cell: CellSize) {
        let set = &mut self.screens[screen as usize];
        let mut removed = Vec::new();
        // Inline images move: where they are now.
        let mut inline = InlineLines::None;
        for img in &mut set.images {
            let is_inline = img.inline;
            img.placements.retain_mut(|p| {
                let keep = p.scroll(ev, cell);
                if !keep {
                    removed.push(p.serial);
                } else if is_inline {
                    inline.add(p.line, p.height_in_rows(cell), cell);
                }
                keep
            });
        }
        self.inline[screen as usize] = inline;
        // Anonymous images can no longer be referred to once their last
        // placement is gone.
        set.images
            .retain(|img| img.id != 0 || img.number != 0 || !img.placements.is_empty());
        // This runs for every scrolled line: only the children of what
        // went away are looked at.
        self.remove_children(screen, removed);
    }

    /// The lines the screen's placements are anchored to, for
    /// [`set_anchors`](Graphics::set_anchors) after a reflow moved them.
    /// Empty (no allocation) without placements.
    pub fn anchors(&self, screen: Screen) -> Vec<u64> {
        self.set(screen)
            .images
            .iter()
            .flat_map(|img| img.placements.iter())
            .filter(|p| !p.is_virtual)
            .map(|p| u64::try_from(p.line).unwrap_or(u64::MAX))
            .collect()
    }

    /// Move the screen's placements to `lines`, in the order of
    /// [`anchors`](Graphics::anchors).
    pub fn set_anchors(&mut self, screen: Screen, lines: &[u64]) {
        let inline = &mut self.inline[screen as usize];
        if *inline != InlineLines::None {
            *inline = InlineLines::Unknown;
        }
        let placements = self
            .set_mut(screen)
            .images
            .iter_mut()
            .flat_map(|img| img.placements.iter_mut())
            .filter(|p| !p.is_virtual);
        for (p, &line) in placements.zip(lines) {
            if let Ok(line) = i64::try_from(line) {
                p.line = line;
            }
        }
    }

    /// Drop placements whose lines all left the scrollback (`first_line`
    /// is the oldest line still stored).
    pub fn prune(&mut self, screen: Screen, first_line: i64, cell: CellSize) {
        let set = self.set_mut(screen);
        let mut removed = Vec::new();
        for img in &mut set.images {
            img.placements.retain(|p| {
                let keep = p.is_virtual || p.line + p.height_in_rows(cell) > first_line;
                if !keep {
                    removed.push(p.serial);
                }
                keep
            });
        }
        if !removed.is_empty() {
            set.images
                .retain(|img| img.id != 0 || img.number != 0 || !img.placements.is_empty());
            self.remove_children(screen, removed);
        }
    }

    /// Whether a placement of `img` on `screen` was visible when last
    /// drawn (virtual placements count as visible).
    fn visible(&self, screen: Screen, img: &store::Image) -> bool {
        let Some(view) = self.last_view else {
            return false;
        };
        view.screen == screen
            && img.placements.iter().any(|p| {
                p.is_virtual || {
                    let rows = p.height_in_rows(view.cell);
                    p.line < view.top + view.rows as i64 && p.line + rows > view.top
                }
            })
    }

    /// Evict images until the quota and the image count limit hold:
    /// images without visible placements first, transient ones first,
    /// least recently used first. `keep` (the image just added) goes
    /// last.
    fn enforce_quota(&mut self, keep: Option<u64>) {
        self.evict(keep, 0);
    }

    /// Evict images as [`enforce_quota`](Graphics::enforce_quota) does,
    /// until `extra` more bytes fit as well.
    fn evict(&mut self, keep: Option<u64>, extra: usize) {
        self.room = 0;
        let over = |g: &Graphics| {
            g.used().saturating_add(extra) > g.limit
                || g.screens.iter().any(|s| s.images.len() > MAX_IMAGES)
        };
        if !over(self) {
            return;
        }
        let mut candidates: Vec<(bool, bool, bool, u64, u64)> = Vec::new();
        for (screen, set) in [Screen::Primary, Screen::Alternate]
            .into_iter()
            .zip(&self.screens)
        {
            for img in &set.images {
                candidates.push((
                    Some(img.key) == keep,
                    self.visible(screen, img),
                    !img.transient,
                    img.atime,
                    img.key,
                ));
            }
        }
        candidates.sort_unstable();
        for (.., key) in candidates {
            if !over(self) {
                break;
            }
            for set in &mut self.screens {
                set.images.retain(|img| img.key != key);
            }
        }
        self.remove_orphans(Screen::Primary);
        self.remove_orphans(Screen::Alternate);
    }

    // ----- drawing -----------------------------------------------------------------

    /// The placements visible in `view`, in drawing order (by z-index,
    /// then image, then placement age), including the images Unicode
    /// placeholders in `rows` (the visible rows) show.
    ///
    /// Animations of the images drawn advance to the frame due at `now`;
    /// returns when the next frame is due.
    pub fn draws<'a>(
        &mut self,
        view: View,
        rows: impl Iterator<Item = &'a Row>,
        now: Instant,
        out: &mut Vec<ImageDraw>,
    ) -> Option<Instant> {
        out.clear();
        self.last_view = Some(view);
        let Graphics {
            screens,
            runs,
            shown_virtual,
            virtuals,
            resolver,
            ..
        } = self;
        let set = &screens[view.screen as usize];
        if set.images.is_empty() {
            return None;
        }
        let cell = view.cell;
        let mut order: Vec<(i32, u64, u64, ImageDraw)> = Vec::new();

        runs.clear();
        shown_virtual.clear();
        virtuals.clear();
        let has_virtual = set
            .images
            .iter()
            .any(|img| img.placements.iter().any(|p| p.is_virtual));
        if has_virtual {
            for (y, row) in rows.enumerate() {
                if row.cells().iter().any(|c| c.c == PLACEHOLDER) {
                    placeholder::scan_row(row.cells(), y, runs);
                }
            }
        }
        if !runs.is_empty() {
            index_virtuals(set, virtuals);
        }
        for (n, run) in runs.iter().enumerate() {
            let Some(&(i, j)) = virtuals.get(&(run.image_id, run.placement_id)) else {
                continue;
            };
            let img = &set.images[i];
            let vp = &img.placements[j];
            let (row, col) = (run.row as i64, run.col as i64);
            shown_virtual
                .entry((img.key, vp.serial))
                .and_modify(|v| *v = (v.0.min(row), v.1.min(col)))
                .or_insert((row, col));
            if let Some(draw) = cell_image(img, vp, run, cell) {
                order.push((PLACEHOLDER_Z, img.key, n as u64, draw));
            }
        }

        let height = view.rows as f64 * f64::from(cell.h);
        let relative = set
            .images
            .iter()
            .any(|img| img.placements.iter().any(|p| p.parent.is_some()));
        if relative {
            resolver.reset(set);
        }
        for (i, img) in set.images.iter().enumerate() {
            for (j, p) in img.placements.iter().enumerate() {
                if p.is_virtual {
                    continue;
                }
                let (line, col) = match p.parent {
                    None => (p.line, p.col),
                    Some(_) => match resolver.resolve(set, (i, j), shown_virtual, view.top) {
                        Some(cell) => cell,
                        None => continue,
                    },
                };
                let row = (line - view.top) as f64;
                let r = p.dest(row, col as f64, cell);
                if r.top >= height || r.bottom <= 0.0 || r.right <= r.left || r.bottom <= r.top {
                    continue;
                }
                // Clip to the visible rows, cutting the source to match.
                let scale = f64::from(p.src.h) / (r.bottom - r.top);
                let (top, bottom) = (r.top.max(0.0), r.bottom.min(height));
                let src_y = f64::from(p.src.y) + (top - r.top) * scale;
                let draw = ImageDraw {
                    image: img.key,
                    src: ImageRect {
                        x: p.src.x,
                        y: src_y as f32,
                        width: p.src.w,
                        height: ((bottom - top) * scale) as f32,
                    },
                    dst: ImageRect {
                        x: r.left as f32,
                        y: top as f32,
                        width: (r.right - r.left) as f32,
                        height: (bottom - top) as f32,
                    },
                    z: p.z,
                };
                match &p.holes {
                    None => order.push((p.z, img.key, p.serial, draw)),
                    Some(holes) => {
                        let origin = (col as f64 * f64::from(cell.w), row * f64::from(cell.h));
                        for_each_uncut(&draw, holes, origin, cell, |d| {
                            order.push((p.z, img.key, p.serial, d));
                        });
                    }
                }
            }
        }
        order.sort_by_key(|&(z, key, serial, _)| (z, key, serial));
        out.extend(order.into_iter().map(|(.., d)| d));
        let mut drawn: Vec<u64> = out.iter().map(|d| d.image).collect();
        drawn.sort_unstable();
        drawn.dedup();
        self.animate(view.screen, &drawn, now)
    }

    /// The pixels of image `key` (on either screen), converting indexed
    /// colour with `palette`.
    pub fn pixels(
        &mut self,
        key: u64,
        palette: impl FnOnce() -> (u64, IndexedPalette),
    ) -> Option<ImagePixels> {
        let img = self
            .screens
            .iter_mut()
            .find_map(|s| s.by_key(key).map(|i| &mut s.images[i]))?;
        let rgba = img.rgba(palette);
        Some(ImagePixels {
            width: img.width,
            height: img.height,
            rgba,
            version: img.version,
        })
    }

    /// What the store holds.
    pub fn stats(&self) -> ImageStats {
        let images = self.screens.iter().flat_map(|s| s.images.iter());
        ImageStats {
            images: images.clone().count(),
            placements: images.map(|img| img.placements.len()).sum(),
            bytes: self.used(),
        }
    }

    /// Whether image `key` exists.
    pub fn has_image(&self, key: u64) -> bool {
        self.screens.iter().any(|s| s.by_key(key).is_some())
    }
}

/// Index the virtual placements of `set` that placeholders can show:
/// (image id, placement id) → (image index, placement index), the first
/// image with an id and its first placement with an id winning, and
/// placement id 0 standing for the image's first virtual placement.
/// Call `f` with the parts of `draw` outside the cells cut out of its
/// placement, whose top-left cell is at pixel `origin`: one per run of
/// uncut cells, rows alike merged.
fn for_each_uncut(
    draw: &ImageDraw,
    holes: &Holes,
    origin: (f64, f64),
    cell: CellSize,
    mut f: impl FnMut(ImageDraw),
) {
    let (cw, ch) = (f64::from(cell.w), f64::from(cell.h));
    let (cols, rows) = holes.size();
    let mut y = 0;
    while y < rows {
        let bits = holes.row(y);
        let mut end = y + 1;
        while end < rows && holes.row(end) == bits {
            end += 1;
        }
        // Past the last row nothing is cut: the image goes on below.
        let top = origin.1 + f64::from(y) * ch;
        let bottom = if end == rows {
            f64::INFINITY
        } else {
            origin.1 + f64::from(end) * ch
        };
        let mut x = 0;
        while x < cols {
            if holes.has(x, y) {
                x += 1;
                continue;
            }
            let start = x;
            while x < cols && !holes.has(x, y) {
                x += 1;
            }
            let left = origin.0 + f64::from(start) * cw;
            let right = if x == cols {
                f64::INFINITY
            } else {
                origin.0 + f64::from(x) * cw
            };
            if let Some(part) = clip_draw(draw, left, top, right, bottom) {
                f(part);
            }
        }
        y = end;
    }
}

/// The part of `draw` inside the pixel rectangle `left..right` ×
/// `top..bottom`, with its source cut to match.
fn clip_draw(draw: &ImageDraw, left: f64, top: f64, right: f64, bottom: f64) -> Option<ImageDraw> {
    let d = draw.dst;
    let (x0, y0) = (f64::from(d.x), f64::from(d.y));
    let (x1, y1) = (x0 + f64::from(d.width), y0 + f64::from(d.height));
    let (l, t, r, b) = (x0.max(left), y0.max(top), x1.min(right), y1.min(bottom));
    if r <= l || b <= t {
        return None;
    }
    let sx = f64::from(draw.src.width) / f64::from(d.width);
    let sy = f64::from(draw.src.height) / f64::from(d.height);
    Some(ImageDraw {
        src: ImageRect {
            x: (f64::from(draw.src.x) + (l - x0) * sx) as f32,
            y: (f64::from(draw.src.y) + (t - y0) * sy) as f32,
            width: ((r - l) * sx) as f32,
            height: ((b - t) * sy) as f32,
        },
        dst: ImageRect {
            x: l as f32,
            y: t as f32,
            width: (r - l) as f32,
            height: (b - t) as f32,
        },
        ..*draw
    })
}

fn index_virtuals(set: &ImageSet, out: &mut HashMap<(u32, u32), (usize, usize)>) {
    let mut first_image: HashMap<u32, usize> = HashMap::new();
    for (i, img) in set.images.iter().enumerate() {
        if img.id == 0 || *first_image.entry(img.id).or_insert(i) != i {
            continue;
        }
        for (j, p) in img.placements.iter().enumerate() {
            if p.is_virtual {
                out.entry((img.id, 0)).or_insert((i, j));
                out.entry((img.id, p.id)).or_insert((i, j));
            }
        }
    }
}

/// Where a placement's top-left cell is: absolute line, column and the
/// number of parent links to its root placement.
#[derive(Debug, Clone, Copy)]
struct Anchor {
    line: i64,
    col: i64,
    depth: usize,
}

/// Resolves relative placements to cells, each at most once per frame,
/// so long chains and many children of one parent cost no more than
/// placements without parents.
#[derive(Debug, Clone, Default)]
struct Resolver {
    /// Index in `anchors` of each image's first placement.
    first: Vec<usize>,
    /// Per placement: `None` until resolved, then where it is (`None`
    /// if it cannot be drawn).
    anchors: Vec<Option<Option<Anchor>>>,
}

impl Resolver {
    /// Forget the last frame and make room for the placements of `set`.
    fn reset(&mut self, set: &ImageSet) {
        self.first.clear();
        self.anchors.clear();
        for img in &set.images {
            self.first.push(self.anchors.len());
            self.anchors
                .resize(self.anchors.len() + img.placements.len(), None);
        }
    }

    /// The top-left cell (absolute line, column) of placement `at`
    /// (image and placement index in `set`), following relative
    /// placements to their root. A virtual root is where its placeholders
    /// are (`shown_virtual`, viewport rows below `top`). `None` if an
    /// ancestor is missing, or virtual and not shown, or the chain has
    /// more than [`put::PARENT_DEPTH_LIMIT`] links.
    fn resolve(
        &mut self,
        set: &ImageSet,
        at: (usize, usize),
        shown_virtual: &HashMap<(u64, u64), (i64, i64)>,
        top: i64,
    ) -> Option<(i64, i64)> {
        // The placements met on the way up whose cells are not known yet,
        // with the offset from their parent.
        let mut chain = [(0, 0, 0, 0); put::PARENT_DEPTH_LIMIT];
        let mut len = 0;
        let (mut i, mut j) = at;
        let root = loop {
            let slot = self.first[i] + j;
            if let Some(known) = self.anchors[slot] {
                break known;
            }
            let img = &set.images[i];
            let p = &img.placements[j];
            let parent = match p.parent {
                _ if p.is_virtual => {
                    let own = shown_virtual
                        .get(&(img.key, p.serial))
                        .map(|&(row, col)| Anchor {
                            line: top + row,
                            col,
                            depth: 0,
                        });
                    self.anchors[slot] = Some(own);
                    break own;
                }
                None => {
                    let own = Some(Anchor {
                        line: p.line,
                        col: p.col,
                        depth: 0,
                    });
                    self.anchors[slot] = Some(own);
                    break own;
                }
                Some(parent) => parent,
            };
            if len == chain.len() {
                // Too many links from `at`; the placements on the way are
                // resolved when they are drawn themselves.
                self.anchors[self.first[at.0] + at.1] = Some(None);
                return None;
            }
            chain[len] = (i, j, parent.dx, parent.dy);
            len += 1;
            match set.locate(parent.image, parent.placement) {
                Some(next) => (i, j) = next,
                None => break None,
            }
        };
        let mut anchor = root;
        for &(i, j, dx, dy) in chain[..len].iter().rev() {
            anchor = anchor.and_then(|a| {
                (a.depth < put::PARENT_DEPTH_LIMIT).then(|| Anchor {
                    line: a.line + i64::from(dy),
                    col: a.col + i64::from(dx),
                    depth: a.depth + 1,
                })
            });
            self.anchors[self.first[i] + j] = Some(anchor);
        }
        anchor.map(|a| (a.line, a.col))
    }
}

/// The part of `img` the placeholder cells of `run` show: the image is
/// fit into the virtual placement's box of cells (keeping its aspect
/// ratio, centred, like kitty), and the run shows the part of that box
/// under its cells. Positions are relative to the viewport.
fn cell_image(
    img: &store::Image,
    vp: &placement::Placement,
    run: &Run,
    cell: CellSize,
) -> Option<ImageDraw> {
    let (iw, ih) = (f64::from(img.width), f64::from(img.height));
    let (cw, ch) = (f64::from(cell.w), f64::from(cell.h));
    let cols = if vp.cols != 0 {
        f64::from(vp.cols)
    } else {
        (iw / cw).ceil()
    };
    let rows = if vp.rows != 0 {
        f64::from(vp.rows)
    } else {
        (ih / ch).ceil()
    };
    let (box_w, box_h) = (cols * cw, rows * ch);
    let (scale, ox, oy) = if iw * box_h > ih * box_w {
        let scale = box_w / iw;
        (scale, 0.0, (box_h - ih * scale) / 2.0)
    } else {
        let scale = box_h / ih;
        (scale, (box_w - iw * scale) / 2.0, 0.0)
    };
    // The run's cells and the image, in box coordinates.
    let x0 = f64::from(run.img_col) * cw;
    let y0 = f64::from(run.img_row) * ch;
    let (x1, y1) = (x0 + f64::from(run.len) * cw, y0 + ch);
    let left = x0.max(ox);
    let top = y0.max(oy);
    let right = x1.min(ox + iw * scale);
    let bottom = y1.min(oy + ih * scale);
    if right <= left || bottom <= top {
        return None;
    }
    Some(ImageDraw {
        image: img.key,
        src: ImageRect {
            x: ((left - ox) / scale) as f32,
            y: ((top - oy) / scale) as f32,
            width: ((right - left) / scale) as f32,
            height: ((bottom - top) / scale) as f32,
        },
        dst: ImageRect {
            x: (run.col as f64 * cw + left - x0) as f32,
            y: (run.row as f64 * ch + top - y0) as f32,
            width: (right - left) as f32,
            height: (bottom - top) as f32,
        },
        z: PLACEHOLDER_Z,
    })
}
