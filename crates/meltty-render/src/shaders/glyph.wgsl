// Glyphs: quads textured from the glyph atlas. Needs common.wgsl.
//
// Coverage masks (R8) are tinted with the instance colour; colour glyphs
// (RGBA8, premultiplied) are drawn as they are, scaled by the colour's alpha.
// Glyphs drawn at their bitmap size read texels directly, so the result is
// exact; stretched glyphs are filtered, clamped to their own texels so
// neighbouring glyphs never bleed in.

@group(1) @binding(0) var mask_atlas: texture_2d<f32>;
@group(1) @binding(1) var color_atlas: texture_2d<f32>;
@group(1) @binding(2) var atlas_sampler: sampler;

const FLAG_COLOR: u32 = 1u;
const FLAG_SCALED: u32 = 2u;

struct GlyphInput {
    // Top-left corner in physical pixels.
    @location(0) pos: vec2<i32>,
    // Size on screen in physical pixels.
    @location(1) size: vec2<u32>,
    // Source rectangle in atlas texels: x, y, width, height.
    @location(2) uv: vec4<u32>,
    // Straight-alpha, sRGB-encoded colour.
    @location(3) color: vec4<f32>,
    @location(4) flags: u32,
};

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    // Atlas texel coordinate of the fragment.
    @location(0) texel: vec2<f32>,
    @location(1) @interpolate(flat) uv: vec4<f32>,
    @location(2) @interpolate(flat) color: vec4<f32>,
    @location(3) @interpolate(flat) flags: u32,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, glyph: GlyphInput) -> VertexOutput {
    let corner = quad_corner(vertex);
    let uv = vec4<f32>(glyph.uv);
    let p = vec2<f32>(glyph.pos) + corner * vec2<f32>(glyph.size);

    var out: VertexOutput;
    out.position = to_clip(p);
    out.texel = uv.xy + corner * uv.zw;
    out.uv = uv;
    out.color = glyph.color;
    let scaled = any(glyph.size != glyph.uv.zw);
    out.flags = (glyph.flags & FLAG_COLOR) | select(0u, FLAG_SCALED, scaled);
    return out;
}

// Adjusts mask coverage for perceived weight; mirrors
// `TextRendering::apply` (text.rs), see there.
fn text_coverage(coverage: f32, color: vec3<f32>) -> f32 {
    if coverage <= 0.0 {
        return 0.0;
    }
    let luminance = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
    let corrected = mix(coverage, pow(coverage, 1.0 / globals.text_gamma), luminance);
    let k = globals.text_contrast;
    return clamp(corrected * (1.0 + k) / (1.0 + corrected * k), 0.0, 1.0);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let is_color = (in.flags & FLAG_COLOR) != 0u;
    var texel: vec4<f32>;
    if (in.flags & FLAG_SCALED) != 0u {
        let lo = in.uv.xy + vec2<f32>(0.5);
        let hi = in.uv.xy + in.uv.zw - vec2<f32>(0.5);
        let t = clamp(in.texel, lo, hi);
        if is_color {
            let dims = vec2<f32>(textureDimensions(color_atlas));
            texel = textureSampleLevel(color_atlas, atlas_sampler, t / dims, 0.0);
        } else {
            let dims = vec2<f32>(textureDimensions(mask_atlas));
            texel = textureSampleLevel(mask_atlas, atlas_sampler, t / dims, 0.0);
        }
    } else {
        let lo = vec2<i32>(in.uv.xy);
        let hi = lo + vec2<i32>(in.uv.zw) - vec2<i32>(1);
        let t = clamp(vec2<i32>(floor(in.texel)), lo, hi);
        if is_color {
            texel = textureLoad(color_atlas, t, 0);
        } else {
            texel = textureLoad(mask_atlas, t, 0);
        }
    }

    if is_color {
        return texel * in.color.a;
    }
    let alpha = text_coverage(texel.r, in.color.rgb) * in.color.a;
    return vec4<f32>(in.color.rgb * alpha, alpha);
}
