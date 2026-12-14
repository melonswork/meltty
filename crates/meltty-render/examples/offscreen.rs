//! Renders the demo scene offscreen and writes it to a PNG.
//!
//! ```sh
//! cargo run -p meltty-render --example offscreen -- [out.png] [width height scale]
//! ```

mod demo;

use std::error::Error;
use std::fs::File;
use std::io::BufWriter;

use meltty_render::{OffscreenTarget, Renderer, RendererOptions, Scene};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .unwrap_or_else(|| "meltty-render-demo.png".into());
    let mut number = |default: f32| -> Result<f32, Box<dyn Error>> {
        Ok(args
            .next()
            .map(|a| a.parse())
            .transpose()?
            .unwrap_or(default))
    };
    let (width, height, scale) = (number(1200.0)? as u32, number(720.0)? as u32, number(2.0)?);

    let mut renderer = Renderer::new_headless(RendererOptions::default())?;
    let info = renderer.adapter_info();
    println!("{} ({:?})", info.name, info.backend);
    let mut target = OffscreenTarget::new(&mut renderer, width, height)?;
    let mut demo = demo::Demo::new();
    let mut scene = Scene::new();
    demo.build(&mut renderer, &mut scene, width, height, scale);
    let status = renderer.render_offscreen(&mut target, &scene)?;
    let image = renderer.read_pixels(&target)?;
    println!(
        "{status:?}: {} quads, {} glyphs, {} images",
        scene.quad_count(),
        scene.glyph_count(),
        scene.image_count()
    );

    let mut encoder = png::Encoder::new(BufWriter::new(File::create(&path)?), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    let mut pixels = image.pixels;
    // PNG stores straight alpha; the scene is opaque, so this is a no-op
    // unless the demo is made translucent.
    meltty_render::unpremultiply_rgba8(&mut pixels);
    writer.write_image_data(&pixels)?;
    writer.finish()?;
    println!("wrote {path}");
    Ok(())
}
