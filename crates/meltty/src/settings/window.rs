//! The settings window as an OS window: a winit window and surface that
//! draws the [`SettingsView`] with the shared renderer and feeds it the
//! window's pointer, keyboard and input method events. What the view asks
//! of the application comes back as [`Effect`]s (see `app/settings.rs`).

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use anyhow::Context;
use meltty_config::options::Page;
use meltty_config::{Action, Appearance, Config, Platform};
use meltty_render::{FrameStatus, Rect, RenderError, Scene, SurfaceOptions, WindowSurface};
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::ModifiersState;
use winit::window::{CursorIcon, Fullscreen, Window, WindowId};

use super::draw::{Canvas, UiFont};
use super::model::Model;
use super::text_field::{ClipboardAccess, MemoryClipboard};
use super::view::{Effect, SettingsView};
use crate::app::Shared;
use crate::clipboard::{Clipboard, Selection};
use crate::config;
use crate::input::keyboard::{self, Keystroke, RawKey};
use crate::platform;
use crate::script::{MouseStep, Step};
use crate::snapshot_mode::write_scene_png;

/// The window's title.
const TITLE: &str = "meltty Settings";
/// The size it opens with, logical pixels.
const SIZE: (f64, f64) = (980.0, 680.0);
/// The smallest it gets, logical pixels.
pub const MIN_SIZE: (f64, f64) = (640.0, 420.0);

/// The settings window.
pub struct SettingsWindow {
    window: Arc<Window>,
    surface: WindowSurface,
    view: SettingsView,
    font: UiFont,
    canvas: Canvas,
    scene: Scene,
    modifiers: ModifiersState,
    /// The input method is on (a text field has the keyboard).
    ime_allowed: bool,
    /// The font list was asked for (once).
    families_asked: bool,
    /// Copy and paste in scripted runs, which never touch the real
    /// clipboard.
    private_clipboard: Option<MemoryClipboard>,
    pointer_text: bool,
    frames: u64,
}

impl std::fmt::Debug for SettingsWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsWindow")
            .field("view", &self.view)
            .field("frames", &self.frames)
            .finish_non_exhaustive()
    }
}

/// The system clipboard as the text fields use it (the command palette's
/// query too).
pub(crate) struct SystemClipboard<'a>(pub(crate) &'a mut Clipboard);

impl ClipboardAccess for SystemClipboard<'_> {
    fn get(&mut self) -> Option<String> {
        self.0.text(Selection::Clipboard)
    }

    fn set(&mut self, text: &str) {
        self.0.set_text(Selection::Clipboard, text);
    }
}

/// The window's title for the config file at `path`: with that file
/// when it is not the default one (`--config`).
fn title(path: Option<&Path>) -> String {
    match path {
        Some(path) if !config::is_default_file(path) => {
            format!("{TITLE} — {}", config::shown_path(path))
        }
        _ => TITLE.to_owned(),
    }
}

impl SettingsWindow {
    /// Open the settings window on `page`. The renderer and the font index
    /// exist: a terminal window opened first.
    pub fn open(
        event_loop: &ActiveEventLoop,
        shared: &mut Shared,
        page: Page,
    ) -> anyhow::Result<SettingsWindow> {
        let config = &shared.settings.config;
        let attributes = Window::default_attributes()
            .with_title(title(shared.settings.path.as_deref()))
            .with_inner_size(LogicalSize::new(SIZE.0, SIZE.1))
            .with_min_inner_size(LogicalSize::new(MIN_SIZE.0, MIN_SIZE.1))
            .with_active(!shared.background);
        let attributes = platform::settings_window_attributes(attributes);
        let window = Arc::new(
            event_loop
                .create_window(attributes)
                .context("creating the settings window")?,
        );
        let scale = window.scale_factor() as f32;
        let spec = config::font_spec(config);
        let index = match &shared.font_index {
            Some(index) => index.clone(),
            None => crate::paint::fonts::Fonts::new(None, &spec, scale)
                .context("loading fonts")?
                .index()
                .clone(),
        };
        let font = UiFont::new(index, &spec, scale).context("loading the interface font")?;
        log::debug!("settings: interface font {:?}", font.family);
        let size = window.inner_size();
        let renderer = shared
            .renderer
            .as_mut()
            .context("no renderer for the settings window")?;
        let surface = renderer.create_surface(
            window.clone(),
            size.width,
            size.height,
            SurfaceOptions::default(),
        )?;
        let model = Model::new(
            config,
            shared.settings.path.clone(),
            Platform::current(),
            shared.appearance,
        );
        window.request_redraw();
        Ok(SettingsWindow {
            window,
            surface,
            view: SettingsView::new(model, page),
            font,
            canvas: Canvas::default(),
            scene: Scene::new(),
            modifiers: ModifiersState::empty(),
            ime_allowed: false,
            families_asked: false,
            private_clipboard: shared.background.then(MemoryClipboard::default),
            pointer_text: false,
            frames: 0,
        })
    }

