//! One OS window: the winit window and its surface, the tabs and panes in
//! it (a [`meltty_mux::Window`]), its fonts and painter, keyboard and IME
//! state, the cursor blink and redraw scheduling.
//!
//! Panes are owned by the window they are shown in. The application
//! (`app.rs`) routes pane events to the right window and handles what
//! concerns more than one window ([`Request`]).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use meltty_config::schema::{MAX_FONT_SIZE, MIN_FONT_SIZE, StartupMode};
use meltty_config::{Action, Config};
use meltty_input::{KeyEvent, KeyState};
use meltty_mux::LayoutParams;
use meltty_pty::ExitStatus;
use meltty_render::{
    FrameStatus, RenderError, Renderer, RendererOptions, SurfaceOptions, WindowSurface,
};
use meltty_term::{Attention, Scroll, TermEvent, TermModes, TermSize};
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Ime, Modifiers, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::PhysicalKey;
use winit::window::{Fullscreen, UserAttentionType, Window, WindowId};

use crate::actions::{self, Request};
use crate::app::Shared;
use crate::clipboard::Selection;
use crate::config;
use crate::input::drop::shell_quoted;
use crate::input::keyboard::{self, Keystroke, RawKey, SwallowedKeys};
use crate::input::typed::{LineEdge, Typed};
use crate::layout::{self, ChromeLayout, Mux, TitleBar};
use crate::paint::command_palette::PaletteColors;
use crate::paint::cursor::Preedit;
use crate::paint::decor::DecorParams;
use crate::paint::fonts::Fonts;
use crate::paint::sessions::SessionColors;
use crate::paint::tab_bar::{ChromePaint, RowPaint, TabBarPaint};
use crate::paint::timestamps::Timestamps;
use crate::paint::{FrameParams, Painter, PanePaint, Popup, images};
use crate::pane::{Pane, PaneId};
use crate::pane_title::TitleColors;
use crate::platform;
use crate::prompts::{self, Jump};
use crate::secure_input;
use crate::session::WindowSetup;
use crate::snapshot_mode::{unix_now, write_scene_png};
use crate::tabs::ChromeColors;
use crate::tabs::progress::animates;
use crate::tabs::row::RowButton;
use crate::timestamps::TimeFormat;
use crate::undo_close::ClosedPanes;
use confirm::Receivers;

pub(crate) mod appearance;
mod bell;
mod command_palette;
mod confirm;
mod context_menu;
mod copy;
mod events;
mod find;
mod find_all;
mod history;
mod links;
mod menu_bar;
mod move_pane;
mod notice;
mod notifications;
mod osc52;
mod overlays;
mod pane_drag;
mod panes;
mod passwords;
mod pointer;
mod progress;
mod quick_select;
mod reconfigure;
mod scrollback;
mod select;
mod session;
mod sessions;
mod shell;
mod tab_bar;
mod title_bars;
mod title_row;
mod undo;
mod watch;

use overlays::{OverlayKey, Overlays};
use pointer::Pointer;
use tab_bar::TabBarState;
use title_row::TitleRow;

/// Title of windows whose program set none.
const DEFAULT_TITLE: &str = "meltty";
/// A blinking cursor stops blinking (stays on) after this long without
/// keyboard input, so an idle window costs no CPU.
const BLINK_IDLE_STOP: Duration = Duration::from_secs(15);
/// The foreground program is looked up for the title at most this often.
const TITLE_INTERVAL: Duration = Duration::from_millis(250);
/// Font zoom step, in points.
const FONT_STEP: f32 = 1.0;
/// Capacity the input scratch buffer keeps after a big paste, in bytes.
const INPUT_BUFFER_KEPT: usize = 4096;
/// After a frame the GPU could not provide, the first wait before drawing
/// again; it doubles, up to the maximum, while frames keep failing (each
/// attempt may block for the GPU's timeout).
const FRAME_RETRY_MIN: Duration = Duration::from_millis(100);
const FRAME_RETRY_MAX: Duration = Duration::from_secs(2);

/// Whether a paste goes in the paste history once it is pasted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Remember {
    /// It does (moved to the top if it is there): a paste from the
    /// clipboard or the history, a quick select hint.
    Yes,
    /// It does not: a dropped file's path, a text its owner marked
    /// secret.
    No,
}

/// Cursor blink state.
#[derive(Debug)]
struct Blink {
    /// Blink phase: the cursor is shown.
    on: bool,
    /// When the phase flips next, while blinking.
    next: Option<Instant>,
    /// The last keyboard input.
    last_input: Instant,
    /// The blink interval; `None` never blinks.
    interval: Option<Duration>,
}

impl Blink {
    fn new(config: &Config) -> Blink {
        let interval = (config.cursor.blink && config.cursor.blink_interval_ms > 0)
            .then(|| Duration::from_millis(u64::from(config.cursor.blink_interval_ms)));
        Blink {
            on: true,
            next: None,
            last_input: Instant::now(),
            interval,
        }
    }

    /// Show the cursor and restart the blink cycle.
    fn reset(&mut self, now: Instant) {
        self.on = true;
        self.last_input = now;
        self.next = self.interval.map(|i| now + i);
    }
}

/// Throttles looking up the foreground program for the title.
#[derive(Debug, Default)]
struct TitleCheck {
    /// The last lookup.
    last: Option<Instant>,
    /// A lookup is due then.
    due: Option<Instant>,
}

impl TitleCheck {
    /// Ask for a lookup: right away if the last one was long enough ago,
    /// else when it will be.
    fn request(&mut self, now: Instant) {
        let earliest = self.last.map_or(now, |last| last + TITLE_INTERVAL);
        self.due = Some(self.due.map_or(earliest, |d| d.min(earliest)).max(now));
    }

    /// A lookup happened at `now`.
    fn done(&mut self, now: Instant) {
        self.last = Some(now);
        self.due = None;
    }
}

/// Resizes of the terminals faster than this are never held back.
const SLOW_RESIZE: Duration = Duration::from_millis(8);

/// Spaces out slow resizes of the terminals. A resize reflows every
/// pane's scrollback under its lock on the main thread; with large
/// scrollbacks that takes longer than a frame. While the layout keeps
/// changing (a live window drag, repeated font zooms), the next resize
/// then waits as long as the last one took: frames keep coming in
/// between (the panes show their old size) and the terminals catch up
/// when the layout settles.
#[derive(Debug, Default)]
struct ResizePace {
    /// The next resize waits until then.
    next: Option<Instant>,
}

impl ResizePace {
    /// Whether the terminals may be resized at `now`.
    fn ready(&self, now: Instant) -> bool {
        self.next.is_none_or(|next| now >= next)
    }

    /// A resize ran from `start` to `end`.
    fn done(&mut self, start: Instant, end: Instant) {
        let took = end.saturating_duration_since(start);
        self.next = (took >= SLOW_RESIZE).then(|| {
            log::debug!("resizing the terminals took {took:.2?}: the next one waits as long");
            end + took
        });
    }
}

/// Draws again after a frame was not drawn for a reason no event will
/// report the end of (a GPU timeout, typically while the window is
/// hidden), so the last output does not stay undrawn.
#[derive(Debug)]
struct FrameRetry {
    /// The wait before the next attempt after another failure.
    delay: Duration,
    /// When to draw again.
    due: Option<Instant>,
}

impl Default for FrameRetry {
    fn default() -> FrameRetry {
        FrameRetry {
            delay: FRAME_RETRY_MIN,
            due: None,
        }
    }
}

impl FrameRetry {
    /// A frame failed at `now`: try again after the current delay, and
    /// wait longer if that fails too.
    fn failed(&mut self, now: Instant) {
        self.due = Some(now + self.delay);
        self.delay = (self.delay * 2).min(FRAME_RETRY_MAX);
    }

