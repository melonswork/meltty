//! Headless tests of glyph drawing and the glyph atlas.

mod common;

use std::cell::Cell;

use common::{assert_pixel, assert_region, blend, gpu, gpu_with, render, render_with_status};
use meltty_render::{
    AtlasGlyph, AtlasOptions, AtlasReset, ClipRect, Color, FrameStatus, GlyphBitmap, GlyphFormat,
    OffscreenTarget, Rect, Renderer, RendererOptions, Scene, TextRendering,
};

/// A renderer without text weight adjustments, so coverage blends exactly.
fn gpu_plain() -> Option<Renderer> {
    gpu_plain_with(RendererOptions::default())
}

fn gpu_plain_with(options: RendererOptions) -> Option<Renderer> {
    let mut gpu = gpu_with(options)?;
    gpu.set_text_rendering(TextRendering::PLAIN);
    Some(gpu)
}

fn bitmap(format: GlyphFormat, width: u32, height: u32, data: &[u8]) -> GlyphBitmap<'_> {
    GlyphBitmap {
        format,
        width,
        height,
        left: 0,
        top: 0,
        data,
    }
}

fn mask(width: u32, height: u32, data: &[u8]) -> GlyphBitmap<'_> {
    bitmap(GlyphFormat::Mask, width, height, data)
}

/// Inserts a glyph that must fit.
fn insert(gpu: &mut Renderer, key: u64, bitmap: GlyphBitmap<'_>) -> AtlasGlyph {
    gpu.glyph(key, || Some(bitmap))
        .expect("atlas not reset")
        .expect("glyph stored")
}

fn scene(clear: Color) -> Scene {
    let mut scene = Scene::new();
    scene.clear(clear);
    scene
}

const BG: [u8; 3] = [10, 20, 30];
const FG: [u8; 3] = [200, 100, 50];

#[test]
fn mask_glyph_is_tinted_and_blended_by_coverage() {
    let Some(mut gpu) = gpu_plain() else { return };
    let coverage = [0u8, 64, 128, 255];
    let g = insert(&mut gpu, 1, mask(4, 1, &coverage));
    let mut s = scene(Color::rgb(BG[0], BG[1], BG[2]));
    s.layer(None)
        .glyph(2.0, 3.0, g, Color::rgb(FG[0], FG[1], FG[2]));
    let img = render(&mut gpu, 8, 8, &s);
    for (i, &a) in coverage.iter().enumerate() {
        assert_pixel(&img, 2 + i as u32, 3, blend(FG, BG, a), 1);
    }
    // Nothing around it.
    assert_pixel(&img, 1, 3, blend(FG, BG, 0), 0);
    assert_pixel(&img, 6, 3, blend(FG, BG, 0), 0);
    assert_pixel(&img, 2, 4, blend(FG, BG, 0), 0);
}

#[test]
fn mask_glyph_colour_alpha_fades_it() {
    let Some(mut gpu) = gpu_plain() else { return };
    let g = insert(&mut gpu, 1, mask(1, 1, &[255]));
    let mut s = scene(Color::BLACK);
    s.layer(None)
        .glyph(0.0, 0.0, g, Color::WHITE.with_alpha(128));
    let img = render(&mut gpu, 2, 2, &s);
    assert_pixel(&img, 0, 0, [128, 128, 128, 255], 1);
}

#[test]
fn glyph_offsets_place_the_bitmap_relative_to_the_rounded_origin() {
    let Some(mut gpu) = gpu_plain() else { return };
    let data = [255u8; 4];
    let g = insert(
        &mut gpu,
        7,
        GlyphBitmap {
            left: 1,
            top: 3,
            ..mask(2, 2, &data)
        },
    );
    assert_eq!((g.width(), g.height(), g.left(), g.top()), (2, 2, 1, 3));
    let mut s = scene(Color::BLACK);
    // Origin rounds to (10, 21); the bitmap's top-left is at (11, 18).
    s.layer(None).glyph(10.4, 20.6, g, Color::WHITE);
    let img = render(&mut gpu, 16, 24, &s);
    assert_region(&img, 11, 18, 13, 20, [255, 255, 255, 255]);
    assert_pixel(&img, 10, 18, [0, 0, 0, 255], 0);
    assert_pixel(&img, 13, 18, [0, 0, 0, 255], 0);
    assert_pixel(&img, 11, 17, [0, 0, 0, 255], 0);
    assert_pixel(&img, 11, 20, [0, 0, 0, 255], 0);
}