    /// The winit window id.
    pub fn id(&self) -> WindowId {
        self.window.id()
    }

    /// Bring the window to the front with the keyboard focus.
    pub fn focus(&self) {
        self.window.set_minimized(false);
        platform::focus_window(&self.window);
    }

    /// Whether the window has the keyboard.
    pub fn has_focus(&self) -> bool {
        self.window.has_focus()
    }

    /// Show `page`.
    pub fn show_page(&mut self, page: Page) -> Vec<Effect> {
        let mut effects = self.view.show_page(page, Instant::now());
        self.after_input(&mut effects);
        effects
    }

    /// The surface, for moving it to a new GPU device.
    pub fn surface_mut(&mut self) -> &mut WindowSurface {
        &mut self.surface
    }

    /// Ask for a frame.
    pub fn request_redraw(&self) {
        self.window.request_redraw();
    }

    /// Show the configuration just applied (written here or elsewhere),
    /// and the file's problems, for the system `appearance`.
    pub fn refresh(&mut self, config: &Config, appearance: Appearance) {
        self.view.set_appearance(appearance);
        self.view.refresh(config);
        self.window.request_redraw();
    }

    /// The file changed but cannot be loaded: show why, with `config`
    /// still in effect (a theme preview goes on).
    pub fn reread(&mut self, config: &Config) {
        self.view.reread(config);
        self.window.request_redraw();
    }

    /// The system appearance is now `appearance`, with `config` in effect
    /// (under a theme preview, which goes on). Returns the theme preview
    /// that changes, if one does.
    pub fn set_system_appearance(
        &mut self,
        appearance: Appearance,
        config: &Config,
    ) -> Option<Effect> {
        let preview = self.view.set_system_appearance(appearance, config);
        self.window.request_redraw();
        preview
    }

    /// Whether the font picker waits for the installed families; `true`
    /// once, the caller lists them ([`set_families`](Self::set_families)).
    pub fn take_families_request(&mut self) -> bool {
        if self.view.wants_families() && !self.families_asked {
            self.families_asked = true;
            return true;
        }
        false
    }

    /// The installed monospace families, for the font picker.
    pub fn set_families(&mut self, families: Vec<String>) {
        self.view.set_families(families);
        self.window.request_redraw();
    }

    /// The font index the window's fonts come from.
    pub fn font_index(&self) -> Arc<meltty_font::FontIndex> {
        self.font.index().clone()
    }