    /// A frame was drawn.
    fn drawn(&mut self) {
        *self = FrameRetry::default();
    }

    /// Whether an attempt is due at `now`; forgets it.
    fn take_due(&mut self, now: Instant) -> bool {
        let due = self.due.is_some_and(|d| d <= now);
        if due {
            self.due = None;
        }
        due
    }
}

/// The earlier of two optional instants.
fn earliest(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// One terminal window.
pub struct TermWindow {
    window: Arc<Window>,
    surface: WindowSurface,
    mux: Mux,
    panes: HashMap<PaneId, Pane>,
    fonts: Fonts,
    painter: Painter,
    focused: bool,
    occluded: bool,
    modifiers: Modifiers,
    swallowed: SwallowedKeys,
    blink: Blink,
    /// When to look up the foreground program for the title.
    title_check: TitleCheck,
    /// When to draw again after the GPU provided no frame.
    frame_retry: FrameRetry,
    /// The mouse.
    pointer: Pointer,
    /// The tab bar.
    tab_bar: TabBarState,
    /// The search bar, copy mode and other modes that take the keyboard.
    overlays: Overlays,
    /// The window focus and focused pane last brought up to date by
    /// [`TermWindow::sync_focus`].
    synced_focus: (bool, PaneId),
    /// A synchronized update holds drawing until then.
    sync_deadline: Option<Instant>,
    /// The terminals must be resized to the layout before drawing.
    layout_dirty: bool,
    /// When they may be resized.
    resize_pace: ResizePace,
    /// The title bar the window has: as it opened, switched by a reload
    /// as far as the window can switch, and for a unified row as high as
    /// AppKit lays it out.
    title_bar: TitleBar,
    /// The unified title row.
    title_row: TitleRow,
    /// The window is fullscreen (where title bars hide).
    fullscreen: bool,
    /// The size the window was given for `columns` × `lines`, while it
    /// still has it and the cells have not changed (no font zoom or
    /// reload): a scale change sizes it for the new scale. On Wayland the
    /// scale is often only known once the window is shown, after it was
    /// sized for a guess.
    config_size: Option<PhysicalSize<u32>>,
    /// When the font size last changed, until the frame showing it (for
    /// the zoom latency log line).
    zoomed: Option<Instant>,
    /// The title as set (with the secure keyboard entry mark).
    title: String,
    /// Secure keyboard entry is on: the title is marked.
    secure_mark: bool,
    ime_area: Option<(i32, i32)>,
    /// Scratch buffer for encoded input.
    input: Vec<u8>,
    /// Scratch buffer for terminal events produced on the main thread.
    events: Vec<TermEvent>,
    frames: u64,
    /// The inline question showing, if any (see `confirm.rs`).
    question: Option<confirm::Question>,
    /// The notice showing, if any (see `notice.rs`).
    notice: Option<notice::Notice>,
    /// A request the user just said yes to (closing the window, quitting).
    confirmed: Option<Request>,
    /// Whether the program in a pane may read the clipboard (OSC 52), as
    /// answered the first time it asked.
    clipboard_access: HashMap<PaneId, bool>,
    /// Panes flashing for a visual bell, since when (see `bell.rs`).
    flashes: HashMap<PaneId, Instant>,
    /// When the bell rang last.
    last_bell: Option<Instant>,
    /// While timestamps are shown (`toggle_timestamps`), how they are
    /// written.
    timestamps: Option<TimeFormat>,
    /// Panes and tabs the user closed, kept for `undo_close`.
    closed: ClosedPanes<Pane>,
    /// The tabs, splits, names or window size changed since the session
    /// last asked (see [`TermWindow::take_layout_changed`]).
    layout_changed: bool,
}

impl std::fmt::Debug for TermWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TermWindow")
            .field("id", &self.window.id())
            .field("panes", &self.panes.len())
            .finish_non_exhaustive()
    }
}

impl TermWindow {
    /// Open a window as `setup` says: its tabs and panes, and where.
    pub fn open(
        event_loop: &ActiveEventLoop,
        shared: &mut Shared,
        setup: WindowSetup,
    ) -> anyhow::Result<TermWindow> {
        let WindowSetup {
            mux,
            launches,
            names,
            pane_names,
            pane_colors,
            frame,
        } = setup;
        let config = &shared.settings.config;
        let guess = event_loop
            .primary_monitor()
            .map_or(1.0, |m| m.scale_factor() as f32);
        let mut fonts = Fonts::new(shared.font_index.clone(), &config::font_spec(config), guess)
            .context("loading fonts")?;
        shared
            .font_index
            .get_or_insert_with(|| fonts.index().clone());
        let transparent = config.window.opacity < 1.0;
        let title_bar = platform::title_bar(config);
        let mut size = initial_size(config, &fonts, title_bar, mux.len());
        let saved_size = frame.and_then(|f| f.size);
        let position = frame
            .and_then(|f| f.position)
            .filter(|&p| on_a_monitor(event_loop, p))
            .map(|(x, y)| PhysicalPosition::new(x, y));
        let mut attributes = Window::default_attributes()
            .with_title(DEFAULT_TITLE)
            .with_transparent(transparent)
            .with_blur(config.window.blur && transparent)
            .with_active(!shared.background)
            .with_decorations(platform::system_decorations(config.window.decorations));
        attributes = match saved_size {
            Some((width, height)) => attributes.with_inner_size(LogicalSize::new(width, height)),
            None => attributes.with_inner_size(size),
        };
        if let Some(position) = position {
            attributes = attributes.with_position(position);
        }
        let mode = match frame {
            Some(f) if f.fullscreen => StartupMode::Fullscreen,
            Some(f) if f.maximized => StartupMode::Maximized,
            Some(_) => StartupMode::Windowed,
            None => config.window.startup_mode,
        };
        attributes = match mode {
            StartupMode::Windowed => attributes,
            StartupMode::Maximized => attributes.with_maximized(true),
            StartupMode::Fullscreen => {
                attributes.with_fullscreen(Some(Fullscreen::Borderless(None)))
            }
        };
        let attributes = platform::window_attributes(attributes, config);
        let attributes = platform::startup_token(attributes, event_loop);
        let window = Arc::new(
            event_loop
                .create_window(attributes)
                .context("creating the window")?,
        );
        if let Some(position) = position {
            // Where `with_position` puts the content on macOS, this puts
            // the title bar, as saved.
            window.set_outer_position(position);
        }
        // Placed on a display with another scale than the guess.
        if fonts.set_scale_factor(window.scale_factor() as f32) && saved_size.is_none() {
            size = initial_size(config, &fonts, title_bar, mux.len());
            let _ = window.request_inner_size(size);
        }
        let config_size = (mode == StartupMode::Windowed && saved_size.is_none()).then_some(size);
        let inner = window.inner_size();
        let surface_options = SurfaceOptions {
            transparent,
            ..SurfaceOptions::default()
        };
        let surface = match &mut shared.renderer {
            Some(renderer) => renderer.create_surface(
                window.clone(),
                inner.width,
                inner.height,
                surface_options,
            )?,
            None => {
                let options = RendererOptions::default()
                    .with_display_handle(event_loop.owned_display_handle());
                let (mut renderer, surface) = Renderer::new_with_window(
                    options,
                    window.clone(),
                    inner.width,
                    inner.height,
                    surface_options,
                )?;
                renderer.set_image_budget(images::gpu_budget(config));
                let info = renderer.adapter_info();
                log::info!("GPU: {} ({:?})", info.name, info.backend);
                shared.renderer = Some(renderer);
                surface
            }
        };
        window.set_ime_allowed(true);
        platform::configure_window(&window, config);

        let title_row = TitleRow::new(&window, title_bar);
        let fullscreen = window.fullscreen().is_some();
        let focused = mux.focused_pane();
        let mut this = TermWindow {
            window,
            surface,
            mux,
            panes: HashMap::new(),
            fonts,
            painter: Painter::new(),
            focused: false,
            occluded: false,
            modifiers: Modifiers::default(),
            swallowed: SwallowedKeys::default(),
            blink: Blink::new(config),
            synced_focus: (false, focused),
            title_check: TitleCheck::default(),
            frame_retry: FrameRetry::default(),
            pointer: Pointer::default(),
            tab_bar: TabBarState::default(),
            overlays: Overlays::default(),
            sync_deadline: None,
            layout_dirty: false,
            resize_pace: ResizePace::default(),
            title_bar,
            title_row,
            fullscreen,
            config_size,
            zoomed: None,
            title: DEFAULT_TITLE.to_owned(),
            secure_mark: shared.secure_input.is_on(),
            ime_area: None,
            input: Vec::new(),
            events: Vec::new(),
            frames: 0,
            question: None,
            notice: None,
            confirmed: None,
            clipboard_access: HashMap::new(),
            flashes: HashMap::new(),
            last_bell: None,
            timestamps: None,
            closed: ClosedPanes::default(),
            layout_changed: false,
        };
        this.tab_bar.set_shortcuts(config);
        for (tab, name) in names {
            this.tab_bar.set_name(tab, &name);
        }
        if this.place_title_buttons()
            && let Some(old) = this.config_size
        {
            // The title bar grew for the row: size the window for it, and
            // for the tab bar a restored window's tabs show.
            let size = initial_size(config, &this.fonts, this.title_bar, this.mux.len());
            if size != old {
                let _ = this.window.request_inner_size(size);
                this.config_size = Some(size);
            }
        }
        let mut failure = None;
        let mut failures = Vec::new();
        for (pane, launch) in launches {
            if let Err(e) = this.spawn_pane(pane, &launch, shared) {
                log::error!("{e:#}");
                failures.push(panes::start_failure(&launch, &e));
                failure.get_or_insert(e);
                // The model has a pane without a program: take it out.
                if this.close_pane(pane) {
                    return Err(failure.unwrap_or_else(|| anyhow::anyhow!("no panes started")));
                }
            }
        }
        for (pane, name) in pane_names {
            if let Some(pane) = this.panes.get_mut(&pane) {
                pane.chrome.set_name(&name);
            }
        }
        for (pane, color) in pane_colors {
            if let Some(pane) = this.panes.get_mut(&pane) {
                pane.chrome.tab_color = Some(color);
            }
        }
        this.relayout();
        // The panes that started are open; the others say why not.
        if let Some(text) = panes::start_failures(&failures) {
            this.show_notice(text);
        }
        Ok(this)
    }

