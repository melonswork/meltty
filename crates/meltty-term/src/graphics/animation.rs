//! Animation: frames (`a=f`), animation control (`a=a`), frame
//! composition (`a=c`), deleting frames (`d=f`) and running animations.
//!
//! Every frame is stored fully composed (RGBA of the whole image), so the
//! current frame can be handed to the renderer as is; frames count
//! against the memory quota like images do. Animations only advance
//! while an image is drawn, when the renderer asks for the placements
//! ([`Graphics::animate`]), at most one frame per call like kitty.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::command::Command;
use super::decode::Pixels;
use super::kitty::Decoded;
use super::store::{AnimationState, Frame, Image, ImageData};
use super::{Graphics, GraphicsError, Screen};

/// Gap of new frames that do not give one, in milliseconds.
const DEFAULT_GAP: u32 = 40;

/// Most frames per image.
pub(crate) const MAX_FRAMES: usize = 10_000;

/// The gap a frame command's `z` asks for: positive milliseconds, negative
/// for a gapless frame, 0 for the default.
fn gap(z: i32, default: u32) -> u32 {
    match z {
        0 => default,
        z if z < 0 => 0,
        z => z.unsigned_abs(),
    }
}

impl Image {
    /// Total time of one loop of the animation, in milliseconds.
    fn duration(&self) -> u64 {
        self.frames().iter().map(|f| u64::from(f.gap)).sum()
    }

    /// Whether the animation should advance when drawn.
    fn animates(&self) -> bool {
        let a = &self.animation;
        a.state != AnimationState::Stopped
            && self.frames().len() > 1
            && self.duration() > 0
            && (a.max_loops == 0 || a.loops < a.max_loops)
    }

    /// Show frame `index`.
    fn show(&mut self, index: usize, now: Instant) {
        if self.animation.current != index {
            self.animation.current = index;
            self.version += 1;
        }
        self.animation.shown_at = Some(now);
    }

    fn frames_mut(&mut self) -> Option<&mut Vec<Frame>> {
        match &mut self.data {
            ImageData::Rgba(frames) => Some(frames),
            ImageData::Indexed { .. } => None,
        }
    }

    /// Advance the animation if the current frame's time is up. Returns
    /// when it next has to be called, if it is running.
    fn step(&mut self, now: Instant) -> Option<Instant> {
        if !self.animates() {
            return None;
        }
        let count = self.frames().len();
        let current = self.animation.current.min(count - 1);
        let shown_at = *self.animation.shown_at.get_or_insert(now);
        let due = shown_at + Duration::from_millis(u64::from(self.frames()[current].gap));
        if now < due {
            return Some(due);
        }
        let mut next = current;
        // Skip gapless frames; at most one loop.
        for _ in 0..count {
            let candidate = (next + 1) % count;
            if candidate == 0 {
                if self.animation.state == AnimationState::Loading {
                    // Wait at the last frame for more.
                    break;
                }
                self.animation.loops += 1;
                if self.animation.max_loops != 0 && self.animation.loops >= self.animation.max_loops
                {
                    break;
                }
            }
            next = candidate;
            if self.frames()[next].gap != 0 {
                break;
            }
        }
        if next == current {
            return None;
        }
        self.show(next, now);
        let gap = self.frames()[next].gap;
        self.animates()
            .then(|| now + Duration::from_millis(u64::from(gap)))
    }
}

