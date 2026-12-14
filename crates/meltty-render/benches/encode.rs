//! CPU cost of a full terminal frame: 200×60 cells, each with a background
//! quad and a glyph (12k of each), drawn offscreen.
//!
//! ```sh
//! cargo bench -p meltty-render --bench encode
//! ```
//!
//! Reports, per frame: building the scene (with atlas lookups), encoding
//! and submitting it (`render_offscreen`: instance uploads, render pass,
//! submit) and the wall time until the GPU finished.

use std::hint::black_box;
use std::time::{Duration, Instant};

use meltty_render::{
    Color, GlyphBitmap, GlyphFormat, OffscreenTarget, Rect, RenderError, Renderer, RendererOptions,
    Scene, wgpu,
};

const COLUMNS: u32 = 200;
const ROWS: u32 = 60;
const CELL: (u32, u32) = (9, 18);
const FRAMES: usize = 300;

/// A deterministic glyph-like mask for `key`.
fn mask(key: u64, out: &mut Vec<u8>) {
    let (w, h) = (CELL.0 - 2, CELL.1 - 6);
    out.clear();
    out.extend((0..w * h).map(|i| ((u64::from(i) * 37 + key * 101) % 256) as u8));
}

fn build(renderer: &mut Renderer, scene: &mut Scene, scratch: &mut Vec<u8>, frame: usize) {
    scene.clear(Color::rgb(0x1e, 0x1e, 0x2e));
    let mut layer = scene.layer(None);
    for row in 0..ROWS {
        for col in 0..COLUMNS {
            let (x, y) = ((col * CELL.0) as f32, (row * CELL.1) as f32);
            let n = (row * COLUMNS + col) as usize + frame;
            let bg = Color::rgb((n % 7 * 30) as u8, (n % 5 * 40) as u8, 0x40);
            layer.background(Rect::new(x, y, CELL.0 as f32, CELL.1 as f32), bg);
            // 94 printable ASCII glyphs, as in a busy text screen.
            let key = (n % 94) as u64;
            let scratch = &mut *scratch;
            let glyph = renderer.glyph(key, move || {
                mask(key, scratch);
                Some(GlyphBitmap {
                    format: GlyphFormat::Mask,
                    width: CELL.0 - 2,
                    height: CELL.1 - 6,
                    left: 1,
                    top: 13,
                    data: scratch,
                })
            });
            if let Ok(Some(glyph)) = glyph {
                layer.glyph(x, y + 14.0, glyph, Color::WHITE);
            }
        }
    }
    // A cursor and a selection, like a real frame.
    layer.overlay(
        Rect::new(0.0, 0.0, 9.0, 18.0),
        Color::WHITE.with_alpha(0xc0),
    );
    layer.overlay(
        Rect::new(0.0, 36.0, 900.0, 54.0),
        Color::rgba(0x89, 0xb4, 0xfa, 0x50),
    );
}

struct Stats(Vec<Duration>);

impl Stats {
    fn report(mut self, what: &str) {
        self.0.sort();
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let mean = self.0.iter().sum::<Duration>() / self.0.len() as u32;
        println!(
            "{what:<28} median {:>7.3} ms   mean {:>7.3} ms   p95 {:>7.3} ms   min {:>7.3} ms",
            ms(self.0[self.0.len() / 2]),
            ms(mean),
            ms(self.0[self.0.len() * 95 / 100]),
            ms(self.0[0]),
        );
    }
}

fn main() -> Result<(), RenderError> {
    // `cargo test --benches` runs benches with `--bench` absent: keep that
    // quick.
    let (frames, warmup) = if std::env::args().any(|a| a == "--bench") {
        (FRAMES, 10)
    } else {
        (3, 0)
    };
    let mut renderer = match Renderer::new_headless(RendererOptions::default()) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(reason)) => {
            println!("skipped: no GPU adapter ({reason})");
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let info = renderer.adapter_info();
    println!("{} ({:?})", info.name, info.backend);
    let mut target = OffscreenTarget::new(&mut renderer, COLUMNS * CELL.0, ROWS * CELL.1)?;
    let mut scene = Scene::new();
    let mut scratch = Vec::new();

    let (mut builds, mut encodes, mut totals) = (Vec::new(), Vec::new(), Vec::new());
    // Warm up: rasterize glyphs, grow the instance buffers.
    for frame in 0..frames + warmup {
        let start = Instant::now();
        build(&mut renderer, &mut scene, &mut scratch, frame);
        let built = Instant::now();
        let status = renderer.render_offscreen(&mut target, &scene)?;
        let _ = black_box(status);
        let encoded = Instant::now();
        renderer
            .device()
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })
            .map_err(|e| RenderError::Readback(e.to_string()))?;
        if frame >= warmup {
            builds.push(built - start);
            encodes.push(encoded - built);
            totals.push(start.elapsed());
        }
    }
    println!(
        "{} quads, {} glyphs per frame, {} frames",
        scene.quad_count(),
        scene.glyph_count(),
        frames
    );
    Stats(builds).report("build scene");
    Stats(encodes).report("encode + submit");
    Stats(totals).report("frame until GPU done");
    Ok(())
}