    /// The winit window id.
    pub fn id(&self) -> WindowId {
        self.window.id()
    }

    /// Whether `pane` is in this window (in any tab, or closed and kept
    /// for `undo_close`).
    pub fn has_pane(&self, pane: PaneId) -> bool {
        self.panes.contains_key(&pane) || self.closed.contains(pane)
    }

    /// Frames drawn so far.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// The window's fonts.
    pub fn fonts_mut(&mut self) -> &mut Fonts {
        &mut self.fonts
    }

    /// The surface the window is drawn into (moved to a new GPU device
    /// after the old one was lost).
    pub fn surface_mut(&mut self) -> &mut WindowSurface {
        &mut self.surface
    }

    /// Ask for a redraw.
    pub fn request_redraw(&self) {
        self.window.request_redraw();
    }

    /// The focused pane of the active tab.
    pub fn focused_pane(&self) -> Option<&Pane> {
        self.panes.get(&self.mux.focused_pane())
    }

    fn visible(&self, pane: PaneId) -> bool {
        self.mux.active_tab().contains(pane)
    }

    // --- layout ---

    fn layout_params(&self, config: &Config) -> LayoutParams {
        layout::layout_params(
            config,
            self.fonts.metrics(),
            self.surface.size(),
            self.fonts.system().scale_factor(),
            &self.chrome_layout(config),
        )
    }

    /// The terminal size of `pane` in the current layout.
    fn pane_size(&self, config: &Config, pane: PaneId) -> TermSize {
        let params = self.layout_params(config);
        let m = self.fonts.metrics();
        let place = self
            .mux
            .tabs()
            .iter()
            .find(|t| t.contains(pane))
            .and_then(|t| t.layout(&params).pane(pane).copied());
        match place {
            Some(place) => layout::term_size(&place, m),
            None => TermSize {
                cols: 2,
                rows: 1,
                cell_width: u16::try_from(m.cell_width).unwrap_or(u16::MAX),
                cell_height: u16::try_from(m.cell_height).unwrap_or(u16::MAX),
            },
        }
    }

    /// The layout changed (window size, scale, font size, panes): resize
    /// the terminals before the next frame. Coalesces the bursts of resize
    /// events a window manager sends while animating, so terminals reflow
    /// and programs get `SIGWINCH` once per frame at most, and less often
    /// when reflowing is slow (see [`ResizePace`]).
    fn relayout(&mut self) {
        self.layout_dirty = true;
        self.layout_changed = true;
        self.window.request_redraw();
    }

    /// Resize the terminals and PTYs of the active tab's panes to the
    /// current layout.
    ///
    /// The panes of the other tabs keep their size until their tab is
    /// shown (activating a tab lays out again): a resize reflows the
    /// whole scrollback, so a window drag would otherwise reflow every
    /// pane of every tab on every frame.
    fn resize_panes(&mut self, shared: &mut Shared) {
        self.layout_dirty = false;
        self.quiet_after_resize();
        let config = &shared.settings.config;
        let params = self.layout_params(config);
        let m = *self.fonts.metrics();
        let mut events = std::mem::take(&mut self.events);
        let mut resized = Vec::new();
        for place in self.mux.active_tab().layout(&params).panes {
            if let Some(pane) = self.panes.get_mut(&place.pane) {
                events.clear();
                pane.resize(layout::term_size(&place, &m), &mut events);
                if !events.is_empty() {
                    resized.push((place.pane, std::mem::take(&mut events)));
                }
            }
        }
        self.events = events;
        for (pane, events) in resized {
            self.on_term_events(pane, events, shared);
        }
        self.window.request_redraw();
    }

    // --- events from panes ---

    /// New output in `pane`.
    pub fn on_wake(&mut self, pane: PaneId, shared: &mut Shared) {
        if let Some(closed) = self.closed.get(pane) {
            // Not drawn: take the wake-up so the next one is sent.
            closed.io().take_wake();
            return;
        }
        self.watch_output(pane, shared);
        let titled = self.tab_bar.pane_titles && self.mux.active_tab().contains(pane);
        if pane == self.mux.focused_pane() || self.names_a_tab(pane) || titled {
            // Output often means another program took over the terminal.
            self.title_check.request(Instant::now());
        }
        self.check_progress_owner(pane);
        if self.visible(pane) {
            self.window.request_redraw();
        } else {
            self.mark_activity(pane);
            if let Some(pane) = self.panes.get(&pane) {
                // Not drawn: take the wake-up so the next one is sent.
                pane.io().take_wake();
            }
        }
    }

    /// A synchronized update in `pane` holds drawing until `deadline`.
    pub fn on_sync_hold(&mut self, pane: PaneId, deadline: Instant) {
        if self.visible(pane) {
            self.sync_deadline = Some(self.sync_deadline.map_or(deadline, |d| d.min(deadline)));
        }
    }