impl Graphics {
    /// Store transmitted frame data (`a=f`) as frame `number` (1-based; one
    /// past the last frame adds a frame) of image `key`.
    pub(crate) fn add_frame(
        &mut self,
        cmd: &Command,
        screen: Screen,
        key: u64,
        number: u32,
        decoded: Decoded,
    ) -> Result<(), GraphicsError> {
        let limit = self.limit;
        let set = self.set_mut(screen);
        let Some(i) = set.by_key(key) else {
            return Err(GraphicsError::new("ENOENT", "Image is gone"));
        };
        let img = &mut set.images[i];
        let Pixels::Rgba(data) = decoded.pixels else {
            return Err(GraphicsError::new(
                "EINVAL",
                "Animation is not supported for indexed color images",
            ));
        };
        let (iw, ih) = (img.width, img.height);
        if decoded.width > iw {
            let msg = format!(
                "Frame width {} larger than image width: {iw}",
                decoded.width
            );
            return Err(GraphicsError::new("EINVAL", msg));
        }
        if decoded.height > ih {
            let msg = format!(
                "Frame height {} larger than image height: {ih}",
                decoded.height
            );
            return Err(GraphicsError::new("EINVAL", msg));
        }
        let over = Layer {
            pixels: &data,
            width: decoded.width,
            height: decoded.height,
        };
        let (x, y) = (cmd.x, cmd.y);
        let blend = cmd.cell_x != 1;
        let frames = img.frames().len();
        let index = number as usize - 1;
        if index < frames {
            // Edit an existing frame.
            let current = img.animation.current;
            let Some(all) = img.frames_mut() else {
                return Err(GraphicsError::new("EINVAL", "No frames"));
            };
            let frame = &mut all[index];
            if cmd.z != 0 {
                frame.gap = gap(cmd.z, DEFAULT_GAP);
            }
            let canvas = Arc::make_mut(&mut frame.pixels);
            compose(canvas, iw, ih, &over, (0, 0), (x, y), None, blend);
            if index == current {
                img.version += 1;
            }
            return Ok(());
        }
        if frames >= MAX_FRAMES {
            return Err(GraphicsError::new("ENOSPC", "Too many frames"));
        }
        let size = super::decode::rgba_len(iw, ih).unwrap_or(usize::MAX);
        let full = || GraphicsError::new("ENOSPC", "Cache size exceeded cannot add new frames");
        if img.cost().saturating_add(size) > limit {
            return Err(full());
        }
        // Room for the new frame before it is made, next to the data.
        if !self.make_room(size, data.capacity(), Some(key)) {
            return Err(full());
        }
        let set = self.set_mut(screen);
        let Some(i) = set.by_key(key) else {
            return Err(GraphicsError::new("ENOENT", "Image is gone"));
        };
        let img = &mut set.images[i];
        let mut canvas = if cmd.cols != 0 {
            let base = cmd.cols as usize - 1;
            match img.frames().get(base) {
                Some(f) => f.pixels.as_ref().clone(),
                None => {
                    let msg = format!("No frame with number: {} found", cmd.cols);
                    return Err(GraphicsError::new("EINVAL", msg));
                }
            }
        } else {
            let [r, g, b, a] = cmd.cell_y.to_be_bytes();
            [r, g, b, a].repeat(size / 4)
        };
        compose(&mut canvas, iw, ih, &over, (0, 0), (x, y), None, blend);
        let frame = Frame {
            pixels: Arc::new(canvas),
            gap: gap(cmd.z, DEFAULT_GAP),
        };
        if let Some(all) = img.frames_mut() {
            all.push(frame);
        }
        self.enforce_quota(Some(key));
        Ok(())
    }

    /// `a=a`: change frame gaps, the current frame, the animation state and
    /// the number of loops of image `key`.
    pub(crate) fn control_animation(&mut self, cmd: &Command, screen: Screen, key: u64) {
        let now = Instant::now();
        let set = self.set_mut(screen);
        let Some(i) = set.by_key(key) else {
            return;
        };
        let img = &mut set.images[i];
        let count = img.frames().len();
        if cmd.rows != 0
            && cmd.z != 0
            && let Some(frames) = img.frames_mut()
            && let Some(frame) = frames.get_mut(cmd.rows as usize - 1)
        {
            frame.gap = gap(cmd.z, 0);
        }
        if cmd.cols != 0 && (cmd.cols as usize) <= count {
            img.show(cmd.cols as usize - 1, now);
        }
        if cmd.data_width != 0 {
            let old = img.animation.state;
            let state = match cmd.data_width {
                1 => AnimationState::Stopped,
                2 => AnimationState::Loading,
                3 => AnimationState::Running,
                _ => old,
            };
            img.animation.state = state;
            if old == AnimationState::Stopped && state != AnimationState::Stopped {
                img.animation.shown_at = Some(now);
            }
            img.animation.loops = 0;
        }
        if cmd.data_height != 0 {
            img.animation.max_loops = cmd.data_height - 1;
        }
    }