#[test]
fn colour_glyph_is_drawn_as_is() {
    let Some(mut gpu) = gpu_plain() else { return };
    // Premultiplied: opaque red, half-transparent green, transparent, white.
    let data = [
        255, 0, 0, 255, /**/ 0, 128, 0, 128, //
        0, 0, 0, 0, /**/ 255, 255, 255, 255,
    ];
    let g = insert(&mut gpu, 1, bitmap(GlyphFormat::Color, 2, 2, &data));
    assert_eq!(g.format(), GlyphFormat::Color);
    let mut s = scene(Color::rgb(0, 0, 200));
    // The colour's RGB is ignored for colour glyphs.
    s.layer(None).glyph(1.0, 1.0, g, Color::BLACK);
    let img = render(&mut gpu, 4, 4, &s);
    assert_pixel(&img, 1, 1, [255, 0, 0, 255], 0);
    // 128/255 green over (1 - 128/255) of the blue background.
    assert_pixel(&img, 2, 1, [0, 128, 99, 255], 1);
    assert_pixel(&img, 1, 2, [0, 0, 200, 255], 0);
    assert_pixel(&img, 2, 2, [255, 255, 255, 255], 0);
}

#[test]
fn colour_glyph_opacity_comes_from_the_colour_alpha() {
    let Some(mut gpu) = gpu_plain() else { return };
    let g = insert(
        &mut gpu,
        1,
        bitmap(GlyphFormat::Color, 1, 1, &[255, 255, 255, 255]),
    );
    let mut s = scene(Color::BLACK);
    s.layer(None)
        .glyph(0.0, 0.0, g, Color::BLACK.with_alpha(128));
    let img = render(&mut gpu, 1, 1, &s);
    assert_pixel(&img, 0, 0, [128, 128, 128, 255], 1);
}

#[test]
fn stretched_glyph_fills_its_rect_without_bleeding() {
    let Some(mut gpu) = gpu_plain() else { return };
    // A neighbour in the atlas that must not bleed into the stretched glyph.
    insert(&mut gpu, 1, bitmap(GlyphFormat::Color, 2, 2, &[255; 16]));
    let g = insert(
        &mut gpu,
        2,
        bitmap(GlyphFormat::Color, 2, 2, &[0, 0, 255, 255].repeat(4)),
    );
    let mut s = scene(Color::BLACK);
    s.layer(None)
        .glyph_in_rect(Rect::new(2.0, 2.0, 8.0, 8.0), g, Color::WHITE);
    let img = render(&mut gpu, 12, 12, &s);
    assert_region(&img, 2, 2, 10, 10, [0, 0, 255, 255]);
    assert_pixel(&img, 1, 5, [0, 0, 0, 255], 0);
    assert_pixel(&img, 10, 5, [0, 0, 0, 255], 0);
}

#[test]
fn stretched_glyph_is_filtered() {
    let Some(mut gpu) = gpu_plain() else { return };
    let g = insert(&mut gpu, 1, mask(2, 1, &[0, 255]));
    let mut s = scene(Color::BLACK);
    s.layer(None)
        .glyph_in_rect(Rect::new(0.0, 0.0, 8.0, 1.0), g, Color::WHITE);
    let img = render(&mut gpu, 8, 1, &s);
    let row: Vec<u8> = (0..8).map(|x| img.pixel(x, 0).unwrap()[0]).collect();
    // Clamped at the ends, a ramp in between.
    assert_eq!(row[0], 0);
    assert_eq!(row[7], 255);
    assert!(row.windows(2).all(|w| w[0] <= w[1]), "{row:?}");
    assert!(row[3] > 0 && row[3] < 255, "{row:?}");
}

