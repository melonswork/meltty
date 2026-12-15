//! Image textures: one per image, keyed by the caller, evicted least
//! recently used first when over a byte budget.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::color::premultiply_rgba8;
use crate::hash::BuildKeyHasher;

/// RGBA8 pixels of an image to upload.
#[derive(Clone, Copy, Debug)]
pub struct ImageData<'a> {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Rows from top to bottom, tightly packed, 4 bytes per pixel (RGBA,
    /// sRGB-encoded). Extra bytes are ignored.
    pub pixels: &'a [u8],
    /// Whether `pixels` already has premultiplied alpha. Image decoders
    /// produce straight alpha (`false`): the texture keeps it and the
    /// shader premultiplies texels before filtering them, so transparent
    /// edges do not darken and the upload needs no converted copy.
    pub premultiplied: bool,
}

/// An image on the GPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ImageInfo {
    /// Width of the image as uploaded, in pixels. Source rectangles of
    /// [`ImageQuad`](crate::ImageQuad)s are in this coordinate space even
    /// when the texture was downscaled.
    pub width: u32,
    /// Height of the image as uploaded, in pixels.
    pub height: u32,
    /// GPU memory the texture takes, in bytes.
    pub bytes: u64,
}

/// Default image budget: 256 MiB of textures.
pub(crate) const DEFAULT_IMAGE_BUDGET: u64 = 256 << 20;
/// Default limit of a texture side; larger images are downscaled.
pub(crate) const DEFAULT_MAX_IMAGE_SIZE: u32 = 8192;

pub(crate) struct GpuImage {
    pub(crate) bind_group: wgpu::BindGroup,
    info: ImageInfo,
    /// Frame number of the last frame that used or ensured the image.
    /// Atomic only so that the cache stays `Sync`; it is never contended.
    last_used: AtomicU64,
    /// Kept alive with the bind group (dropped on eviction), and written
    /// again when the image's pixels change at the same size.
    texture: wgpu::Texture,
    /// The texture holds straight alpha.
    straight: bool,
}

impl GpuImage {
    pub(crate) fn info(&self) -> ImageInfo {
        self.info
    }

    /// Whether the texture holds straight alpha (the image shader
    /// premultiplies it).
    pub(crate) fn straight(&self) -> bool {
        self.straight
    }

    pub(crate) fn touch(&self, frame: u64) {
        self.last_used.store(frame, Ordering::Relaxed);
    }

    fn last_used(&self) -> u64 {
        self.last_used.load(Ordering::Relaxed)
    }
}

pub(crate) struct ImageCache {
    entries: HashMap<u64, GpuImage, BuildKeyHasher>,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    budget: u64,
    used: u64,
    max_size: u32,
    /// Number of the frame being built; incremented by every draw call.
    frame: u64,
}

