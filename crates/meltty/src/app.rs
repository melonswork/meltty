//! The application: the winit event loop, the windows, and the state they
//! share (configuration, renderer and glyph atlas, font index, clipboard).
//!
//! Threads (see `docs/ARCHITECTURE.md`): this main thread runs the event
//! loop, input, layout and painting. Each pane has a reader thread that
//! parses its output, a writer thread and a child waiter (`io.rs`,
//! `meltty-pty`); they reach the main thread through [`UserEvent`]s sent
//! with the event loop proxy. Idle, the loop waits with
//! [`ControlFlow::Wait`]; timers (cursor blink, synchronized update
//! deadlines) use [`ControlFlow::WaitUntil`] only while needed. The config
//! watcher thread sends reloaded configurations the same way.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use meltty_config::options::Page;
use meltty_config::watch::ConfigWatcher;
use meltty_config::{Appearance, Config, ConfigUpdate, LoadedConfig, Platform};
use meltty_font::FontIndex;
use meltty_pty::ExitStatus;
use meltty_render::{FrameStatus, RenderError, Renderer, RendererOptions, WindowSurface};
use meltty_term::TermEvent;
use parking_lot::Mutex;
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::WindowId;

use crate::actions::Request;
use crate::cli::Cli;
use crate::clipboard::Clipboard;
use crate::command_palette::recent::{self, RecentCommands};
use crate::config::{self, Changes, Settings};
use crate::hotkey::{self, Hotkey};
use crate::io::Notify;
use crate::menu::bar::{self, BarState};
use crate::menu::{MenuChoice, MenuCommand};
use crate::named_layouts;
use crate::notify::{Feedback, FeedbackSink, Notifier, Resolved};
use crate::pane::{PaneId, PaneLaunch};
use crate::passwords::{self, worker};
use crate::platform;
use crate::script::{self, Script, Step};
use crate::secure_input::SecureInput;
use crate::session::{self, Frame, Session, SessionFile, WindowSetup};
use crate::sessions::Current;
use crate::settings::view::Effect;
use crate::settings::window::SettingsWindow;
use crate::tabs::ChromeColors;
use crate::tabs::progress;
use crate::triggers;
use crate::window::TermWindow;
use crate::window::appearance;

mod palette_theme;
mod rearrange;
mod sessions;
mod settings_window;

use settings_window::ThemePreview;

/// Environment variable naming a PNG file that receives every frame
/// drawn (rendered again offscreen), for debugging and agents.
pub const DEBUG_FRAME_ENV: &str = "MELTTY_DEBUG_FRAME_PNG";

/// Attempts at moving the windows to a new GPU device after the old one
/// was lost, before meltty gives up and quits.
const GPU_RECOVERY_ATTEMPTS: u32 = 3;
/// The wait after a failed attempt, times the number of failures (a GPU
/// may take a moment to come back after a driver reset or resume).
const GPU_RECOVERY_DELAY: Duration = Duration::from_secs(1);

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
    /// The config file changed (the config watcher).
    Config(Box<ConfigUpdate>),
    /// A request from outside the windows (the macOS application menu),
    /// handled in the active window.
    Request(Request),
    /// A desktop notification was clicked or closed.
    Notification(Feedback),
    /// The global hotkey was pressed.
    Hotkey,
    /// The desktop's light or dark appearance (where winit does not
    /// report it).
    Appearance(Appearance),
    /// The password store answered the password manager with this ticket.
    Passwords(worker::Ticket, Box<worker::Reply>),
    /// The installed monospace font families, for the settings window.
    FontFamilies(Vec<String>),
    /// What the lookup with this ticket found out about (some of) the
    /// panes the jump-to-session picker of this window lists; a lookup
    /// sends what it finds in several parts.
    SessionDetails(WindowId, u64, Vec<(PaneId, crate::sessions::Details)>),
    /// Texts were forgotten in the paste history: the pickers open in
    /// other windows still show them.
    PasteHistoryForgotten,
    /// An item chosen in a native menu.
    Menu(MenuChoice),
    /// The scrollback a window asked for is written to a file to open in
    /// the pager (or could not be).
    Scrollback(WindowId, Result<Box<crate::scrollback::PagerTab>, String>),
}

/// Sends notification clicks and closes (from any thread) to the event
/// loop.
fn notification_sink(proxy: EventLoopProxy<UserEvent>) -> FeedbackSink {
    let proxy = Mutex::new(proxy);
    Arc::new(move |feedback| {
        let _ = proxy.lock().send_event(UserEvent::Notification(feedback));
    })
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
    /// Windows open without taking the keyboard focus (scripted runs, so
    /// typing in other apps does not land in them).
    pub background: bool,
    /// Desktop notifications.
    pub notifier: Notifier,
    /// Secure keyboard entry.
    pub secure_input: SecureInput,
    /// The commands run from the command palette last (kept in the
    /// state directory, except in scripted runs).
    pub recent_commands: RecentCommands,
    /// The system's light or dark appearance, which a theme with `mode =
    /// "system"` follows (dark until the system tells).
    pub appearance: Appearance,
    /// Terminal windows open (for the commands that pick a pane of any
    /// of them).
    pub windows: usize,
    /// The password manager's store on its thread, started when first
    /// used.
    passwords: Option<worker::StoreWorker>,
    proxy: EventLoopProxy<UserEvent>,
}

impl Shared {
    /// The password manager's store (see [`passwords::open_store`]), on a
    /// thread of its own that answers to the event loop.
    pub fn password_store(&mut self) -> &worker::StoreWorker {
        let background = self.background;
        let proxy = Mutex::new(self.proxy.clone());
        self.passwords.get_or_insert_with(|| {
            let sink: worker::Sink = Arc::new(move |ticket, reply| {
                let event = UserEvent::Passwords(ticket, Box::new(reply));
                let _ = proxy.lock().send_event(event);
            });
            worker::StoreWorker::spawn(passwords::open_store(background), sink)
        })
    }

    /// Something that sends events to the event loop from another
    /// thread.
    pub fn event_sender(&self) -> EventLoopProxy<UserEvent> {
        self.proxy.clone()
    }

