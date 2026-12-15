//! Headless tests of recovering from the loss of the GPU device.

mod common;

use common::{assert_pixel, gpu, render, render_with_status};
use meltty_render::{
    Color, FrameStatus, GlyphBitmap, GlyphFormat, OffscreenTarget, RenderError, Renderer,
    RendererOptions, Scene, TextRendering,
};

/// Lose the renderer's device, as a driver reset would.
fn lose(gpu: &Renderer) {
    gpu.device().destroy();
    // wgpu reports the loss once the queue is idle.
    let _ = gpu.device().poll(wgpu::PollType::wait_indefinitely());
    assert!(gpu.is_device_lost());
}

fn white_glyph(gpu: &mut Renderer) -> meltty_render::AtlasGlyph {
    let data = [255u8; 4];
    gpu.glyph(7, || {
        Some(GlyphBitmap {
            format: GlyphFormat::Mask,
            width: 2,
            height: 2,
            left: 0,
            top: 0,
            data: &data,
        })
    })
    .expect("atlas not reset")
    .expect("glyph stored")
}

fn glyph_scene(glyph: meltty_render::AtlasGlyph) -> Scene {
    let mut scene = Scene::new();
    scene.clear(Color::BLACK);
    scene.layer(None).glyph(0.0, 0.0, glyph, Color::WHITE);
    scene
}

#[test]
fn a_lost_device_is_replaced_by_a_new_one() {
    let Some(mut gpu) = gpu() else { return };
    let text = TextRendering {
        gamma: 1.5,
        contrast: 0.25,
    };
    gpu.set_text_rendering(text);
    let old = white_glyph(&mut gpu);
    let mut target = OffscreenTarget::new(&mut gpu, 4, 4).unwrap();
    lose(&gpu);
    assert!(matches!(
        gpu.render_offscreen(&mut target, &glyph_scene(old)),
        Err(RenderError::DeviceLost)
    ));

    gpu.recover(RendererOptions::default(), &mut [])
        .expect("recovered");
    assert!(!gpu.is_device_lost());
    assert_eq!(gpu.text_rendering(), text, "settings carry over");

    // Draws again, into targets made for the new device.
    let mut s = Scene::new();
    s.clear(Color::rgb(10, 20, 30));
    let img = render(&mut gpu, 4, 4, &s);
    assert_pixel(&img, 1, 1, [10, 20, 30, 255], 0);

    // Glyphs cached on the old device are invalid: a scene holding them
    // is redrawn, and the glyph is rasterized again.
    let mut target = OffscreenTarget::new(&mut gpu, 4, 4).unwrap();
    let (status, _) = render_with_status(&mut gpu, &mut target, &glyph_scene(old));
    assert_eq!(status, FrameStatus::StaleGlyphs);
    gpu.set_text_rendering(TextRendering::PLAIN);
    let new = white_glyph(&mut gpu);
    let (status, img) = render_with_status(&mut gpu, &mut target, &glyph_scene(new));
    assert_eq!(status, FrameStatus::Drawn);
    assert_pixel(&img, 0, 0, [255, 255, 255, 255], 0);
}
