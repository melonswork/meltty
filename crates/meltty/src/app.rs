//! The application: the winit event loop, the windows, and the state they
//! share (configuration, renderer and glyph atlas, font index, clipboard).
//!
//! Threads (see `docs/ARCHITECTURE.md`): this main thread runs the event
//! loop, input, layout and painting. Each pane has a reader thread that
//! parses its output, a writer thread and a child waiter (`io.rs`,
//! `meltty-pty`); they reach the main thread through [`UserEvent`]s sent
//! with the event loop proxy. Idle, the loop waits with
//! [`ControlFlow::Wait`]; timers (cursor blink, synchronized update
//! deadlines) use [`ControlFlow::WaitUntil`] only while needed.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use meltty_config::Platform;
use meltty_font::FontIndex;
use meltty_pty::ExitStatus;
use meltty_render::{FrameStatus, RenderError, Renderer};
use meltty_term::TermEvent;
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::WindowId;

use crate::actions::Request;
use crate::cli::Cli;
use crate::clipboard::Clipboard;
use crate::config::Settings;
use crate::io::Notify;
use crate::pane::{PaneId, PaneLaunch};
use crate::platform;
use crate::window::TermWindow;

/// Environment variable naming a PNG file that receives every frame
/// drawn (rendered again offscreen), for debugging and agents.
pub const DEBUG_FRAME_ENV: &str = "MELTTY_DEBUG_FRAME_PNG";

/// Events from other threads to the event loop.
#[derive(Debug)]
pub enum UserEvent {
    /// A pane has new output to draw.
    Wake(PaneId),
    /// Terminal events of a pane (title, bell, mode changes).
    Term(PaneId, Vec<TermEvent>),
    /// A synchronized update in a pane holds drawing until the deadline.
    SyncHold(PaneId, Instant),
    /// A pane's program exited.
    Exited(PaneId, ExitStatus),
}

/// Sends a pane's IO events to the event loop.
struct ProxyNotify {
    proxy: EventLoopProxy<UserEvent>,
    pane: PaneId,
}

impl ProxyNotify {
    fn send(&self, event: UserEvent) {
        // Fails only when the event loop is gone (quitting).
        let _ = self.proxy.send_event(event);
    }
}

impl Notify for ProxyNotify {
    fn wake(&self) {
        self.send(UserEvent::Wake(self.pane));
    }

    fn term_events(&self, events: Vec<TermEvent>) {
        self.send(UserEvent::Term(self.pane, events));
    }

    fn sync_hold(&self, deadline: Instant) {
        self.send(UserEvent::SyncHold(self.pane, deadline));
    }

    fn exited(&self, status: ExitStatus) {
        self.send(UserEvent::Exited(self.pane, status));
    }
}

/// State shared by all windows.
pub struct Shared {
    /// The configuration.
    pub settings: Settings,
    /// The renderer, created with the first window. All windows share it
    /// and so its glyph atlas.
    pub renderer: Option<Renderer>,
    /// The system font index, loaded with the first window's fonts.
    pub font_index: Option<Arc<FontIndex>>,
    /// The system clipboard.
    pub clipboard: Clipboard,
    /// Where to write every drawn frame as PNG (`MELTTY_DEBUG_FRAME_PNG`).
    pub debug_frame: Option<PathBuf>,
    proxy: EventLoopProxy<UserEvent>,
}

impl Shared {
    /// A [`Notify`] sending `pane`'s events to the event loop.
    pub fn notify(&self, pane: PaneId) -> Arc<dyn Notify> {
        Arc::new(ProxyNotify {
            proxy: self.proxy.clone(),
            pane,
        })
    }
}

/// The application state driven by the event loop.
pub struct App {
    shared: Shared,
    windows: HashMap<WindowId, TermWindow>,
    pane_windows: HashMap<PaneId, WindowId>,
    /// What the first window runs (`-e`, `--working-directory`).
    first_launch: Option<PaneLaunch>,
    started: Instant,
    first_frame: bool,
    error: Option<anyhow::Error>,
}

