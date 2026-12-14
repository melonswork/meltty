// Images: textured quads, one texture per image. Needs common.wgsl.
//
// Textures hold premultiplied RGBA. Sampling is linear and clamped to the
// source rectangle (half a texel inside it), so drawing part of an image
// never bleeds in the pixels around that part.

@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;

struct ImageInput {
    // Destination x, y, width, height in physical pixels.
    @location(0) dst: vec4<f32>,
    // Source rectangle in normalized texture coordinates: x0, y0, x1, y1.
    @location(1) src: vec4<f32>,
    @location(2) opacity: f32,
};

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) src: vec4<f32>,
    @location(2) @interpolate(flat) opacity: f32,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, quad: ImageInput) -> VertexOutput {
    let corner = quad_corner(vertex);
    var out: VertexOutput;
    out.position = to_clip(quad.dst.xy + corner * quad.dst.zw);
    out.uv = mix(quad.src.xy, quad.src.zw, corner);
    out.src = quad.src;
    out.opacity = quad.opacity;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let half_texel = 0.5 / vec2<f32>(textureDimensions(image));
    let lo = min(in.src.xy, in.src.zw) + half_texel;
    let hi = max(in.src.xy, in.src.zw) - half_texel;
    let uv = clamp(in.uv, min(lo, hi), max(lo, hi));
    return textureSampleLevel(image, image_sampler, uv, 0.0) * in.opacity;
}
