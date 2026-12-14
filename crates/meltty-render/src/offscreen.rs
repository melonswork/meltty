//! Offscreen render targets and readback.

use std::sync::mpsc;
use std::time::Duration;

use crate::frame::FrameResources;
use crate::{RenderError, Renderer, unpremultiply_rgba8};

/// How long [`Renderer::read_pixels`] waits for the GPU.
const READBACK_TIMEOUT: Duration = Duration::from_secs(10);

/// A texture to render into without a window, with a buffer to read it
/// back. Pixels are RGBA8, premultiplied alpha, sRGB-encoded like a window
/// surface, so snapshots look exactly like the window.
pub struct OffscreenTarget {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    readback: wgpu::Buffer,
    padded_bytes_per_row: u32,
    width: u32,
    height: u32,
    frame: FrameResources,
}

impl std::fmt::Debug for OffscreenTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OffscreenTarget")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl OffscreenTarget {
    /// The texture format of offscreen targets.
    pub(crate) const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    /// A `width × height` target. Fails if either side is zero or larger
    /// than [`Renderer::max_texture_size`].
    pub fn new(
        renderer: &mut Renderer,
        width: u32,
        height: u32,
    ) -> Result<OffscreenTarget, RenderError> {
        let max = renderer.max_texture_size();
        if width == 0 || height == 0 || width > max || height > max {
            return Err(RenderError::InvalidSize { width, height, max });
        }
        renderer.prepare_format(Self::FORMAT);
        let device = &renderer.device;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("meltty offscreen"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: Self::FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let padded_bytes_per_row = padded_bytes_per_row(width);
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("meltty readback"),
            size: u64::from(padded_bytes_per_row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Ok(OffscreenTarget {
            texture,
            view,
            readback,
            padded_bytes_per_row,
            width,
            height,
            frame: renderer.new_frame_resources(),
        })
    }

    /// Width and height in pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub(crate) fn parts(&mut self) -> (&wgpu::TextureView, &mut FrameResources, u32, u32) {
        (&self.view, &mut self.frame, self.width, self.height)
    }
}

/// Bytes per row of a readback copy: `4 * width` rounded up to wgpu's
/// required 256-byte alignment.
fn padded_bytes_per_row(width: u32) -> u32 {
    (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

/// An RGBA8 image read back from the GPU, rows tightly packed, top row first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RgbaImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Premultiplied alpha until [`RgbaImage::unpremultiply`] is called.
    pub pixels: Vec<u8>,
}

impl RgbaImage {
    /// The pixel at `(x, y)`, or `None` outside the image.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = (y as usize * self.width as usize + x as usize) * 4;
        self.pixels[i..i + 4].try_into().ok()
    }

    /// Converts the pixels to straight alpha (what PNG files store).
    pub fn unpremultiply(&mut self) {
        unpremultiply_rgba8(&mut self.pixels);
    }
}

impl Renderer {
    /// Copies the target's current contents back to the CPU. Blocks until
    /// the GPU has finished all submitted work for it.
    pub fn read_pixels(&self, target: &OffscreenTarget) -> Result<RgbaImage, RenderError> {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("meltty readback"),
            });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &target.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(target.padded_bytes_per_row),
                    rows_per_image: Some(target.height),
                },
            },
            wgpu::Extent3d {
                width: target.width,
                height: target.height,
                depth_or_array_layers: 1,
            },
        );
        let submission = self.queue.submit([encoder.finish()]);

        let (tx, rx) = mpsc::channel();
        target
            .readback
            .map_async(wgpu::MapMode::Read, .., move |result| {
                // The receiver only goes away if we stopped waiting.
                let _ = tx.send(result);
            });
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: submission,
                timeout: Some(READBACK_TIMEOUT),
            })
            .map_err(|e| RenderError::Readback(e.to_string()))?;
        rx.recv_timeout(READBACK_TIMEOUT)
            .map_err(|e| RenderError::Readback(e.to_string()))?
            .map_err(|e| RenderError::Readback(e.to_string()))?;

        let row_bytes = target.width as usize * 4;
        let mut pixels = Vec::with_capacity(row_bytes * target.height as usize);
        {
            let mapped = target
                .readback
                .get_mapped_range(..)
                .map_err(|e| RenderError::Readback(e.to_string()))?;
            for row in mapped.chunks(target.padded_bytes_per_row as usize) {
                pixels.extend_from_slice(&row[..row_bytes]);
            }
        }
        target.readback.unmap();
        Ok(RgbaImage {
            width: target.width,
            height: target.height,
            pixels,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_padded_to_256_bytes() {
        assert_eq!(padded_bytes_per_row(1), 256);
        assert_eq!(padded_bytes_per_row(64), 256);
        assert_eq!(padded_bytes_per_row(65), 512);
    }

    #[test]
    fn pixel_lookup() {
        let img = RgbaImage {
            width: 2,
            height: 1,
            pixels: vec![1, 2, 3, 4, 5, 6, 7, 8],
        };
        assert_eq!(img.pixel(1, 0), Some([5, 6, 7, 8]));
        assert_eq!(img.pixel(2, 0), None);
        assert_eq!(img.pixel(0, 1), None);
    }
}