    /// Terminal events of `pane` (other than replies).
    pub fn on_term_events(&mut self, id: PaneId, events: Vec<TermEvent>, shared: &mut Shared) {
        if self.closed.contains(id) {
            // A closed pane neither asks nor shows anything.
            return;
        }
        let focused = id == self.mux.focused_pane();
        for event in events {
            match event {
                TermEvent::TitleChanged(title) => {
                    if let Some(pane) = self.panes.get_mut(&id) {
                        pane.title = title;
                    }
                    if focused {
                        self.update_title();
                    }
                }
                TermEvent::Bell => self.ring(id, shared),
                TermEvent::RequestAttention(attention) => self.request_attention(attention),
                TermEvent::CursorStyleChanged(_) => {
                    self.blink.reset(Instant::now());
                    self.window.request_redraw();
                }
                TermEvent::MouseModesChanged(modes) => {
                    if let Some(pane) = self.panes.get_mut(&id) {
                        pane.mouse_modes = modes;
                    }
                    self.refresh_pointer(shared);
                }
                TermEvent::AlternateScreen(on) => {
                    if let Some(pane) = self.panes.get_mut(&id) {
                        pane.alt_screen = on;
                    }
                }
                TermEvent::PointerShapeChanged(shape) => {
                    if let Some(pane) = self.panes.get_mut(&id) {
                        pane.pointer_shape = shape;
                    }
                    self.refresh_pointer(shared);
                }
                TermEvent::ProgressChanged(progress) => self.on_progress(id, progress),
                event @ TermEvent::TabColorChanged(_) => {
                    if let Some(pane) = self.panes.get_mut(&id) {
                        pane.chrome.take_color(&event);
                    }
                    // Its tab, title bar or handle may show it.
                    self.layout_changed = true;
                    if self.names_a_tab(id) || self.visible(id) {
                        self.window.request_redraw();
                    }
                }
                TermEvent::CwdChanged(cwd) => {
                    if let Some(pane) = self.panes.get_mut(&id) {
                        pane.chrome.cwd = Some(cwd.path);
                    }
                    if self.names_a_tab(id) {
                        self.window.request_redraw();
                    }
                }
                other => self.on_other_event(id, other, shared),
            }
        }
    }

    /// The program in `pane` exited. Returns whether the window has no
    /// panes left and must close.
    pub fn on_pane_exited(&mut self, pane: PaneId, status: ExitStatus) -> bool {
        log::info!("{pane}: {status}");
        if self.closed.exited(pane) {
            return false;
        }
        let last = self.close_pane(pane);
        self.sync_focus();
        // A question the pane showed went with it.
        self.drop_stale_question();
        last
    }

    /// Title the window after the focused pane: the title its program set,
    /// else the name of its foreground program (looked up again now).
    pub(super) fn update_title(&mut self) {
        let focused = self.mux.focused_pane();
        if let Some(pane) = self.panes.get_mut(&focused)
            && pane.title.is_none()
        {
            pane.process_name = pane.foreground_name();
        }
        if self.refresh_tab_processes() {
            self.window.request_redraw();
        }
        self.title_check.done(Instant::now());
        // While a new shell starts, the title it replaces stays.
        let name = self.tab_bar.name(self.mux.active_tab().id());
        let Some(title) = name.or_else(|| self.focused_pane().and_then(Pane::display_title)) else {
            return;
        };
        let title = if self.secure_mark {
            format!("{} {title}", secure_input::TITLE_MARK)
        } else {
            title.to_owned()
        };
        if title != self.title {
            log::debug!("title: {title}");
            self.window.set_title(&title);
            self.title = title;
            if matches!(self.title_bar, TitleBar::Unified(_)) {
                // The row may show it.
                self.window.request_redraw();
            }
        }
    }

    /// A program asked for the user's attention (OSC 1337
    /// `RequestAttention`): bounce the Dock icon or flash the taskbar
    /// entry once or until the window is activated, or stop.
    fn request_attention(&self, attention: Attention) {
        let request = match attention {
            Attention::Once | Attention::Fireworks => Some(UserAttentionType::Informational),
            Attention::Continuous => Some(UserAttentionType::Critical),
            Attention::Cancel => None,
        };
        if request.is_none() || !self.focused {
            self.window.request_user_attention(request);
        }
    }

    /// Show or hide the window (the hotkey, where the app cannot hide).
    pub fn set_visible(&self, visible: bool) {
        self.window.set_visible(visible);
    }

    /// Bring the window to the front with the keyboard focus, restored
    /// when it is minimized (on Wayland, ask for attention: see
    /// [`platform::focus_window`]).
    pub fn focus(&self) {
        platform::focus_window(&self.window);
    }

    /// Mark the title while secure keyboard entry is on.
    pub fn set_secure_mark(&mut self, on: bool) {
        self.secure_mark = on;
        self.update_title();
    }

    // --- window events ---

    /// Handle a window event other than redraws.
    pub fn handle_event(&mut self, event: WindowEvent, shared: &mut Shared) -> Option<Request> {
        let request = self.dispatch(event, shared);
        self.sync_focus();
        self.drop_stale_question();
        request
    }

