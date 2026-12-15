//! Headless tests of image textures: sampling, stacking and the LRU cache.

mod common;

use std::cell::Cell;

use common::{assert_pixel, assert_region, gpu, gpu_with, render};
use meltty_render::{
    ClipRect, Color, GlyphBitmap, GlyphFormat, ImageData, ImageQuad, Rect, Renderer,
    RendererOptions, Scene, TextRendering,
};

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];
const YELLOW: [u8; 4] = [255, 255, 0, 255];
const MAGENTA: [u8; 4] = [255, 0, 255, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];

fn scene(clear: Color) -> Scene {
    let mut scene = Scene::new();
    scene.clear(clear);
    scene
}

/// A `width × height` image whose pixels come from `f(x, y)`.
fn pixels(width: u32, height: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .flat_map(|(x, y)| f(x, y))
        .collect()
}

fn solid(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
    pixels(width, height, |_, _| color)
}

/// Uploads opaque or premultiplied pixels under `key`.
fn upload(gpu: &mut Renderer, key: u64, width: u32, height: u32, data: &[u8]) {
    let info = gpu.image(key, || {
        Some(ImageData {
            width,
            height,
            pixels: data,
            premultiplied: true,
        })
    });
    assert!(info.is_some(), "image {key} uploaded");
}

/// A 4×4 image with red, green, blue and white 2×2 quadrants.
fn quadrants() -> Vec<u8> {
    pixels(4, 4, |x, y| match (x < 2, y < 2) {
        (true, true) => RED,
        (false, true) => GREEN,
        (true, false) => BLUE,
        (false, false) => WHITE,
    })
}

#[test]
fn image_at_its_own_size_shows_exact_pixels() {
    let Some(mut gpu) = gpu() else { return };
    let data = pixels(4, 2, |x, y| [x as u8 * 60, y as u8 * 200, 7, 255]);
    upload(&mut gpu, 1, 4, 2, &data);
    let mut s = scene(Color::BLACK);
    s.layer(None)
        .image(ImageQuad::new(1, Rect::new(1.0, 1.0, 4.0, 2.0)));
    let img = render(&mut gpu, 6, 4, &s);
    for y in 0..2 {
        for x in 0..4 {
            assert_pixel(&img, x + 1, y + 1, [x as u8 * 60, y as u8 * 200, 7, 255], 1);
        }
    }
    assert_pixel(&img, 0, 1, BLACK, 0);
    assert_pixel(&img, 5, 1, BLACK, 0);
}

#[test]
fn source_sub_rect_fills_the_destination_without_bleeding() {
    let Some(mut gpu) = gpu() else { return };
    upload(&mut gpu, 1, 4, 4, &quadrants());
    let mut s = scene(Color::BLACK);
    {
        let mut layer = s.layer(None);
        let white = ImageQuad::new(1, Rect::new(0.0, 0.0, 8.0, 8.0));
        layer.image(white.with_src(Rect::new(2.0, 2.0, 2.0, 2.0)));
        let red = ImageQuad::new(1, Rect::new(8.0, 0.0, 4.0, 4.0));
        layer.image(red.with_src(Rect::new(0.0, 0.0, 2.0, 2.0)));
    }
    let img = render(&mut gpu, 12, 8, &s);
    assert_region(&img, 0, 0, 8, 8, WHITE);
    assert_region(&img, 8, 0, 12, 4, RED);
    assert_region(&img, 8, 4, 12, 8, BLACK);
}

#[test]
fn whole_image_is_scaled_with_linear_filtering() {
    let Some(mut gpu) = gpu() else { return };
    upload(&mut gpu, 1, 4, 4, &quadrants());
    let mut s = scene(Color::BLACK);
    s.layer(None)
        .image(ImageQuad::new(1, Rect::new(0.0, 0.0, 16.0, 16.0)));
    let img = render(&mut gpu, 16, 16, &s);
    // Quadrant interiors keep their colour; the seams are blended.
    assert_pixel(&img, 2, 2, RED, 0);
    assert_pixel(&img, 13, 2, GREEN, 0);
    assert_pixel(&img, 2, 13, BLUE, 0);
    assert_pixel(&img, 13, 13, WHITE, 0);
    let [r, g, ..] = img.pixel(8, 2).unwrap();
    assert!(r > 0 && r < 255 && g > 0 && g < 255, "seam {r} {g}");
}

