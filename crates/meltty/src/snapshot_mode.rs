//! Headless rendering: `meltty --snapshot OUT.png`.
//!
//! Feeds a file's bytes (`--input FILE`) or a command's output (`-e CMD`,
//! run in a real PTY until it exits or `--wait-ms` passes) into a
//! terminal, paints it with the real painter into an offscreen target and
//! writes a PNG. Tests and agents use it to check rendering without a
//! window; [`write_scene_png`] also serves `MELTTY_DEBUG_FRAME_PNG` in the
//! GUI.

use std::fs::File;
use std::io::{BufWriter, Read};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use meltty_config::Config;
use meltty_pty::ExitStatus;
use meltty_render::{
    FrameStatus, OffscreenTarget, Rect, Renderer, RendererOptions, RgbaImage, Scene,
};
use meltty_term::{TermEvent, TermSize, Terminal};
use parking_lot::{Condvar, FairMutex, Mutex};

use crate::cli::{Cli, SnapshotArgs};
use crate::config::{self, Settings};
use crate::io::{MAX_PARSE_CHUNK, Notify};
use crate::paint::fonts::Fonts;
use crate::paint::{
    FrameParams, FrameStats, Painter, PanePaint, PaneRender, images, update_snapshot,
};
use crate::pane::{Pane, PaneId, PaneLaunch};

/// Largest `--input` file read.
const MAX_INPUT: u64 = 256 << 20;

/// Run the snapshot mode.
pub fn run(cli: &Cli, args: &SnapshotArgs, settings: &Settings) -> anyhow::Result<()> {
    let config = &settings.config;
    let start = Instant::now();
    let mut fonts =
        Fonts::new(None, &config::font_spec(config), args.scale).context("loading fonts")?;
    let m = *fonts.metrics();
    let size = TermSize {
        cols: args.cols,
        rows: args.rows,
        cell_width: u16::try_from(m.cell_width).unwrap_or(u16::MAX),
        cell_height: u16::try_from(m.cell_height).unwrap_or(u16::MAX),
    };
    log::debug!("fonts ready in {:?}: {m:?}", start.elapsed());

    let term = if let Some(command) = &cli.command {
        run_command(command, cli, config, size, args.wait)?
    } else {
        let mut term = Terminal::new(size, config::term_config(config));
        if let Some(input) = &args.input {
            let mut bytes = Vec::new();
            File::open(input)
                .and_then(|f| f.take(MAX_INPUT).read_to_end(&mut bytes))
                .with_context(|| format!("reading {}", input.display()))?;
            feed(&mut term, &bytes);
        }
        Arc::new(FairMutex::new(term))
    };

    let mut renderer = Renderer::new_headless(RendererOptions::default())?;
    renderer.set_image_budget(images::gpu_budget(config));
    let mut render = PaneRender::default();
    let (image, stats) = render_terminal(&mut renderer, &mut fonts, &term, &mut render, config)?;
    log::info!(
        "frame: {} rows built in {:.2} ms",
        stats.rows_built,
        stats.build_time.as_secs_f64() * 1000.0
    );
    // Steady state: rebuild every row with a warm atlas and shaping cache
    // (what a frame of scrolling output costs).
    render.snapshot.clear_caches();
    let (_, warm) = render_terminal(&mut renderer, &mut fonts, &term, &mut render, config)?;
    log::info!(
        "frame: {} rows rebuilt with a warm atlas in {:.2} ms",
        warm.rows_built,
        warm.build_time.as_secs_f64() * 1000.0
    );
    write_png(&args.out, &image).with_context(|| format!("writing {}", args.out.display()))?;
    log::info!(
        "wrote {} ({}x{} px) in {:?}",
        args.out.display(),
        image.width,
        image.height,
        start.elapsed()
    );
    Ok(())
}

/// Feed bytes to a terminal in parser-sized slices, dropping replies.
pub fn feed(term: &mut Terminal, bytes: &[u8]) {
    for slice in bytes.chunks(MAX_PARSE_CHUNK) {
        term.advance(slice);
        term.drain_events().for_each(drop);
    }
}