    /// `a=c`: compose a rectangle of frame `r` onto frame `c` of image
    /// `key`.
    pub(crate) fn compose(
        &mut self,
        cmd: &Command,
        screen: Screen,
        key: u64,
    ) -> Result<(), GraphicsError> {
        let set = self.set_mut(screen);
        let Some(i) = set.by_key(key) else {
            return Err(GraphicsError::new("ENOENT", "Image is gone"));
        };
        let img = &mut set.images[i];
        let (iw, ih) = (img.width, img.height);
        let id = img.id;
        let count = img.frames().len();
        if count == 0 {
            return Err(GraphicsError::new(
                "EINVAL",
                "Composition is not supported for indexed color images",
            ));
        }
        let frame_index = |n: u32| (n != 0 && n as usize <= count).then(|| n as usize - 1);
        let Some(src) = frame_index(cmd.rows) else {
            let msg = format!(
                "No source frame number {} exists in image id: {id}",
                cmd.rows
            );
            return Err(GraphicsError::new("ENOENT", msg));
        };
        let Some(dst) = frame_index(cmd.cols) else {
            let msg = format!(
                "No destination frame number {} exists in image id: {id}",
                cmd.cols
            );
            return Err(GraphicsError::new("ENOENT", msg));
        };
        let w = u64::from(if cmd.width != 0 { cmd.width } else { iw });
        let h = u64::from(if cmd.height != 0 { cmd.height } else { ih });
        let (dx, dy) = (u64::from(cmd.x), u64::from(cmd.y));
        let (sx, sy) = (u64::from(cmd.cell_x), u64::from(cmd.cell_y));
        if dx + w > u64::from(iw) || dy + h > u64::from(ih) {
            return Err(GraphicsError::new(
                "EINVAL",
                "The destination rectangle is out of bounds",
            ));
        }
        if sx + w > u64::from(iw) || sy + h > u64::from(ih) {
            return Err(GraphicsError::new(
                "EINVAL",
                "The source rectangle is out of bounds",
            ));
        }
        if src == dst && sx.max(dx) < sx.min(dx) + w && sy.max(dy) < sy.min(dy) + h {
            return Err(GraphicsError::new(
                "EINVAL",
                "The source and destination rectangles overlap and the src and destination \
                 frames are the same",
            ));
        }
        let current = img.animation.current;
        let Some(frames) = img.frames_mut() else {
            return Err(GraphicsError::new("EINVAL", "No frames"));
        };
        let source = frames[src].pixels.clone();
        let over = Layer {
            pixels: &source,
            width: iw,
            height: ih,
        };
        // All bounded by the image size (checked above).
        let rect = (sx as u32, sy as u32, w as u32, h as u32);
        let canvas = Arc::make_mut(&mut frames[dst].pixels);
        compose(
            canvas,
            iw,
            ih,
            &over,
            (rect.0, rect.1),
            (dx as u32, dy as u32),
            Some((rect.2, rect.3)),
            cmd.cursor_movement != 1,
        );
        if dst == current {
            img.version += 1;
        }
        Ok(())
    }

    /// Delete a frame (`d=f`, `d=F`: frame `r`, the root frame if 0) of
    /// the image `cmd` addresses. An image with a single frame is deleted
    /// by `d=F` and left alone by `d=f`.
    pub(crate) fn delete_frames(&mut self, cmd: &Command, screen: Screen) {
        if cmd.id == 0 && cmd.number == 0 {
            log::debug!("graphics: delete frames without image id or number");
            return;
        }
        let set = self.set_mut(screen);
        let Some(i) = set.find(cmd.id, cmd.number) else {
            return;
        };
        let img = &mut set.images[i];
        let count = img.frames().len();
        if count <= 1 {
            if cmd.delete == b'F' {
                set.images.remove(i);
                self.remove_orphans(screen);
            }
            return;
        }
        let index = (cmd.rows as usize).clamp(1, count) - 1;
        let current = img.animation.current;
        if let Some(frames) = img.frames_mut() {
            frames.remove(index);
        }
        let left = count - 1;
        if current >= left {
            img.animation.current = left - 1;
            img.version += 1;
        } else if current > index {
            img.animation.current -= 1;
        } else if current == index {
            img.version += 1;
        }
    }

    /// Advance the animations of the images `keys` (those drawn,
    /// sorted) on `screen`. Returns when the next frame is due.
    pub(crate) fn animate(
        &mut self,
        screen: Screen,
        keys: &[u64],
        now: Instant,
    ) -> Option<Instant> {
        let set = self.set_mut(screen);
        let mut next: Option<Instant> = None;
        for img in &mut set.images {
            if img.frames().len() > 1
                && keys.binary_search(&img.key).is_ok()
                && let Some(due) = img.step(now)
            {
                next = Some(next.map_or(due, |n| n.min(due)));
            }
        }
        next
    }
}

