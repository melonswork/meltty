//! Helpers for the painter's pixel tests.

#![allow(dead_code)]

use std::ops::{Deref, DerefMut};

use meltty_render::{RenderError, Renderer, RendererOptions};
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