#[test]
fn glyphs_draw_between_backgrounds_and_overlays() {
    let Some(mut gpu) = gpu_plain() else { return };
    let g = insert(&mut gpu, 1, mask(4, 4, &[255; 16]));
    let mut s = scene(Color::BLACK);
    {
        let mut layer = s.layer(None);
        layer.overlay(Rect::new(0.0, 0.0, 2.0, 4.0), Color::rgb(0, 255, 0));
        layer.glyph(0.0, 0.0, g, Color::WHITE);
        layer.background(Rect::new(0.0, 0.0, 8.0, 4.0), Color::rgb(255, 0, 0));
    }
    let img = render(&mut gpu, 8, 4, &s);
    assert_pixel(&img, 0, 0, [0, 255, 0, 255], 0);
    assert_pixel(&img, 3, 0, [255, 255, 255, 255], 0);
    assert_pixel(&img, 5, 0, [255, 0, 0, 255], 0);
}

#[test]
fn glyphs_are_clipped_by_their_layer() {
    let Some(mut gpu) = gpu_plain() else { return };
    let g = insert(&mut gpu, 1, mask(4, 4, &[255; 16]));
    let mut s = scene(Color::BLACK);
    s.layer(Some(ClipRect::new(0, 0, 2, 4)))
        .glyph(0.0, 0.0, g, Color::WHITE);
    let img = render(&mut gpu, 4, 4, &s);
    assert_region(&img, 0, 0, 2, 4, [255, 255, 255, 255]);
    assert_region(&img, 2, 0, 4, 4, [0, 0, 0, 255]);
}

#[test]
fn rasterizer_runs_once_per_key_and_empty_results_are_cached() {
    let Some(mut gpu) = gpu_plain() else { return };
    let calls = Cell::new(0);
    let data = [255u8; 4];
    for _ in 0..3 {
        let g = gpu.glyph(1, || {
            calls.set(calls.get() + 1);
            Some(mask(2, 2, &data))
        });
        assert!(matches!(g, Ok(Some(_))));
        let empty = gpu.glyph(2, || {
            calls.set(calls.get() + 1);
            None
        });
        assert_eq!(empty, Ok(None));
        let zero_sized = gpu.glyph(3, || {
            calls.set(calls.get() + 1);
            Some(mask(0, 5, &[]))
        });
        assert_eq!(zero_sized, Ok(None));
    }
    assert_eq!(calls.get(), 3);
    assert_eq!(gpu.atlas_stats().glyphs, 3);
}

#[test]
fn bitmaps_that_cannot_be_stored_are_rejected_without_panicking() {
    let Some(mut gpu) = gpu_plain_with(small_atlas(16, 64)) else {
        return;
    };
    // Too little data.
    assert_eq!(gpu.glyph(1, || Some(mask(8, 8, &[0; 10]))), Ok(None));
    // Larger than the atlas can ever be.
    let big = vec![255; 65 * 2];
    assert_eq!(gpu.glyph(2, || Some(mask(65, 2, &big))), Ok(None));
    // Offsets outside the supported range.
    let g = GlyphBitmap {
        left: 1 << 20,
        ..mask(1, 1, &[255])
    };
    assert_eq!(gpu.glyph(3, || Some(g)), Ok(None));
    // Huge dimensions do not overflow the size computation.
    assert_eq!(
        gpu.glyph(4, || Some(mask(u32::MAX, u32::MAX, &[]))),
        Ok(None)
    );
    assert_eq!(gpu.error_count(), 0);
}

fn small_atlas(initial: u32, max: u32) -> RendererOptions {
    let mut options = RendererOptions::default();
    options.atlas = AtlasOptions {
        initial_size: initial,
        max_mask_size: max,
        max_color_size: max,
    };
    options
}

/// Coverage of pixel `(x, y)` of the `i`-th 8×8 test glyph.
fn test_coverage(i: u32, x: u32, y: u32) -> u8 {
    (i * 37 + x * 13 + y * 29) as u8
}

fn test_glyph(i: u32) -> Vec<u8> {
    (0..64).map(|p| test_coverage(i, p % 8, p / 8)).collect()
}

