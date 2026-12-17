//! Headless rendering: `meltty --snapshot OUT.png`.
//!
//! Feeds a file's bytes (`--input FILE`) or a command's output (`-e CMD`,
//! run in a real PTY until it exits or `--wait-ms` passes) into a
//! terminal, paints it with the real painter into an offscreen target and
//! writes a PNG. Tests and agents use it to check rendering without a
//! window; [`write_scene_png`] also serves `MELTTY_DEBUG_FRAME_PNG` in the
//! GUI.
//!
//! With `--snapshot-layout` the `--size` area is split first, exactly as
//! a window of that size would be ([`crate::layout`]), and every pane
//! gets the input (or runs the command) at its own size: dividers,
//! dimming, the focused pane and, with several tabs, the tab bar are
//! painted as in a window. With `--layout NAME` the active tab of the
//! named layout's first window is painted so, its panes running their
//! commands, with the tab and pane names and colours it gives.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Read};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use meltty_config::{Config, Platform};
use meltty_mux::{PaneClosed, Tab, TabId};
use meltty_pty::ExitStatus;
use meltty_render::{
    FrameStatus, OffscreenTarget, Rect, Renderer, RendererOptions, RgbaImage, Scene,
};
use meltty_term::{Progress, Rgb, TermEvent, TermSize, Terminal};
use parking_lot::{Condvar, FairMutex, Mutex};

use crate::cli::{Cli, SnapshotArgs};
use crate::config::{self, Settings};
use crate::io::{MAX_PARSE_CHUNK, Notify};
use crate::layout::{self, ChromeLayout, Mux, Outcome, TopChrome};
use crate::named_layouts;
use crate::paint::decor::DecorParams;
use crate::paint::fonts::Fonts;
use crate::paint::tab_bar::{ChromePaint, PaneBar, TabBarPaint, TitleBarPaint};
use crate::paint::timestamps::Timestamps;
use crate::paint::{
    FrameParams, FrameStats, Painter, PanePaint, PaneRender, images, update_snapshot,
};
use crate::pane::{Pane, PaneId, PaneLaunch};
use crate::pane_title::{TitleColors, TitleState};
use crate::tabs::bar::{self, BarLayout};
use crate::tabs::progress;
use crate::tabs::title::{pane_title, tab_shortcuts, tab_title};
use crate::tabs::{ChromeColors, TabView};
use crate::timestamps::TimeFormat;

/// Largest `--input` file read.
const MAX_INPUT: u64 = 256 << 20;

/// Where a snapshot catches indeterminate progress in its animation: the
/// middle, so the sliding segment is whole.
const SNAPSHOT_PHASE: f32 = 0.5;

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
    let input = match &args.input {
        Some(path) => {
            let mut bytes = Vec::new();
            File::open(path)
                .and_then(|f| f.take(MAX_INPUT).read_to_end(&mut bytes))
                .with_context(|| format!("reading {}", path.display()))?;
            bytes
        }
        None => Vec::new(),
    };
    let make_term = |size: TermSize| match &cli.command {
        Some(command) => {
            let launch =
                PaneLaunch::from_cli(Some(command.clone()), cli.working_directory.clone(), config);
            run_command(&launch, config, size, args.wait)
        }
        None => {
            let mut term = Terminal::new(size, config::term_config(config));
            feed(&mut term, &input);
            Ok(Arc::new(FairMutex::new(term)))
        }
    };

    let mut renderer = Renderer::new_headless(RendererOptions::default())?;
    renderer.set_image_budget(images::gpu_budget(config));
    if let Some(name) = &cli.layout {
        let layout =
            (config.layouts.get(name)).with_context(|| named_layouts::unknown(name, config))?;
        let setup = named_layouts::window_setups(layout, &config.colors)
            .into_iter()
            .next()
            .context("the layout opens no window")?;
        let launches: HashMap<PaneId, PaneLaunch> = setup.launches.iter().cloned().collect();
        let make_pane_term = |pane: PaneId, size: TermSize| match launches.get(&pane) {
            Some(launch) if launch.command.is_some() => {
                run_command(launch, config, size, args.wait)
            }
            _ => make_term(size),
        };
        let view = SnapshotTabs {
            mux: setup.mux,
            names: setup.names.into_iter().collect(),
            pane_names: setup.pane_names.into_iter().collect(),
            pane_colors: setup.pane_colors.into_iter().collect(),
        };
        return run_layout(
            cli,
            args,
            &mut renderer,
            &mut fonts,
            config,
            view,
            make_pane_term,
            start,
        );
    }
    if !args.layout.is_empty() {
        let view = SnapshotTabs::from_commands(args, &fonts, config)?;
        return run_layout(
            cli,
            args,
            &mut renderer,
            &mut fonts,
            config,
            view,
            |_, size| make_term(size),
            start,
        );
    }
    let term = make_term(size)?;
    let mut render = PaneRender::default();
    let format = args.timestamps.then(|| time_format(config));
    let stamps = format.as_ref().map(|format| Timestamps {
        format,
        now: unix_now(),
    });
    let (image, stats) = render_terminal_with(
        &mut renderer,
        &mut fonts,
        &term,
        &mut render,
        config,
        stamps,
    )?;
    log::info!(
        "frame: {} rows built in {:.2} ms",
        stats.rows_built,
        stats.build_time.as_secs_f64() * 1000.0
    );
    // Steady state: rebuild every row with a warm atlas and shaping cache
    // (what a frame of scrolling output costs).
    render.snapshot.clear_caches();
    let (_, warm) = render_terminal_with(
        &mut renderer,
        &mut fonts,
        &term,
        &mut render,
        config,
        stamps,
    )?;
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

