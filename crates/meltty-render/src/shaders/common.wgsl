// Shared prelude, prepended to every shader (see pipelines.rs).
//
// Coordinates are physical pixels, origin top-left, y down. Colours arrive
// sRGB-encoded and are blended premultiplied in gamma space: no target is an
// sRGB format, so nothing converts to linear on the way.

struct Globals {
    // Target size in physical pixels.
    viewport: vec2<f32>,
    // Text rendering parameters, used by the glyph shader.
    text_gamma: f32,
    text_contrast: f32,
};

@group(0) @binding(0) var<uniform> globals: Globals;

// Pixel position to clip space.
fn to_clip(p: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(
        p.x / globals.viewport.x * 2.0 - 1.0,
        1.0 - p.y / globals.viewport.y * 2.0,
        0.0,
        1.0,
    );
}

// Corner of a quad drawn as a 4-vertex triangle strip: (0,0), (1,0), (0,1),
// (1,1).
fn quad_corner(vertex: u32) -> vec2<f32> {
    return vec2<f32>(f32(vertex & 1u), f32(vertex >> 1u));
}
