// Quads: filled rectangles with optional SDF rounded corners and borders.
//
// One instance per quad, drawn as a 4-vertex triangle strip. Colours arrive
// sRGB-encoded with straight alpha and are blended premultiplied in gamma
// space (the target is not an sRGB format).

struct Globals {
    // Target size in physical pixels.
    viewport: vec2<f32>,
    // Text rendering parameters, used by the glyph shader.
    text_gamma: f32,
    text_contrast: f32,
};

@group(0) @binding(0) var<uniform> globals: Globals;

struct QuadInput {
    // x, y, width, height in physical pixels.
    @location(0) rect: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) border_color: vec4<f32>,
    // Corner radius, border width.
    @location(3) params: vec2<f32>,
};

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    // Fragment position relative to the quad's centre, in pixels.
    @location(0) local: vec2<f32>,
    @location(1) @interpolate(flat) half_size: vec2<f32>,
    // Premultiplied.
    @location(2) @interpolate(flat) color: vec4<f32>,
    // Premultiplied.
    @location(3) @interpolate(flat) border_color: vec4<f32>,
    // Corner radius (clamped to the quad), border width.
    @location(4) @interpolate(flat) params: vec2<f32>,
};

fn to_clip(p: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(
        p.x / globals.viewport.x * 2.0 - 1.0,
        1.0 - p.y / globals.viewport.y * 2.0,
        0.0,
        1.0,
    );
}

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, quad: QuadInput) -> VertexOutput {
    let corner = vec2<f32>(f32(vertex & 1u), f32(vertex >> 1u));
    let half_size = quad.rect.zw * 0.5;
    let radius = min(quad.params.x, min(half_size.x, half_size.y));
    // Anti-aliased edges need a pixel of room around the shape; plain quads
    // are drawn exactly over their rectangle so their edges stay hard.
    let anti_aliased = radius > 0.0 || quad.params.y > 0.0;
    let pad = select(0.0, 1.0, anti_aliased);
    let p = quad.rect.xy - vec2<f32>(pad) + corner * (quad.rect.zw + vec2<f32>(2.0 * pad));

    var out: VertexOutput;
    out.position = to_clip(p);
    out.local = p - (quad.rect.xy + half_size);
    out.half_size = half_size;
    out.color = vec4<f32>(quad.color.rgb * quad.color.a, quad.color.a);
    out.border_color = vec4<f32>(quad.border_color.rgb * quad.border_color.a, quad.border_color.a);
    out.params = vec2<f32>(radius, quad.params.y);
    return out;
}

// Signed distance from `p` to a rounded box centred at the origin: negative
// inside, positive outside, in pixels.
fn rounded_box_sdf(p: vec2<f32>, half_size: vec2<f32>, radius: f32) -> f32 {
    let q = abs(p) - half_size + vec2<f32>(radius);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let radius = in.params.x;
    let border = in.params.y;
    if radius <= 0.0 && border <= 0.0 {
        return in.color;
    }
    // Pixel centres are half a pixel inside a whole-pixel edge, so a
    // coverage ramp of `0.5 - d` keeps axis-aligned edges on whole pixels
    // exact (fully in or fully out) and anti-aliases curves.
    let d = rounded_box_sdf(in.local, in.half_size, radius);
    let coverage = clamp(0.5 - d, 0.0, 1.0);
    var color = in.color;
    if border > 0.0 {
        let inner = clamp(0.5 - (d + border), 0.0, 1.0);
        color = mix(in.border_color, in.color, inner);
    }
    return color * coverage;
}