/// The tabs a split snapshot paints, with the names and colours given to
/// tabs and panes.
struct SnapshotTabs {
    mux: Mux,
    names: HashMap<TabId, String>,
    pane_names: HashMap<PaneId, String>,
    pane_colors: HashMap<PaneId, Rgb>,
}

impl SnapshotTabs {
    /// The tabs `--snapshot-layout`'s commands make of one pane.
    fn from_commands(
        args: &SnapshotArgs,
        fonts: &Fonts,
        config: &Config,
    ) -> anyhow::Result<SnapshotTabs> {
        let m = *fonts.metrics();
        let scale = fonts.system().scale_factor();
        let (width, height) = content_size(args, fonts, config);
        let edges = ChromeLayout::new(config, (width, height), scale, TopChrome::None, 0);
        let params = layout::layout_params(config, &m, (width, height), scale, &edges);
        let mut mux = Mux::new(Tab::new(PaneId::next()));
        for &command in &args.layout {
            let closed = match layout::apply(&mut mux, command, &params) {
                Outcome::Close(panes) => panes,
                Outcome::CloseTabs(tabs) => tabs.concat(),
                _ => Vec::new(),
            };
            for pane in closed {
                if let Ok(PaneClosed::Window) = mux.close_pane(pane) {
                    anyhow::bail!("--snapshot-layout closed the last pane");
                }
            }
        }
        Ok(SnapshotTabs {
            mux,
            names: HashMap::new(),
            pane_names: HashMap::new(),
            pane_colors: HashMap::new(),
        })
    }
}

/// The window size for `--size` without the tab bar, physical pixels.
fn content_size(args: &SnapshotArgs, fonts: &Fonts, config: &Config) -> (u32, u32) {
    let m = fonts.metrics();
    let scale = fonts.system().scale_factor();
    let width =
        u32::from(args.cols) * m.cell_width + 2 * layout::px(config.window.padding.x, scale);
    let height =
        u32::from(args.rows) * m.cell_height + 2 * layout::px(config.window.padding.y, scale);
    (width, height)
}