    /// A [`Notify`] sending `pane`'s events to the event loop.
    pub fn notify(&self, pane: PaneId) -> Arc<dyn Notify> {
        Arc::new(ProxyNotify {
            proxy: self.proxy.clone(),
            pane,
        })
    }

    /// Forget `text` in the paste history, in the pickers of the other
    /// windows too.
    pub fn forget_paste(&mut self, text: &str) {
        self.clipboard.forget_paste(text);
        let _ = self.proxy.send_event(UserEvent::PasteHistoryForgotten);
    }

    /// Forget the whole paste history, in the pickers of the other
    /// windows too.
    pub fn clear_paste_history(&mut self) {
        self.clipboard.clear_history();
        let _ = self.proxy.send_event(UserEvent::PasteHistoryForgotten);
    }
}

/// The application state driven by the event loop.
pub struct App {
    shared: Shared,
    windows: HashMap<WindowId, TermWindow>,
    /// The windows in the order they were opened.
    order: Vec<WindowId>,
    /// The window that had focus last (or was opened last).
    active_window: Option<WindowId>,
    /// `MELTTY_DEBUG_ACTIONS`.
    script: Script,
    /// What the first window runs (`-e`, `--working-directory`).
    first_launch: Option<PaneLaunch>,
    /// `--layout NAME`: the named layout opened instead of the first
    /// window.
    first_layout: Option<String>,
    /// The saved session may be opened instead of the first window (no
    /// `-e`, `-d`, `--layout` or `--no-restore`).
    restore: bool,
    /// Where the session is saved; `None` without a home directory, while
    /// another meltty process has the session, and in scripted runs
    /// unless `MELTTY_SESSION_FILE` names a file.
    session: Option<SessionFile>,
    started: Instant,
    first_frame: bool,
    error: Option<anyhow::Error>,
    /// Watches the config file while the app runs.
    _watcher: Option<ConfigWatcher>,
    /// The progress of all windows on the Dock tile.
    dock: platform::Dock,
    /// Whether meltty is in front, for the hotkey.
    focus: hotkey::Focus,
    /// The global hotkey (`hotkey`), once one is configured.
    hotkey: Option<Hotkey>,
    /// Global hotkeys work here (not on Wayland); known once running.
    hotkeys_supported: bool,
    /// Failed attempts at replacing a lost GPU device.
    gpu_failures: u32,
    /// When to try replacing the lost GPU device again.
    gpu_retry: Option<Instant>,
    /// When the menu bar's state is next gathered (macOS).
    bar_refresh: bar::Refresh,
    /// Problems in the config file found at startup, for the first window.
    config_notice: Option<String>,
    /// The settings window, while open.
    settings: Option<SettingsWindow>,
    /// `MELTTY_DEBUG_ACTIONS` steps go to the settings window (opened or
    /// focused last).
    script_settings: bool,
    /// A theme the terminal windows preview from the settings window.
    preview: ThemePreview,
    /// The theme the command palette's theme list shows in every window.
    palette_theme: Option<palette_theme::PaletteTheme>,
    /// The desktop's light or dark appearance where winit does not report
    /// it (Linux).
    appearance_watcher: platform::AppearanceWatcher,
}

/// How long the first window waits for the desktop's appearance (Linux),
/// so that it does not open in the wrong theme.
const INITIAL_APPEARANCE_WAIT: Duration = Duration::from_millis(150);

