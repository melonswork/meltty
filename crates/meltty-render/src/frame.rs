//! Per-target GPU resources and frame encoding.

use std::ops::Range;

use crate::images::ImageCache;
use crate::pipelines::{GLYPH_SLOT, Globals, IMAGE_SLOT, Pipelines, RECT_SLOT, SharedLayouts};
use crate::scene::{GlyphInstance, ImageInstance, LayerRanges, RectInstance, Scene};
use crate::{ClipRect, Color};

/// Smallest instance buffer, in bytes.
const MIN_INSTANCE_BUFFER: u64 = 16 * 1024;

/// A vertex buffer for per-instance data that persists across frames and
/// grows to the next power of two when a frame needs more room.
pub(crate) struct InstanceBuffer {
    label: &'static str,
    buffer: wgpu::Buffer,
}

impl InstanceBuffer {
    fn new(device: &wgpu::Device, label: &'static str) -> InstanceBuffer {
        InstanceBuffer {
            label,
            buffer: create_vertex_buffer(device, label, MIN_INSTANCE_BUFFER),
        }
    }

    pub(crate) fn buffer(&self) -> &wgpu::Buffer {
        &self.buffer
    }

    /// Writes `parts` back to back from offset 0, growing the buffer first
    /// if needed. Returns the number of bytes written: parts that would
    /// exceed the device's maximum buffer size are cut off (logged).
    pub(crate) fn write(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        parts: &[&[u8]],
    ) -> u64 {
        let needed: u64 = parts.iter().map(|p| p.len() as u64).sum();
        if needed > self.buffer.size() {
            let max = device.limits().max_buffer_size;
            let size = needed
                .checked_next_power_of_two()
                .unwrap_or(u64::MAX)
                .clamp(MIN_INSTANCE_BUFFER, max.max(MIN_INSTANCE_BUFFER));
            log::debug!("growing {} instance buffer to {size} bytes", self.label);
            self.buffer = create_vertex_buffer(device, self.label, size);
        }
        let capacity = self.buffer.size();
        let mut offset = 0u64;
        for part in parts {
            let room = capacity - offset;
            let len = (part.len() as u64).min(room);
            if len < part.len() as u64 {
                log::warn!(
                    "{} instances exceed the GPU buffer limit, dropping some",
                    self.label
                );
            }
            // Instance sizes are multiples of 4, as write_buffer requires.
            if len > 0 {
                queue.write_buffer(&self.buffer, offset, &part[..len as usize]);
            }
            offset += len;
        }
        offset
    }
}

fn create_vertex_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// One image draw call: consecutive instances showing the same image.
struct ImageDraw {
    key: u64,
    bind_group: wgpu::BindGroup,
    instances: Range<u32>,
}

/// GPU resources owned by one render target (window surface or offscreen
/// texture): the uniform block, the instance buffers, and scratch space
/// for resolving image draws, all reused from frame to frame.
pub(crate) struct FrameResources {
    globals: wgpu::Buffer,
    globals_bind_group: wgpu::BindGroup,
    last_globals: Option<Globals>,
    rects: InstanceBuffer,
    glyphs: InstanceBuffer,
    images: InstanceBuffer,
    image_instances: Vec<ImageInstance>,
    image_draws: Vec<ImageDraw>,
    /// Per layer: the image draws of its three planes (under the
    /// backgrounds, below the text, above the text).
    layer_image_draws: Vec<[Range<u32>; 3]>,
}

