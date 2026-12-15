//! Helpers for headless rendering tests.

#![allow(dead_code)]

use std::ops::{Deref, DerefMut};

use meltty_render::{
    FrameStatus, OffscreenTarget, RenderError, Renderer, RendererOptions, RgbaImage, Scene,
};
use parking_lot::{ReentrantMutex, ReentrantMutexGuard};

/// Taken by every thread that has a renderer, so tests running in
/// parallel never have GPU devices at the same time. Debug builds name
/// every GPU object, and the Vulkan loader (1.4.309, Debian 13) crashes
/// when one thread names an object while another destroys its device.
/// One thread may hold several renderers.
static GPU: ReentrantMutex<()> = ReentrantMutex::new(());

/// A headless renderer, with this thread's turn on the GPU.
pub struct Gpu {
    renderer: Renderer,
    // Dropped after the renderer.
    _turn: ReentrantMutexGuard<'static, ()>,
}

impl Deref for Gpu {
    type Target = Renderer;

    fn deref(&self) -> &Renderer {
        &self.renderer
    }
}

impl DerefMut for Gpu {
    fn deref_mut(&mut self) -> &mut Renderer {
        &mut self.renderer
    }
}

/// A headless renderer, or `None` (with a note on stderr) on machines
/// without a GPU adapter, so tests skip instead of failing there.
pub fn gpu() -> Option<Gpu> {
    gpu_with(RendererOptions::default())
}

/// Like [`gpu`] with custom options.
pub fn gpu_with(options: RendererOptions) -> Option<Gpu> {
    let turn = GPU.lock();
    match Renderer::new_headless(options) {
        Ok(renderer) => Some(Gpu {
            renderer,
            _turn: turn,
        }),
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
    let (status, image) = render_with_status(renderer, target, scene);
    assert_eq!(status, FrameStatus::Drawn);
    image
}

/// Renders `scene` into `target`, reads it back and returns the status too.
pub fn render_with_status(
    renderer: &mut Renderer,
    target: &mut OffscreenTarget,
    scene: &Scene,
) -> (FrameStatus, RgbaImage) {
    let status = renderer.render_offscreen(target, scene).expect("render");
    let image = renderer.read_pixels(target).expect("readback");
    assert_eq!(
        renderer.error_count(),
        0,
        "wgpu reported errors, last: {:?}",
        renderer.last_error()
    );
    (status, image)
}

/// `fg` blended over `bg` with coverage `a` (0..=255), in gamma space, the
/// way the renderer blends.
pub fn blend(fg: [u8; 3], bg: [u8; 3], a: u8) -> [u8; 4] {
    let a = f32::from(a) / 255.0;
    let mix = |f: u8, b: u8| (f32::from(f) * a + f32::from(b) * (1.0 - a)).round() as u8;
    [mix(fg[0], bg[0]), mix(fg[1], bg[1]), mix(fg[2], bg[2]), 255]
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