/// Paint a terminal (with `config`'s padding and colours) into an image
/// exactly as big as its cell grid plus padding.
pub fn render_terminal(
    renderer: &mut Renderer,
    fonts: &mut Fonts,
    term: &FairMutex<Terminal>,
    render: &mut PaneRender,
    config: &Config,
) -> anyhow::Result<(RgbaImage, FrameStats)> {
    update_snapshot(term, render);
    let m = *fonts.metrics();
    let scale = fonts.system().scale_factor();
    let pad_x = (config.window.padding.x * scale).round();
    let pad_y = (config.window.padding.y * scale).round();
    let snap = &render.snapshot;
    let width = (snap.cols as f32 * m.cell_width as f32 + 2.0 * pad_x) as u32;
    let height = (snap.rows.len() as f32 * m.cell_height as f32 + 2.0 * pad_y) as u32;
    let mut painter = Painter::new();
    let params = FrameParams {
        background: config::term_rgb(config.colors.background),
        opacity: 1.0,
        blink_on: true,
        unfocused_cursor: config.cursor.unfocused,
        dim_inactive: 0.0,
        dividers: &[],
        divider_color: config::term_rgb(config.colors.divider),
        ligatures: config.font.ligatures,
    };
    let mut panes = [PanePaint {
        render,
        tile: Rect::new(0.0, 0.0, width as f32, height as f32),
        origin: (pad_x, pad_y),
        focused: true,
        active: true,
        preedit: None,
    }];
    painter.build(renderer, fonts, &mut panes, &params);
    let stats = painter.stats();
    let image = render_scene(renderer, painter.scene(), width, height)?;
    Ok((image, stats))
}

/// Render a scene offscreen and read it back (straight alpha).
pub fn render_scene(
    renderer: &mut Renderer,
    scene: &Scene,
    width: u32,
    height: u32,
) -> anyhow::Result<RgbaImage> {
    let mut target = OffscreenTarget::new(renderer, width, height)?;
    let status = renderer.render_offscreen(&mut target, scene)?;
    if status != FrameStatus::Drawn {
        log::warn!("offscreen frame: {status:?}");
    }
    let mut image = renderer.read_pixels(&target)?;
    image.unpremultiply();
    Ok(image)
}

/// Render a scene offscreen and write it as a PNG (for
/// `MELTTY_DEBUG_FRAME_PNG`).
pub fn write_scene_png(
    renderer: &mut Renderer,
    scene: &Scene,
    width: u32,
    height: u32,
    path: &Path,
) -> anyhow::Result<()> {
    let image = render_scene(renderer, scene, width, height)?;
    write_png(path, &image).with_context(|| format!("writing {}", path.display()))
}

/// Write an RGBA image as a PNG.
pub fn write_png(path: &Path, image: &RgbaImage) -> anyhow::Result<()> {
    let file = BufWriter::new(File::create(path)?);
    let mut encoder = png::Encoder::new(file, image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&image.pixels)?;
    writer.finish()?;
    Ok(())
}

/// Run `command` in a PTY until it exits (or `wait` passes) and return
/// its terminal.
fn run_command(
    command: &[std::ffi::OsString],
    cli: &Cli,
    config: &Config,
    size: TermSize,
    wait: Duration,
) -> anyhow::Result<Arc<FairMutex<Terminal>>> {
    let exit = Arc::new(ExitWait::default());
    let launch = PaneLaunch::from_cli(
        Some(command.to_vec()),
        cli.working_directory.clone(),
        config,
    );
    let mut pane = Pane::spawn(PaneId::next(), &launch, config, size, exit.clone())
        .context("starting the command")?;
    match exit.wait(wait) {
        Some(status) => {
            log::info!("command {status}");
            if !pane.wait_reader(Duration::from_millis(500)) {
                log::warn!("output still open after the command exited");
            }
        }
        None => log::info!("command still running after {wait:?}, taking the snapshot"),
    }
    Ok(pane.term().clone())
}

/// Waits for a pane's child to exit.
#[derive(Default)]
struct ExitWait {
    status: Mutex<Option<ExitStatus>>,
    cond: Condvar,
}

impl ExitWait {
    fn wait(&self, timeout: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + timeout;
        let mut status = self.status.lock();
        while status.is_none() {
            if self.cond.wait_until(&mut status, deadline).timed_out() {
                break;
            }
        }
        *status
    }
}

impl Notify for ExitWait {
    fn wake(&self) {}
    fn term_events(&self, _: Vec<TermEvent>) {}
    fn sync_hold(&self, _: Instant) {}
    fn exited(&self, status: ExitStatus) {
        *self.status.lock() = Some(status);
        self.cond.notify_all();
    }
}