#[test]
fn atlas_grows_and_keeps_its_contents() {
    let Some(mut gpu) = gpu_plain_with(small_atlas(16, 64)) else {
        return;
    };
    let count = 40;
    let datas: Vec<Vec<u8>> = (0..count).map(test_glyph).collect();
    let mut glyphs = Vec::new();
    for (i, data) in datas.iter().enumerate() {
        glyphs.push(insert(&mut gpu, i as u64, mask(8, 8, data)));
        // A colour glyph now and then grows the colour atlas too, which must
        // not lose the mask atlas from the bind group.
        if i % 4 == 0 {
            let rgba = [255, 0, 255, 255].repeat(64);
            insert(
                &mut gpu,
                1000 + i as u64,
                bitmap(GlyphFormat::Color, 8, 8, &rgba),
            );
        }
    }
    let stats = gpu.atlas_stats();
    assert_eq!(stats.mask_size, (64, 64));
    assert!(stats.color_size.0 > 16, "{stats:?}");
    assert_eq!(stats.generation, 0);

    let mut s = scene(Color::BLACK);
    {
        let mut layer = s.layer(None);
        for (i, g) in glyphs.iter().enumerate() {
            let (x, y) = ((i % 10) as f32 * 8.0, (i / 10) as f32 * 8.0);
            layer.glyph(x, y, *g, Color::WHITE);
        }
    }
    let img = render(&mut gpu, 80, 32, &s);
    for i in 0..count {
        for y in 0..8 {
            for x in 0..8 {
                let c = test_coverage(i, x, y);
                let (px, py) = (i % 10 * 8 + x, i / 10 * 8 + y);
                assert_pixel(&img, px, py, [c, c, c, 255], 0);
            }
        }
    }
}

#[test]
fn full_atlas_resets_once_per_frame() {
    // 16×16 holds four 8×8 glyphs and cannot grow.
    let Some(mut gpu) = gpu_plain_with(small_atlas(16, 16)) else {
        return;
    };
    let datas: Vec<Vec<u8>> = (0..8).map(test_glyph).collect();
    let calls = Cell::new(0);
    let lookup = |gpu: &mut Renderer, i: usize| {
        gpu.glyph(i as u64, || {
            calls.set(calls.get() + 1);
            Some(mask(8, 8, &datas[i]))
        })
    };
    let build = |glyphs: &[AtlasGlyph]| {
        let mut s = scene(Color::BLACK);
        let mut layer = s.layer(None);
        layer.background(Rect::new(0.0, 8.0, 32.0, 8.0), Color::rgb(0, 0, 255));
        for (i, g) in glyphs.iter().enumerate() {
            layer.glyph(i as f32 * 8.0, 0.0, *g, Color::WHITE);
        }
        s
    };
    let mut target = OffscreenTarget::new(&mut gpu, 32, 16).unwrap();

    let old: Vec<AtlasGlyph> = (0..4)
        .map(|i| lookup(&mut gpu, i).unwrap().unwrap())
        .collect();
    let stale_scene = build(&old);
    assert_eq!(lookup(&mut gpu, 4), Err(AtlasReset));
    assert_eq!(gpu.atlas_stats().generation, 1);

    // Rebuilding the frame works: glyphs are rasterized again into the
    // emptied atlas.
    let new: Vec<AtlasGlyph> = [4, 0, 1, 2]
        .iter()
        .map(|&i| lookup(&mut gpu, i).unwrap().unwrap())
        .collect();
    assert_eq!(calls.get(), 4 + 1 + 4);
    // Still in the same frame: a second overflow skips the glyph instead of
    // resetting again.
    assert_eq!(lookup(&mut gpu, 5), Ok(None));
    assert_eq!(gpu.atlas_stats().generation, 1);

    // A scene built before the reset is drawn without its glyphs.
    let (status, img) = render_with_status(&mut gpu, &mut target, &stale_scene);
    assert_eq!(status, FrameStatus::StaleGlyphs);
    assert_region(&img, 0, 0, 32, 8, [0, 0, 0, 255]);
    assert_region(&img, 0, 8, 32, 16, [0, 0, 255, 255]);

    let (status, img) = render_with_status(&mut gpu, &mut target, &build(&new));
    assert_eq!(status, FrameStatus::Drawn);
    for (slot, i) in [4u32, 0, 1, 2].into_iter().enumerate() {
        let c = test_coverage(i, 3, 5);
        assert_pixel(&img, slot as u32 * 8 + 3, 5, [c, c, c, 255], 0);
    }

    // After a draw call the next overflow may reset again.
    assert_eq!(lookup(&mut gpu, 6), Err(AtlasReset));
    assert_eq!(gpu.atlas_stats().generation, 2);
}