    /// Handle a window event.
    pub fn handle_event(&mut self, event: WindowEvent, shared: &mut Shared) -> Vec<Effect> {
        let now = Instant::now();
        let mut effects = match event {
            WindowEvent::CloseRequested => {
                let mut effects = self.view.flush();
                effects.push(Effect::Close);
                effects
            }
            WindowEvent::Resized(size) => {
                self.surface.resize(size.width, size.height);
                self.view.dirty = true;
                Vec::new()
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.font.set_scale_factor(scale_factor as f32);
                self.view.dirty = true;
                Vec::new()
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
                self.view
                    .set_modifiers(keyboard::convert_modifiers(self.modifiers));
                Vec::new()
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } => {
                let unmodified = keyboard::unmodified_key(&event);
                let raw = RawKey::from_winit(&event, &unmodified);
                // Option composes characters in text fields: the key with
                // every modifier held goes to the view, whose fields
                // insert its text and whose shortcuts see Option.
                match Keystroke::new(&raw, self.modifiers, true) {
                    Some(stroke) => self.key(&stroke.bind, shared, now),
                    None => Vec::new(),
                }
            }
            WindowEvent::Ime(ime) => {
                match ime {
                    Ime::Preedit(text, _) => self.view.preedit(Some(&text)),
                    Ime::Commit(text) => {
                        self.view.preedit(None);
                        self.view.text(&text);
                    }
                    Ime::Disabled => self.view.preedit(None),
                    Ime::Enabled => {}
                }
                Vec::new()
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.view
                    .pointer_moved(position.x as f32, position.y as f32);
                Vec::new()
            }
            WindowEvent::CursorLeft { .. } => {
                self.view.pointer_left();
                Vec::new()
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => self.view.mouse_button(state == ElementState::Pressed, now),
            WindowEvent::MouseWheel { delta, .. } => {
                let scale = self.window.scale_factor() as f32;
                match delta {
                    MouseScrollDelta::LineDelta(_, y) => self.view.wheel(y, false, scale),
                    MouseScrollDelta::PixelDelta(PhysicalPosition { y, .. }) => {
                        self.view.wheel(y as f32, true, scale);
                    }
                }
                Vec::new()
            }
            WindowEvent::Focused(false) => {
                // Like leaving a field: what was typed is written.
                self.view.flush()
            }
            _ => Vec::new(),
        };
        self.after_input(&mut effects);
        effects
    }

    fn key(
        &mut self,
        key: &meltty_input::KeyEvent,
        shared: &mut Shared,
        now: Instant,
    ) -> Vec<Effect> {
        match &mut self.private_clipboard {
            Some(clipboard) => self.view.key(key, clipboard, now),
            None => {
                let mut clipboard = SystemClipboard(&mut shared.clipboard);
                self.view.key(key, &mut clipboard, now)
            }
        }
    }

    /// Edit ▸ Copy, Paste, Select All or Find… from the menu bar, for
    /// this window's text fields. `None`: not one of them.
    pub fn edit_action(&mut self, action: &Action, shared: &mut Shared) -> Option<Vec<Effect>> {
        let now = Instant::now();
        let mut effects = Vec::new();
        let taken = match &mut self.private_clipboard {
            Some(clipboard) => self.view.edit_action(action, clipboard, now, &mut effects),
            None => {
                let mut clipboard = SystemClipboard(&mut shared.clipboard);
                self.view
                    .edit_action(action, &mut clipboard, now, &mut effects)
            }
        };
        if !taken {
            return None;
        }
        self.after_input(&mut effects);
        Some(effects)
    }

    /// A step of `MELTTY_DEBUG_ACTIONS` played in this window (actions
    /// are the caller's).
    pub fn simulate(&mut self, step: &Step, shared: &mut Shared) -> Vec<Effect> {
        let now = Instant::now();
        let scale = self.window.scale_factor() as f32;
        let mut effects = match step {
            Step::Mouse(MouseStep::Move(x, y)) => {
                self.view.pointer_moved(*x as f32, *y as f32);
                Vec::new()
            }
            Step::Mouse(MouseStep::Press(MouseButton::Left)) => self.view.mouse_button(true, now),
            Step::Mouse(MouseStep::Release(MouseButton::Left)) => {
                self.view.mouse_button(false, now)
            }
            Step::Mouse(MouseStep::Wheel(lines)) => {
                self.view.wheel(*lines, false, scale);
                Vec::new()
            }
            Step::Mouse(MouseStep::Pixels(px)) => {
                self.view.wheel(*px as f32, true, scale);
                Vec::new()
            }
            Step::Key(combo) => {
                let key = crate::script::key_event(*combo);
                self.view.set_modifiers(key.mods);
                let effects = self.key(&key, shared, now);
                self.view
                    .set_modifiers(keyboard::convert_modifiers(self.modifiers));
                effects
            }
            Step::Type(text) => {
                self.view.text(text);
                Vec::new()
            }
            // Actions, appearances and menus are the application's.
            Step::Mouse(_)
            | Step::Modifiers(_)
            | Step::Action(_)
            | Step::Drop(_)
            | Step::Sleep(_)
            | Step::Appearance(_)
            | Step::Menu(_) => Vec::new(),
        };
        self.after_input(&mut effects);
        effects
    }

    /// After input: draw again when something changed, keep the input
    /// method, its candidate window and the pointer shape in step, and
    /// add the theme to preview if that changed.
    fn after_input(&mut self, effects: &mut Vec<Effect>) {
        effects.extend(self.view.take_preview());
        if self.view.dirty || self.view.animating() {
            self.window.request_redraw();
        }
        let wants_text = self.view.wants_text();
        if wants_text != self.ime_allowed {
            self.ime_allowed = wants_text;
            self.window.set_ime_allowed(wants_text);
        }
        let text = self.view.hovering_text();
        if text != self.pointer_text {
            self.pointer_text = text;
            let icon = if text {
                CursorIcon::Text
            } else {
                CursorIcon::Default
            };
            self.window.set_cursor(icon);
        }
    }

    /// Write what is being typed (the window closes, the app quits).
    pub fn flush(&mut self) -> Vec<Effect> {
        self.view.flush()
    }

    /// Minimize the window.
    pub fn minimize(&self) {
        self.window.set_minimized(true);
    }

    /// Enter or leave fullscreen.
    pub fn toggle_fullscreen(&self) {
        let fullscreen = match self.window.fullscreen() {
            Some(_) => None,
            None => Some(Fullscreen::Borderless(None)),
        };
        self.window.set_fullscreen(fullscreen);
    }

    /// Draw a frame.
    pub fn redraw(&mut self, shared: &mut Shared) -> Result<FrameStatus, RenderError> {
        let Some(renderer) = shared.renderer.as_mut() else {
            return Ok(FrameStatus::Skipped);
        };
        if renderer.is_device_lost() {
            return Err(RenderError::DeviceLost);
        }
        let (width, height) = self.surface.size();
        let now = Instant::now();
        super::build_frame(
            &mut self.view,
            &mut self.font,
            renderer,
            &mut self.canvas,
            &mut self.scene,
            (width, height),
            now,
        );
        self.window.pre_present_notify();
        let status = renderer.render(&mut self.surface, &self.scene)?;
        match status {
            FrameStatus::Drawn => {
                self.frames += 1;
                if let Some(path) = &shared.debug_frame
                    && let Err(e) = write_scene_png(renderer, &self.scene, width, height, path)
                {
                    log::warn!("MELTTY_DEBUG_FRAME_PNG: {e:#}");
                }
            }
            FrameStatus::StaleGlyphs | FrameStatus::Retry => self.window.request_redraw(),
            FrameStatus::Skipped => {}
        }
        if self.view.animating() {
            self.window.request_redraw();
        }
        if let Some(area) = self.view.ime_area {
            self.set_ime_area(area);
        }
        Ok(status)
    }

    fn set_ime_area(&self, area: Rect) {
        self.window.set_ime_cursor_area(
            PhysicalPosition::new(area.x as f64, area.y as f64),
            PhysicalSize::new(area.width.max(1.0) as f64, area.height as f64),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_names_a_file_other_than_the_default_one() {
        assert_eq!(title(None), "meltty Settings");
        let default = meltty_config::default_config_path();
        assert_eq!(title(default.as_deref()), "meltty Settings");
        assert_eq!(
            title(Some(Path::new("/etc/meltty/work.toml"))),
            "meltty Settings — /etc/meltty/work.toml"
        );
        if let Some(home) = meltty_config::path::home_dir()
            && home.parent().is_some()
        {
            let work = home.join(".config/meltty/work.toml");
            assert_eq!(
                title(Some(&work)),
                "meltty Settings — ~/.config/meltty/work.toml"
            );
        }
    }
}