#[test]
fn straight_alpha_is_premultiplied_on_upload() {
    let Some(mut gpu) = gpu() else { return };
    let data = [255, 0, 0, 128];
    let info = gpu.image(1, || {
        Some(ImageData {
            width: 1,
            height: 1,
            pixels: &data,
            premultiplied: false,
        })
    });
    assert_eq!(info.map(|i| (i.width, i.height, i.bytes)), Some((1, 1, 4)));
    let mut s = scene(Color::rgb(0, 0, 255));
    s.layer(None)
        .image(ImageQuad::new(1, Rect::new(0.0, 0.0, 2.0, 2.0)));
    let img = render(&mut gpu, 2, 2, &s);
    assert_pixel(&img, 1, 1, [128, 0, 127, 255], 1);
}

#[test]
fn straight_alpha_is_premultiplied_before_filtering() {
    let Some(mut gpu) = gpu() else { return };
    // Opaque red next to transparent black, in straight alpha, stretched
    // over white: the seam is pink, not darkened by the black.
    let data = [255, 0, 0, 255, 0, 0, 0, 0];
    gpu.image(1, || {
        Some(ImageData {
            width: 2,
            height: 1,
            pixels: &data,
            premultiplied: false,
        })
    })
    .unwrap();
    let mut s = scene(Color::WHITE);
    s.layer(None)
        .image(ImageQuad::new(1, Rect::new(0.0, 0.0, 16.0, 1.0)));
    let img = render(&mut gpu, 16, 1, &s);
    assert_pixel(&img, 0, 0, RED, 1);
    assert_pixel(&img, 15, 0, WHITE, 1);
    // Halfway between the texel centres: half red over white.
    let [r, g, b, _] = img.pixel(8, 0).unwrap();
    assert!(
        r >= 250 && g == b && (100..160).contains(&g),
        "seam {r} {g} {b}"
    );

    // Downscaled images too.
    let mut options = RendererOptions::default();
    options.max_image_size = 2;
    let Some(mut gpu) = gpu_with(options) else {
        return;
    };
    let data = pixels(4, 1, |x, _| {
        if x < 2 {
            [255, 0, 0, 255]
        } else {
            [0, 0, 0, 0]
        }
    });
    gpu.image(1, || {
        Some(ImageData {
            width: 4,
            height: 1,
            pixels: &data,
            premultiplied: false,
        })
    })
    .unwrap();
    let img = render(&mut gpu, 16, 1, &s);
    assert_pixel(&img, 0, 0, RED, 1);
    assert_pixel(&img, 15, 0, WHITE, 1);
    let [r, g, b, _] = img.pixel(8, 0).unwrap();
    assert!(
        r >= 250 && g == b && (100..160).contains(&g),
        "seam {r} {g} {b}"
    );
}

#[test]
fn opacity_fades_the_image() {
    let Some(mut gpu) = gpu() else { return };
    upload(&mut gpu, 1, 1, 1, &WHITE);
    let mut s = scene(Color::BLACK);
    s.layer(None)
        .image(ImageQuad::new(1, Rect::new(0.0, 0.0, 1.0, 1.0)).with_opacity(0.25));
    let img = render(&mut gpu, 1, 1, &s);
    assert_pixel(&img, 0, 0, [64, 64, 64, 255], 1);
}