/// Run the GUI until the last window closes. `started` is when the
/// process started, for the time-to-first-frame log line.
pub fn run(cli: &Cli, settings: Settings, started: Instant) -> anyhow::Result<()> {
    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let debug_frame = std::env::var_os(DEBUG_FRAME_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let launch = PaneLaunch::from_cli(
        cli.command.clone(),
        cli.working_directory.clone(),
        &settings.config,
    );
    let mut app = App {
        shared: Shared {
            settings,
            renderer: None,
            font_index: None,
            clipboard: Clipboard::new(),
            debug_frame,
            proxy: event_loop.create_proxy(),
        },
        windows: HashMap::new(),
        pane_windows: HashMap::new(),
        first_launch: Some(launch),
        started,
        first_frame: false,
        error: None,
    };
    event_loop.run_app(&mut app)?;
    match app.error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

impl App {
    fn open_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        launch: &PaneLaunch,
    ) -> anyhow::Result<()> {
        let pane = PaneId::next();
        let notify = self.shared.notify(pane);
        let window = TermWindow::open(event_loop, &mut self.shared, pane, notify, launch)?;
        let id = window.id();
        for pane in window.pane_ids() {
            self.pane_windows.insert(pane, id);
        }
        self.windows.insert(id, window);
        Ok(())
    }

    fn close_window(&mut self, event_loop: &ActiveEventLoop, id: WindowId) {
        if let Some(window) = self.windows.remove(&id) {
            self.pane_windows.retain(|_, w| *w != id);
            log::debug!("window closed after {} frames", window.frames());
            // Dropping the panes hangs up their programs.
            drop(window);
        }
        if self.windows.is_empty() {
            event_loop.exit();
        }
    }

    fn window_of(&mut self, pane: PaneId) -> Option<&mut TermWindow> {
        let id = self.pane_windows.get(&pane)?;
        self.windows.get_mut(id)
    }

    fn request(&mut self, event_loop: &ActiveEventLoop, window: WindowId, request: Request) {
        match request {
            Request::CloseWindow => self.close_window(event_loop, window),
            Request::Quit => {
                self.windows.clear();
                self.pane_windows.clear();
                event_loop.exit();
            }
            Request::NewWindow => {
                if let Err(e) = self.open_window(event_loop, &PaneLaunch::default()) {
                    log::error!("cannot open a window: {e:#}");
                }
            }
            Request::OpenConfigFile => self.open_config_file(),
            Request::ReloadConfig => {
                // TODO(app): stage 2 reloads (and watches) the config.
                log::info!("reloading the configuration is not available yet");
            }
        }
    }

    fn open_config_file(&self) {
        let Some(path) = &self.shared.settings.path else {
            log::warn!("no config file location (no home directory)");
            return;
        };
        match meltty_config::create_config_file(path, Platform::current()) {
            Ok(true) => log::info!("created {}", path.display()),
            Ok(false) => {}
            Err(e) => {
                log::error!("cannot create {}: {e}", path.display());
                return;
            }
        }
        if let Err(e) = platform::open_in_editor(path) {
            log::error!("cannot open {}: {e}", path.display());
        }
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop, id: WindowId) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        match window.redraw(&mut self.shared) {
            Ok(FrameStatus::Drawn) if !self.first_frame => {
                self.first_frame = true;
                log::info!(
                    "first frame after {:.1} ms",
                    self.started.elapsed().as_secs_f64() * 1000.0
                );
                // Fallback fonts are scanned in the background from now on.
                window.fonts_mut().system_mut().prepare_fallback_scan();
            }
            Ok(_) => {}
            Err(RenderError::DeviceLost) => {
                self.error = Some(anyhow::anyhow!("the GPU device was lost"));
                event_loop.exit();
            }
            Err(e) => log::error!("drawing failed: {e}"),
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        if let StartCause::ResumeTimeReached { .. } = cause {
            let now = Instant::now();
            for window in self.windows.values_mut() {
                window.on_timer(now);
            }
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let Some(launch) = self.first_launch.take() else {
            return;
        };
        if let Err(e) = self.open_window(event_loop, &launch) {
            self.error = Some(e);
            event_loop.exit();
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Wake(pane) => {
                if let Some(window) = self.window_of(pane) {
                    window.on_wake(pane);
                }
            }
            UserEvent::Term(pane, events) => {
                if let Some(&id) = self.pane_windows.get(&pane)
                    && let Some(window) = self.windows.get_mut(&id)
                {
                    window.on_term_events(pane, events, &mut self.shared);
                }
            }
            UserEvent::SyncHold(pane, deadline) => {
                if let Some(window) = self.window_of(pane) {
                    window.on_sync_hold(pane, deadline);
                }
            }
            UserEvent::Exited(pane, status) => {
                let Some(&id) = self.pane_windows.get(&pane) else {
                    return;
                };
                self.pane_windows.remove(&pane);
                let Some(window) = self.windows.get_mut(&id) else {
                    return;
                };
                if window.on_pane_exited(pane, status, &mut self.shared) {
                    self.close_window(event_loop, id);
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if let WindowEvent::RedrawRequested = event {
            self.redraw(event_loop, id);
            return;
        }
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        if let Some(request) = window.handle_event(event, &mut self.shared) {
            self.request(event_loop, id, request);
        }
        // Panes closed by an action.
        if let Some(window) = self.windows.get_mut(&id) {
            for pane in window.take_closed() {
                self.pane_windows.remove(&pane);
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let next = self
            .windows
            .values_mut()
            .filter_map(|w| w.next_deadline(now))
            .min();
        event_loop.set_control_flow(match next {
            Some(deadline) => ControlFlow::WaitUntil(deadline),
            None => ControlFlow::Wait,
        });
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.windows.clear();
    }
}