/// RGBA pixels to compose onto a canvas.
struct Layer<'a> {
    pixels: &'a [u8],
    width: u32,
    height: u32,
}

/// Compose the rectangle at `from` of `over` (all of it from there if
/// `size` is `None`) onto `canvas` (`width × height` RGBA) at `to`,
/// alpha blending if `blend`, else replacing pixels. Clipped to both.
#[allow(clippy::too_many_arguments)]
fn compose(
    canvas: &mut [u8],
    width: u32,
    height: u32,
    over: &Layer<'_>,
    from: (u32, u32),
    to: (u32, u32),
    size: Option<(u32, u32)>,
    blend: bool,
) {
    let (w, h) = size.unwrap_or((
        over.width.saturating_sub(from.0),
        over.height.saturating_sub(from.1),
    ));
    let w = w
        .min(over.width.saturating_sub(from.0))
        .min(width.saturating_sub(to.0)) as usize;
    let h = h
        .min(over.height.saturating_sub(from.1))
        .min(height.saturating_sub(to.1)) as usize;
    if w == 0 || h == 0 {
        return;
    }
    let (ow, cw) = (over.width as usize * 4, width as usize * 4);
    for row in 0..h {
        let src = (from.1 as usize + row) * ow + from.0 as usize * 4;
        let dst = (to.1 as usize + row) * cw + to.0 as usize * 4;
        let (Some(src), Some(dst)) = (
            over.pixels.get(src..src + w * 4),
            canvas.get_mut(dst..dst + w * 4),
        ) else {
            return;
        };
        if blend {
            let (dst, _) = dst.as_chunks_mut::<4>();
            let (src, _) = src.as_chunks::<4>();
            for (d, s) in dst.iter_mut().zip(src) {
                blend_pixel(d, s);
            }
        } else {
            dst.copy_from_slice(src);
        }
    }
}

/// `over` blended over `under`, both straight alpha RGBA.
fn blend_pixel(under: &mut [u8; 4], over: &[u8; 4]) {
    let a_o = u32::from(over[3]);
    if a_o == 255 {
        under.copy_from_slice(over);
        return;
    }
    if a_o == 0 {
        return;
    }
    let a_u = u32::from(under[3]);
    // In units of 1/255²: alpha of the result.
    let a_u_rest = a_u * (255 - a_o);
    let a = a_o * 255 + a_u_rest;
    for c in 0..3 {
        let v = (u32::from(over[c]) * a_o * 255 + u32::from(under[c]) * a_u_rest + a / 2) / a;
        under[c] = v.min(255) as u8;
    }
    under[3] = ((a + 127) / 255).min(255) as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blending_straight_alpha() {
        let mut px = [0, 0, 255, 255];
        blend_pixel(&mut px, &[255, 0, 0, 128]);
        assert_eq!(px, [128, 0, 127, 255]);
        let mut px = [0, 0, 0, 0];
        blend_pixel(&mut px, &[255, 10, 20, 128]);
        assert_eq!(px, [255, 10, 20, 128]);
        let mut px = [1, 2, 3, 4];
        blend_pixel(&mut px, &[9, 9, 9, 0]);
        assert_eq!(px, [1, 2, 3, 4]);
    }

    #[test]
    fn compose_clips_to_both_images() {
        // A 2×2 canvas, a 3×1 layer placed at (1, 1).
        let mut canvas = vec![0u8; 2 * 2 * 4];
        let pixels: Vec<u8> = (1..=12).collect();
        let layer = Layer {
            pixels: &pixels,
            width: 3,
            height: 1,
        };
        compose(&mut canvas, 2, 2, &layer, (0, 0), (1, 1), None, false);
        assert_eq!(&canvas[12..], &[1, 2, 3, 4]);
        assert!(canvas[..12].iter().all(|&b| b == 0));
        // Out of bounds positions do nothing.
        compose(&mut canvas, 2, 2, &layer, (5, 0), (0, 0), None, false);
        compose(&mut canvas, 2, 2, &layer, (0, 0), (9, 9), None, false);
        assert_eq!(&canvas[12..], &[1, 2, 3, 4]);
    }

    #[test]
    fn gaps() {
        assert_eq!(gap(0, 40), 40);
        assert_eq!(gap(-5, 40), 0);
        assert_eq!(gap(100, 40), 100);
        assert_eq!(gap(i32::MIN, 40), 0);
    }
}
