//! Helpers for headless rendering tests.

#![allow(dead_code)]

use meltty_render::{OffscreenTarget, RenderError, Renderer, RendererOptions, RgbaImage, Scene};

/// A headless renderer, or `None` (with a note on stderr) on machines
/// without a GPU adapter, so tests skip instead of failing there.
pub fn gpu() -> Option<Renderer> {
    gpu_with(RendererOptions::default())
}

/// Like [`gpu`] with custom options.
pub fn gpu_with(options: RendererOptions) -> Option<Renderer> {
    match Renderer::new_headless(options) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) => {
            eprintln!("skipping: no GPU adapter ({e})");
            None
        }
        Err(e) => panic!("creating the renderer failed: {e}"),
    }
}

/// Renders `scene` into a fresh `width × height` target and reads it back.
pub fn render(renderer: &mut Renderer, width: u32, height: u32, scene: &Scene) -> RgbaImage {
    let mut target = OffscreenTarget::new(renderer, width, height).expect("offscreen target");
    render_into(renderer, &mut target, scene)
}

/// Renders `scene` into `target` and reads it back.
pub fn render_into(
    renderer: &mut Renderer,
    target: &mut OffscreenTarget,
    scene: &Scene,
) -> RgbaImage {
    let status = renderer.render_offscreen(target, scene).expect("render");
    assert_eq!(status, meltty_render::FrameStatus::Drawn);
    let image = renderer.read_pixels(target).expect("readback");
    assert_eq!(
        renderer.error_count(),
        0,
        "wgpu reported errors, last: {:?}",
        renderer.last_error()
    );
    image
}

/// Asserts that a pixel matches within `tolerance` per channel.
#[track_caller]
pub fn assert_pixel(image: &RgbaImage, x: u32, y: u32, want: [u8; 4], tolerance: u8) {
    let got = image.pixel(x, y).expect("pixel inside the image");
    let close = got
        .iter()
        .zip(want)
        .all(|(g, w)| g.abs_diff(w) <= tolerance);
    assert!(
        close,
        "pixel ({x}, {y}) is {got:?}, want {want:?} (±{tolerance})"
    );
}

/// Asserts that every pixel in the half-open box is `want` exactly.
#[track_caller]
pub fn assert_region(image: &RgbaImage, x0: u32, y0: u32, x1: u32, y1: u32, want: [u8; 4]) {
    for y in y0..y1 {
        for x in x0..x1 {
            assert_pixel(image, x, y, want, 0);
        }
    }
}
