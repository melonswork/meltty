//! Per-target GPU resources and frame encoding.

use crate::pipelines::{GLYPH_SLOT, Globals, Pipelines, RECT_SLOT, SharedLayouts};
use crate::scene::{GlyphInstance, LayerRanges, RectInstance, Scene};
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

/// GPU resources owned by one render target (window surface or offscreen
/// texture): the uniform block and the instance buffers.
pub(crate) struct FrameResources {
    globals: wgpu::Buffer,
    globals_bind_group: wgpu::BindGroup,
    last_globals: Option<Globals>,
    rects: InstanceBuffer,
    glyphs: InstanceBuffer,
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
        }
    }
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
        let mut draw = PassState {
            pass,
            pipelines: cx.pipelines,
            atlas: cx.atlas,
            bound: Bound::Nothing,
            rect_count,
            glyph_count,
        };
        for layer in scene.layer_ranges() {
            draw.layer(&layer, overlay_base, target);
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
}

struct PassState<'p> {
    pass: wgpu::RenderPass<'p>,
    pipelines: &'p Pipelines,
    atlas: &'p wgpu::BindGroup,
    bound: Bound,
    /// Rect instances actually uploaded (may be fewer than in the scene).
    rect_count: u32,
    /// Glyph instances uploaded: none if they are stale.
    glyph_count: u32,
}

impl PassState<'_> {
    fn layer(&mut self, layer: &LayerRanges, overlay_base: u32, target: &TargetView<'_>) {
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
        self.rects(layer.backgrounds.clone());
        self.glyphs(layer.glyphs.clone());
        self.rects(overlay_base + layer.overlays.start..overlay_base + layer.overlays.end);
    }

    fn glyphs(&mut self, range: std::ops::Range<u32>) {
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

    fn rects(&mut self, range: std::ops::Range<u32>) {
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
