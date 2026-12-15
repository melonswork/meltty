//! Images placed by the kitty graphics protocol (and Unicode
//! placeholders): copied from the terminal along with the snapshot,
//! uploaded to the renderer when they change and drawn into the pane's
//! layer by z-index (below the cell backgrounds, below the text or above
//! it).
//!
//! The terminal hands out image keys that are unique in the process, so
//! all panes share the renderer's image cache. A pane uploads the images
//! it draws, uploads them again when their pixels change (animation,
//! edits, palette changes of indexed images) and drops them from the GPU
//! once the terminal deleted them or the pane is closed. Images the
//! renderer evicted to stay in its budget are uploaded again when drawn.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use meltty_config::Config;
use meltty_render::{ImageData, ImageQuad, Layer, Rect, Renderer};
use meltty_term::Terminal;
use meltty_term::graphics::{ImageDraw, ImagePixels};

/// Images uploaded by panes that were closed since, to drop from the GPU
/// at the next frame (panes are dropped where no renderer is at hand).
static ORPHANS: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// The GPU image budget for `config`: the terminal's image memory limit
/// (one terminal's worth, shared by every pane and window; images not
/// drawn recently are evicted first and uploaded again when needed).
pub fn gpu_budget(config: &Config) -> u64 {
    u64::from(config.terminal.image_memory_limit_mb) << 20
}

/// A pane's images, kept between frames.
#[derive(Debug, Default)]
pub struct PaneImages {
    /// Visible placements in drawing order, in pixels relative to the
    /// cell grid.
    draws: Vec<ImageDraw>,
    /// The draws of the previous update (reused).
    previous: Vec<ImageDraw>,
    /// Keys of the images drawn, sorted (reused).
    keys: Vec<u64>,
    /// Pixels of the images drawn, by key.
    pixels: HashMap<u64, ImagePixels>,
    /// Version of each image this pane uploaded, by key.
    uploaded: HashMap<u64, u64>,
    /// Images uploaded that the terminal deleted since.
    gone: Vec<u64>,
    /// When an animation shows its next frame.
    next_frame: Option<Instant>,
}

impl PaneImages {
    /// Copy the visible placements of `term` and the pixels of the images
    /// they show, advancing animations to `now`. Runs with the terminal
    /// locked: no copies of pixels, only reference counts. Returns
    /// whether anything changed.
    pub fn update(&mut self, term: &mut Terminal, now: Instant) -> bool {
        std::mem::swap(&mut self.draws, &mut self.previous);
        self.next_frame = term.image_draws(now, &mut self.draws);
        let mut changed = self.draws != self.previous;

        self.keys.clear();
        self.keys.extend(self.draws.iter().map(|d| d.image));
        self.keys.sort_unstable();
        self.keys.dedup();
        let keys = &self.keys;
        self.pixels.retain(|key, _| keys.binary_search(key).is_ok());
        for &key in keys {
            let Some(pixels) = term.image_pixels(key) else {
                continue;
            };
            let known = self.pixels.get(&key).map(|p| p.version);
            if known != Some(pixels.version) {
                changed = true;
                self.pixels.insert(key, pixels);
            }
        }
        for &key in self.uploaded.keys() {
            if keys.binary_search(&key).is_err() && !term.has_image(key) {
                self.gone.push(key);
            }
        }
        changed
    }

    /// When an animation shows its next frame, if any is running.
    pub fn next_frame(&self) -> Option<Instant> {
        self.next_frame
    }

    /// Whether an animation frame is due at `now`; forgets it, so a frame
    /// is requested once (the next update schedules the one after).
    pub fn take_due(&mut self, now: Instant) -> bool {
        let due = self.next_frame.is_some_and(|t| t <= now);
        if due {
            self.next_frame = None;
        }
        due
    }
}

impl Drop for PaneImages {
    fn drop(&mut self) {
        if self.uploaded.is_empty() {
            return;
        }
        if let Ok(mut orphans) = ORPHANS.lock() {
            orphans.extend(self.uploaded.keys());
        }
    }
}

