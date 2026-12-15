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
use meltty_config::Config;
use meltty_config::schema::{Bell, Decorations, StartupMode};
use meltty_input::{KeyEvent, KeyState, encode_focus, encode_key, encode_paste, encode_text};
use meltty_mux::{LayoutParams, PaneClosed, Size, Tab};
use meltty_pty::ExitStatus;
use meltty_render::{
    FrameStatus, Rect, RenderError, Renderer, RendererOptions, SurfaceOptions, WindowSurface,
};
use meltty_term::{Scroll, TermEvent, TermModes, TermSize};
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{Ime, Modifiers, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::window::{Fullscreen, UserAttentionType, Window, WindowId};

use crate::actions::{self, Request};
use crate::app::Shared;
use crate::clipboard::Selection;
use crate::config;
use crate::input::keyboard::{self, RawKey, SwallowedKeys};
use crate::io::Notify;
use crate::paint::cursor::Preedit;
use crate::paint::fonts::Fonts;
use crate::paint::{FrameParams, Painter, PanePaint, images};
use crate::pane::{Pane, PaneId, PaneLaunch};
use crate::platform;
use crate::snapshot_mode::write_scene_png;

/// Title of windows whose program set none.
const DEFAULT_TITLE: &str = "meltty";
/// A blinking cursor stops blinking (stays on) after this long without
/// keyboard input, so an idle window costs no CPU.
const BLINK_IDLE_STOP: Duration = Duration::from_secs(15);
/// Font zoom step and limits, in points.
const FONT_STEP: f32 = 1.0;
const FONT_MIN: f32 = 4.0;
const FONT_MAX: f32 = 200.0;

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

/// One terminal window.
pub struct TermWindow {
    window: Arc<Window>,
    surface: WindowSurface,
    mux: meltty_mux::Window<PaneId>,
    panes: HashMap<PaneId, Pane>,
    fonts: Fonts,
    painter: Painter,
    focused: bool,
    occluded: bool,
    modifiers: Modifiers,
    swallowed: SwallowedKeys,
    blink: Blink,
    /// A synchronized update holds drawing until then.
    sync_deadline: Option<Instant>,
    /// The terminals must be resized to the layout before drawing.
    layout_dirty: bool,
    title: String,
    ime_area: Option<(i32, i32)>,
    /// Scratch buffer for encoded input.
    input: Vec<u8>,
    /// Scratch buffer for terminal events produced on the main thread.
    events: Vec<TermEvent>,
    /// Panes closed since [`TermWindow::take_closed`] was last called.
    closed: Vec<PaneId>,
    frames: u64,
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
    /// Open a window running `launch` in its first pane `pane`, whose IO
    /// threads report to `notify`.
    pub fn open(
        event_loop: &ActiveEventLoop,
        shared: &mut Shared,
        pane: PaneId,
        notify: Arc<dyn Notify>,
        launch: &PaneLaunch,
    ) -> anyhow::Result<TermWindow> {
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
        let mut attributes = Window::default_attributes()
            .with_title(DEFAULT_TITLE)
            .with_inner_size(initial_size(config, &fonts))
            .with_transparent(transparent)
            .with_decorations(config.window.decorations != Decorations::None);
        attributes = match config.window.startup_mode {
            StartupMode::Windowed => attributes,
            StartupMode::Maximized => attributes.with_maximized(true),
            StartupMode::Fullscreen => {
                attributes.with_fullscreen(Some(Fullscreen::Borderless(None)))
            }
        };
        let attributes = platform::window_attributes(attributes, config);
        let window = Arc::new(
            event_loop
                .create_window(attributes)
                .context("creating the window")?,
        );
        // Placed on a display with another scale than the guess.
        if fonts.set_scale_factor(window.scale_factor() as f32) {
            let _ = window.request_inner_size(initial_size(config, &fonts));
        }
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

        let mut this = TermWindow {
            window,
            surface,
            mux: meltty_mux::Window::new(Tab::new(pane)),
            panes: HashMap::new(),
            fonts,
            painter: Painter::new(),
            focused: false,
            occluded: false,
            modifiers: Modifiers::default(),
            swallowed: SwallowedKeys::default(),
            blink: Blink::new(config),
            sync_deadline: None,
            layout_dirty: false,
            title: DEFAULT_TITLE.to_owned(),
            ime_area: None,
            input: Vec::new(),
            events: Vec::new(),
            closed: Vec::new(),
            frames: 0,
        };
        let size = this.pane_size(config, pane);
        let new = Pane::spawn(pane, launch, config, size, notify)
            .with_context(|| format!("starting {}", describe(launch)))?;
        this.panes.insert(pane, new);
        this.window.request_redraw();
        Ok(this)
    }

    /// The winit window id.
    pub fn id(&self) -> WindowId {
        self.window.id()
    }

    /// The panes in this window.
    pub fn pane_ids(&self) -> impl Iterator<Item = PaneId> + '_ {
        self.panes.keys().copied()
    }

    /// Panes closed since the last call (by actions; exits are reported
    /// by the application itself).
    pub fn take_closed(&mut self) -> std::vec::Drain<'_, PaneId> {
        self.closed.drain(..)
    }

    /// Frames drawn so far.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// The window's fonts.
    pub fn fonts_mut(&mut self) -> &mut Fonts {
        &mut self.fonts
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
        let (width, height) = self.surface.size();
        let scale = self.fonts.system().scale_factor();
        let pad_x = px(config.window.padding.x, scale);
        let pad_y = px(config.window.padding.y, scale);
        let m = self.fonts.metrics();
        LayoutParams {
            area: meltty_mux::Rect::new(
                pad_x as i32,
                pad_y as i32,
                width.saturating_sub(2 * pad_x),
                height.saturating_sub(2 * pad_y),
            ),
            divider: px(config.panes.divider_width, scale),
            min_pane: Size::new(m.cell_width * 2, m.cell_height),
            cell: Some(Size::new(m.cell_width, m.cell_height)),
            padding: 0,
        }
    }

    /// The terminal size of `pane` in the current layout.
    fn pane_size(&self, config: &Config, pane: PaneId) -> TermSize {
        let params = self.layout_params(config);
        let m = self.fonts.metrics();
        let (cols, rows) = self
            .mux
            .tabs()
            .iter()
            .find(|t| t.contains(pane))
            .and_then(|t| t.layout(&params).pane(pane).map(|p| (p.cols, p.rows)))
            .unwrap_or((0, 0));
        TermSize {
            cols: cols.max(2),
            rows: rows.max(1),
            cell_width: u16::try_from(m.cell_width).unwrap_or(u16::MAX),
            cell_height: u16::try_from(m.cell_height).unwrap_or(u16::MAX),
        }
    }

    /// The layout changed (window size, scale, font size, panes): resize
    /// the terminals before the next frame. Coalesces the bursts of resize
    /// events a window manager sends while animating, so terminals reflow
    /// and programs get `SIGWINCH` once per frame at most.
    fn relayout(&mut self) {
        self.layout_dirty = true;
        self.window.request_redraw();
    }

    /// Resize every pane's terminal and PTY to the current layout.
    fn resize_panes(&mut self, shared: &mut Shared) {
        self.layout_dirty = false;
        let config = &shared.settings.config;
        let params = self.layout_params(config);
        let m = *self.fonts.metrics();
        let mut events = std::mem::take(&mut self.events);
        let mut resized = Vec::new();
        for tab in self.mux.tabs() {
            for layout in tab.layout(&params).panes {
                let size = TermSize {
                    cols: layout.cols.max(2),
                    rows: layout.rows.max(1),
                    cell_width: u16::try_from(m.cell_width).unwrap_or(u16::MAX),
                    cell_height: u16::try_from(m.cell_height).unwrap_or(u16::MAX),
                };
                if let Some(pane) = self.panes.get_mut(&layout.pane) {
                    events.clear();
                    pane.resize(size, &mut events);
                    if !events.is_empty() {
                        resized.push((layout.pane, std::mem::take(&mut events)));
                    }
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
    pub fn on_wake(&mut self, pane: PaneId) {
        if self.visible(pane) {
            self.window.request_redraw();
        } else if let Some(pane) = self.panes.get(&pane) {
            // Not drawn: take the wake-up so the next one is sent.
            pane.io().take_wake();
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
                TermEvent::Bell => self.bell(&shared.settings.config),
                TermEvent::CursorStyleChanged(_) => {
                    self.blink.reset(Instant::now());
                    self.window.request_redraw();
                }
                // TODO(app): stage 2 uses mouse modes (pointer shape,
                // reporting) and the alternate screen (scroll wheel).
                _ => {}
            }
        }
    }

    /// The program in `pane` exited. Returns whether the window has no
    /// panes left and must close.
    pub fn on_pane_exited(&mut self, pane: PaneId, status: ExitStatus) -> bool {
        log::info!("{pane}: {status}");
        self.close_pane(pane)
    }

    /// Remove `pane` (its PTY is hung up). Returns whether it was the
    /// window's last pane.
    pub fn close_pane(&mut self, pane: PaneId) -> bool {
        self.closed.push(pane);
        match self.mux.close_pane(pane) {
            Ok(PaneClosed::Window) => {
                self.panes.remove(&pane);
                return true;
            }
            Ok(PaneClosed::Pane { .. } | PaneClosed::Tab { .. }) => {}
            Err(e) => log::debug!("{pane}: {e}"),
        }
        self.panes.remove(&pane);
        self.relayout();
        self.update_title();
        false
    }

    fn update_title(&mut self) {
        let title = self
            .focused_pane()
            .and_then(|p| p.title.as_deref())
            .filter(|t| !t.is_empty())
            .unwrap_or(DEFAULT_TITLE);
        if title != self.title {
            self.window.set_title(title);
            self.title = title.to_owned();
        }
    }

    fn bell(&self, config: &Config) {
        // TODO(app): stage 2 flashes the pane (visual bell) or plays a
        // sound.
        if config.terminal.bell != Bell::None && !self.focused {
            self.window
                .request_user_attention(Some(UserAttentionType::Informational));
        }
    }

    // --- window events ---

    /// Handle a window event other than redraws.
    pub fn handle_event(&mut self, event: WindowEvent, shared: &mut Shared) -> Option<Request> {
        match event {
            WindowEvent::CloseRequested => return Some(Request::CloseWindow),
            WindowEvent::Resized(size) => {
                self.surface.resize(size.width, size.height);
                self.relayout();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if self.fonts.set_scale_factor(scale_factor as f32) {
                    log::debug!("scale factor {scale_factor}");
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
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers,
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } => return self.keyboard_input(&event, shared),
            WindowEvent::Ime(ime) => self.ime(ime),
            _ => {}
        }
        None
    }

    fn set_focus(&mut self, focused: bool) {
        self.focused = focused;
        if !focused {
            self.swallowed.clear();
        }
        self.blink.reset(Instant::now());
        if let Some(pane) = self.panes.get(&self.mux.focused_pane()) {
            let reporting = pane
                .term()
                .lock()
                .modes()
                .contains(TermModes::FOCUS_REPORTING);
            self.input.clear();
            if encode_focus(focused, reporting, &mut self.input) {
                pane.write(self.input.as_slice());
            }
        }
        self.window.request_redraw();
    }

    fn keyboard_input(
        &mut self,
        event: &winit::event::KeyEvent,
        shared: &mut Shared,
    ) -> Option<Request> {
        let config = &shared.settings.config;
        let unmodified = keyboard::unmodified_key(event);
        let raw = RawKey::from_winit(event, &unmodified);
        let alt = platform::alt_is_alt(config, &self.modifiers);
        let key = keyboard::convert(&raw, self.modifiers.state(), alt)?;
        if key.state == KeyState::Release && self.swallowed.take(event.physical_key) {
            return None;
        }
        if let Some(binding) = config.keybindings.lookup(&key) {
            let action = binding.action.clone();
            log::debug!("{:?} → {action}", binding.combo);
            self.swallowed.swallow(event.physical_key);
            return actions::perform(&action, self, shared);
        }
        self.send_key(&key);
        None
    }

    fn send_key(&mut self, key: &KeyEvent) {
        let Some(pane) = self.focused_pane() else {
            return;
        };
        let modes = pane.term().lock().keyboard_modes();
        let mut input = std::mem::take(&mut self.input);
        input.clear();
        if encode_key(key, &modes, &mut input) {
            self.write_input(&input);
        }
        self.input = input;
    }

    fn ime(&mut self, ime: Ime) {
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
                let modes = pane.term().lock().keyboard_modes();
                let mut input = std::mem::take(&mut self.input);
                input.clear();
                if encode_text(&text, &modes, &mut input) {
                    self.write_input(&input);
                }
                self.input = input;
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

    /// Send typed input to the focused pane (every pane of the tab while
    /// broadcasting), scrolled to the bottom.
    pub fn write_input(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.blink.reset(Instant::now());
        let mut scrolled = false;
        for id in self.mux.active_tab().input_panes() {
            if let Some(pane) = self.panes.get(&id) {
                pane.write(bytes);
                let mut term = pane.term().lock();
                if term.grid().display_offset() != 0 {
                    scrolled |= term.scroll_display(Scroll::Bottom);
                }
            }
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

    /// Paste text from `selection` into the focused pane (bracketed when
    /// the program asked for it).
    pub fn paste(&mut self, shared: &mut Shared, selection: Selection) {
        let Some(text) = shared.clipboard.text(selection) else {
            return;
        };
        let Some(pane) = self.focused_pane() else {
            return;
        };
        let bracketed = pane
            .term()
            .lock()
            .modes()
            .contains(TermModes::BRACKETED_PASTE);
        if let Some(danger) = meltty_input::paste_danger(&text, bracketed) {
            // TODO(app): stage 2 asks before pasting.
            log::info!("pasting text with {danger:?}");
        }
        let mut input = Vec::with_capacity(text.len() + 12);
        if encode_paste(&text, bracketed, &mut input) {
            self.write_input(&input);
        }
    }

    /// Change the font size of this window (font zoom), keeping the window
    /// size: the panes get more or fewer cells.
    pub fn set_font_size(&mut self, points: f32) {
        let points = points.clamp(FONT_MIN, FONT_MAX);
        if self.fonts.set_size(points) {
            log::debug!("font size {points} pt");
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

    /// Close the focused pane. Returns whether the window is now empty.
    pub fn close_focused_pane(&mut self) -> bool {
        let pane = self.mux.focused_pane();
        log::info!("{pane}: closed");
        self.close_pane(pane)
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
        let mut next = self.sync_deadline;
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
    pub fn on_timer(&mut self, now: Instant) {
        if self.sync_deadline.is_some_and(|d| d <= now) {
            self.sync_deadline = None;
            self.window.request_redraw();
        }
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
        if self.layout_dirty {
            self.resize_panes(shared);
        }
        let config = &shared.settings.config;
        let Some(renderer) = shared.renderer.as_mut() else {
            return Ok(FrameStatus::Skipped);
        };
        let params = self.layout_params(config);
        let tab = self.mux.active_tab();
        let layout = tab.layout(&params);
        let focused = tab.focused();
        let (width, height) = self.surface.size();
        let single = layout.panes.len() == 1;
        let mut paints = Vec::with_capacity(layout.panes.len());
        for pane in self.panes.values_mut() {
            let Some(place) = layout.pane(pane.id()) else {
                continue;
            };
            pane.update_snapshot();
            let is_focused = pane.id() == focused;
            paints.push(PanePaint {
                render: &mut pane.render,
                tile: tile(place.rect, params.area, width, height),
                origin: (place.content.x as f32, place.content.y as f32),
                focused: self.focused && is_focused,
                active: single || is_focused,
                preedit: pane.preedit.as_ref(),
            });
        }
        let dividers: Vec<Rect> = layout.dividers.iter().map(|d| rect(d.rect)).collect();
        let frame = FrameParams {
            background: config::term_rgb(config.colors.background),
            opacity: config.window.opacity,
            blink_on: self.blink.on,
            unfocused_cursor: config.cursor.unfocused,
            dim_inactive: config.panes.dim_inactive,
            dividers: &dividers,
            divider_color: config::term_rgb(config.colors.divider),
            ligatures: config.font.ligatures,
        };
        self.painter
            .build(renderer, &mut self.fonts, &mut paints, &frame);
        drop(paints);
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
                if let Some(path) = &shared.debug_frame
                    && let Err(e) =
                        write_scene_png(renderer, self.painter.scene(), width, height, path)
                {
                    log::warn!("MELTTY_DEBUG_FRAME_PNG: {e:#}");
                }
            }
            // The atlas was reset after building: build and draw again.
            FrameStatus::StaleGlyphs => self.window.request_redraw(),
            FrameStatus::Skipped => {}
        }
        self.update_ime_area(&layout);
        Ok(status)
    }

    /// Tell the input method where the cursor is, for its candidate window.
    fn update_ime_area(&mut self, layout: &meltty_mux::Layout<PaneId>) {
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

/// Logical pixels → physical pixels.
fn px(logical: f32, scale: f32) -> u32 {
    (logical.max(0.0) * scale).round() as u32
}

/// The inner size for `window.columns × window.lines` cells plus padding.
fn initial_size(config: &Config, fonts: &Fonts) -> PhysicalSize<u32> {
    let m = fonts.metrics();
    let scale = fonts.system().scale_factor();
    let cols = u32::from(config.window.columns.max(2));
    let rows = u32::from(config.window.lines.max(1));
    PhysicalSize::new(
        cols * m.cell_width + 2 * px(config.window.padding.x, scale),
        rows * m.cell_height + 2 * px(config.window.padding.y, scale),
    )
}

/// A mux rectangle for the renderer.
fn rect(r: meltty_mux::Rect) -> Rect {
    Rect::new(r.x as f32, r.y as f32, r.width as f32, r.height as f32)
}

/// A pane's tile, extended over the window padding where it touches the
/// edge of the pane area, so a pane background reaches the window edge.
fn tile(r: meltty_mux::Rect, area: meltty_mux::Rect, width: u32, height: u32) -> Rect {
    let left = if r.x <= area.x { 0 } else { r.x };
    let top = if r.y <= area.y { 0 } else { r.y };
    let right = if r.right() >= area.right() {
        width as i32
    } else {
        r.right()
    };
    let bottom = if r.bottom() >= area.bottom() {
        height as i32
    } else {
        r.bottom()
    };
    Rect::new(
        left as f32,
        top as f32,
        (right - left).max(0) as f32,
        (bottom - top).max(0) as f32,
    )
}

/// What a pane runs, for messages.
fn describe(launch: &PaneLaunch) -> String {
    match &launch.command {
        Some(command) => command
            .iter()
            .map(|a| a.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" "),
        None => "the shell".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_reach_the_window_edges() {
        let area = meltty_mux::Rect::new(10, 8, 100, 50);
        let t = tile(area, area, 120, 66);
        assert_eq!((t.x, t.y, t.width, t.height), (0.0, 0.0, 120.0, 66.0));
        let left = meltty_mux::Rect::new(10, 8, 40, 50);
        let t = tile(left, area, 120, 66);
        assert_eq!((t.x, t.width), (0.0, 50.0));
    }

    #[test]
    fn logical_to_physical() {
        assert_eq!(px(6.0, 2.0), 12);
        assert_eq!(px(-1.0, 2.0), 0);
        assert_eq!(px(1.3, 1.5), 2);
    }
}
