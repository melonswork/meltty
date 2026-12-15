// Images: textured quads, one texture per image. Needs common.wgsl.
//
// Textures hold premultiplied RGBA, or straight RGBA (as decoded, so
// uploads need no converted copy), which is premultiplied texel by
// texel before filtering so transparent pixels do not darken their
// neighbours. Sampling is linear and clamped to the source rectangle
// (half a texel inside it), so drawing part of an image never bleeds in
// the pixels around that part.

@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;

struct ImageInput {
    // Destination x, y, width, height in physical pixels.
    @location(0) dst: vec4<f32>,
    // Source rectangle in normalized texture coordinates: x0, y0, x1, y1.
    @location(1) src: vec4<f32>,
    @location(2) opacity: f32,
    // 1 if the texture holds straight alpha.
    @location(3) straight: u32,
};

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) src: vec4<f32>,
    @location(2) @interpolate(flat) opacity: f32,
    @location(3) @interpolate(flat) straight: u32,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, quad: ImageInput) -> VertexOutput {
    let corner = quad_corner(vertex);
    var out: VertexOutput;
    out.position = to_clip(quad.dst.xy + corner * quad.dst.zw);
    out.uv = mix(quad.src.xy, quad.src.zw, corner);
    out.src = quad.src;
    out.opacity = quad.opacity;
    out.straight = quad.straight;
    return out;
}

// Texel `p` of a straight alpha texture, clamped to its edges
// (`last` is the last texel), premultiplied.
fn premultiplied_texel(p: vec2<i32>, last: vec2<i32>) -> vec4<f32> {
    let c = textureLoad(image, clamp(p, vec2<i32>(0), last), 0);
    return vec4<f32>(c.rgb * c.a, c.a);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let dims = textureDimensions(image);
    let size = vec2<f32>(dims);
    let half_texel = 0.5 / size;
    let lo = min(in.src.xy, in.src.zw) + half_texel;
    let hi = max(in.src.xy, in.src.zw) - half_texel;
    let uv = clamp(in.uv, min(lo, hi), max(lo, hi));
    if in.straight == 0u {
        return textureSampleLevel(image, image_sampler, uv, 0.0) * in.opacity;
    }
    // Bilinear filtering by hand, on premultiplied texels.
    let pos = uv * size - 0.5;
    let base = floor(pos);
    let f = pos - base;
    let i = vec2<i32>(base);
    let last = vec2<i32>(dims) - vec2<i32>(1);
    let top = mix(
        premultiplied_texel(i, last),
        premultiplied_texel(i + vec2<i32>(1, 0), last),
        f.x,
    );
    let bottom = mix(
        premultiplied_texel(i + vec2<i32>(0, 1), last),
        premultiplied_texel(i + vec2<i32>(1, 1), last),
        f.x,
    );
    return mix(top, bottom, f.y) * in.opacity;
}