/// Draw a pane's images into its layer, with the cell grid at `origin`.
pub fn paint_images(
    layer: &mut Layer<'_>,
    renderer: &mut Renderer,
    images: &mut PaneImages,
    origin: (f32, f32),
) {
    if let Ok(mut orphans) = ORPHANS.lock() {
        for key in orphans.drain(..) {
            renderer.remove_image(key);
        }
    }
    for key in images.gone.drain(..) {
        renderer.remove_image(key);
        images.uploaded.remove(&key);
    }
    for draw in &images.draws {
        let Some(pixels) = images.pixels.get(&draw.image) else {
            continue;
        };
        let data = ImageData {
            width: pixels.width,
            height: pixels.height,
            pixels: &pixels.rgba,
            premultiplied: false,
        };
        let upload = if images.uploaded.insert(draw.image, pixels.version) == Some(pixels.version) {
            renderer.image(draw.image, || Some(data))
        } else {
            // New pixels (the next frame of an animation, an edit):
            // replace what the GPU has, in the same texture if it fits.
            renderer.update_image(draw.image, &data)
        };
        if upload.is_none() {
            continue;
        }
        let (src, dst) = (draw.src, draw.dst);
        let dst = Rect::new(origin.0 + dst.x, origin.1 + dst.y, dst.width, dst.height);
        let src = Rect::new(src.x, src.y, src.width, src.height);
        layer.image(ImageQuad::new(draw.image, dst).with_src(src).with_z(draw.z));
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use meltty_term::{TermConfig, TermSize};

    use super::*;

    fn b64(data: &[u8]) -> String {
        const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in data.chunks(3) {
            let b = [
                chunk[0],
                *chunk.get(1).unwrap_or(&0),
                *chunk.get(2).unwrap_or(&0),
            ];
            let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(char::from(ABC[(n >> (18 - 6 * i) & 63) as usize]));
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    fn term() -> Terminal {
        let size = TermSize {
            cols: 20,
            rows: 5,
            cell_width: 10,
            cell_height: 20,
        };
        Terminal::new(size, TermConfig::default())
    }

    fn send(t: &mut Terminal, ctrl: &str, data: &[u8]) {
        t.advance(format!("\x1b_G{ctrl};{}\x1b\\", b64(data)).as_bytes());
    }

    const RED: [u8; 6] = [255, 0, 0, 255, 0, 0];
    const GREEN: [u8; 6] = [0, 255, 0, 0, 255, 0];

    #[test]
    fn base64_helper() {
        assert_eq!(b64(b"Man"), "TWFu");
        assert_eq!(b64(b"Ma"), "TWE=");
        assert_eq!(b64(b"M"), "TQ==");
    }

    #[test]
    fn copies_placements_and_pixels() {
        let mut t = term();
        let mut images = PaneImages::default();
        let now = Instant::now();
        assert!(!images.update(&mut t, now));
        send(&mut t, "a=T,i=1,f=24,s=2,v=1,q=2", &RED);
        assert!(images.update(&mut t, now));
        assert_eq!(images.draws.len(), 1);
        let key = images.draws[0].image;
        assert_eq!(images.pixels[&key].rgba[..4], [255, 0, 0, 255]);
        assert!(!images.update(&mut t, now), "nothing changed");
        // Showing another frame changes the pixels.
        send(&mut t, "a=f,i=1,f=24,s=2,v=1,q=2", &GREEN);
        send(&mut t, "a=a,i=1,c=2", &[]);
        assert!(images.update(&mut t, now));
        assert_eq!(images.pixels[&key].rgba[..4], [0, 255, 0, 255]);
        // Scrolled away: nothing drawn, no pixels kept.
        t.advance(b"\r\n\r\n\r\n\r\n\r\n");
        assert!(images.update(&mut t, now));
        assert!(images.draws.is_empty() && images.pixels.is_empty());
    }

    #[test]
    fn deleted_images_leave_the_gpu() {
        let mut t = term();
        let mut images = PaneImages::default();
        let now = Instant::now();
        send(&mut t, "a=T,i=1,f=24,s=2,v=1,q=2", &RED);
        images.update(&mut t, now);
        let key = images.draws[0].image;
        images.uploaded.insert(key, 0);
        // Deleting the placement keeps the image (it may be placed again).
        send(&mut t, "a=d,d=i,i=1", &[]);
        images.update(&mut t, now);
        assert!(images.gone.is_empty());
        send(&mut t, "a=d,d=I,i=1", &[]);
        images.update(&mut t, now);
        assert_eq!(images.gone, [key]);
    }

    #[test]
    fn animations_ask_for_frames() {
        let mut t = term();
        let mut images = PaneImages::default();
        let now = Instant::now();
        send(&mut t, "a=T,i=1,f=24,s=2,v=1,q=2", &RED);
        send(&mut t, "a=f,i=1,f=24,s=2,v=1,z=50,q=2", &GREEN);
        images.update(&mut t, now);
        assert_eq!(images.next_frame(), None, "stopped");
        send(&mut t, "a=a,i=1,r=1,z=50,s=3", &[]);
        images.update(&mut t, now);
        let due = images.next_frame().unwrap();
        assert!(due > now);
        assert!(!images.take_due(now));
        assert!(images.take_due(due));
        assert_eq!(images.next_frame(), None, "asked once");
        assert!(images.update(&mut t, due + Duration::from_millis(1)));
        assert_eq!(
            images.pixels.values().next().unwrap().rgba[..4],
            [0, 255, 0, 255]
        );
        assert!(images.next_frame().is_some());
    }
}