/// Snapshot of split panes: the panes of the active tab of `view`, each
/// with its own terminal from `make_term`.
#[allow(clippy::too_many_arguments)]
fn run_layout(
    cli: &Cli,
    args: &SnapshotArgs,
    renderer: &mut Renderer,
    fonts: &mut Fonts,
    config: &Config,
    view: SnapshotTabs,
    make_term: impl Fn(PaneId, TermSize) -> anyhow::Result<Arc<FairMutex<Terminal>>>,
    start: Instant,
) -> anyhow::Result<()> {
    let m = *fonts.metrics();
    let scale = fonts.system().scale_factor();
    let (width, height) = content_size(args, fonts, config);
    let timestamps = args.timestamps.then(|| time_format(config));
    let SnapshotTabs {
        mux,
        names,
        pane_names,
        pane_colors,
    } = view;
    // The window grows by the tab bar of the tabs the commands opened.
    let bar_height = if config.tabs.visibility.is_visible(mux.len()) {
        bar::height(m.cell_height)
    } else {
        0
    };
    let height = height + bar_height;
    let size = (width, height);
    let edges = ChromeLayout::new(config, size, scale, TopChrome::None, bar_height);
    let params = layout::layout_params(config, &m, size, scale, &edges);
    let bar = edges
        .tab_bar
        .map(|rect| BarLayout::new(rect, mux.len(), mux.active(), m.cell_width));
    let bounds = edges.bounds;
    let tab = mux.active_tab();
    let layout = tab.layout(&params);
    let focused = tab.focused();
    let single = layout.panes.len() == 1;
    let mut terms = HashMap::new();
    for place in &layout.panes {
        let term = make_term(place.pane, layout::term_size(place, &m))?;
        terms.insert(place.pane, term);
    }
    if bar.is_some() {
        // The panes that name the other tabs.
        for other in mux.tabs() {
            let pane = other.focused();
            if let (false, Some(place)) = (
                terms.contains_key(&pane),
                other.layout(&params).pane(pane).copied(),
            ) {
                terms.insert(pane, make_term(pane, layout::term_size(&place, &m))?);
            }
        }
    }
    let program = cli
        .command
        .as_ref()
        .and_then(|c| c.first())
        .and_then(|p| Path::new(p).file_name())
        .map(|p| p.to_string_lossy().into_owned());
    let tabs: Vec<(String, Option<Progress>, Option<Rgb>)> = mux
        .tabs()
        .iter()
        .map(|t| {
            let title = {
                let term = terms.get(&t.focused()).map(|term| term.lock());
                let title = term.as_ref().and_then(|t| t.title());
                let cwd = term
                    .as_ref()
                    .and_then(|t| t.working_directory())
                    .map(|wd| wd.path.as_path());
                let color = pane_colors
                    .get(&t.focused())
                    .copied()
                    .or_else(|| term.as_ref().and_then(|t| t.tab_color()));
                let title = match names.get(&t.id()) {
                    Some(name) => name.clone(),
                    None => tab_title(title, program.as_deref(), cwd, None).into_owned(),
                };
                (title, color)
            };
            let progress = progress::aggregate(
                t.panes()
                    .iter()
                    .filter_map(|p| terms.get(p)?.lock().progress()),
            );
            let (title, color) = title;
            (title, progress.filter(|_| config.tabs.show_progress), color)
        })
        .collect();
    let shortcuts = if config.tabs.show_shortcuts {
        tab_shortcuts(&config.keybindings, Platform::current())
    } else {
        Vec::new()
    };
    let views: Vec<TabView<'_>> = tabs
        .iter()
        .enumerate()
        .map(|(index, (title, progress, color))| TabView {
            title,
            active: index == mux.active(),
            progress: *progress,
            color: *color,
            mark: None,
            shortcut: shortcuts
                .get(index)
                .filter(|s| !s.is_empty())
                .map(String::as_str),
            watched: false,
        })
        .collect();
    // Without a tab bar, progress goes on the panes.
    let thickness = bar::progress_thickness(m.cell_height) as f32;
    let pane_bars: Vec<PaneBar> = layout
        .panes
        .iter()
        .filter(|_| bar.is_none() && config.tabs.show_progress)
        .filter_map(|place| {
            let progress = terms.get(&place.pane)?.lock().progress()?;
            let tile = layout::tile_in(place.rect, params.area, bounds);
            Some(PaneBar {
                rect: Rect::new(tile.x, tile.y, tile.width, thickness),
                progress,
            })
        })
        .collect();
    // Pane title bars (`panes.handles = "title_bars"`).
    let bar_titles: Vec<(Rect, Rect, String, TitleState, Option<Rgb>)> = layout
        .panes
        .iter()
        .filter_map(|place| {
            let bar = place.title_bar?;
            let term = terms.get(&place.pane)?.lock();
            let cwd = term.working_directory().map(|wd| wd.path.as_path());
            let title = match pane_names.get(&place.pane) {
                Some(name) => name.clone(),
                None => pane_title(term.title(), program.as_deref(), cwd, None).into_owned(),
            };
            let state = TitleState::of(place.pane == focused, tab.is_broadcasting());
            Some((
                layout::tile_in(bar, params.area, bounds),
                layout::rect(bar),
                title,
                state,
                pane_colors.get(&place.pane).copied().or(term.tab_color()),
            ))
        })
        .collect();
    let title_colors = TitleColors::new(config);
    let title_bars: Vec<TitleBarPaint<'_>> = bar_titles
        .iter()
        .map(|(rect, bar, title, state, color)| {
            let (background, foreground) = title_colors.tinted(*state, *color);
            TitleBarPaint {
                rect: *rect,
                bar: *bar,
                title,
                background,
                foreground,
                bell: None,
                watched: false,
            }
        })
        .collect();
    let chrome = ChromePaint {
        row: None,
        tab_bar: bar.as_ref().map(|layout| TabBarPaint {
            layout,
            tabs: &views,
            above: None,
        }),
        pane_bars: &pane_bars,
        badges: &[],
        colors: ChromeColors::new(config),
        phase: SNAPSHOT_PHASE,
    };
    let mut panes = Vec::with_capacity(layout.panes.len());
    for place in &layout.panes {
        let Some(term) = terms.get(&place.pane) else {
            continue;
        };
        let mut render = PaneRender::default();
        (render.snapshot).set_minimum_contrast(config.colors.minimum_contrast);
        update_snapshot(term, &mut render);
        panes.push((place, render));
    }
    let mut paints: Vec<PanePaint<'_>> = panes
        .iter_mut()
        .map(|(place, render)| PanePaint {
            render,
            tile: layout::tile_in(place.rect, params.area, bounds),
            origin: (place.content.x as f32, place.content.y as f32),
            focused: place.pane == focused,
            active: single || place.pane == focused,
            preedit: None,
        })
        .collect();
    let dividers = layout::dividers(&layout, params.area, bounds);
    let frame = FrameParams {
        background: config::term_rgb(config.colors.background),
        opacity: 1.0,
        blink_on: true,
        unfocused_cursor: config.cursor.unfocused,
        dim_inactive: config.panes.dim_inactive,
        dividers: &dividers,
        divider_color: config::term_rgb(config.colors.divider),
        ligatures: config.font.ligatures,
        broadcast: (tab.is_broadcasting() && !single)
            .then(|| config::term_rgb(config.colors.progress.paused)),
        chrome: Some(&chrome),
        decor: DecorParams::new(config),
        timestamps: timestamps.as_ref().map(|format| Timestamps {
            format,
            now: unix_now(),
        }),
        palette: None,
        title_bars: &title_bars,
        corner_handle: None,
        pane_drag: None,
        menu: None,
    };
    let mut painter = Painter::new();
    painter.build(renderer, fonts, &mut paints, &frame);
    let image = render_scene(renderer, painter.scene(), width, height)?;
    write_png(&args.out, &image).with_context(|| format!("writing {}", args.out.display()))?;
    log::info!(
        "wrote {} ({}x{} px, {} panes) in {:?}",
        args.out.display(),
        image.width,
        image.height,
        layout.panes.len(),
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

/// How `--timestamps` writes times.
fn time_format(config: &Config) -> TimeFormat {
    TimeFormat::new(config.terminal.timestamps_format.as_deref())
}

/// The clock's time in seconds since the Unix epoch.
pub fn unix_now() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u32::try_from(d.as_secs()).unwrap_or(u32::MAX))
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
    render_terminal_with(renderer, fonts, term, render, config, None)
}

