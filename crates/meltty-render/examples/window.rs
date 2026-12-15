//! Draws the demo scene into a window.
//!
//! ```sh
//! cargo run -p meltty-render --example window -- [--opacity 0.85] [--immediate] [--frames N]
//! ```
//!
//! Resize the window or move it between displays to exercise surface
//! reconfiguration. Keys: `t` toggles transparency, `p` cycles the present
//! mode, `Escape` quits. `--frames N` redraws continuously and quits after
//! N frames, printing the frame rate and the average CPU time per frame.

mod demo;

use std::error::Error;
use std::sync::Arc;
use std::time::{Duration, Instant};

use meltty_render::{
    FrameStatus, PresentMode, RenderError, Renderer, RendererOptions, Scene, SurfaceOptions,
    WindowSurface,
};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

struct Gpu {
    window: Arc<Window>,
    renderer: Renderer,
    surface: WindowSurface,
}

struct App {
    gpu: Option<Gpu>,
    demo: demo::Demo,
    scene: Scene,
    surface_options: SurfaceOptions,
    /// Quit after this many frames, redrawing continuously.
    frames: Option<u32>,
    drawn: u32,
    build_time: Duration,
    render_time: Duration,
    started: Option<Instant>,
    error: Option<Box<dyn Error>>,
}

impl App {
    fn redraw(&mut self) -> Result<(), RenderError> {
        let Some(gpu) = &mut self.gpu else {
            return Ok(());
        };
        let start = Instant::now();
        self.started.get_or_insert(start);
        let (width, height) = gpu.surface.size();
        let scale = gpu.window.scale_factor() as f32;
        self.demo
            .build(&mut gpu.renderer, &mut self.scene, width, height, scale);
        let built = Instant::now();
        gpu.window.pre_present_notify();
        let status = gpu.renderer.render(&mut gpu.surface, &self.scene)?;
        match status {
            FrameStatus::Drawn => {
                self.drawn += 1;
                self.build_time += built - start;
                self.render_time += built.elapsed();
            }
            // The atlas was reset while building, or no frame was
            // available: build and draw again.
            FrameStatus::StaleGlyphs | FrameStatus::Retry => gpu.window.request_redraw(),
            FrameStatus::Skipped => {}
        }
        if self.frames.is_some() {
            gpu.window.request_redraw();
        }
        Ok(())
    }

    fn key(&mut self, event_loop: &ActiveEventLoop, key: &Key) {
        let Some(gpu) = &mut self.gpu else { return };
        let mut options = gpu.surface.options();
        match key.as_ref() {
            Key::Named(NamedKey::Escape) => event_loop.exit(),
            Key::Character("t") => {
                options.transparent = !options.transparent;
                self.demo.opacity = if options.transparent { 0.8 } else { 1.0 };
            }
            Key::Character("p") => {
                options.present_mode = match options.present_mode {
                    PresentMode::Vsync => PresentMode::LowLatency,
                    PresentMode::LowLatency => PresentMode::Immediate,
                    PresentMode::Immediate => PresentMode::Vsync,
                };
            }
            _ => return,
        }
        gpu.surface.set_options(options);
        println!(
            "{:?} -> {:?}, transparent: {}",
            options.present_mode,
            gpu.surface.present_mode(),
            gpu.surface.is_transparent()
        );
        gpu.window.request_redraw();
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("meltty-render")
            .with_inner_size(LogicalSize::new(1000.0, 600.0))
            .with_transparent(true);
        let result = event_loop
            .create_window(attributes)
            .map_err(Box::<dyn Error>::from)
            .and_then(|window| {
                let window = Arc::new(window);
                let size = window.inner_size();
                let options = RendererOptions::default()
                    .with_display_handle(event_loop.owned_display_handle());
                let (renderer, surface) = Renderer::new_with_window(
                    options,
                    window.clone(),
                    size.width,
                    size.height,
                    self.surface_options,
                )?;
                Ok(Gpu {
                    window,
                    renderer,
                    surface,
                })
            });
        match result {
            Ok(gpu) => {
                let info = gpu.renderer.adapter_info();
                println!(
                    "{} ({:?}): {:?}, {:?}, transparent: {}",
                    info.name,
                    info.backend,
                    gpu.surface.format(),
                    gpu.surface.present_mode(),
                    gpu.surface.is_transparent()
                );
                self.gpu = Some(gpu);
            }
            Err(error) => {
                self.error = Some(error);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(gpu) = &mut self.gpu {
                    gpu.surface.resize(size.width, size.height);
                    gpu.window.request_redraw();
                }
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                // A `Resized` with the new physical size follows.
                if let Some(gpu) = &self.gpu {
                    gpu.window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.redraw() {
                    self.error = Some(error.into());
                    event_loop.exit();
                }
                if self.frames.is_some_and(|n| self.drawn >= n) {
                    event_loop.exit();
                }
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        logical_key,
                        state: ElementState::Pressed,
                        ..
                    },
                ..
            } => self.key(event_loop, &logical_key),
            _ => {}
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut surface_options = SurfaceOptions::default();
    let mut demo = demo::Demo::new();
    let mut frames = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--opacity" => {
                demo.opacity = args.next().ok_or("--opacity needs a value")?.parse()?;
                surface_options.transparent = demo.opacity < 1.0;
            }
            "--immediate" => {
                surface_options.present_mode = PresentMode::Immediate;
                surface_options.max_frame_latency = 1;
            }
            "--frames" => frames = Some(args.next().ok_or("--frames needs a value")?.parse()?),
            _ => return Err(format!("unknown argument {arg}").into()),
        }
    }
    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = App {
        gpu: None,
        demo,
        scene: Scene::new(),
        surface_options,
        frames,
        drawn: 0,
        build_time: Duration::ZERO,
        render_time: Duration::ZERO,
        started: None,
        error: None,
    };
    event_loop.run_app(&mut app)?;
    if let Some(started) = app.started.filter(|_| app.drawn > 0) {
        let per_frame = |d: Duration| d.as_secs_f64() * 1000.0 / f64::from(app.drawn);
        // Rendering includes waiting for a free drawable, which paces the
        // loop to the display with vsync.
        println!(
            "{} frames, {:.1} fps, per frame: build {:.3} ms, render {:.3} ms",
            app.drawn,
            f64::from(app.drawn) / started.elapsed().as_secs_f64(),
            per_frame(app.build_time),
            per_frame(app.render_time),
        );
    }
    match app.error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}
