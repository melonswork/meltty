//! Headless tests of clearing, quads, blending, clipping and layer order.

mod common;

use common::{assert_pixel, assert_region, gpu, render};
use meltty_render::{ClipRect, Color, OffscreenTarget, Quad, Rect, RenderError, Scene};

const BLUE: Color = Color::rgb(0, 0, 255);
const RED: Color = Color::rgb(255, 0, 0);
const GREEN: Color = Color::rgb(0, 255, 0);

fn scene(clear: Color) -> Scene {
    let mut scene = Scene::new();
    scene.clear(clear);
    scene
}

#[test]
fn clears_to_exact_colour() {
    let Some(mut gpu) = gpu() else { return };
    let img = render(&mut gpu, 16, 8, &scene(Color::rgb(10, 20, 30)));
    assert_eq!(img.pixels.len(), 16 * 8 * 4);
    assert_region(&img, 0, 0, 16, 8, [10, 20, 30, 255]);
}

#[test]
fn translucent_clear_is_premultiplied() {
    let Some(mut gpu) = gpu() else { return };
    let img = render(&mut gpu, 4, 4, &scene(Color::rgba(255, 0, 0, 128)));
    assert_pixel(&img, 1, 1, [128, 0, 0, 128], 1);
}

#[test]
fn opaque_quad_covers_exactly_its_pixels() {
    let Some(mut gpu) = gpu() else { return };
    let mut s = scene(BLUE);
    s.layer(None).background(Rect::new(2.0, 3.0, 4.0, 5.0), RED);
    let img = render(&mut gpu, 10, 10, &s);
    assert_region(&img, 2, 3, 6, 8, [255, 0, 0, 255]);
    for (x, y) in [(1, 3), (6, 3), (2, 2), (2, 8), (5, 8), (6, 7)] {
        assert_pixel(&img, x, y, [0, 0, 255, 255], 0);
    }
}

#[test]
fn translucent_quad_blends_over_clear_colour() {
    let Some(mut gpu) = gpu() else { return };
    let mut s = scene(BLUE);
    s.layer(None)
        .background(Rect::new(0.0, 0.0, 4.0, 4.0), RED.with_alpha(128));
    let img = render(&mut gpu, 4, 4, &s);
    // 255 * 128/255 red over 255 * (1 - 128/255) blue.
    assert_pixel(&img, 2, 2, [128, 0, 127, 255], 1);
}

#[test]
fn translucent_quad_over_transparent_clear_stays_premultiplied() {
    let Some(mut gpu) = gpu() else { return };
    let mut s = scene(Color::TRANSPARENT);
    s.layer(None)
        .background(Rect::new(0.0, 0.0, 4.0, 4.0), Color::WHITE.with_alpha(128));
    let img = render(&mut gpu, 4, 4, &s);
    assert_pixel(&img, 0, 0, [128, 128, 128, 128], 1);
    let mut straight = img.clone();
    straight.unpremultiply();
    assert_pixel(&straight, 0, 0, [255, 255, 255, 128], 1);
}

#[test]
fn layer_clip_scissors_its_items() {
    let Some(mut gpu) = gpu() else { return };
    let mut s = scene(BLUE);
    s.layer(Some(ClipRect::new(2, 1, 3, 4)))
        .background(Rect::new(0.0, 0.0, 10.0, 10.0), RED);
    let img = render(&mut gpu, 10, 10, &s);
    assert_region(&img, 2, 1, 5, 5, [255, 0, 0, 255]);
    assert_pixel(&img, 1, 1, [0, 0, 255, 255], 0);
    assert_pixel(&img, 5, 1, [0, 0, 255, 255], 0);
    assert_pixel(&img, 2, 0, [0, 0, 255, 255], 0);
    assert_pixel(&img, 2, 5, [0, 0, 255, 255], 0);
}

#[test]
fn clips_outside_the_target_are_clamped_or_skipped() {
    let Some(mut gpu) = gpu() else { return };
    let mut s = scene(BLUE);
    s.layer(Some(ClipRect::new(100, 100, 5, 5)))
        .background(Rect::new(0.0, 0.0, 10.0, 10.0), GREEN);
    s.layer(Some(ClipRect::new(8, 8, 1000, 1000)))
        .background(Rect::new(0.0, 0.0, 10.0, 10.0), RED);
    let img = render(&mut gpu, 10, 10, &s);
    assert_region(&img, 0, 0, 8, 8, [0, 0, 255, 255]);
    assert_region(&img, 8, 8, 10, 10, [255, 0, 0, 255]);
}