/// Run the GUI until the last window closes. `started` is when the
/// process started, for the time-to-first-frame log line.
///
/// The configuration is loaded here, after the config watcher started, so
/// an edit made during startup is not missed.
pub fn run(cli: &Cli, started: Instant) -> anyhow::Result<()> {
    let script = debug_script();
    let background = !script.is_empty();
    let mut builder = EventLoop::<UserEvent>::with_user_event();
    platform::event_loop(&mut builder, background);
    let event_loop = builder.build().map_err(platform::event_loop_error)?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let path = meltty_config::config_path(cli.config.as_deref());
    let watcher = path.as_ref().and_then(|path| {
        let proxy = event_loop.create_proxy();
        let on_change = move |update| {
            let _ = proxy.send_event(UserEvent::Config(Box::new(update)));
        };
        ConfigWatcher::spawn(path, Platform::current(), on_change)
            .inspect_err(|e| log::warn!("not watching the config file: {e}"))
            .ok()
    });
    let appearance_watcher = {
        let proxy = event_loop.create_proxy();
        platform::AppearanceWatcher::spawn(move |appearance| {
            let _ = proxy.send_event(UserEvent::Appearance(appearance));
        })
    };
    let (settings, config_notice) = config::load_from(path, cli.config.is_some());
    triggers::install(&settings.config);
    log::info!(
        "meltty {} (config {:?}, theme {}, font {} {} pt)",
        env!("CARGO_PKG_VERSION"),
        settings.path,
        settings.config.theme,
        settings.config.font.family,
        settings.config.font.size,
    );
    let debug_frame = std::env::var_os(DEBUG_FRAME_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let launch = PaneLaunch::from_cli(
        cli.command.clone(),
        cli.working_directory.clone(),
        &settings.config,
    );
    let restore = cli.command.is_none()
        && cli.working_directory.is_none()
        && cli.layout.is_none()
        && !cli.no_restore;
    let session = session_file(background, settings.path.as_deref())
        .and_then(|path| SessionFile::claim(path, Instant::now()));
    let mut app = App {
        shared: Shared {
            settings,
            renderer: None,
            font_index: None,
            clipboard: Clipboard::from_env(),
            debug_frame,
            background,
            notifier: Notifier::new(notification_sink(event_loop.create_proxy())),
            secure_input: SecureInput::default(),
            recent_commands: RecentCommands::in_file(recent::default_path(background)),
            appearance: Appearance::Dark,
            windows: 0,
            passwords: None,
            proxy: event_loop.create_proxy(),
        },
        windows: HashMap::new(),
        order: Vec::new(),
        active_window: None,
        script,
        first_launch: Some(launch),
        first_layout: cli.layout.clone(),
        restore,
        session,
        started,
        first_frame: false,
        error: None,
        _watcher: watcher,
        dock: platform::Dock::new(),
        focus: hotkey::Focus::new(platform::HOTKEY_FOCUS_GRACE),
        hotkey: None,
        hotkeys_supported: false,
        gpu_failures: 0,
        gpu_retry: None,
        bar_refresh: bar::Refresh::new(),
        config_notice,
        appearance_watcher,
        settings: None,
        script_settings: false,
        preview: ThemePreview::default(),
        palette_theme: None,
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
        setup: WindowSetup,
    ) -> anyhow::Result<WindowId> {
        let window = TermWindow::open(event_loop, &mut self.shared, setup)?;
        let id = window.id();
        self.active_window = Some(id);
        self.order.push(id);
        self.windows.insert(id, window);
        self.shared.windows = self.windows.len();
        Ok(id)
    }

    /// Move `pane` out of window `from` into a new window at `at` (see
    /// `window/move_pane.rs`). Nothing changes when it is that window's
    /// only pane or the new window does not open.
    fn move_pane_to_new_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        from: WindowId,
        pane: PaneId,
        at: Option<(i32, i32)>,
    ) {
        if !self
            .windows
            .get(&from)
            .is_some_and(|w| w.can_give_pane(pane))
        {
            return;
        }
        let frame = at.map(|position| Frame {
            position: Some(position),
            ..Frame::default()
        });
        let to = match self.open_window(event_loop, WindowSetup::for_pane(pane, frame)) {
            Ok(id) => id,
            Err(e) => {
                log::error!("cannot open a window for {pane}: {e:#}");
                return;
            }
        };
        let moved = self.windows.get_mut(&from).and_then(|w| w.take_pane(pane));
        match (moved, self.windows.get_mut(&to)) {
            (Some(moved), Some(window)) => window.adopt_pane(moved, &self.shared),
            // Invariant: checked above; an empty window would only show
            // nothing.
            _ => self.close_window(event_loop, to),
        }
    }

    /// Move the active tab of window `from` with its panes into a new
    /// window (`move_tab_to_new_window`). Nothing changes when it is that
    /// window's only tab or the new window does not open.
    fn move_tab_to_new_window(&mut self, event_loop: &ActiveEventLoop, from: WindowId) {
        let Some((tab, name)) = self.windows.get(&from).and_then(TermWindow::tab_to_give) else {
            return;
        };
        let to = match self.open_window(event_loop, WindowSetup::for_tab(tab, name)) {
            Ok(id) => id,
            Err(e) => {
                log::error!("cannot open a window for the tab: {e:#}");
                return;
            }
        };
        let moved = self.windows.get_mut(&from).and_then(TermWindow::take_tab);
        match (moved, self.windows.get_mut(&to)) {
            (Some(panes), Some(window)) => {
                for pane in panes {
                    window.adopt_pane(pane, &self.shared);
                }
            }
            // Invariant: checked above; an empty window would only show
            // nothing.
            _ => self.close_window(event_loop, to),
        }
    }

    /// Close window `id`; meltty quits with its last window. The session
    /// keeps the last window when it was closed with its panes (as
    /// quitting does), not when its last pane closed or exited.
    fn close_window(&mut self, event_loop: &ActiveEventLoop, id: WindowId) {
        if self.windows.len() == 1 {
            match self.windows.get(&id) {
                Some(window) if window.has_panes() => self.save_session(),
                Some(_) => self.save_session_of(&Session::new(Vec::new())),
                None => {}
            }
        }
        if let Some(window) = self.windows.remove(&id) {
            log::debug!("window closed after {} frames", window.frames());
            // Dropping the panes hangs up their programs.
            drop(window);
        }
        self.order.retain(|&other| other != id);
        self.shared.windows = self.windows.len();
        if self.windows.is_empty() {
            event_loop.exit();
        } else if let Some(session) = &mut self.session {
            session.changed(Instant::now());
        }
    }

    /// Open the windows of the layout `name`, the first one on top; its
    /// panes without a `cwd` start in `cwd`. Returns how many opened, or
    /// what is wrong.
    fn open_layout(
        &mut self,
        event_loop: &ActiveEventLoop,
        name: &str,
        cwd: Option<&Path>,
    ) -> Result<usize, String> {
        let config = &self.shared.settings.config;
        let Some(layout) = config.layouts.get(name) else {
            return Err(named_layouts::unknown(name, config));
        };
        let mut setups = named_layouts::window_setups(layout, &config.colors);
        let mut opened = 0;
        for mut setup in setups.drain(..).rev() {
            for (_, launch) in &mut setup.launches {
                if launch.cwd.is_none() {
                    launch.cwd = cwd.map(Path::to_path_buf);
                }
            }
            match self.open_window(event_loop, setup) {
                Ok(_) => opened += 1,
                Err(e) => log::error!("layout {name}: cannot open a window: {e:#}"),
            }
        }
        log::info!("layout {name}: opened {opened} windows");
        match opened {
            0 => Err(format!("layout \"{name}\": no window could open")),
            n => Ok(n),
        }
    }

    /// Save window `id` as the layout `name` in the config file (one of
    /// that name is replaced) and load the file again; says how it went
    /// in the window.
    fn save_layout(&mut self, id: WindowId, name: &str) {
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        let home = meltty_config::path::home_dir();
        let layout = window.as_layout(&self.shared.settings.config.colors);
        let table = match layout.to_toml(home.as_deref()) {
            Ok(table) => table,
            Err(e) => {
                // It would not load back: nothing is written.
                log::warn!("layout {name} not saved: {e}");
                if let Some(window) = self.windows.get_mut(&id) {
                    window.show_notice(format!("Layout not saved: {e}"));
                }
                return;
            }
        };
        let Some(path) = self.shared.settings.path.clone() else {
            self.show_config_notice(Some("Layout not saved: no config file location".into()));
            return;
        };
        let file = path.file_name().map(|f| f.to_string_lossy().into_owned());
        let file = file.unwrap_or_default();
        let mut written = true;
        let edit = |e: &mut meltty_config::edit::ConfigEditor| written = e.set_layout(name, &table);
        match meltty_config::edit::edit_config_file(&path, edit) {
            Ok(_) if !written => {
                log::warn!("layout {name} not saved: `layouts` is not a table");
                if let Some(window) = self.windows.get_mut(&id) {
                    let text = format!("Layout not saved: `layouts` in {file} is not a table");
                    window.show_notice(text);
                }
            }
            Ok(_) => {
                log::info!("layout {name} saved to {}", path.display());
                let update = meltty_config::load(&path);
                // Problems in the file stay what the window says.
                let clean = update
                    .as_ref()
                    .is_ok_and(|loaded| config::problems_notice(loaded, &path).is_none());
                self.reload_config(update);
                if let Some(window) = self.windows.get_mut(&id).filter(|_| clean) {
                    window.show_notice(format!("Saved the layout “{name}” in {file}"));
                }
            }
            Err(e) => {
                log::error!("cannot save the layout {name}: {e}");
                self.show_config_notice(Some(format!("Layout not saved: {e}")));
            }
        }
    }

    /// Open the windows of the saved session, if restoring is on and
    /// there is one. Returns whether a window opened.
    fn restore_session(&mut self, event_loop: &ActiveEventLoop) -> bool {
        if !self.restore || !self.shared.settings.config.window.restore_session {
            return false;
        }
        let Some(saved) = self.session.as_ref().and_then(|s| session::load(s.path())) else {
            return false;
        };
        let mut opened = 0;
        // The active window is saved first and opened last, on top.
        for state in saved.windows.iter().rev() {
            let Some(setup) = WindowSetup::restore(state) else {
                continue;
            };
            match self.open_window(event_loop, setup) {
                Ok(_) => opened += 1,
                Err(e) => log::error!("session: cannot open a saved window: {e:#}"),
            }
        }
        log::info!("session: restored {opened} windows");
        opened > 0
    }

    /// The open windows as the session saves them, the active one first.
    fn session_now(&self) -> Session {
        let mut ids: Vec<WindowId> = self
            .order
            .iter()
            .copied()
            .filter(|id| self.windows.contains_key(id))
            .collect();
        if let Some(i) = ids.iter().position(|&id| Some(id) == self.active_window) {
            let active = ids.remove(i);
            ids.insert(0, active);
        }
        let windows = ids
            .iter()
            .filter_map(|id| self.windows.get(id))
            .map(TermWindow::session_state)
            .collect();
        Session::new(windows)
    }

    /// Save the open windows (`window.restore_session`).
    fn save_session(&mut self) {
        if self.session.is_some() {
            let session = self.session_now();
            self.save_session_of(&session);
        }
    }

    fn save_session_of(&mut self, session: &Session) {
        if !self.shared.settings.config.window.restore_session {
            return;
        }
        if let Some(file) = &mut self.session {
            file.save(session, Instant::now());
        }
    }

    /// Save the session when it changed a moment ago or it is time anyway.
    /// Returns when to look again.
    fn session_timer(&mut self, now: Instant) -> Option<Instant> {
        if !self.shared.settings.config.window.restore_session || self.windows.is_empty() {
            return None;
        }
        let mut changed = false;
        for window in self.windows.values_mut() {
            changed |= window.take_layout_changed();
        }
        let file = self.session.as_mut()?;
        if changed {
            file.changed(now);
        }
        if file.is_due(now) {
            self.save_session();
        }
        self.session.as_ref().map(SessionFile::deadline)
    }

    /// Show the progress of all windows on the Dock tile (`tabs.show_progress`).
    fn update_dock(&mut self) {
        let config = &self.shared.settings.config;
        let all = progress::aggregate(self.windows.values().filter_map(TermWindow::progress));
        let bar = all
            .filter(|_| config.tabs.show_progress)
            .map(|p| progress::still(p, &ChromeColors::new(config)));
        self.dock.show(bar);
    }

    /// Tell the user in the active window, once, that copy and paste only
    /// work within meltty (the system clipboard could not be opened).
    fn show_clipboard_notice(&mut self) {
        let Some(notice) = self.shared.clipboard.take_notice() else {
            return;
        };
        let active = self
            .active_window
            .filter(|id| self.windows.contains_key(id))
            .or_else(|| self.windows.keys().next().copied());
        match active.and_then(|id| self.windows.get_mut(&id)) {
            Some(window) => window.show_notice(notice),
            None => log::info!("{notice}"),
        }
    }

    /// Ask in `window` before `request` ends programs running in it (or,
    /// for `all`, in any window). Returns whether it asked.
    fn ask_before(&mut self, window: WindowId, request: Request, all: bool) -> bool {
        let busy: Vec<String> = if all {
            self.windows
                .values()
                .flat_map(TermWindow::busy_programs_in_window)
                .collect()
        } else {
            self.windows
                .get(&window)
                .map(TermWindow::busy_programs_in_window)
                .unwrap_or_default()
        };
        match self.windows.get_mut(&window) {
            Some(target) => target.ask_before_request(request, &busy, &self.shared),
            None => false,
        }
    }

    /// Register the configured hotkey (the first time one is configured,
    /// set up the hotkey machinery).
    fn sync_hotkey(&mut self) {
        let combo = &self.shared.settings.config.hotkey;
        if !combo.is_empty() && !self.hotkeys_supported {
            log::warn!(
                "hotkey {combo}: not registered on Wayland (no key grabs; meltty does not use the GlobalShortcuts portal)"
            );
            return;
        }
        if self.hotkey.is_none() && !combo.is_empty() {
            let proxy = Mutex::new(self.shared.proxy.clone());
            self.hotkey = Hotkey::new(move || {
                let _ = proxy.lock().send_event(UserEvent::Hotkey);
            });
        }
        if let Some(hotkey) = &mut self.hotkey {
            hotkey.set(combo);
        }
    }

    /// The hotkey: hide meltty if it has the focus, else bring it to the
    /// front.
    fn hotkey_pressed(&mut self) {
        if self.focus.hides(Instant::now()) {
            self.focus.hidden();
            if !platform::hide_application() {
                for window in self.windows.values() {
                    window.set_visible(false);
                }
            }
            return;
        }
        platform::show_application();
        for window in self.windows.values() {
            window.set_visible(true);
        }
        let active = self.active_window.and_then(|id| self.windows.get(&id));
        if let Some(window) = active.or_else(|| self.windows.values().next()) {
            window.focus();
        }
    }

    /// A notification was clicked or closed: tell the pane's window.
    fn notification_feedback(&mut self, feedback: Feedback) {
        let Some(Resolved { pane, notification }) = self.shared.notifier.feedback(feedback) else {
            return;
        };
        let Some(window) = self.window_of(pane) else {
            return;
        };
        match feedback {
            Feedback::Activated { button, .. } => {
                window.notification_clicked(pane, &notification, button);
            }
            Feedback::Closed { .. } => window.notification_closed(pane, &notification),
        }
    }

    /// The window showing `pane`. There are few windows, and pane events
    /// are coalesced, so a search is cheaper than keeping a registry in
    /// sync with every split and close.
    fn window_of(&mut self, pane: PaneId) -> Option<&mut TermWindow> {
        self.windows.values_mut().find(|w| w.has_pane(pane))
    }

    /// An item chosen in a native menu: a context menu's for its pane, a
    /// menu bar item's for the window in front.
    fn menu_choice(&mut self, event_loop: &ActiveEventLoop, choice: MenuChoice) {
        let (window, pane, command) = match choice {
            MenuChoice::Context {
                window,
                pane,
                command,
            } => (Some(window), Some(pane), command),
            MenuChoice::Bar(MenuCommand::Action(action)) if self.settings_in_front() => {
                self.settings_action(event_loop, &action);
                return;
            }
            // Terminal State ▸ is about the terminal window in front: it
            // comes to the front to show what changed.
            MenuChoice::Bar(command @ MenuCommand::Mode(_)) if self.settings_in_front() => {
                let front = self.front_window();
                if let Some(window) = front.and_then(|id| self.windows.get(&id))
                    && !self.shared.background
                {
                    window.focus();
                }
                (front, None, command)
            }
            MenuChoice::Bar(command) => (self.front_window(), None, command),
        };
        let Some(window) = window.filter(|id| self.windows.contains_key(id)) else {
            if command == MenuCommand::Action(meltty_config::Action::Quit) {
                event_loop.exit();
            }
            return;
        };
        let request = self
            .windows
            .get_mut(&window)
            .and_then(|w| w.run_menu_command(pane, command, &mut self.shared));
        if let Some(request) = request {
            self.request(event_loop, window, request);
        }
    }

    /// What the menu bar shows: the window in front.
    fn bar_state(&self) -> BarState {
        let window = self.front_window().and_then(|id| self.windows.get(&id));
        let mut state = match window {
            Some(window) => window.bar_state(&self.shared),
            None => BarState {
                secure_input: self.shared.secure_input.is_on(),
                ..BarState::default()
            },
        };
        state.settings = self.settings_in_front();
        state
    }

    /// The window in front (the active one, else any).
    fn front_window(&self) -> Option<WindowId> {
        self.active_window
            .filter(|id| self.windows.contains_key(id))
            .or_else(|| self.windows.keys().next().copied())
    }

    fn request(&mut self, event_loop: &ActiveEventLoop, window: WindowId, request: Request) {
        match request {
            Request::CloseWindow => {
                if !self.ask_before(window, request, false) {
                    self.close_window(event_loop, window);
                }
            }
            Request::Quit => {
                if !self.ask_before(window, request, true) {
                    self.save_session();
                    self.windows.clear();
                    event_loop.exit();
                }
            }
            Request::NewWindow => {
                let launch = self
                    .windows
                    .get(&window)
                    .map(|w| w.new_pane_launch(&self.shared.settings.config))
                    .unwrap_or_default();
                if let Err(e) = self.open_window(event_loop, WindowSetup::new(launch)) {
                    log::error!("cannot open a window: {e:#}");
                }
            }
            Request::Hide => {
                platform::hide_application();
            }
            Request::HideOthers => platform::hide_other_applications(),
            Request::OpenConfigFile => self.open_config_file(),
            Request::OpenSettings => self.open_settings(event_loop),
            Request::OpenKeybindings => self.open_settings_page(event_loop, Page::Keybindings),
            Request::ToggleSecureInput => {
                let on = self.shared.secure_input.toggle();
                for window in self.windows.values_mut() {
                    window.set_secure_mark(on);
                }
            }
            Request::SaveTheme(name) => self.save_palette_theme(&name),
            Request::SaveLayout(name) => self.save_layout(window, &name),
            Request::OpenLayout { name, cwd } => {
                if let Err(problem) = self.open_layout(event_loop, &name, cwd.as_deref()) {
                    log::error!("{problem}");
                    self.show_config_notice(Some(problem));
                }
            }
            Request::JumpToSession => self.jump_to_session(window),
            Request::FocusPane(pane) => self.focus_pane(pane),
            Request::SwapPaneWith => self.pick_pane_to_swap(window),
            Request::SwapPanes(pane) => self.swap_panes(window, pane),
            Request::MovePaneTo => self.pick_pane_to_move_to(window),
            Request::MovePaneBeside(pane) => self.move_pane_beside(event_loop, window, pane),
            Request::MovePaneToNewWindow { pane, at, pointer } => {
                let beside = pointer.and_then(|p| self.pane_at_other_window(window, p));
                match beside {
                    Some(target) => self.move_pane_beside_of(event_loop, window, pane, target),
                    None => self.move_pane_to_new_window(event_loop, window, pane, at),
                }
            }
            Request::MoveTabToNewWindow => self.move_tab_to_new_window(event_loop, window),
            Request::FindInAllPanes => self.find_in_all_panes(window),
            Request::GoToMatch { pane, found } => {
                let shared = &mut self.shared;
                if let Some(target) = self.windows.values_mut().find(|w| w.has_pane(pane)) {
                    target.go_to_match(pane, found, shared);
                    // Scripted runs leave the keyboard focus where it is.
                    if target.id() != window && !shared.background {
                        target.focus();
                    }
                }
            }
            Request::ReloadConfig => match self.shared.settings.path.clone() {
                Some(path) => self.reload_config(meltty_config::load(&path)),
                None => log::warn!("no config file location (no home directory)"),
            },
        }
    }

    /// Open find in all panes in `window`, or close it there. It offers
    /// every pane of every window: this window's current tab first (its
    /// focused pane first), then its other tabs, then the other windows
    /// in the order they were opened, numbered when there are several. It
    /// closes in the other windows.
    fn find_in_all_panes(&mut self, window: WindowId) {
        let Some(searching) = self.windows.get_mut(&window) else {
            return;
        };
        if searching.close_find_all() {
            return;
        }
        let focused = searching.focused_pane().map(crate::pane::Pane::id);
        let several = self.order.len() > 1;
        let mut candidates = Vec::new();
        let mut count = 0;
        for &id in &self.order {
            let Some(w) = self.windows.get_mut(&id) else {
                continue;
            };
            // Numbered as the session picker numbers them.
            count += 1;
            if id != window {
                w.close_find_all();
            }
            candidates.extend(w.find_candidates(several.then_some(count), id == window));
        }
        // As jump to session lists them, the focused pane first.
        crate::sessions::by_recent_focus(&mut candidates, focused, Current::First, |c| {
            (c.target.pane, c.focused_at)
        });
        if let Some(searching) = self.windows.get_mut(&window) {
            searching.open_find_all(candidates, &self.shared);
        }
    }

    /// Apply a reloaded configuration to every window. A file that cannot
    /// be read or parsed keeps the configuration in effect; invalid values
    /// fall back to their defaults, as at startup. Problems are shown in
    /// the active window too.
    fn reload_config(&mut self, update: ConfigUpdate) {
        let loaded = match update {
            Ok(loaded) => loaded,
            Err(e) => {
                log::error!("{e}; keeping the configuration in effect");
                self.show_config_notice(Some(config::error_notice(&e, "not applied")));
                // The settings window shows the error and stops writing.
                if let Some(settings) = &mut self.settings {
                    settings.reread(self.preview.in_effect(&self.shared.settings.config));
                }
                return;
            }
        };
        self.apply_config(loaded);
    }

    /// Show a problem with the config file in the active window, or take
    /// down what an earlier load showed (`None`: no problems now). Other
    /// notices stay.
    fn show_config_notice(&mut self, notice: Option<String>) {
        let active = self
            .active_window
            .filter(|id| self.windows.contains_key(id))
            .or_else(|| self.windows.keys().next().copied());
        for (id, window) in &mut self.windows {
            match &notice {
                Some(text) if Some(*id) == active => window.show_config_notice(text.clone()),
                _ => window.hide_config_notice(),
            }
        }
    }

    fn apply_config(&mut self, loaded: LoadedConfig) {
        // What is loaded replaces a preview (a theme list open in the
        // palette previews its theme again, over it).
        self.preview.end();
        self.palette_theme = None;
        if let Some(path) = &self.shared.settings.path {
            config::report(&loaded, path);
            let notice = config::problems_notice(&loaded, path);
            self.show_config_notice(notice);
        }
        let mut config = loaded.config;
        config.set_system_appearance(self.shared.appearance);
        log::info!("configuration reloaded");
        self.replace_config(config);
    }

    /// The system appearance is now `appearance`: switch the theme where
    /// it follows the system.
    fn set_system_appearance(&mut self, appearance: Appearance) {
        if appearance == self.shared.appearance {
            return;
        }
        log::info!("system appearance: {}", appearance.name());
        self.shared.appearance = appearance;
        // A theme preview goes back to the colours of this appearance.
        self.preview.set_system_appearance(appearance);
        let config = &self.shared.settings.config;
        if config.theme.follows_system() {
            let mut config = config.clone();
            config.set_system_appearance(appearance);
            self.replace_config(config);
        }
        // Last: while a theme is previewed, the configuration in effect is
        // the one under the preview, not the one the windows show. The
        // preview goes on, against the new appearance.
        let Some(settings) = &mut self.settings else {
            return;
        };
        let in_effect = self.preview.in_effect(&self.shared.settings.config);
        if let Some(Effect::Preview(config)) = settings.set_system_appearance(appearance, in_effect)
        {
            self.preview_config(config.map(|c| *c));
        }
    }

    /// Put `config` in effect in every window.
    fn replace_config(&mut self, config: Config) {
        let old = std::mem::replace(&mut self.shared.settings.config, config);
        if old.triggers != self.shared.settings.config.triggers {
            triggers::install(&self.shared.settings.config);
        }
        if old.hotkey != self.shared.settings.config.hotkey {
            self.sync_hotkey();
        }
        if old.keybindings != self.shared.settings.config.keybindings {
            platform::set_menu_keys(&self.shared.settings.config.keybindings);
        }
        let changes = Changes::between(&old, &self.shared.settings.config);
        log::info!("configuration changes: {changes:?}");
        for window in self.windows.values_mut() {
            window.apply_config(&old, changes, &mut self.shared);
        }
        if let Some(settings) = &mut self.settings {
            settings.refresh(&self.shared.settings.config, self.shared.appearance);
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

    /// Run the `MELTTY_DEBUG_ACTIONS` steps that are due in the active
    /// window.
    fn run_script(&mut self, event_loop: &ActiveEventLoop, now: Instant) {
        while let Some(step) = self.script.due(now) {
            self.bar_refresh.changed();
            if let Step::Appearance(appearance) = step {
                log::info!("{}: {step:?}", script::DEBUG_ACTIONS_ENV);
                self.set_system_appearance(appearance);
                continue;
            }
            if let Step::Menu(path) = &step {
                log::info!("{}: {step:?}", script::DEBUG_ACTIONS_ENV);
                self.choose_menu_bar_item(event_loop, path);
                continue;
            }
            if self.script_settings && self.settings.is_some() {
                log::info!("{} (settings): {step:?}", script::DEBUG_ACTIONS_ENV);
                self.settings_step(event_loop, step);
                continue;
            }
            let id = self
                .active_window
                .filter(|id| self.windows.contains_key(id))
                .or_else(|| self.windows.keys().next().copied());
            let Some(id) = id else {
                return;
            };
            log::info!("{}: {step:?}", script::DEBUG_ACTIONS_ENV);
            let Some(window) = self.windows.get_mut(&id) else {
                return;
            };
            let request = match step {
                Step::Action(action) => window.perform(&action, &mut self.shared),
                Step::Mouse(mouse) => window.simulate_mouse(mouse, &mut self.shared),
                Step::Key(combo) => {
                    window.simulate_key(&script::key_event(combo), &mut self.shared)
                }
                Step::Type(text) => {
                    window.simulate_text(text, &mut self.shared);
                    None
                }
                Step::Modifiers(mods) => {
                    window.simulate_modifiers(mods, &self.shared);
                    None
                }
                Step::Drop(path) => {
                    window.handle_event(WindowEvent::DroppedFile(path), &mut self.shared)
                }
                Step::Sleep(_) | Step::Appearance(_) | Step::Menu(_) => None,
            };
            if let Some(request) = request {
                self.request(event_loop, id, request);
            }
        }
    }

    /// Choose the menu bar item at `path` (titles, `/` between) as a
    /// click would: the native menu bar's, else the menu button's.
    fn choose_menu_bar_item(&mut self, event_loop: &ActiveEventLoop, path: &str) {
        let titles: Vec<&str> = path.split('/').map(str::trim).collect();
        let found = match platform::choose_menu_bar_item(&titles) {
            Some(found) => found,
            None => {
                let Some(id) = self.front_window() else {
                    return;
                };
                let Some(window) = self.windows.get_mut(&id) else {
                    return;
                };
                match window.choose_menu_item(&titles, &mut self.shared) {
                    Some(request) => {
                        if let Some(request) = request {
                            self.request(event_loop, id, request);
                        }
                        true
                    }
                    None => false,
                }
            }
        };
        if !found {
            log::warn!("menu bar: no item {path:?}");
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
                self.script.start(Instant::now());
            }
            Ok(_) => {}
            Err(RenderError::DeviceLost) => {
                // Unless an attempt is already scheduled.
                if self.gpu_retry.is_none() {
                    self.recover_gpu(event_loop);
                }
            }
            Err(e) => log::error!("drawing failed: {e}"),
        }
    }

    /// The GPU device was lost (a driver reset, the GPU removed, some
    /// drivers after sleep): move every window to a new device and draw
    /// them again, keeping the panes and their programs. Quits only when
    /// that keeps failing.
    fn recover_gpu(&mut self, event_loop: &ActiveEventLoop) {
        self.gpu_retry = None;
        let Some(renderer) = self.shared.renderer.as_mut() else {
            return;
        };
        let options =
            RendererOptions::default().with_display_handle(event_loop.owned_display_handle());
        let mut surfaces: Vec<&mut WindowSurface> = self
            .windows
            .values_mut()
            .map(TermWindow::surface_mut)
            .chain(self.settings.as_mut().map(SettingsWindow::surface_mut))
            .collect();
        match renderer.recover(options, &mut surfaces) {
            Ok(()) => {
                self.gpu_failures = 0;
                let info = renderer.adapter_info();
                log::warn!(
                    "the GPU device was lost; drawing with {} ({:?}) again",
                    info.name,
                    info.backend
                );
                for window in self.windows.values() {
                    window.request_redraw();
                }
                if let Some(settings) = &self.settings {
                    settings.request_redraw();
                }
            }
            Err(e) => {
                self.gpu_failures += 1;
                if self.gpu_failures >= GPU_RECOVERY_ATTEMPTS {
                    self.error = Some(anyhow::anyhow!(
                        "the GPU device was lost and could not be replaced: {e}"
                    ));
                    event_loop.exit();
                } else {
                    log::error!("the GPU device was lost and could not be replaced yet: {e}");
                    self.gpu_retry = Some(Instant::now() + GPU_RECOVERY_DELAY * self.gpu_failures);
                }
            }
        }
    }
}

/// Where to save the session of meltty with the config file `config`: in
/// scripted runs (`background`) only a file named by
/// `MELTTY_SESSION_FILE`, so they never touch the user's.
fn session_file(background: bool, config: Option<&std::path::Path>) -> Option<PathBuf> {
    let named = std::env::var_os(session::SESSION_FILE_ENV).is_some_and(|v| !v.is_empty());
    if background && !named {
        log::info!(
            "session: not saved or restored in scripted runs without {}",
            session::SESSION_FILE_ENV
        );
        return None;
    }
    session::session_path(config)
}

/// The script in `MELTTY_DEBUG_ACTIONS`, if any.
fn debug_script() -> Script {
    let Some(text) = std::env::var_os(script::DEBUG_ACTIONS_ENV) else {
        return Script::default();
    };
    match script::parse(&text.to_string_lossy()) {
        Ok(steps) => Script::new(steps),
        Err(e) => {
            log::error!("{}: {e}", script::DEBUG_ACTIONS_ENV);
            Script::default()
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        if let StartCause::Init = cause {
            platform::install_menu_bar(&self.shared.settings.config.keybindings);
            let proxy = Mutex::new(self.shared.proxy.clone());
            platform::on_menu_choice(Box::new(move |choice| {
                let _ = proxy.lock().send_event(UserEvent::Menu(choice));
            }));
            self.hotkeys_supported = platform::global_hotkeys(event_loop);
            self.sync_hotkey();
            if !platform::file_drops(event_loop) {
                log::info!(
                    "dropping files on windows does not work on Wayland; \
                     it does under XWayland (start meltty with WAYLAND_DISPLAY= )"
                );
            }
        }
        if let StartCause::ResumeTimeReached { .. } = cause {
            let now = Instant::now();
            if self.gpu_retry.is_some_and(|t| t <= now) {
                self.recover_gpu(event_loop);
            }
            let shared = &mut self.shared;
            for window in self.windows.values_mut() {
                window.on_timer(now, shared);
            }
            self.run_script(event_loop, now);
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let Some(launch) = self.first_launch.take() else {
            return;
        };
        // Before the first window, so that it opens in the right colours.
        let system = event_loop
            .system_theme()
            .map(appearance::of_theme)
            .or_else(|| self.appearance_watcher.initial(INITIAL_APPEARANCE_WAIT));
        if let Some(system) = system {
            self.shared.appearance = system;
        }
        let appearance = self.shared.appearance;
        self.shared
            .settings
            .config
            .set_system_appearance(appearance);
        let mut layout_notice = None;
        let opened = match self.first_layout.take() {
            Some(name) => match self.open_layout(event_loop, &name, launch.cwd.as_deref()) {
                Ok(_) => true,
                Err(problem) => {
                    log::error!("{problem}");
                    layout_notice = Some(problem);
                    false
                }
            },
            None => self.restore_session(event_loop),
        };
        if !opened && let Err(e) = self.open_window(event_loop, WindowSetup::new(launch)) {
            self.error = Some(e);
            event_loop.exit();
            return;
        }
        // The layout's problem first, then the config file's, which may
        // be why it is not there.
        let notice = match (layout_notice, self.config_notice.take()) {
            (Some(layout), Some(config)) => Some(format!("{layout}; {config}")),
            (layout, config) => layout.or(config),
        };
        if notice.is_some() {
            self.show_config_notice(notice);
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Wake(_) | UserEvent::SyncHold(..) => self.bar_refresh.output(Instant::now()),
            _ => self.bar_refresh.changed(),
        }
        match event {
            UserEvent::Wake(pane) => {
                let shared = &mut self.shared;
                if let Some(window) = self.windows.values_mut().find(|w| w.has_pane(pane)) {
                    window.on_wake(pane, shared);
                }
            }
            UserEvent::Term(pane, events) => {
                let shared = &mut self.shared;
                if let Some(window) = self.windows.values_mut().find(|w| w.has_pane(pane)) {
                    window.on_term_events(pane, events, shared);
                }
            }
            UserEvent::SyncHold(pane, deadline) => {
                if let Some(window) = self.window_of(pane) {
                    window.on_sync_hold(pane, deadline);
                }
            }
            UserEvent::Exited(pane, status) => {
                let Some(window) = self.window_of(pane) else {
                    return;
                };
                if window.on_pane_exited(pane, status) {
                    let id = window.id();
                    self.close_window(event_loop, id);
                }
            }
            UserEvent::Config(update) => self.reload_config(*update),
            UserEvent::Notification(feedback) => self.notification_feedback(feedback),
            UserEvent::Hotkey => self.hotkey_pressed(),
            UserEvent::Appearance(appearance) => self.set_system_appearance(appearance),
            UserEvent::Passwords(ticket, reply) => {
                // No window waits for it if its picker closed: dropping the
                // reply wipes a password in it.
                if let Some(window) = self
                    .windows
                    .values_mut()
                    .find(|w| w.waits_for_passwords(ticket))
                {
                    window.password_reply(ticket, *reply, &mut self.shared);
                }
            }
            UserEvent::FontFamilies(families) => self.font_families(families),
            UserEvent::SessionDetails(window, ticket, details) => {
                self.session_details(window, ticket, details);
            }
            UserEvent::PasteHistoryForgotten => {
                for window in self.windows.values_mut() {
                    window.paste_history_forgotten(&self.shared);
                }
            }
            UserEvent::Request(request) => {
                let window = self.front_window();
                match window {
                    Some(window) => self.request(event_loop, window, request),
                    None if request == Request::Quit => event_loop.exit(),
                    None => {}
                }
            }
            UserEvent::Menu(choice) => self.menu_choice(event_loop, choice),
            UserEvent::Scrollback(window, tab) => {
                // A window closed meanwhile: the file goes with `tab`.
                let shared = &mut self.shared;
                let request = self
                    .windows
                    .get_mut(&window)
                    .and_then(|w| w.open_pager(tab, shared));
                if let Some(request) = request {
                    self.request(event_loop, window, request);
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if !matches!(event, WindowEvent::RedrawRequested) {
            self.bar_refresh.changed();
        }
        if self.is_settings(id) {
            self.settings_event(event_loop, event);
            return;
        }
        if let WindowEvent::RedrawRequested = event {
            self.redraw(event_loop, id);
            return;
        }
        if let WindowEvent::ThemeChanged(theme) = event {
            self.set_system_appearance(appearance::of_theme(theme));
        }
        if let (WindowEvent::Moved(_), Some(session)) = (&event, &mut self.session) {
            session.changed(Instant::now());
        }
        if let WindowEvent::Focused(focused) = event {
            if focused {
                self.active_window = Some(id);
                self.script_settings = false;
            }
            self.focus.set(focused, Instant::now());
            self.shared.secure_input.set_focused(focused);
        }
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        if let Some(request) = window.handle_event(event, &mut self.shared) {
            self.request(event_loop, id, request);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.sync_palette_theme();
        self.update_dock();
        self.show_clipboard_notice();
        let now = Instant::now();
        if platform::MENU_BAR && self.bar_refresh.due(now) {
            platform::update_menu_bar(|| self.bar_state());
        }
        let held = self.windows.values().any(TermWindow::wants_secure_input);
        self.shared.secure_input.set_held(held);
        let session = self.session_timer(now);
        let bar_due = self.bar_refresh.deadline().filter(|_| platform::MENU_BAR);
        let next = self
            .windows
            .values_mut()
            .filter_map(|w| w.next_deadline(now))
            .chain(self.script.deadline())
            .chain(self.gpu_retry)
            .chain(session)
            .chain(bar_due)
            .min();
        event_loop.set_control_flow(match next {
            Some(deadline) => ControlFlow::WaitUntil(deadline),
            None => ControlFlow::Wait,
        });
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        if let Some(mut settings) = self.settings.take() {
            // Typing not written yet is written; nothing is applied now.
            drop(settings.flush());
        }
        if !self.windows.is_empty() {
            self.save_session();
        }
        self.windows.clear();
        self.dock.show(None);
    }
}