#[test]
fn image_planes_stack_around_backgrounds_text_and_overlays() {
    let Some(mut gpu) = gpu() else { return };
    gpu.set_text_rendering(TextRendering::PLAIN);
    for (key, color) in [(1, YELLOW), (2, GREEN), (3, BLUE)] {
        upload(&mut gpu, key, 1, 1, &color);
    }
    let mask = [255u8; 2];
    let glyph = gpu
        .glyph(1, || {
            Some(GlyphBitmap {
                format: GlyphFormat::Mask,
                width: 1,
                height: 2,
                left: 0,
                top: 0,
                data: &mask,
            })
        })
        .unwrap()
        .unwrap();
    let mut s = scene(Color::BLACK);
    {
        let mut layer = s.layer(None);
        let row = |x0: f32, x1: f32| Rect::new(x0, 0.0, x1 - x0, 2.0);
        // Added in reverse of the drawing order on purpose.
        layer.overlay(row(7.0, 8.0), Color::rgb(255, 0, 255));
        layer.image(ImageQuad::new(3, row(5.0, 8.0)).with_z(1));
        layer.glyph(3.0, 0.0, glyph, Color::WHITE);
        layer.image(ImageQuad::new(2, row(2.0, 6.0)).with_z(-1));
        layer.background(row(0.0, 4.0), Color::rgb(255, 0, 0));
        layer.image(ImageQuad::new(1, row(0.0, 10.0)).with_z(i32::MIN));
    }
    let img = render(&mut gpu, 10, 2, &s);
    let want = [
        RED, RED, GREEN, WHITE, GREEN, BLUE, BLUE, MAGENTA, YELLOW, YELLOW,
    ];
    for (x, color) in want.into_iter().enumerate() {
        assert_pixel(&img, x as u32, 1, color, 0);
    }
}

#[test]
fn higher_z_draws_on_top_regardless_of_insertion_order() {
    let Some(mut gpu) = gpu() else { return };
    upload(&mut gpu, 1, 1, 1, &RED);
    upload(&mut gpu, 2, 1, 1, &GREEN);
    let mut s = scene(Color::BLACK);
    {
        let mut layer = s.layer(None);
        layer.image(ImageQuad::new(2, Rect::new(0.0, 0.0, 2.0, 1.0)).with_z(7));
        layer.image(ImageQuad::new(1, Rect::new(1.0, 0.0, 2.0, 1.0)).with_z(3));
    }
    let img = render(&mut gpu, 3, 1, &s);
    assert_pixel(&img, 0, 0, GREEN, 0);
    assert_pixel(&img, 1, 0, GREEN, 0);
    assert_pixel(&img, 2, 0, RED, 0);
}

#[test]
fn images_are_clipped_by_their_layer() {
    let Some(mut gpu) = gpu() else { return };
    upload(&mut gpu, 1, 1, 1, &RED);
    let mut s = scene(Color::BLACK);
    s.layer(Some(ClipRect::new(1, 1, 2, 2)))
        .image(ImageQuad::new(1, Rect::new(0.0, 0.0, 4.0, 4.0)));
    let img = render(&mut gpu, 4, 4, &s);
    assert_region(&img, 1, 1, 3, 3, RED);
    assert_pixel(&img, 0, 0, BLACK, 0);
    assert_pixel(&img, 3, 3, BLACK, 0);
}

#[test]
fn per_cell_quads_of_two_images_reassemble_them() {
    // Like kitty unicode placeholders: one quad per cell, images
    // interleaved, so batching must split at every change of image.
    let Some(mut gpu) = gpu() else { return };
    let a = pixels(4, 4, |x, y| [x as u8 * 60, y as u8 * 60, 0, 255]);
    let b = pixels(4, 4, |x, y| [0, x as u8 * 60, y as u8 * 60, 255]);
    upload(&mut gpu, 1, 4, 4, &a);
    upload(&mut gpu, 2, 4, 4, &b);
    let mut s = scene(Color::BLACK);
    {
        let mut layer = s.layer(None);
        for y in 0..4 {
            for x in 0..4 {
                for (key, dx) in [(1u64, 0.0), (2, 4.0)] {
                    let cell = Rect::new(x as f32, y as f32, 1.0, 1.0);
                    let dst = Rect::new(cell.x + dx, cell.y, 1.0, 1.0);
                    layer.image(ImageQuad::new(key, dst).with_src(cell));
                }
            }
        }
    }
    let img = render(&mut gpu, 8, 4, &s);
    for y in 0..4u8 {
        for x in 0..4u8 {
            let (px, py) = (u32::from(x), u32::from(y));
            assert_pixel(&img, px, py, [x * 60, y * 60, 0, 255], 1);
            assert_pixel(&img, px + 4, py, [0, x * 60, y * 60, 255], 1);
        }
    }
}

