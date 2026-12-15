//! The image store: decoded images of one screen, with client ids and
//! numbers, and the memory accounting the quota works on.
//!
//! Protocol neutral: the kitty graphics protocol addresses images by id
//! and number, inline image protocols (iTerm2, sixel) add anonymous
//! images. Images are freed by the protocol handlers or evicted by the
//! quota (see [`Graphics`](super::Graphics)).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use super::decode::{IndexedPalette, indexed_to_rgba};
use super::placement::Placement;

/// Fixed cost charged per image on top of its pixels, so that floods of
/// tiny images also hit the quota.
pub(crate) const IMAGE_OVERHEAD: usize = 1024;

/// Most images kept per screen; adding more evicts like the quota does.
pub(crate) const MAX_IMAGES: usize = 4096;

/// Most placements per screen; more are refused.
pub(crate) const MAX_PLACEMENTS: usize = 16384;

/// Process-wide image keys: unique across terminals, so a renderer shared
/// by several panes can use them as texture keys directly.
static NEXT_KEY: AtomicU64 = AtomicU64::new(1);

/// A new unique image key.
pub(crate) fn next_key() -> u64 {
    NEXT_KEY.fetch_add(1, Ordering::Relaxed)
}

/// One frame of an image: fully composed RGBA pixels.
#[derive(Debug, Clone)]
pub(crate) struct Frame {
    /// Straight RGBA, `width × height × 4` bytes.
    pub pixels: Arc<Vec<u8>>,
    /// How long the frame is shown in an animation, in milliseconds; 0
    /// for a gapless frame, which is skipped.
    pub gap: u32,
}

impl Frame {
    /// A frame with no gap (the root frame of a new image).
    pub fn new(pixels: Vec<u8>) -> Frame {
        Frame {
            pixels: Arc::new(pixels),
            gap: 0,
        }
    }
}

/// Whether and how an image animates (`a=a,s=…`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum AnimationState {
    #[default]
    Stopped,
    /// Running, but waiting for more frames at the last one.
    Loading,
    /// Running, looping.
    Running,
}

/// The animation of an image with several frames.
#[derive(Debug, Clone, Default)]
pub(crate) struct Animation {
    pub state: AnimationState,
    /// The frame shown (0 is the root frame).
    pub current: usize,
    /// When the current frame was shown, while running.
    pub shown_at: Option<Instant>,
    /// Loops to play; 0 loops forever.
    pub max_loops: u32,
    /// Loops played.
    pub loops: u32,
}

/// An image's pixels.
#[derive(Debug, Clone)]
pub(crate) enum ImageData {
    /// RGBA frames; the first is the root frame. Never empty.
    Rgba(Vec<Frame>),
    /// Indexed colour (`f=8`, `f=16`): drawn with the terminal's palette,
    /// so converted to RGBA when drawn and again when the palette changes.
    Indexed {
        /// One palette index per pixel, followed by alpha with `alpha`.
        data: Vec<u8>,
        alpha: bool,
        /// The last conversion and the fingerprint of the palette used.
        rgba: Option<(u64, Arc<Vec<u8>>)>,
    },
}

/// A stored image.
#[derive(Debug, Clone)]
pub(crate) struct Image {
    /// Unique key (texture key for the renderer).
    pub key: u64,
    /// Client id (`i`); 0 for anonymous images.
    pub id: u32,
    /// Client number (`I`); 0 if none.
    pub number: u32,
    pub width: u32,
    pub height: u32,
    pub data: ImageData,
    /// Last use, for least-recently-used eviction (a logical clock).
    pub atime: u64,
    /// Transmitted with the transient usage hint (`N=1`): evicted first.
    pub transient: bool,
    /// Changes whenever the pixels shown change.
    pub version: u64,
    /// In creation order, so sorted by serial (lookups rely on it): new
    /// placements are appended, replaced ones keep their serial.
    pub placements: Vec<Placement>,
    pub animation: Animation,
    /// Placed at the cursor by an inline image protocol (sixel, iTerm2)
    /// rather than the kitty graphics protocol.
    pub inline: bool,
}

impl Image {
    /// A new image with one frame (or indexed data).
    pub fn new(width: u32, height: u32, data: ImageData) -> Image {
        Image {
            key: next_key(),
            id: 0,
            number: 0,
            width,
            height,
            data,
            atime: 0,
            transient: false,
            version: 0,
            placements: Vec::new(),
            animation: Animation::default(),
            inline: false,
        }
    }

    /// The frames (none for indexed colour images).
    pub fn frames(&self) -> &[Frame] {
        match &self.data {
            ImageData::Rgba(frames) => frames,
            ImageData::Indexed { .. } => &[],
        }
    }

    /// Memory charged to the quota.
    pub fn cost(&self) -> usize {
        let pixels = match &self.data {
            ImageData::Rgba(frames) => frames.iter().map(|f| f.pixels.len()).sum(),
            // The RGBA conversion is made when the image is drawn.
            ImageData::Indexed { data, .. } => {
                data.len() + super::decode::rgba_len(self.width, self.height).unwrap_or(0)
            }
        };
        pixels + IMAGE_OVERHEAD
    }