    fn dispatch(&mut self, event: WindowEvent, shared: &mut Shared) -> Option<Request> {
        match event {
            WindowEvent::CloseRequested => return Some(Request::CloseWindow),
            WindowEvent::Resized(size) => {
                if self.config_size != Some(size) {
                    self.config_size = None;
                }
                self.surface.resize(size.width, size.height);
                // Its boxes were placed for the old size.
                self.close_menu();
                // Entering and leaving fullscreen always resizes.
                self.fullscreen = self.window.fullscreen().is_some();
                self.relayout();
            }
            WindowEvent::ScaleFactorChanged {
                scale_factor,
                mut inner_size_writer,
            } => {
                if self.fonts.set_scale_factor(scale_factor as f32) {
                    log::debug!("scale factor {scale_factor}");
                    self.close_menu();
                    if self.config_size.is_some() {
                        let tabs = self.mux.tabs().len();
                        let config = &shared.settings.config;
                        let size = initial_size(config, &self.fonts, self.title_bar, tabs);
                        self.config_size = inner_size_writer
                            .request_inner_size(size)
                            .is_ok()
                            .then_some(size);
                    }
                    self.relayout();
                }
            }
            WindowEvent::Focused(focused) => self.set_focus(focused),
            WindowEvent::Occluded(occluded) => {
                self.occluded = occluded;
                if !occluded {
                    self.window.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers;
                // Shift bypasses mouse reporting: text cursor or arrow.
                self.refresh_pointer(shared);
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } => return self.keyboard_input(&event, shared),
            WindowEvent::Ime(ime) => {
                if let Ime::Commit(_) = ime {
                    self.hide_pointer_while_typing(shared);
                }
                self.ime(ime, shared);
            }
            WindowEvent::CursorMoved { position, .. } => self.pointer_moved(position, shared),
            WindowEvent::CursorLeft { .. } => self.cursor_left(),
            WindowEvent::MouseInput { state, button, .. } => {
                return self.mouse_button(state, button, shared);
            }
            WindowEvent::MouseWheel { delta, phase, .. } => self.mouse_wheel(delta, phase, shared),
            // One event per file: each pastes its quoted path.
            WindowEvent::DroppedFile(path) => {
                self.paste_text(&shell_quoted(&path), shared, Remember::No);
            }
            _ => {}
        }
        None
    }

    fn set_focus(&mut self, focused: bool) {
        self.focused = focused;
        if matches!(self.title_bar, TitleBar::Unified(_)) {
            // The row dims while the window is inactive.
            self.window.request_redraw();
        }
        if !focused {
            self.swallowed.clear();
            self.close_menu();
        }
        self.sync_focus();
    }

    fn keyboard_input(
        &mut self,
        event: &winit::event::KeyEvent,
        shared: &mut Shared,
    ) -> Option<Request> {
        // A question whose pane lost the focus or is gone must not take
        // (and answer with) keys meant for another pane.
        self.drop_stale_question();
        if self.has_question() {
            return self.question_key(event, shared);
        }
        if event.state == ElementState::Pressed {
            // Seen: the key goes on to the program.
            self.hide_notice();
        }
        let config = &shared.settings.config;
        let unmodified = keyboard::unmodified_key(event);
        let raw = RawKey::from_winit(event, &unmodified);
        let alt = platform::alt_is_alt(config, &self.modifiers);
        let mut stroke = Keystroke::new(&raw, self.modifiers.state(), alt)?;
        let locks = platform::lock_modifiers(&raw, self.modifiers.state());
        stroke.key.mods |= locks;
        stroke.bind.mods |= locks;
        if stroke.key.state == KeyState::Release && self.swallowed.take(event.physical_key) {
            return None;
        }
        self.dispatch_key(&stroke, Some(event.physical_key), shared)
    }

    /// A key after conversion: its keybinding's action, else the focused
    /// pane's program. `physical` is the key whose release to drop when
    /// a binding takes the press.
    fn dispatch_key(
        &mut self,
        stroke: &Keystroke,
        physical: Option<PhysicalKey>,
        shared: &mut Shared,
    ) -> Option<Request> {
        if self.pane_drag_key(stroke) {
            if let Some(physical) = physical {
                self.swallowed.swallow(physical);
            }
            return None;
        }
        let palette = self.palette_has_keyboard()
            || self.sessions_has_keyboard()
            || self.find_all_has_keyboard()
            || self.quick_select_has_keyboard();
        match self.overlay_key(stroke, shared) {
            OverlayKey::Handled(request) => {
                // The palette, the session picker, find in all panes or
                // quick select may close on this key (Enter, Escape, a
                // hint's last letter): its release must not reach the
                // program either.
                if palette
                    && stroke.key.state != KeyState::Release
                    && let Some(physical) = physical
                {
                    self.swallowed.swallow(physical);
                }
                return request;
            }
            OverlayKey::BindingsOnly => {
                let action = shared
                    .settings
                    .config
                    .keybindings
                    .lookup(&stroke.bind)
                    .map(|b| b.action.clone())?;
                if let Some(physical) = physical {
                    self.swallowed.swallow(physical);
                }
                return self.perform(&action, shared);
            }
            OverlayKey::Pass => {}
        }
        let config = &shared.settings.config;
        if let Some(binding) = config.keybindings.lookup(&stroke.bind) {
            let action = binding.action.clone();
            log::debug!("{:?} → {action}", binding.combo);
            if let Some(physical) = physical {
                self.swallowed.swallow(physical);
            }
            return self.perform(&action, shared);
        }
        let key = &stroke.key;
        if key.state != KeyState::Release && !keyboard::is_modifier(key) {
            self.hide_pointer_while_typing(shared);
        }
        self.send_key(key);
        None
    }

    /// A simulated key press from `MELTTY_DEBUG_ACTIONS`: like a real
    /// one, it answers an inline question that shows.
    pub fn simulate_key(&mut self, key: &KeyEvent, shared: &mut Shared) -> Option<Request> {
        self.drop_stale_question();
        if self.has_question() {
            if key.state == KeyState::Release {
                return None;
            }
            let mut buf = [0; 4];
            let question_key = confirm::QuestionKey {
                key: confirm::Pressed::from_input(&key.key, &mut buf),
                text: key.text.as_deref(),
                repeat: key.state == KeyState::Repeat,
                shortcut: confirm::QuestionKey::is_shortcut(key.mods),
            };
            return self.answer_question(question_key, shared);
        }
        self.dispatch_key(&Keystroke::same(key.clone()), None, shared)
    }

    /// Simulated typing from `MELTTY_DEBUG_ACTIONS`, as an input method
    /// would commit it.
    pub fn simulate_text(&mut self, text: String, shared: &mut Shared) {
        self.ime(Ime::Commit(text), shared);
    }

    fn send_key(&mut self, key: &KeyEvent) {
        self.write_typed(Typed::Key(key));
    }

    fn ime(&mut self, ime: Ime, shared: &mut Shared) {
        if self.question_takes_text() {
            // Composing text is not shown in the bar; the result is.
            if let Ime::Commit(text) = &ime {
                self.question_text(text);
            }
            return;
        }
        let taken = match &ime {
            Ime::Preedit(text, _) => self.overlay_ime(None, Some(text), shared),
            Ime::Commit(text) => self.overlay_ime(Some(text), None, shared),
            Ime::Enabled | Ime::Disabled => false,
        };
        if taken {
            return;
        }
        let focused = self.mux.focused_pane();
        match ime {
            Ime::Enabled => {}
            Ime::Preedit(text, cursor) => {
                if let Some(pane) = self.panes.get_mut(&focused) {
                    pane.preedit = (!text.is_empty()).then(|| Preedit {
                        text,
                        cursor: cursor.map(|(start, _)| start),
                    });
                }
                self.window.request_redraw();
            }
            Ime::Commit(text) => {
                let Some(pane) = self.panes.get_mut(&focused) else {
                    return;
                };
                pane.preedit = None;
                self.write_typed(Typed::Text(&text));
                self.window.request_redraw();
            }
            Ime::Disabled => {
                if let Some(pane) = self.panes.get_mut(&focused) {
                    pane.preedit = None;
                }
                self.window.request_redraw();
            }
        }
    }

    // --- operations used by actions ---

    /// Perform a keybinding action in this window.
    pub fn perform(&mut self, action: &Action, shared: &mut Shared) -> Option<Request> {
        let request = actions::perform(action, self, shared);
        self.sync_focus();
        request
    }

    /// Scroll the focused pane to the previous or next shell prompt.
    pub fn jump_to_prompt(&mut self, jump: Jump) {
        let Some(pane) = self.focused_pane() else {
            return;
        };
        let moved = {
            let mut term = pane.term().lock();
            prompts::prompt_scroll(term.grid(), jump).is_some_and(|s| term.scroll_display(s))
        };
        if moved {
            self.window.request_redraw();
        }
    }

    /// Send typed input to the focused pane (every pane of the tab while
    /// broadcasting), scrolled to the bottom.
    pub fn write_input(&mut self, bytes: &[u8]) {
        self.write_typed(Typed::Bytes(bytes));
    }

    /// Go to the start or end of the line being typed in the focused
    /// pane (every pane of the tab while broadcasting): the shell's
    /// Ctrl-A or Ctrl-E, Home or End in a full-screen program.
    pub fn write_line_edge(&mut self, edge: LineEdge) {
        self.write_typed(Typed::Line(edge));
    }

    /// Send typed input to the focused pane (every pane of the tab while
    /// broadcasting), each encoded with its own terminal's modes, and
    /// scroll them to the bottom. What they print right after is its
    /// echo for their watches ([`crate::watch::ECHO_TIME`]).
    fn write_typed(&mut self, typed: Typed<'_>) {
        let mut input = std::mem::take(&mut self.input);
        let mut wrote = false;
        let mut scrolled = false;
        let now = Instant::now();
        for id in self.mux.input_panes() {
            let Some(pane) = self.panes.get_mut(&id) else {
                continue;
            };
            input.clear();
            let mut term = pane.term().lock();
            if !typed.encode(&term, &mut input) || input.is_empty() {
                continue;
            }
            if term.grid().display_offset() != 0 {
                scrolled |= term.scroll_display(Scroll::Bottom);
            }
            drop(term);
            pane.write(input.as_slice());
            pane.chrome.watch.typed(now);
            wrote = true;
        }
        // A big paste does not keep its buffer.
        input.clear();
        input.shrink_to(INPUT_BUFFER_KEPT);
        self.input = input;
        if wrote {
            self.blink.reset(Instant::now());
        }
        if scrolled {
            self.window.request_redraw();
        }
    }

    /// Scroll the focused pane's view.
    pub fn scroll(&mut self, scroll: Scroll) {
        if let Some(pane) = self.focused_pane()
            && pane.term().lock().scroll_display(scroll)
        {
            self.window.request_redraw();
        }
    }

    /// Change the focused pane's terminal on the main thread.
    pub fn update_focused(
        &mut self,
        shared: &mut Shared,
        f: impl FnOnce(&mut meltty_term::Terminal),
    ) {
        let id = self.mux.focused_pane();
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let mut events = Vec::new();
        pane.update(&mut events, f);
        self.on_term_events(id, events, shared);
        self.window.request_redraw();
    }

    /// Reset the focused pane's terminal and clear its screen and
    /// scrollback (`reset_and_clear`, asked first).
    pub fn reset_and_clear(&mut self, shared: &mut Shared) {
        self.update_focused(shared, |term| {
            term.reset();
            term.clear_scrollback();
        });
        // Form feed: shells and full-screen programs redraw.
        self.write_input(b"\x0c");
    }

    /// Paste text from `selection` into the focused pane (bracketed when
    /// the program asked for it). A text its owner marked secret (a
    /// password manager's copy) stays out of the paste history.
    pub fn paste(&mut self, shared: &mut Shared, selection: Selection) {
        if let Some(clip) = shared.clipboard.text_to_paste(selection) {
            let remember = if clip.secret {
                Remember::No
            } else {
                Remember::Yes
            };
            self.paste_text(&clip.text, shared, remember);
        }
    }

    /// Paste `text` into the focused pane (or its overlay; every pane of
    /// the tab while broadcasting), bracketed where the program asked for
    /// it. Text that could run commands or act as keys in any of them
    /// waits for a yes first, as `terminal.confirm_paste` says. The paste
    /// history gets it once it is pasted, as `remember` says, never when
    /// the answer is no or the password manager takes it.
    pub(crate) fn paste_text(&mut self, text: &str, shared: &mut Shared, remember: Remember) {
        // What is pasted into the password manager can be a password.
        let remember = remember == Remember::Yes && !self.passwords_has_keyboard();
        if self.question_text(text.lines().next().unwrap_or_default()) || self.overlay_paste(text) {
            if remember {
                shared.clipboard.record_paste(text);
            }
            return;
        }
        let Some(receivers) = self.paste_receivers() else {
            return;
        };
        let confirm = shared.settings.config.terminal.confirm_paste;
        if let Some(danger) = confirm.danger(text, receivers.bracketed) {
            self.ask_before_paste(text, danger, receivers, remember);
            return;
        }
        self.paste_unasked(text, remember, shared);
    }

    /// Paste `text` without asking (no need, or the user said yes),
    /// bracketed where the program asks for it by now, and put it in the
    /// paste history if `remember`.
    fn paste_unasked(&mut self, text: &str, remember: bool, shared: &mut Shared) {
        self.write_typed(Typed::Paste(text));
        if remember {
            shared.clipboard.record_paste(text);
        }
    }

    /// The panes a paste goes to (the focused one, or every pane of the
    /// tab while broadcasting) and whether all their programs turned on
    /// bracketed paste; `None` without any.
    fn paste_receivers(&self) -> Option<Receivers> {
        let bracketed = self
            .mux
            .active_tab()
            .input_panes()
            .into_iter()
            .filter_map(|id| self.panes.get(&id))
            .map(|pane| {
                pane.term()
                    .lock()
                    .modes()
                    .contains(TermModes::BRACKETED_PASTE)
            });
        Receivers::of(bracketed)
    }

    /// Change the font size of this window (font zoom), keeping the window
    /// size: the panes get more or fewer cells.
    pub fn set_font_size(&mut self, points: f32) {
        let points = font_size(points);
        if self.fonts.set_size(points) {
            self.zoomed = Some(Instant::now());
            self.config_size = None;
            self.relayout();
        }
    }

    /// Make the font one step bigger (`steps` > 0) or smaller.
    pub fn zoom(&mut self, steps: f32) {
        let size = self.fonts.system().size() + steps * FONT_STEP;
        self.set_font_size(size);
    }

    /// Enter or leave fullscreen.
    pub fn toggle_fullscreen(&self) {
        let fullscreen = self.window.fullscreen().is_some();
        self.window
            .set_fullscreen((!fullscreen).then_some(Fullscreen::Borderless(None)));
    }

    /// Minimize the window.
    pub fn minimize(&self) {
        self.window.set_minimized(true);
    }

    /// Show or hide when each line was written, in every pane of the
    /// window (`toggle_timestamps`).
    pub fn toggle_timestamps(&mut self, config: &Config) {
        self.timestamps = match self.timestamps {
            Some(_) => None,
            None => Some(TimeFormat::new(
                config.terminal.timestamps_format.as_deref(),
            )),
        };
        self.window.request_redraw();
    }

    // --- timers ---

    fn cursor_blinks(&self) -> bool {
        self.focused
            && !self.occluded
            && self.blink.interval.is_some()
            && self
                .focused_pane()
                .and_then(|p| p.render.snapshot.cursor)
                .is_some_and(|c| c.blinking)
    }

    /// The next time [`TermWindow::on_timer`] must run, if any.
    pub fn next_deadline(&mut self, now: Instant) -> Option<Instant> {
        let mut next = earliest(self.sync_deadline, self.title_check.due);
        if self.layout_dirty {
            next = earliest(next, self.resize_pace.next);
        }
        next = earliest(next, self.frame_retry.due);
        next = earliest(next, self.notice_deadline());
        next = earliest(next, self.progress_deadline(now));
        next = earliest(next, self.autoscroll_deadline());
        next = earliest(next, self.closed.deadline());
        next = earliest(next, self.watch_deadline());
        next = earliest(next, self.find_all_deadline());
        if self.cursor_blinks() && now.duration_since(self.blink.last_input) < BLINK_IDLE_STOP {
            let interval = self.blink.interval?;
            let blink = *self.blink.next.get_or_insert(now + interval);
            next = Some(next.map_or(blink, |n| n.min(blink)));
        } else {
            self.blink.next = None;
            if !self.blink.on {
                self.blink.on = true;
                self.window.request_redraw();
            }
        }
        if !self.occluded {
            // The next frame of an animated image.
            let frames = self
                .panes
                .values()
                .filter_map(|p| p.render.images.next_frame());
            next = next.into_iter().chain(frames).min();
        }
        next
    }

    /// Run timers that are due.
    pub fn on_timer(&mut self, now: Instant, shared: &mut Shared) {
        if self.title_check.due.is_some_and(|d| d <= now) {
            self.update_title();
        }
        self.progress_timer(now);
        self.autoscroll(now);
        self.expire_closed(now);
        if self.sync_deadline.is_some_and(|d| d <= now) {
            self.sync_deadline = None;
            self.window.request_redraw();
        }
        if self.layout_dirty && self.resize_pace.ready(now) {
            self.window.request_redraw();
        }
        if self.frame_retry.take_due(now) {
            self.window.request_redraw();
        }
        self.notice_timer(now);
        self.watch_timer(now, shared);
        self.find_all_timer(now);
        if let (Some(next), Some(interval)) = (self.blink.next, self.blink.interval)
            && next <= now
        {
            self.blink.on = !self.blink.on;
            self.blink.next = Some(now + interval);
            self.window.request_redraw();
        }
        for pane in self.panes.values_mut() {
            if pane.render.images.take_due(now) {
                self.window.request_redraw();
            }
        }
    }

    // --- drawing ---

    /// Draw a frame.
    pub fn redraw(&mut self, shared: &mut Shared) -> Result<FrameStatus, RenderError> {
        let start = Instant::now();
        if self.layout_dirty && self.resize_pace.ready(start) {
            self.resize_panes(shared);
            self.resize_pace.done(start, Instant::now());
        }
        if self.animate_bell(Instant::now()) {
            self.window.request_redraw();
        }
        self.update_overlays(shared);
        let config = &shared.settings.config;
        let Some(renderer) = shared.renderer.as_mut() else {
            return Ok(FrameStatus::Skipped);
        };
        if renderer.is_device_lost() {
            // Nothing can be built on it until the application replaced it.
            return Err(RenderError::DeviceLost);
        }
        self.place_title_buttons();
        let params = self.layout_params(config);
        let chrome_layout = self.chrome_layout(config);
        let bar = self.tab_bar_layout(config);
        let row = self.row_layout(config);
        // A row with the title shows the active tab's progress.
        let row_progress = row
            .as_ref()
            .filter(|r| r.tabs.is_none() && chrome_layout.tab_bar.is_none())
            .and_then(|_| self.tab_progress(self.mux.active()))
            .filter(|_| config.tabs.show_progress);
        let row_color = self
            .panes
            .get(&self.mux.focused_pane())
            .and_then(|p| p.chrome.tab_color);
        self.clear_active_marks();
        if bar.is_some() {
            self.tab_bar.update_titles(&self.mux, &self.panes);
            let progress: Vec<_> = (0..self.mux.len())
                .map(|i| self.tab_progress(i).filter(|_| config.tabs.show_progress))
                .collect();
            self.tab_bar.set_progress(progress);
        }
        let (width, height) = self.surface.size();
        let bounds = chrome_layout.bounds;
        self.place_palette((width, height), bounds.y as f32);
        self.place_sessions((width, height), bounds.y as f32);
        self.place_find_all((width, height), bounds.y as f32, &params);
        self.drop_stale_menu();
        // The menu button looks held while its menus are open.
        let row_pressed = self
            .title_row
            .pressed()
            .or(self.bar_menu_open().then_some(RowButton::Menu));
        let tab = self.mux.active_tab();
        let layout = tab.layout(&params);
        let focused = tab.focused();
        let single = layout.panes.len() == 1;
        let title_row = row.as_ref().is_some_and(|r| r.tabs.is_none());
        let pane_bars = if bar.is_none() && !title_row {
            self.pane_bars(config, &layout, |r| layout::tile_in(r, params.area, bounds))
        } else {
            Vec::new()
        };
        let phase = self.progress_phase(Instant::now());
        let pane_drag = self.pane_drag_paint(&layout, params.area, bounds, config);
        let corner_handle = self.corner_handle_paint(&layout, params.area, bounds, config);
        let badges = self.watch_badges(
            &layout,
            (params.area, bounds),
            bar.is_some() || row.is_some(),
            corner_handle.and(self.pointer.corner),
            config,
        );
        let (tab_watched, tab_alert) = self.active_tab_watch();
        let bar_texts = self.title_bar_texts(&layout, params.area, bounds);
        self.tab_bar.pane_titles = !bar_texts.is_empty();
        let paused = config::term_rgb(config.colors.progress.paused);
        let normal = config::term_rgb(config.colors.progress.normal);
        let title_colors = TitleColors::new(config);
        let title_bars = title_bars::paints(&bar_texts, &title_colors, paused, normal);
        let mut paints = Vec::with_capacity(layout.panes.len());
        for pane in self.panes.values_mut() {
            let Some(place) = layout.pane(pane.id()) else {
                continue;
            };
            (pane.render.snapshot).set_minimum_contrast(config.colors.minimum_contrast);
            pane.render
                .highlights
                .colors
                .set_search(&config.colors.search);
            pane.update_snapshot();
            let is_focused = pane.id() == focused;
            let tile = layout::tile_in(place.rect, params.area, bounds);
            if let Some(history) = &mut self.overlays.history {
                history.place(pane.id(), tile);
            }
            paints.push(PanePaint {
                render: &mut pane.render,
                tile,
                origin: (place.content.x as f32, place.content.y as f32),
                focused: self.focused && is_focused,
                active: single || is_focused,
                preedit: pane.preedit.as_ref(),
            });
        }
        let dividers = layout::dividers(&layout, params.area, bounds);
        let views = self.tab_bar.views(self.mux.active());
        let animating = bar.as_ref().is_some_and(|b| {
            b.shown()
                .any(|(i, _)| views.get(i).is_some_and(|v| animates(v.progress)))
        }) || pane_bars.iter().any(|b| animates(Some(b.progress)))
            || animates(row_progress);
        let palette = self
            .overlays
            .palette
            .as_ref()
            .and_then(|open| open.paint(PaletteColors::new(config)))
            .or_else(|| {
                (self.overlays.find_all.as_ref())
                    .and_then(|open| open.paint(PaletteColors::new(config)))
            });
        let sessions = self
            .overlays
            .sessions
            .as_ref()
            .and_then(|open| open.paint(SessionColors::new(config)));
        let menu = self.overlays.menu.as_ref().map(|open| open.paint(config));
        let chrome = ChromePaint {
            row: row.as_ref().map(|layout| RowPaint {
                layout,
                tabs: &views,
                title: &self.title,
                color: row_color,
                progress: row_progress,
                hover: self.title_row.hover,
                pressed: row_pressed,
                dim: !self.focused,
                watched: tab_watched,
                alert: tab_alert,
            }),
            tab_bar: bar.as_ref().map(|layout| TabBarPaint {
                layout,
                tabs: &views,
                above: chrome_layout.above.map(layout::rect),
            }),
            pane_bars: &pane_bars,
            badges: &badges,
            colors: ChromeColors::new(config),
            phase,
        };
        let frame = FrameParams {
            background: config::term_rgb(config.colors.background),
            opacity: config.window.opacity,
            blink_on: self.blink.on,
            unfocused_cursor: config.cursor.unfocused,
            dim_inactive: config.panes.dim_inactive,
            dividers: &dividers,
            divider_color: config::term_rgb(config.colors.divider),
            ligatures: config.font.ligatures,
            broadcast: (self.mux.is_receiving(tab) && !single)
                .then(|| config::term_rgb(config.colors.progress.paused)),
            chrome: Some(&chrome),
            decor: DecorParams::new(config),
            timestamps: self.timestamps.as_ref().map(|format| Timestamps {
                format,
                now: unix_now(),
            }),
            palette: palette
                .as_ref()
                .map(Popup::Palette)
                .or(sessions.as_ref().map(Popup::Sessions)),
            title_bars: &title_bars,
            corner_handle,
            pane_drag,
            menu: menu.as_ref(),
        };
        self.painter
            .build(renderer, &mut self.fonts, &mut paints, &frame);
        drop(paints);
        self.tab_bar.animating = animating;
        let stats = self.painter.stats();
        log::trace!(
            "frame: {}/{} rows built in {:?}",
            stats.rows_built,
            stats.rows,
            stats.build_time
        );
        self.window.pre_present_notify();
        let status = renderer.render(&mut self.surface, self.painter.scene())?;
        match status {
            FrameStatus::Drawn => {
                self.frames += 1;
                self.frame_retry.drawn();
                if let Some(zoomed) = self.zoomed.take() {
                    log::debug!(
                        "font size {} pt drawn after {:.2} ms",
                        self.fonts.system().size(),
                        zoomed.elapsed().as_secs_f64() * 1000.0
                    );
                }
                if let Some(path) = &shared.debug_frame
                    && let Err(e) =
                        write_scene_png(renderer, self.painter.scene(), width, height, path)
                {
                    log::warn!("MELTTY_DEBUG_FRAME_PNG: {e:#}");
                }
            }
            // The atlas was reset after building: build and draw again.
            FrameStatus::StaleGlyphs => self.window.request_redraw(),
            // The pane snapshots are already up to date (their wake-ups
            // taken): nothing else may ask for this frame.
            FrameStatus::Retry => self.frame_retry.failed(Instant::now()),
            FrameStatus::Skipped => {}
        }
        self.update_ime_area(&layout);
        Ok(status)
    }

    /// Tell the input method where the cursor is, for its candidate window.
    fn update_ime_area(&mut self, layout: &meltty_mux::Layout<PaneId>) {
        if let Some((x, y, width, height)) = self
            .palette_ime_area()
            .or(self.sessions_ime_area())
            .or_else(|| self.find_all_ime_area())
        {
            // The palette's, the session picker's or find in all panes'
            // query takes the text.
            if self.ime_area != Some((x, y)) {
                self.ime_area = Some((x, y));
                self.window.set_ime_cursor_area(
                    PhysicalPosition::new(x, y),
                    PhysicalSize::new(width, height),
                );
            }
            return;
        }
        let focused = self.mux.focused_pane();
        let (Some(pane), Some(place)) = (self.panes.get(&focused), layout.pane(focused)) else {
            return;
        };
        let Some(cursor) = pane.render.snapshot.cursor else {
            return;
        };
        let m = self.fonts.metrics();
        let x = place.content.x + (cursor.col as u32 * m.cell_width) as i32;
        let y = place.content.y + (cursor.row as u32 * m.cell_height) as i32;
        if self.ime_area != Some((x, y)) {
            self.ime_area = Some((x, y));
            self.window.set_ime_cursor_area(
                PhysicalPosition::new(x, y),
                PhysicalSize::new(m.cell_width, m.cell_height),
            );
        }
    }
}

/// A font size within the sizes the configuration accepts, so zooming
/// never moves away from a configured size and resetting returns to it.
fn font_size(points: f32) -> f32 {
    points.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
}

/// Whether a window whose top-left corner is at `(x, y)` (physical
/// pixels) would show on one of the displays: its title bar must be
/// reachable, or it is placed where new windows go.
fn on_a_monitor(event_loop: &ActiveEventLoop, (x, y): (i32, i32)) -> bool {
    // A corner of the title bar that must be on screen.
    let (x, y) = (i64::from(x) + 40, i64::from(y) + 10);
    event_loop.available_monitors().any(|monitor| {
        let origin = monitor.position();
        let size = monitor.size();
        let (left, top) = (i64::from(origin.x), i64::from(origin.y));
        (left..left + i64::from(size.width)).contains(&x)
            && (top..top + i64::from(size.height)).contains(&y)
    })
}

/// The inner size for `window.columns × window.lines` cells plus padding,
/// the title bar over the content at the top (`title_bar`, as a window
/// that is not fullscreen has it) and a tab bar if it shows for `tabs`
/// tabs.
fn initial_size(
    config: &Config,
    fonts: &Fonts,
    title_bar: TitleBar,
    tabs: usize,
) -> PhysicalSize<u32> {
    let m = fonts.metrics();
    let scale = fonts.system().scale_factor();
    let top = title_bar.top(config, tabs, false, scale, m.cell_height);
    let cols = u32::from(config.window.columns.max(2));
    let rows = u32::from(config.window.lines.max(1));
    let tab_bar = if config.tabs.visibility.is_visible(tabs) {
        crate::tabs::bar::height(m.cell_height)
    } else {
        0
    };
    let grid = (
        cols * m.cell_width + 2 * layout::px(config.window.padding.x, scale),
        rows * m.cell_height + 2 * layout::px(config.window.padding.y, scale),
    );
    let (width, height) = ChromeLayout::window_size(config, grid, scale, top, tab_bar);
    PhysicalSize::new(width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_lookups_are_throttled() {
        let t0 = Instant::now();
        let mut check = TitleCheck::default();
        check.request(t0);
        assert_eq!(check.due, Some(t0), "the first lookup is immediate");
        check.done(t0);
        let t1 = t0 + Duration::from_millis(10);
        check.request(t1);
        assert_eq!(check.due, Some(t0 + TITLE_INTERVAL));
        check.request(t1 + Duration::from_millis(10));
        assert_eq!(check.due, Some(t0 + TITLE_INTERVAL), "requests coalesce");
        check.done(t0 + TITLE_INTERVAL);
        assert_eq!(check.due, None);
        let later = t0 + 10 * TITLE_INTERVAL;
        check.request(later);
        assert_eq!(check.due, Some(later));
    }

    #[test]
    fn slow_resizes_are_spaced_out() {
        let t0 = Instant::now();
        let mut pace = ResizePace::default();
        assert!(pace.ready(t0));
        pace.done(t0, t0 + Duration::from_millis(2));
        assert!(
            pace.ready(t0 + Duration::from_millis(2)),
            "fast: never held"
        );
        let slow = Duration::from_millis(50);
        pace.done(t0, t0 + slow);
        assert!(!pace.ready(t0 + slow));
        assert!(!pace.ready(t0 + slow + Duration::from_millis(49)));
        assert!(pace.ready(t0 + 2 * slow), "waits as long as it took");
        assert_eq!(pace.next, Some(t0 + 2 * slow));
    }

    #[test]
    fn failed_frames_are_retried_with_backoff() {
        let t0 = Instant::now();
        let mut retry = FrameRetry::default();
        assert!(!retry.take_due(t0));
        retry.failed(t0);
        assert_eq!(retry.due, Some(t0 + FRAME_RETRY_MIN));
        assert!(!retry.take_due(t0), "not yet");
        let t1 = t0 + FRAME_RETRY_MIN;
        assert!(retry.take_due(t1));
        assert!(!retry.take_due(t1), "requested once");
        retry.failed(t1);
        assert_eq!(retry.due, Some(t1 + 2 * FRAME_RETRY_MIN), "waits longer");
        for _ in 0..10 {
            retry.failed(t1);
        }
        assert_eq!(retry.due, Some(t1 + FRAME_RETRY_MAX));
        retry.drawn();
        assert_eq!(retry.due, None);
        retry.failed(t1);
        assert_eq!(retry.due, Some(t1 + FRAME_RETRY_MIN), "starts over");
    }

    #[test]
    fn font_zoom_keeps_every_configurable_size() {
        // The largest size the config accepts stays; zooming past it
        // stops there instead of jumping to a smaller size.
        assert_eq!(font_size(MAX_FONT_SIZE), MAX_FONT_SIZE);
        assert_eq!(font_size(MAX_FONT_SIZE + FONT_STEP), MAX_FONT_SIZE);
        assert_eq!(font_size(MIN_FONT_SIZE - FONT_STEP), MIN_FONT_SIZE);
        let loaded = meltty_config::parse("[font]\nsize = 256\n").expect("valid config");
        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
        assert_eq!(font_size(loaded.config.font.size), 256.0);
    }

    #[test]
    fn earliest_of_optional_instants() {
        let t = Instant::now();
        let u = t + Duration::from_secs(1);
        assert_eq!(earliest(Some(u), Some(t)), Some(t));
        assert_eq!(earliest(None, Some(u)), Some(u));
        assert_eq!(earliest(None, None), None);
    }
}