/// [`render_terminal`], showing when each row was written as `timestamps`
/// says (`toggle_timestamps`).
pub fn render_terminal_with(
    renderer: &mut Renderer,
    fonts: &mut Fonts,
    term: &FairMutex<Terminal>,
    render: &mut PaneRender,
    config: &Config,
    timestamps: Option<Timestamps<'_>>,
) -> anyhow::Result<(RgbaImage, FrameStats)> {
    (render.snapshot).set_minimum_contrast(config.colors.minimum_contrast);
    update_snapshot(term, render);
    let m = *fonts.metrics();
    let scale = fonts.system().scale_factor();
    let pad_x = (config.window.padding.x * scale).round();
    let pad_y = (config.window.padding.y * scale).round();
    let snap = &render.snapshot;
    let width = (snap.cols as f32 * m.cell_width as f32 + 2.0 * pad_x) as u32;
    let height = (snap.rows.len() as f32 * m.cell_height as f32 + 2.0 * pad_y) as u32;
    // A single pane has no tab bar: its progress goes along its top.
    let thickness = bar::progress_thickness(m.cell_height) as f32;
    let pane_bars: Vec<PaneBar> = term
        .lock()
        .progress()
        .filter(|_| config.tabs.show_progress)
        .map(|progress| PaneBar {
            rect: Rect::new(0.0, 0.0, width as f32, thickness),
            progress,
        })
        .into_iter()
        .collect();
    let chrome = ChromePaint {
        row: None,
        tab_bar: None,
        pane_bars: &pane_bars,
        badges: &[],
        colors: ChromeColors::new(config),
        phase: SNAPSHOT_PHASE,
    };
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
        broadcast: None,
        chrome: Some(&chrome),
        decor: DecorParams::new(config),
        timestamps,
        palette: None,
        title_bars: &[],
        corner_handle: None,
        pane_drag: None,
        menu: None,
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

/// Run `launch` in a PTY until it exits (or `wait` passes) and return
/// its terminal.
fn run_command(
    launch: &PaneLaunch,
    config: &Config,
    size: TermSize,
    wait: Duration,
) -> anyhow::Result<Arc<FairMutex<Terminal>>> {
    let exit = Arc::new(ExitWait::default());
    let mut pane = Pane::spawn(PaneId::next(), launch, config, size, exit.clone())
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