    /// The pixels shown now, as straight RGBA. Indexed images are
    /// converted with the palette `palette` returns (cached by its
    /// fingerprint).
    pub fn rgba(&mut self, palette: impl FnOnce() -> (u64, IndexedPalette)) -> Arc<Vec<u8>> {
        match &mut self.data {
            ImageData::Rgba(frames) => {
                let current = self.animation.current.min(frames.len() - 1);
                frames[current].pixels.clone()
            }
            ImageData::Indexed { data, alpha, rgba } => {
                let (fingerprint, colors) = palette();
                if let Some((f, px)) = rgba
                    && *f == fingerprint
                {
                    return px.clone();
                }
                let px = Arc::new(indexed_to_rgba(data, *alpha, &colors));
                if rgba.is_some() {
                    self.version += 1;
                }
                *rgba = Some((fingerprint, px.clone()));
                px
            }
        }
    }

    /// Index of the placement with client id `id` (non-zero).
    pub fn placement_by_id(&self, id: u32) -> Option<usize> {
        if id == 0 {
            return None;
        }
        self.placements.iter().position(|p| p.id == id)
    }
}

/// The images of one screen (kitty keeps the main and alternate screens'
/// images apart).
#[derive(Debug, Default, Clone)]
pub(crate) struct ImageSet {
    /// In key order, so images are found by key with a binary search:
    /// add them with [`ImageSet::add`]. Removing keeps the order.
    pub images: Vec<Image>,
}

impl ImageSet {
    /// Add `image`, keeping the key order (new images have the highest
    /// key, so it goes last).
    pub fn add(&mut self, image: Image) {
        let at = self.images.partition_point(|img| img.key < image.key);
        self.images.insert(at, image);
    }

    /// Index of the image with client id `id` (non-zero).
    pub fn by_id(&self, id: u32) -> Option<usize> {
        if id == 0 {
            return None;
        }
        self.images.iter().position(|img| img.id == id)
    }

    /// Index of the newest image with client number `number` (non-zero).
    pub fn by_number(&self, number: u32) -> Option<usize> {
        if number == 0 {
            return None;
        }
        self.images
            .iter()
            .enumerate()
            .filter(|(_, img)| img.number == number)
            .max_by_key(|(_, img)| img.key)
            .map(|(i, _)| i)
    }

    /// Index of the image `key`.
    pub fn by_key(&self, key: u64) -> Option<usize> {
        self.images.binary_search_by_key(&key, |img| img.key).ok()
    }

    /// Indices of image `key` and of its placement `serial`.
    pub fn locate(&self, key: u64, serial: u64) -> Option<(usize, usize)> {
        let i = self.by_key(key)?;
        let placements = &self.images[i].placements;
        let j = placements
            .binary_search_by_key(&serial, |p| p.serial)
            .ok()?;
        Some((i, j))
    }

    /// The image addressed by id, else by number.
    pub fn find(&self, id: u32, number: u32) -> Option<usize> {
        if id != 0 {
            self.by_id(id)
        } else {
            self.by_number(number)
        }
    }

    /// The lowest client id not in use.
    pub fn free_id(&self) -> u32 {
        let mut ids: Vec<u32> = self
            .images
            .iter()
            .map(|img| img.id)
            .filter(|&id| id != 0)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        let mut candidate = 1u32;
        for id in ids {
            if id != candidate {
                break;
            }
            candidate = candidate.saturating_add(1);
        }
        candidate
    }

    /// Memory charged for all images.
    pub fn cost(&self) -> usize {
        self.images.iter().map(Image::cost).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(id: u32, number: u32) -> Image {
        let mut img = Image::new(1, 1, ImageData::Rgba(vec![Frame::new(vec![0; 4])]));
        img.id = id;
        img.number = number;
        img
    }

    #[test]
    fn free_id_fills_gaps() {
        let mut set = ImageSet::default();
        assert_eq!(set.free_id(), 1);
        set.images.push(image(1, 0));
        set.images.push(image(3, 0));
        assert_eq!(set.free_id(), 2);
        set.images.push(image(2, 0));
        assert_eq!(set.free_id(), 4);
    }

    #[test]
    fn number_lookup_finds_the_newest() {
        let mut set = ImageSet::default();
        set.images.push(image(1, 7));
        set.images.push(image(2, 7));
        assert_eq!(set.images[set.by_number(7).unwrap()].id, 2);
        assert_eq!(set.by_number(8), None);
        assert_eq!(set.by_id(0), None);
    }

    #[test]
    fn images_stay_in_key_order() {
        let (a, b, c) = (image(1, 0), image(2, 0), image(3, 0));
        let keys = [a.key, b.key, c.key];
        let mut set = ImageSet::default();
        set.add(c);
        set.add(a);
        set.add(b);
        assert!(set.images.is_sorted_by_key(|img| img.key));
        for (i, key) in keys.into_iter().enumerate() {
            assert_eq!(set.by_key(key), Some(i));
        }
        set.images.remove(1);
        assert_eq!(set.by_key(keys[1]), None);
        assert_eq!(set.by_key(keys[2]), Some(1));
    }

    #[test]
    fn keys_are_unique() {
        assert_ne!(image(0, 0).key, image(0, 0).key);
    }
}
