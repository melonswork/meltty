//! The glyph atlas: glyph bitmaps keyed by the caller, packed into textures.
//!
//! There are two textures: coverage masks (`R8Unorm`, tinted when drawn) and
//! colour glyphs (`Rgba8Unorm`, premultiplied, drawn as they are). Both start
//! small and double (alternating width and height) when full, up to a
//! limit; contents are copied on the GPU, so handles stay valid when an
//! atlas grows. When an atlas at its limit is full, it is cleared and the
//! insertion that found it full returns [`AtlasReset`]: every handle the
//! caller holds is then invalid and the frame must be built again.

mod packer;

use std::collections::HashMap;

use crate::hash::BuildKeyHasher;
use packer::ShelfPacker;

/// What the pixels of a glyph bitmap mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlyphFormat {
    /// One byte of coverage per pixel. Drawn tinted with the colour given in
    /// the scene.
    Mask,
    /// Four bytes per pixel: RGBA, premultiplied alpha, sRGB-encoded (colour
    /// emoji, colour fonts). Drawn as it is; the scene colour's alpha scales
    /// its opacity.
    Color,
}

impl GlyphFormat {
    /// Bytes per pixel of bitmaps in this format.
    pub const fn bytes_per_pixel(self) -> u32 {
        match self {
            GlyphFormat::Mask => 1,
            GlyphFormat::Color => 4,
        }
    }
}

/// A glyph bitmap for the atlas, produced by the caller's rasterizer.
#[derive(Clone, Copy, Debug)]
pub struct GlyphBitmap<'a> {
    /// Pixel format of `data`.
    pub format: GlyphFormat,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Horizontal offset from the glyph origin to the bitmap's left edge,
    /// in pixels, positive to the right.
    pub left: i32,
    /// Vertical offset from the glyph origin *up* to the bitmap's top edge,
    /// in pixels (the usual font convention, origin on the baseline). The
    /// bitmap is drawn with its top-left corner at
    /// `(origin.x + left, origin.y - top)`.
    pub top: i32,
    /// Rows from top to bottom, tightly packed: `width * height *
    /// format.bytes_per_pixel()` bytes. Extra bytes are ignored.
    pub data: &'a [u8],
}

/// A glyph stored in the atlas: what [`Layer::glyph`](crate::Layer::glyph)
/// draws.
///
/// Cheap to copy. Valid until the atlas is reset ([`AtlasReset`] or
/// [`Renderer::clear_glyphs`](crate::Renderer::clear_glyphs)); a scene that
/// holds glyphs from before a reset is drawn without them and reported as
/// [`FrameStatus::StaleGlyphs`](crate::FrameStatus::StaleGlyphs).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AtlasGlyph {
    pub(crate) slot: Slot,
    pub(crate) generation: u32,
}

impl AtlasGlyph {
    /// Pixel format.
    pub fn format(&self) -> GlyphFormat {
        self.slot.format
    }

    /// Bitmap width in pixels.
    pub fn width(&self) -> u32 {
        u32::from(self.slot.width)
    }

    /// Bitmap height in pixels.
    pub fn height(&self) -> u32 {
        u32::from(self.slot.height)
    }

    /// Offset from the origin to the left edge, see [`GlyphBitmap::left`].
    pub fn left(&self) -> i32 {
        i32::from(self.slot.left)
    }

    /// Offset from the origin up to the top edge, see [`GlyphBitmap::top`].
    pub fn top(&self) -> i32 {
        i32::from(self.slot.top)
    }
}

/// Where a glyph lives in its atlas texture, in texels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Slot {
    pub(crate) format: GlyphFormat,
    pub(crate) x: u16,
    pub(crate) y: u16,
    pub(crate) width: u16,
    pub(crate) height: u16,
    pub(crate) left: i16,
    pub(crate) top: i16,
}