impl FrameResources {
    pub(crate) fn new(device: &wgpu::Device, layouts: &SharedLayouts) -> FrameResources {
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("meltty globals"),
            size: size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("meltty globals"),
            layout: &layouts.globals,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            }],
        });
        FrameResources {
            globals,
            globals_bind_group,
            last_globals: None,
            rects: InstanceBuffer::new(device, "meltty rects"),
            glyphs: InstanceBuffer::new(device, "meltty glyphs"),
            images: InstanceBuffer::new(device, "meltty images"),
            image_instances: Vec::new(),
            image_draws: Vec::new(),
            layer_image_draws: Vec::new(),
        }
    }

    /// Looks up the scene's images, marks them used, and groups their
    /// quads into draw calls. Returns how many quads show images that are
    /// not on the GPU (they are skipped).
    fn resolve_images(&mut self, scene: &Scene, images: &ImageCache) -> usize {
        self.image_instances.clear();
        self.image_draws.clear();
        self.layer_image_draws.clear();
        let mut missing = 0;
        for layer in scene.layer_ranges() {
            let planes = scene.image_planes(layer.images).map(|plane| {
                let first_draw = self.image_draws.len();
                for quad in &scene.images()[plane.start as usize..plane.end as usize] {
                    let Some(image) = images.get(quad.key) else {
                        missing += 1;
                        continue;
                    };
                    image.touch(images.frame());
                    let info = image.info();
                    let index = len_u32(&self.image_instances);
                    let mut instance = ImageInstance::new(quad, info.width, info.height);
                    instance.straight = u32::from(image.straight());
                    self.image_instances.push(instance);
                    // Instances are contiguous, so extending the last draw
                    // of this plane batches runs of one image.
                    let in_plane = self.image_draws.len() > first_draw;
                    match self.image_draws.last_mut() {
                        Some(draw) if in_plane && draw.key == quad.key => {
                            draw.instances.end = index + 1;
                        }
                        _ => self.image_draws.push(ImageDraw {
                            key: quad.key,
                            bind_group: image.bind_group.clone(),
                            instances: index..index + 1,
                        }),
                    }
                }
                first_draw as u32..len_u32(&self.image_draws)
            });
            self.layer_image_draws.push(planes);
        }
        missing
    }
}

fn len_u32<T>(v: &[T]) -> u32 {
    u32::try_from(v.len()).unwrap_or(u32::MAX)
}

/// The texture a frame is drawn into.
pub(crate) struct TargetView<'a> {
    pub(crate) view: &'a wgpu::TextureView,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// Whether the target keeps alpha (transparent window, offscreen
    /// texture). Opaque targets get an opaque clear colour.
    pub(crate) keeps_alpha: bool,
}

/// Everything [`encode_frame`] needs from the renderer.
pub(crate) struct EncodeContext<'a> {
    pub(crate) device: &'a wgpu::Device,
    pub(crate) queue: &'a wgpu::Queue,
    pub(crate) pipelines: &'a Pipelines,
    pub(crate) globals: Globals,
    pub(crate) atlas: &'a wgpu::BindGroup,
    /// Whether the scene's glyphs are from the current atlas generation;
    /// stale glyphs are not drawn.
    pub(crate) glyphs_valid: bool,
    pub(crate) images: &'a ImageCache,
}

/// The clear colour for a target: premultiplied when the target keeps
/// alpha, forced opaque otherwise.
pub(crate) fn clear_value(color: Color, keeps_alpha: bool) -> wgpu::Color {
    let color = if keeps_alpha {
        color
    } else {
        color.with_alpha(0xff)
    };
    let [r, g, b, a] = color.to_premultiplied_f32().map(f64::from);
    wgpu::Color { r, g, b, a }
}

/// Uploads the scene's instance data and records its render pass.
pub(crate) fn encode_frame(
    cx: &EncodeContext<'_>,
    frame: &mut FrameResources,
    target: &TargetView<'_>,
    scene: &Scene,
) -> wgpu::CommandBuffer {
    let globals = Globals {
        viewport: [target.width as f32, target.height as f32],
        ..cx.globals
    };
    if frame.last_globals != Some(globals) {
        cx.queue
            .write_buffer(&frame.globals, 0, bytemuck::bytes_of(&globals));
        frame.last_globals = Some(globals);
    }

    // Backgrounds and overlays share one buffer: overlays follow backgrounds.
    let backgrounds = scene.backgrounds();
    let overlays = scene.overlays();
    let rect_bytes = frame.rects.write(
        cx.device,
        cx.queue,
        &[
            bytemuck::cast_slice(backgrounds),
            bytemuck::cast_slice(overlays),
        ],
    );
    let rect_count = (rect_bytes / size_of::<RectInstance>() as u64) as u32;
    let overlay_base = backgrounds.len() as u32;
    let glyph_count = if cx.glyphs_valid && !scene.glyphs().is_empty() {
        let bytes =
            frame
                .glyphs
                .write(cx.device, cx.queue, &[bytemuck::cast_slice(scene.glyphs())]);
        (bytes / size_of::<GlyphInstance>() as u64) as u32
    } else {
        0
    };
    let missing = frame.resolve_images(scene, cx.images);
    if missing > 0 {
        log::debug!("{missing} image quads show images that are not uploaded");
    }
    let image_count = if frame.image_instances.is_empty() {
        0
    } else {
        let bytes = frame.images.write(
            cx.device,
            cx.queue,
            &[bytemuck::cast_slice(&frame.image_instances)],
        );
        (bytes / size_of::<ImageInstance>() as u64) as u32
    };

    let mut encoder = cx
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("meltty frame"),
        });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("meltty scene"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear_value(scene.clear_color(), target.keeps_alpha)),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &frame.globals_bind_group, &[]);
        pass.set_vertex_buffer(RECT_SLOT, frame.rects.buffer().slice(..));
        pass.set_vertex_buffer(GLYPH_SLOT, frame.glyphs.buffer().slice(..));
        pass.set_vertex_buffer(IMAGE_SLOT, frame.images.buffer().slice(..));
        let mut draw = PassState {
            pass,
            pipelines: cx.pipelines,
            atlas: cx.atlas,
            image_draws: &frame.image_draws,
            bound: Bound::Nothing,
            rect_count,
            glyph_count,
            image_count,
        };
        for (layer, images) in scene.layer_ranges().zip(&frame.layer_image_draws) {
            draw.layer(&layer, images, overlay_base, target);
        }
    }
    encoder.finish()
}