#[test]
fn clear_glyphs_invalidates_handles() {
    let Some(mut gpu) = gpu_plain() else { return };
    let calls = Cell::new(0);
    let data = [255u8; 4];
    let lookup = |gpu: &mut Renderer| {
        gpu.glyph(9, || {
            calls.set(calls.get() + 1);
            Some(mask(2, 2, &data))
        })
        .unwrap()
        .unwrap()
    };
    let old = lookup(&mut gpu);
    gpu.clear_glyphs();
    assert_eq!(gpu.atlas_stats().glyphs, 0);
    let mut s = scene(Color::BLACK);
    s.layer(None).glyph(0.0, 0.0, old, Color::WHITE);
    let mut target = OffscreenTarget::new(&mut gpu, 4, 4).unwrap();
    let (status, img) = render_with_status(&mut gpu, &mut target, &s);
    assert_eq!(status, FrameStatus::StaleGlyphs);
    assert_pixel(&img, 0, 0, [0, 0, 0, 255], 0);

    let new = lookup(&mut gpu);
    assert_eq!(calls.get(), 2);
    let mut s = scene(Color::BLACK);
    s.layer(None).glyph(0.0, 0.0, new, Color::WHITE);
    let (status, img) = render_with_status(&mut gpu, &mut target, &s);
    assert_eq!(status, FrameStatus::Drawn);
    assert_pixel(&img, 0, 0, [255, 255, 255, 255], 0);
}

/// Luma of an sRGB-encoded colour, as `TextRendering::apply` expects it.
fn luma([r, g, b]: [u8; 3]) -> f32 {
    (0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b)) / 255.0
}

/// Draws a row of mask pixels with the given coverages in `fg` over `bg`
/// and checks each against the CPU formula of `text`.
fn check_text_rendering(text: TextRendering, fg: [u8; 3], bg: [u8; 3]) {
    let Some(mut gpu) = gpu() else { return };
    gpu.set_text_rendering(text);
    assert_eq!(gpu.text_rendering(), text.sanitized());
    let coverage: Vec<u8> = (0..=255).step_by(15).collect();
    let g = insert(&mut gpu, 1, mask(coverage.len() as u32, 1, &coverage));
    let mut s = scene(Color::rgb(bg[0], bg[1], bg[2]));
    s.layer(None)
        .glyph(0.0, 0.0, g, Color::rgb(fg[0], fg[1], fg[2]));
    let img = render(&mut gpu, coverage.len() as u32, 1, &s);
    for (x, &c) in coverage.iter().enumerate() {
        let a = text.apply(f32::from(c) / 255.0, luma(fg));
        let want = blend(fg, bg, (a * 255.0).round() as u8);
        assert_pixel(&img, x as u32, 0, want, 1);
    }
}

#[test]
fn text_gamma_brightens_light_text() {
    let text = TextRendering {
        gamma: 2.0,
        contrast: 0.0,
    };
    check_text_rendering(text, [255, 255, 255], [0, 0, 0]);
    // A quarter coverage of white text shows as half brightness.
    assert!((text.apply(0.25, 1.0) - 0.5).abs() < 1e-6);
}

#[test]
fn text_gamma_leaves_dark_text_alone() {
    let text = TextRendering {
        gamma: 2.0,
        contrast: 0.0,
    };
    check_text_rendering(text, [0, 0, 0], [255, 255, 255]);
    assert_eq!(text.apply(0.25, 0.0), 0.25);
}

#[test]
fn text_contrast_thickens_text() {
    check_text_rendering(
        TextRendering {
            gamma: 1.0,
            contrast: 1.0,
        },
        [128, 128, 128],
        [20, 20, 20],
    );
}

#[test]
fn default_text_rendering_matches_its_cpu_formula() {
    check_text_rendering(TextRendering::default(), FG, BG);
    check_text_rendering(TextRendering::default(), [30, 30, 30], [250, 250, 240]);
}