impl ImageCache {
    pub(crate) fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        budget: u64,
        max_size: u32,
    ) -> ImageCache {
        ImageCache {
            entries: HashMap::default(),
            layout: layout.clone(),
            sampler: sampler.clone(),
            budget,
            used: 0,
            max_size: max_size.clamp(1, device.limits().max_texture_dimension_2d.max(1)),
            frame: 0,
        }
    }

    pub(crate) fn frame(&self) -> u64 {
        self.frame
    }

    pub(crate) fn end_frame(&mut self) {
        self.frame += 1;
    }

    pub(crate) fn get(&self, key: u64) -> Option<&GpuImage> {
        self.entries.get(&key)
    }

    pub(crate) fn used_bytes(&self) -> u64 {
        self.used
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn budget(&self) -> u64 {
        self.budget
    }

    pub(crate) fn set_budget(&mut self, budget: u64) {
        self.budget = budget;
        self.evict_to_fit(0);
    }

    pub(crate) fn remove(&mut self, key: u64) -> bool {
        match self.entries.remove(&key) {
            Some(image) => {
                self.used -= image.info.bytes;
                true
            }
            None => false,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.used = 0;
    }

    /// See [`Renderer::image`](crate::Renderer::image).
    pub(crate) fn ensure<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: u64,
        load: impl FnOnce() -> Option<ImageData<'a>>,
    ) -> Option<ImageInfo> {
        if let Some(image) = self.entries.get(&key) {
            image.touch(self.frame);
            return Some(image.info);
        }
        let data = load()?;
        let prepared = self.prepare(key, &data)?;
        Some(self.upload(device, queue, key, data.width, data.height, &prepared))
    }

    /// See [`Renderer::update_image`](crate::Renderer::update_image).
    pub(crate) fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: u64,
        data: &ImageData<'_>,
    ) -> Option<ImageInfo> {
        let Some(prepared) = self.prepare(key, data) else {
            self.remove(key);
            return None;
        };
        if let Some(image) = self.entries.get(&key) {
            let size = image.texture.size();
            if (image.info.width, image.info.height) == (data.width, data.height)
                && (size.width, size.height) == (prepared.width, prepared.height)
                && image.straight == prepared.straight
            {
                write_pixels(queue, &image.texture, &prepared);
                image.touch(self.frame);
                return Some(image.info);
            }
            self.remove(key);
        }
        Some(self.upload(device, queue, key, data.width, data.height, &prepared))
    }

    /// The pixels of `data` as the texture holds them, `None` if they are
    /// invalid (logged).
    fn prepare<'a>(&self, key: u64, data: &ImageData<'a>) -> Option<Prepared<'a>> {
        let (w, h) = (data.width, data.height);
        let Some(len) = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4))
            .filter(|&len| len > 0 && data.pixels.len() >= len)
        else {
            log::warn!(
                "image {key:#x}: {w}x{h} with {} bytes of pixels is invalid",
                data.pixels.len()
            );
            return None;
        };

        // Images that fit are uploaded from the caller's bytes, straight
        // alpha included (the shader premultiplies it). Images the GPU or
        // the configured limit cannot hold are downscaled, which needs a
        // copy: premultiplied first, so averaging does not let transparent
        // pixels darken their neighbours.
        let mut pixels = Cow::Borrowed(&data.pixels[..len]);
        let factor = w.max(h).div_ceil(self.max_size).max(1);
        let mut straight = !data.premultiplied;
        if factor > 1 {
            log::info!("image {key:#x} is {w}x{h}, downscaling it by {factor}");
            if straight {
                premultiply_rgba8(pixels.to_mut());
                straight = false;
            }
            pixels = Cow::Owned(downscale_rgba8(&pixels, w, h, factor));
        }
        Some(Prepared {
            width: w.div_ceil(factor),
            height: h.div_ceil(factor),
            pixels,
            straight,
        })
    }

    /// Put `prepared` on the GPU as image `key` (of `w × h` pixels as
    /// given).
    fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: u64,
        w: u32,
        h: u32,
        prepared: &Prepared<'_>,
    ) -> ImageInfo {
        let (tw, th) = (prepared.width, prepared.height);
        let bytes = u64::from(tw) * u64::from(th) * 4;
        self.evict_to_fit(bytes);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("meltty image"),
            size: wgpu::Extent3d {
                width: tw,
                height: th,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        write_pixels(queue, &texture, prepared);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("meltty image"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        let info = ImageInfo {
            width: w,
            height: h,
            bytes,
        };
        self.used += bytes;
        self.entries.insert(
            key,
            GpuImage {
                bind_group,
                info,
                last_used: AtomicU64::new(self.frame),
                texture,
                straight: prepared.straight,
            },
        );
        info
    }

    /// Evicts least recently used images until `extra` more bytes fit the
    /// budget. Images used in the frame being built stay, even if that
    /// leaves the cache over budget.
    fn evict_to_fit(&mut self, extra: u64) {
        while self.used + extra > self.budget {
            let oldest = self
                .entries
                .iter()
                .filter(|(_, image)| image.last_used() < self.frame)
                .min_by_key(|(_, image)| image.last_used())
                .map(|(&key, _)| key);
            let Some(key) = oldest else {
                log::debug!(
                    "image budget exceeded by images in use: {} + {extra} > {} bytes",
                    self.used,
                    self.budget
                );
                return;
            };
            self.remove(key);
        }
    }
}

/// Pixels ready for a texture, downscaled to fit.
struct Prepared<'a> {
    width: u32,
    height: u32,
    pixels: Cow<'a, [u8]>,
    /// Straight alpha (else premultiplied).
    straight: bool,
}

/// Write `prepared` over the whole of `texture` (of its size).
fn write_pixels(queue: &wgpu::Queue, texture: &wgpu::Texture, prepared: &Prepared<'_>) {
    let (w, h) = (prepared.width, prepared.height);
    queue.write_texture(
        texture.as_image_copy(),
        &prepared.pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w * 4),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
}

/// Shrinks an image by an integer `factor`, averaging each
/// `factor × factor` block (blocks at the right and bottom edges may be
/// partial).
fn downscale_rgba8(pixels: &[u8], width: u32, height: u32, factor: u32) -> Vec<u8> {
    let (w, h, f) = (width as usize, height as usize, factor as usize);
    let (nw, nh) = (w.div_ceil(f), h.div_ceil(f));
    let mut out = Vec::with_capacity(nw * nh * 4);
    for by in 0..nh {
        for bx in 0..nw {
            let mut sum = [0u64; 4];
            let mut count = 0u64;
            for y in by * f..((by + 1) * f).min(h) {
                let row = &pixels[(y * w + bx * f) * 4..(y * w + ((bx + 1) * f).min(w)) * 4];
                for px in row.as_chunks::<4>().0 {
                    for (s, &c) in sum.iter_mut().zip(px) {
                        *s += u64::from(c);
                    }
                    count += 1;
                }
            }
            out.extend(sum.map(|s| ((s + count / 2) / count) as u8));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downscale_averages_blocks_including_partial_ones() {
        // 3x2 image, factor 2: a full 2x2 block and a 1x2 partial block.
        #[rustfmt::skip]
        let pixels = [
            0, 0, 0, 255,    100, 0, 0, 255,   7, 7, 7, 7,
            200, 0, 0, 255,  100, 0, 0, 255,   9, 9, 9, 9,
        ];
        let out = downscale_rgba8(&pixels, 3, 2, 2);
        assert_eq!(out, [100, 0, 0, 255, 8, 8, 8, 8]);
    }

    #[test]
    fn downscale_handles_large_factors() {
        let pixels = [10u8; 5 * 5 * 4];
        assert_eq!(downscale_rgba8(&pixels, 5, 5, 8), [10, 10, 10, 10]);
    }
}