/// Which pipeline is bound in the pass.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Bound {
    Nothing,
    Rect,
    Glyph,
    Image,
}

struct PassState<'p> {
    pass: wgpu::RenderPass<'p>,
    pipelines: &'p Pipelines,
    atlas: &'p wgpu::BindGroup,
    image_draws: &'p [ImageDraw],
    bound: Bound,
    /// Rect instances actually uploaded (may be fewer than in the scene).
    rect_count: u32,
    /// Glyph instances uploaded: none if they are stale.
    glyph_count: u32,
    /// Image instances uploaded.
    image_count: u32,
}

impl PassState<'_> {
    fn layer(
        &mut self,
        layer: &LayerRanges,
        images: &[Range<u32>; 3],
        overlay_base: u32,
        target: &TargetView<'_>,
    ) {
        let full = ClipRect::new(0, 0, target.width, target.height);
        let Some(clip) = layer
            .clip
            .unwrap_or(full)
            .clamp_to(target.width, target.height)
        else {
            return;
        };
        self.pass
            .set_scissor_rect(clip.x, clip.y, clip.width, clip.height);
        let [under_backgrounds, below_text, above_text] = images.clone();
        self.images(under_backgrounds);
        self.rects(layer.backgrounds.clone());
        self.images(below_text);
        self.glyphs(layer.glyphs.clone());
        self.images(above_text);
        self.rects(overlay_base + layer.overlays.start..overlay_base + layer.overlays.end);
    }

    fn images(&mut self, draws: Range<u32>) {
        let draws = &self.image_draws[draws.start as usize..draws.end as usize];
        for draw in draws {
            let instances = draw.instances.start.min(self.image_count)
                ..draw.instances.end.min(self.image_count);
            if instances.is_empty() {
                continue;
            }
            if self.bound != Bound::Image {
                self.pass.set_pipeline(&self.pipelines.image);
                self.bound = Bound::Image;
            }
            self.pass.set_bind_group(1, &draw.bind_group, &[]);
            self.pass.draw(0..4, instances);
        }
    }

    fn glyphs(&mut self, range: Range<u32>) {
        let range = range.start.min(self.glyph_count)..range.end.min(self.glyph_count);
        if range.is_empty() {
            return;
        }
        if self.bound != Bound::Glyph {
            self.pass.set_pipeline(&self.pipelines.glyph);
            self.pass.set_bind_group(1, self.atlas, &[]);
            self.bound = Bound::Glyph;
        }
        self.pass.draw(0..4, range);
    }

    fn rects(&mut self, range: Range<u32>) {
        let range = range.start.min(self.rect_count)..range.end.min(self.rect_count);
        if range.is_empty() {
            return;
        }
        if self.bound != Bound::Rect {
            self.pass.set_pipeline(&self.pipelines.rect);
            self.bound = Bound::Rect;
        }
        self.pass.draw(0..4, range);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_value_premultiplies_or_forces_opaque() {
        let c = Color::rgba(255, 0, 0, 51);
        let t = clear_value(c, true);
        assert!((t.r - 0.2).abs() < 1e-6 && (t.a - 0.2).abs() < 1e-6);
        let o = clear_value(c, false);
        assert_eq!((o.r, o.a), (1.0, 1.0));
    }
}