/// The glyph atlas was full and has been cleared to make room.
///
/// Every [`AtlasGlyph`] obtained before is invalid. Clear the scene, build
/// the frame again (glyphs are rasterized again as they are looked up) and
/// draw that. Within one frame (until the next draw call) an atlas is reset
/// at most once: if the rebuilt frame alone does not fit either, the glyphs
/// that do not fit are skipped instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the glyph atlas was full and has been reset")]
pub struct AtlasReset;

/// Size limits of the glyph atlas textures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AtlasOptions {
    /// Side length, in pixels, of each atlas texture when it is created.
    /// Default 1024.
    pub initial_size: u32,
    /// Largest side of the coverage mask texture (1 byte per pixel).
    /// Default 8192 (64 MiB). Also limited by the GPU.
    pub max_mask_size: u32,
    /// Largest side of the colour glyph texture (4 bytes per pixel).
    /// Default 4096 (64 MiB). Also limited by the GPU.
    pub max_color_size: u32,
}

impl Default for AtlasOptions {
    fn default() -> AtlasOptions {
        AtlasOptions {
            initial_size: 1024,
            max_mask_size: 8192,
            max_color_size: 4096,
        }
    }
}

/// Atlas statistics, for debugging overlays and tests.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AtlasStats {
    /// Number of cached glyphs (including empty ones).
    pub glyphs: usize,
    /// Current size of the mask texture.
    pub mask_size: (u32, u32),
    /// Current size of the colour texture.
    pub color_size: (u32, u32),
    /// Fraction of the mask texture in use.
    pub mask_occupancy: f64,
    /// Fraction of the colour texture in use.
    pub color_occupancy: f64,
    /// Incremented by every reset; handles from an older generation are
    /// invalid.
    pub generation: u32,
}

/// Largest atlas side regardless of the GPU, so texel coordinates fit the
/// `u16` instance fields.
const MAX_ATLAS_SIZE: u32 = 16384;

/// The next size of a full atlas: double the shorter side, or `None` at the
/// limit.
fn next_size(width: u32, height: u32, max: u32) -> Option<(u32, u32)> {
    let grow = |side: u32| side.saturating_mul(2).min(max);
    if width <= height && width < max {
        Some((grow(width), height))
    } else if height < max {
        Some((width, grow(height)))
    } else if width < max {
        Some((grow(width), height))
    } else {
        None
    }
}

/// One atlas texture and its packer.
struct Plane {
    format: GlyphFormat,
    packer: ShelfPacker,
    max_size: u32,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// Whether this plane was reset since the last draw call.
    reset_this_frame: bool,
}

impl Plane {
    fn new(device: &wgpu::Device, format: GlyphFormat, initial: u32, max: u32) -> Plane {
        let gpu_max = device.limits().max_texture_dimension_2d.min(MAX_ATLAS_SIZE);
        let max_size = max.clamp(1, gpu_max.max(1));
        let size = initial.clamp(1, max_size);
        let (texture, view) = create_texture(device, format, size, size);
        Plane {
            format,
            packer: ShelfPacker::new(size, size),
            max_size,
            texture,
            view,
            reset_this_frame: false,
        }
    }

    /// Doubles the texture, copying the old contents. Returns `false` at the
    /// size limit.
    fn grow(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
        let (width, height) = self.packer.size();
        let Some((new_width, new_height)) = next_size(width, height, self.max_size) else {
            return false;
        };
        log::debug!(
            "growing the {:?} glyph atlas to {new_width}x{new_height}",
            self.format
        );
        let (texture, view) = create_texture(device, self.format, new_width, new_height);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("meltty atlas growth"),
        });
        encoder.copy_texture_to_texture(
            self.texture.as_image_copy(),
            texture.as_image_copy(),
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        // Submitted right away: uploads already queued for the old texture
        // run before this copy, uploads queued later go to the new texture.
        queue.submit([encoder.finish()]);
        self.texture = texture;
        self.view = view;
        self.packer.grow(new_width, new_height);
        true
    }

    fn upload(&self, queue: &wgpu::Queue, x: u32, y: u32, bitmap: &GlyphBitmap<'_>, len: usize) {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &bitmap.data[..len],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bitmap.width * self.format.bytes_per_pixel()),
                rows_per_image: Some(bitmap.height),
            },
            wgpu::Extent3d {
                width: bitmap.width,
                height: bitmap.height,
                depth_or_array_layers: 1,
            },
        );
    }
}