#[test]
fn quads_of_missing_images_are_skipped() {
    let Some(mut gpu) = gpu() else { return };
    let mut s = scene(Color::BLACK);
    {
        let mut layer = s.layer(None);
        layer.image(ImageQuad::new(404, Rect::new(0.0, 0.0, 2.0, 2.0)));
        layer.overlay(Rect::new(1.0, 1.0, 1.0, 1.0), Color::WHITE);
    }
    let img = render(&mut gpu, 2, 2, &s);
    assert_pixel(&img, 0, 0, BLACK, 0);
    assert_pixel(&img, 1, 1, WHITE, 0);
}

#[test]
fn loader_runs_once_and_invalid_data_is_rejected() {
    let Some(mut gpu) = gpu() else { return };
    let calls = Cell::new(0);
    let data = solid(2, 2, RED);
    for _ in 0..3 {
        let info = gpu.image(1, || {
            calls.set(calls.get() + 1);
            Some(ImageData {
                width: 2,
                height: 2,
                pixels: &data,
                premultiplied: true,
            })
        });
        assert_eq!(info.map(|i| i.bytes), Some(16));
    }
    assert_eq!(calls.get(), 1);
    assert!(gpu.has_image(1));

    let short = gpu.image(2, || {
        Some(ImageData {
            width: 4,
            height: 4,
            pixels: &data,
            premultiplied: true,
        })
    });
    assert_eq!(short, None);
    let empty = gpu.image(3, || {
        Some(ImageData {
            width: 0,
            height: 5,
            pixels: &[],
            premultiplied: true,
        })
    });
    assert_eq!(empty, None);
    let huge = gpu.image(4, || {
        Some(ImageData {
            width: u32::MAX,
            height: u32::MAX,
            pixels: &data,
            premultiplied: true,
        })
    });
    assert_eq!(huge, None);
    assert_eq!(gpu.image(5, || None), None);
    assert_eq!(gpu.image_count(), 1);

    assert!(gpu.remove_image(1));
    assert!(!gpu.remove_image(1));
    assert!(!gpu.has_image(1));
    assert_eq!(gpu.image_memory(), 0);
    assert_eq!(gpu.error_count(), 0);
}

#[test]
fn updating_an_image_writes_its_texture_again() {
    let Some(mut gpu) = gpu() else { return };
    upload(&mut gpu, 1, 2, 2, &solid(2, 2, RED));
    let draw = |gpu: &mut Renderer| {
        let mut s = scene(Color::BLACK);
        s.layer(None)
            .image(ImageQuad::new(1, Rect::new(0.0, 0.0, 2.0, 2.0)));
        render(gpu, 2, 2, &s)
    };
    assert_pixel(&draw(&mut gpu), 1, 1, RED, 0);
    // The next frame of an animation: same size, new pixels.
    let green = solid(2, 2, GREEN);
    let data = ImageData {
        width: 2,
        height: 2,
        pixels: &green,
        premultiplied: true,
    };
    let info = gpu.update_image(1, &data);
    assert_eq!(info.map(|i| (i.width, i.height, i.bytes)), Some((2, 2, 16)));
    assert_eq!((gpu.image_count(), gpu.image_memory()), (1, 16));
    assert_pixel(&draw(&mut gpu), 1, 1, GREEN, 0);
    // Another size: a new texture.
    let blue = solid(4, 4, BLUE);
    let data = ImageData {
        width: 4,
        height: 4,
        pixels: &blue,
        premultiplied: true,
    };
    let info = gpu.update_image(1, &data);
    assert_eq!(info.map(|i| (i.width, i.height)), Some((4, 4)));
    assert_eq!((gpu.image_count(), gpu.image_memory()), (1, 64));
    assert_pixel(&draw(&mut gpu), 1, 1, BLUE, 0);
    // Invalid pixels drop the image.
    let data = ImageData {
        width: 8,
        height: 8,
        pixels: &blue,
        premultiplied: true,
    };
    assert_eq!(gpu.update_image(1, &data), None);
    assert!(!gpu.has_image(1));
    assert_eq!(gpu.image_memory(), 0);
    assert_eq!(gpu.error_count(), 0);
}

