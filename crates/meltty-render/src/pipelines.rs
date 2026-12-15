//! Shaders, bind group layouts and render pipelines.
//!
//! Everything here is created once: layouts and shader modules when the
//! renderer starts, pipelines once per target texture format. Nothing is
//! created per frame.

use bytemuck::{Pod, Zeroable};

use crate::scene::{GlyphInstance, ImageInstance, RectInstance};

/// Vertex buffer slot of each pipeline's instance buffer. Every pipeline
/// uses its own slot so all instance buffers can be bound once per pass.
pub(crate) const RECT_SLOT: u32 = 0;
/// See [`RECT_SLOT`].
pub(crate) const GLYPH_SLOT: u32 = 1;
/// See [`RECT_SLOT`].
pub(crate) const IMAGE_SLOT: u32 = 2;

/// A shader's source with the shared prelude (globals, helpers) in front.
macro_rules! shader_source {
    ($file:literal) => {
        concat!(
            include_str!("shaders/common.wgsl"),
            "\n",
            include_str!(concat!("shaders/", $file))
        )
    };
}

const RECT_WGSL: &str = shader_source!("rect.wgsl");
const GLYPH_WGSL: &str = shader_source!("glyph.wgsl");
const IMAGE_WGSL: &str = shader_source!("image.wgsl");

/// The uniform block shared by all shaders (`Globals` in the WGSL).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct Globals {
    pub(crate) viewport: [f32; 2],
    pub(crate) text_gamma: f32,
    pub(crate) text_contrast: f32,
}

/// Layouts, shader modules and samplers shared by the pipelines of every
/// format.
pub(crate) struct SharedLayouts {
    pub(crate) globals: wgpu::BindGroupLayout,
    /// Group 1 of the glyph pipeline: mask atlas, colour atlas, sampler.
    pub(crate) atlas: wgpu::BindGroupLayout,
    /// Group 1 of the image pipeline: the image texture, sampler.
    pub(crate) image: wgpu::BindGroupLayout,
    /// Linear filtering, clamped to the edge.
    pub(crate) linear_sampler: wgpu::Sampler,
    rect_layout: wgpu::PipelineLayout,
    rect_shader: wgpu::ShaderModule,
    glyph_layout: wgpu::PipelineLayout,
    glyph_shader: wgpu::ShaderModule,
    image_layout: wgpu::PipelineLayout,
    image_shader: wgpu::ShaderModule,
}

/// The pipelines for one target format.
pub(crate) struct Pipelines {
    pub(crate) rect: wgpu::RenderPipeline,
    pub(crate) glyph: wgpu::RenderPipeline,
    pub(crate) image: wgpu::RenderPipeline,
}

const RECT_ATTRIBUTES: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
    0 => Float32x4,
    1 => Unorm8x4,
    2 => Unorm8x4,
    3 => Float32x2,
];

const GLYPH_ATTRIBUTES: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
    0 => Sint16x2,
    1 => Uint16x2,
    2 => Uint16x4,
    3 => Unorm8x4,
    4 => Uint32,
];

const IMAGE_ATTRIBUTES: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
    0 => Float32x4,
    1 => Float32x4,
    2 => Float32,
    3 => Uint32,
];

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

impl SharedLayouts {
    pub(crate) fn new(device: &wgpu::Device) -> SharedLayouts {
        let globals = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("meltty globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(size_of::<Globals>() as u64),
                },
                count: None,
            }],
        });
        let atlas = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("meltty glyph atlas"),
            entries: &[texture_entry(0), texture_entry(1), sampler_entry(2)],
        });
        let image = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("meltty image"),
            entries: &[texture_entry(0), sampler_entry(1)],
        });
        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("meltty linear"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let rect_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("meltty rect"),
            bind_group_layouts: &[Some(&globals)],
            immediate_size: 0,
        });
        let glyph_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("meltty glyph"),
            bind_group_layouts: &[Some(&globals), Some(&atlas)],
            immediate_size: 0,
        });
        let image_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("meltty image"),
            bind_group_layouts: &[Some(&globals), Some(&image)],
            immediate_size: 0,
        });
        let shader = |label, source: &'static str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
        };
        SharedLayouts {
            rect_shader: shader("meltty rect.wgsl", RECT_WGSL),
            glyph_shader: shader("meltty glyph.wgsl", GLYPH_WGSL),
            image_shader: shader("meltty image.wgsl", IMAGE_WGSL),
            globals,
            atlas,
            image,
            linear_sampler,
            rect_layout,
            glyph_layout,
            image_layout,
        }
    }

    pub(crate) fn create_pipelines(
        &self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> Pipelines {
        let rect = create_quad_pipeline(
            device,
            "meltty rect",
            &self.rect_layout,
            &self.rect_shader,
            &vertex_buffers(
                RECT_SLOT,
                wgpu::VertexBufferLayout {
                    array_stride: size_of::<RectInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &RECT_ATTRIBUTES,
                },
            ),
            format,
        );
        let glyph = create_quad_pipeline(
            device,
            "meltty glyph",
            &self.glyph_layout,
            &self.glyph_shader,
            &vertex_buffers(
                GLYPH_SLOT,
                wgpu::VertexBufferLayout {
                    array_stride: size_of::<GlyphInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &GLYPH_ATTRIBUTES,
                },
            ),
            format,
        );
        let image = create_quad_pipeline(
            device,
            "meltty image",
            &self.image_layout,
            &self.image_shader,
            &vertex_buffers(
                IMAGE_SLOT,
                wgpu::VertexBufferLayout {
                    array_stride: size_of::<ImageInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &IMAGE_ATTRIBUTES,
                },
            ),
            format,
        );
        Pipelines { rect, glyph, image }
    }
}

/// A vertex buffer list with `layout` at `slot` and holes before it.
fn vertex_buffers(
    slot: u32,
    layout: wgpu::VertexBufferLayout<'_>,
) -> Vec<Option<wgpu::VertexBufferLayout<'_>>> {
    let mut buffers = vec![None; slot as usize];
    buffers.push(Some(layout));
    buffers
}

/// An instanced triangle-strip pipeline with premultiplied alpha blending.
fn create_quad_pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers,
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::naga;

    /// Parses and validates a shader on the CPU, so shader errors show up
    /// as readable test failures even on machines without a GPU.
    fn validate(name: &str, source: &str) {
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(source)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(source)));
    }

    #[test]
    fn shaders_are_valid_wgsl() {
        validate("rect.wgsl", RECT_WGSL);
        validate("glyph.wgsl", GLYPH_WGSL);
        validate("image.wgsl", IMAGE_WGSL);
    }
}