fn create_texture(
    device: &wgpu::Device,
    format: GlyphFormat,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let (label, format) = match format {
        GlyphFormat::Mask => ("meltty mask atlas", wgpu::TextureFormat::R8Unorm),
        GlyphFormat::Color => ("meltty colour atlas", wgpu::TextureFormat::Rgba8Unorm),
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

/// The glyph cache: key → slot, plus the two atlas textures and the bind
/// group the glyph pipeline samples them through.
pub(crate) struct GlyphAtlas {
    /// `None` caches glyphs with nothing to draw (spaces, rejected bitmaps)
    /// so the rasterizer is not asked again.
    entries: HashMap<u64, Option<Slot>, BuildKeyHasher>,
    mask: Plane,
    color: Plane,
    generation: u32,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    bind_group: wgpu::BindGroup,
}

impl GlyphAtlas {
    pub(crate) fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        options: &AtlasOptions,
    ) -> GlyphAtlas {
        let mask = Plane::new(
            device,
            GlyphFormat::Mask,
            options.initial_size,
            options.max_mask_size,
        );
        let color = Plane::new(
            device,
            GlyphFormat::Color,
            options.initial_size,
            options.max_color_size,
        );
        let bind_group = create_bind_group(device, layout, sampler, &mask, &color);
        GlyphAtlas {
            entries: HashMap::default(),
            mask,
            color,
            generation: 0,
            layout: layout.clone(),
            sampler: sampler.clone(),
            bind_group,
        }
    }

    pub(crate) fn generation(&self) -> u32 {
        self.generation
    }

    /// Starts this (new) atlas after the generations of `previous`, the
    /// atlas it replaces: handles from `previous` are invalid here.
    pub(crate) fn follow(&mut self, previous: &GlyphAtlas) {
        self.generation = previous.generation.wrapping_add(1);
    }

    pub(crate) fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }

    fn plane_mut(&mut self, format: GlyphFormat) -> &mut Plane {
        match format {
            GlyphFormat::Mask => &mut self.mask,
            GlyphFormat::Color => &mut self.color,
        }
    }

    fn handle(&self, slot: Slot) -> AtlasGlyph {
        AtlasGlyph {
            slot,
            generation: self.generation,
        }
    }

    /// See [`Renderer::glyph`](crate::Renderer::glyph).
    pub(crate) fn get_or_insert<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: u64,
        rasterize: impl FnOnce() -> Option<GlyphBitmap<'a>>,
    ) -> Result<Option<AtlasGlyph>, AtlasReset> {
        if let Some(entry) = self.entries.get(&key) {
            return Ok(entry.map(|slot| self.handle(slot)));
        }
        let Some(bitmap) = rasterize() else {
            self.entries.insert(key, None);
            return Ok(None);
        };
        let Some(len) = self.validate(key, &bitmap) else {
            self.entries.insert(key, None);
            return Ok(None);
        };

        let mut grew = false;
        let plane = self.plane_mut(bitmap.format);
        let (x, y) = loop {
            if let Some(pos) = plane.packer.allocate(bitmap.width, bitmap.height) {
                break pos;
            }
            if plane.grow(device, queue) {
                grew = true;
                continue;
            }
            if plane.reset_this_frame {
                // Reset once already: this frame alone has more glyphs than
                // fit. Skip the glyph, but do not cache that, the next frame
                // may have room.
                log::warn!(
                    "{:?} glyph atlas is full at its size limit, skipping a glyph",
                    bitmap.format
                );
                if grew {
                    self.rebind(device);
                }
                return Ok(None);
            }
            self.reset(bitmap.format);
            if grew {
                self.rebind(device);
            }
            return Err(AtlasReset);
        };
        plane.upload(queue, x, y, &bitmap, len);
        if grew {
            self.rebind(device);
        }
        // `validate` checked that every field fits.
        let slot = Slot {
            format: bitmap.format,
            x: x as u16,
            y: y as u16,
            width: bitmap.width as u16,
            height: bitmap.height as u16,
            left: bitmap.left as i16,
            top: bitmap.top as i16,
        };
        self.entries.insert(key, Some(slot));
        Ok(Some(self.handle(slot)))
    }

    /// Checks a bitmap before it goes into the atlas. Returns the number of
    /// data bytes to upload, or `None` for bitmaps that cannot be stored
    /// (empty, too big, too little data, offsets out of range).
    fn validate(&self, key: u64, bitmap: &GlyphBitmap<'_>) -> Option<usize> {
        let (w, h) = (bitmap.width, bitmap.height);
        if w == 0 || h == 0 {
            return None;
        }
        let max = match bitmap.format {
            GlyphFormat::Mask => self.mask.max_size,
            GlyphFormat::Color => self.color.max_size,
        };
        if w > max || h > max {
            log::warn!("glyph {key:#x} is {w}x{h}, larger than the atlas limit {max}");
            return None;
        }
        let offsets_fit = i16::try_from(bitmap.left).is_ok() && i16::try_from(bitmap.top).is_ok();
        if !offsets_fit {
            log::warn!("glyph {key:#x} has out-of-range offsets");
            return None;
        }
        let len = (w as usize)
            .checked_mul(h as usize)?
            .checked_mul(bitmap.format.bytes_per_pixel() as usize)?;
        if bitmap.data.len() < len {
            log::warn!(
                "glyph {key:#x} has {} bytes of data, {w}x{h} needs {len}",
                bitmap.data.len()
            );
            return None;
        }
        Some(len)
    }

    /// Empties one plane after it filled up at its size limit.
    fn reset(&mut self, format: GlyphFormat) {
        log::info!("{format:?} glyph atlas is full, resetting it");
        let plane = self.plane_mut(format);
        plane.packer.clear();
        plane.reset_this_frame = true;
        self.entries
            .retain(|_, slot| !matches!(slot, Some(s) if s.format == format));
        self.generation = self.generation.wrapping_add(1);
    }

    /// Forgets every glyph (font or size changes); keeps the textures.
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.mask.packer.clear();
        self.color.packer.clear();
        self.generation = self.generation.wrapping_add(1);
    }

    /// Marks a frame boundary: each plane may be reset once more.
    pub(crate) fn end_frame(&mut self) {
        self.mask.reset_this_frame = false;
        self.color.reset_this_frame = false;
    }

    fn rebind(&mut self, device: &wgpu::Device) {
        self.bind_group =
            create_bind_group(device, &self.layout, &self.sampler, &self.mask, &self.color);
    }

    pub(crate) fn stats(&self) -> AtlasStats {
        AtlasStats {
            glyphs: self.entries.len(),
            mask_size: self.mask.packer.size(),
            color_size: self.color.packer.size(),
            mask_occupancy: self.mask.packer.occupancy(),
            color_occupancy: self.color.packer.occupancy(),
            generation: self.generation,
        }
    }
}

fn create_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    mask: &Plane,
    color: &Plane,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("meltty glyph atlas"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&mask.view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&color.view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_size_alternates_sides_up_to_the_limit() {
        assert_eq!(next_size(256, 256, 1024), Some((512, 256)));
        assert_eq!(next_size(512, 256, 1024), Some((512, 512)));
        assert_eq!(next_size(1024, 512, 1024), Some((1024, 1024)));
        assert_eq!(next_size(1024, 1024, 1024), None);
        // Non-power-of-two limits are reached exactly.
        assert_eq!(next_size(512, 512, 600), Some((600, 512)));
        assert_eq!(next_size(600, 600, 600), None);
    }
}