#[test]
fn least_recently_used_images_are_evicted_beyond_the_budget() {
    // Each 4×4 image takes 64 bytes; the budget fits three.
    let mut options = RendererOptions::default();
    options.image_budget = 3 * 64;
    let Some(mut gpu) = gpu_with(options) else {
        return;
    };
    let data = solid(4, 4, RED);
    let mut target = meltty_render::OffscreenTarget::new(&mut gpu, 4, 4).unwrap();
    let mut draw = |gpu: &mut Renderer, keys: &[u64]| {
        let mut s = scene(Color::BLACK);
        let mut layer = s.layer(None);
        for &key in keys {
            layer.image(ImageQuad::new(key, Rect::new(0.0, 0.0, 4.0, 4.0)));
        }
        common::render_into(gpu, &mut target, &s);
    };

    // Frame 0: A and B. Frame 1: C, and the frame shows A.
    upload(&mut gpu, 1, 4, 4, &data);
    upload(&mut gpu, 2, 4, 4, &data);
    draw(&mut gpu, &[]);
    upload(&mut gpu, 3, 4, 4, &data);
    draw(&mut gpu, &[1]);
    // Frame 2: D evicts B, the least recently used.
    upload(&mut gpu, 4, 4, 4, &data);
    let present = |gpu: &Renderer| (1..=6).filter(|&k| gpu.has_image(k)).collect::<Vec<_>>();
    assert_eq!(present(&gpu), [1, 3, 4]);
    // Ensuring A marks it used in this frame, so E evicts C instead.
    upload(&mut gpu, 1, 4, 4, &data);
    upload(&mut gpu, 5, 4, 4, &data);
    assert_eq!(present(&gpu), [1, 4, 5]);
    // Everything left is used in this frame: F goes over budget rather than
    // evicting an image the frame needs.
    upload(&mut gpu, 6, 4, 4, &data);
    assert_eq!(present(&gpu), [1, 4, 5, 6]);
    assert_eq!(gpu.image_memory(), 4 * 64);

    // In the next frame, a smaller budget evicts down to it, keeping what
    // that frame uses.
    draw(&mut gpu, &[6]);
    upload(&mut gpu, 6, 4, 4, &data);
    gpu.set_image_budget(2 * 64);
    assert_eq!(gpu.image_memory(), 2 * 64);
    assert!(gpu.has_image(6));
}

#[test]
fn images_beyond_the_size_limit_are_downscaled() {
    let mut options = RendererOptions::default();
    options.max_image_size = 4;
    let Some(mut gpu) = gpu_with(options) else {
        return;
    };
    // 8×8 quadrants of 4×4: downscaled by 2 to 4×4 of 2×2 quadrants.
    let data = pixels(8, 8, |x, y| match (x < 4, y < 4) {
        (true, true) => RED,
        (false, true) => GREEN,
        (true, false) => BLUE,
        (false, false) => WHITE,
    });
    let info = gpu
        .image(1, || {
            Some(ImageData {
                width: 8,
                height: 8,
                pixels: &data,
                premultiplied: true,
            })
        })
        .unwrap();
    // Source rects stay in the coordinates of the image as uploaded.
    assert_eq!((info.width, info.height, info.bytes), (8, 8, 4 * 4 * 4));
    let mut s = scene(Color::BLACK);
    s.layer(None).image(
        ImageQuad::new(1, Rect::new(0.0, 0.0, 4.0, 4.0)).with_src(Rect::new(4.0, 4.0, 4.0, 4.0)),
    );
    let img = render(&mut gpu, 4, 4, &s);
    assert_region(&img, 0, 0, 4, 4, WHITE);
}