#[test]
fn overlays_draw_above_backgrounds_and_later_layers_above_earlier() {
    let Some(mut gpu) = gpu() else { return };
    let mut s = scene(BLUE);
    {
        let mut pane = s.layer(None);
        // Added first, drawn last within the layer.
        pane.overlay(Rect::new(0.0, 0.0, 4.0, 4.0), GREEN);
        pane.background(Rect::new(0.0, 0.0, 8.0, 8.0), RED);
    }
    s.ui_layer()
        .background(Rect::new(2.0, 2.0, 4.0, 4.0), Color::WHITE);
    let img = render(&mut gpu, 8, 8, &s);
    assert_pixel(&img, 0, 0, [0, 255, 0, 255], 0);
    assert_pixel(&img, 7, 7, [255, 0, 0, 255], 0);
    // The UI layer's background covers the pane's overlay.
    assert_pixel(&img, 3, 3, [255, 255, 255, 255], 0);
    assert_pixel(&img, 5, 5, [255, 255, 255, 255], 0);
}

#[test]
fn rounded_corners_are_cut_and_anti_aliased() {
    let Some(mut gpu) = gpu() else { return };
    let mut s = scene(Color::BLACK);
    s.layer(None).background_quad(
        Quad::new(Rect::new(0.0, 0.0, 20.0, 20.0), Color::WHITE).with_corner_radius(8.0),
    );
    let img = render(&mut gpu, 20, 20, &s);
    // Corners are outside the shape.
    for (x, y) in [(0, 0), (19, 0), (0, 19), (19, 19), (1, 1)] {
        assert_pixel(&img, x, y, [0, 0, 0, 255], 0);
    }
    // Straight edges and the middle are fully covered.
    for (x, y) in [(10, 0), (0, 10), (19, 10), (10, 19), (10, 10)] {
        assert_pixel(&img, x, y, [255, 255, 255, 255], 0);
    }
    // On the curve, 45° from the corner circle's centre at (8, 8), coverage
    // is partial.
    let [r, ..] = img.pixel(2, 2).unwrap();
    assert!(r > 0 && r < 255, "rounded corner is not anti-aliased: {r}");
}

#[test]
fn borders_are_drawn_inside_the_rect() {
    let Some(mut gpu) = gpu() else { return };
    let mut s = scene(Color::BLACK);
    {
        let mut layer = s.layer(None);
        layer.background_quad(
            Quad::new(Rect::new(0.0, 0.0, 10.0, 10.0), RED).with_border(2.0, GREEN),
        );
        // Hollow: transparent fill, only the border shows.
        layer.background_quad(
            Quad::new(Rect::new(10.0, 0.0, 10.0, 10.0), Color::TRANSPARENT)
                .with_border(1.0, Color::WHITE),
        );
    }
    let img = render(&mut gpu, 20, 10, &s);
    assert_region(&img, 0, 0, 10, 2, [0, 255, 0, 255]);
    assert_region(&img, 0, 0, 2, 10, [0, 255, 0, 255]);
    assert_region(&img, 8, 0, 10, 10, [0, 255, 0, 255]);
    assert_region(&img, 2, 2, 8, 8, [255, 0, 0, 255]);
    assert_region(&img, 10, 0, 20, 1, [255, 255, 255, 255]);
    assert_region(&img, 11, 1, 19, 9, [0, 0, 0, 255]);
    assert_pixel(&img, 19, 5, [255, 255, 255, 255], 0);
}

#[test]
fn many_quads_grow_the_instance_buffer() {
    let Some(mut gpu) = gpu() else { return };
    let mut s = scene(Color::BLACK);
    {
        let mut layer = s.layer(None);
        for i in 0..100_000u32 {
            let x = (i % 100) as f32;
            let y = (i / 100 % 100) as f32;
            let c = if i >= 90_000 { GREEN } else { RED };
            layer.background(Rect::new(x, y, 1.0, 1.0), c);
        }
    }
    let mut target = OffscreenTarget::new(&mut gpu, 100, 100).unwrap();
    let img = common::render_into(&mut gpu, &mut target, &s);
    // The last 10 000 quads (drawn last) cover every pixel once.
    assert_region(&img, 0, 0, 100, 100, [0, 255, 0, 255]);
    // The grown buffer is reused for a smaller frame.
    let mut small = scene(BLUE);
    small
        .layer(None)
        .background(Rect::new(0.0, 0.0, 1.0, 1.0), RED);
    let img = common::render_into(&mut gpu, &mut target, &small);
    assert_pixel(&img, 0, 0, [255, 0, 0, 255], 0);
    assert_pixel(&img, 1, 0, [0, 0, 255, 255], 0);
}

#[test]
fn offscreen_target_rejects_invalid_sizes() {
    let Some(mut gpu) = gpu() else { return };
    let max = gpu.max_texture_size();
    for (w, h) in [(0, 10), (10, 0), (max + 1, 1)] {
        let err = OffscreenTarget::new(&mut gpu, w, h).unwrap_err();
        assert!(matches!(err, RenderError::InvalidSize { .. }), "{err}");
    }
}
