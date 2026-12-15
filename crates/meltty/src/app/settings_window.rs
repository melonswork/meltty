//! The application's side of the settings window: opening it (one per
//! application), routing its events, and carrying out what it asks for
//! (applying the file it wrote, opening the file, application actions).

use std::time::Instant;

use meltty_config::options::Page;
use meltty_config::{Action, Config};
use meltty_render::RenderError;
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::WindowId;

use super::{App, UserEvent};
use crate::actions::{self, Command, Request};
use crate::config::Changes;
use crate::script::Step;
use crate::settings::view::Effect;
use crate::settings::window::SettingsWindow;

impl App {
    /// Open the settings window, or bring it to the front.
    pub(super) fn open_settings(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(settings) = &self.settings {
            settings.focus();
            self.script_settings = true;
            return;
        }
        match SettingsWindow::open(event_loop, &mut self.shared, Page::Appearance) {
            Ok(window) => {
                log::info!("settings window opened");
                self.settings = Some(window);
                self.script_settings = true;
            }
            Err(e) => log::error!("cannot open the settings window: {e:#}"),
        }
    }

    /// Whether `id` is the settings window.
    pub(super) fn is_settings(&self, id: WindowId) -> bool {
        self.settings.as_ref().is_some_and(|s| s.id() == id)
    }

    /// Close the settings window, writing what is being typed first.
    fn close_settings(&mut self, event_loop: &ActiveEventLoop) {
        let Some(mut settings) = self.settings.take() else {
            return;
        };
        let effects = settings.flush();
        drop(settings);
        self.script_settings = false;
        self.settings_effects(event_loop, effects);
        self.preview_config(None);
        log::info!("settings window closed");
    }

    /// An event of the settings window.
    pub(super) fn settings_event(&mut self, event_loop: &ActiveEventLoop, event: WindowEvent) {
        if let WindowEvent::RedrawRequested = event {
            self.redraw_settings(event_loop);
            return;
        }
        if let WindowEvent::Focused(focused) = event {
            self.focus.set(focused, Instant::now());
            self.shared.secure_input.set_focused(focused);
            if focused {
                self.script_settings = true;
            }
        }
        let Some(settings) = &mut self.settings else {
            return;
        };
        let effects = settings.handle_event(event, &mut self.shared);
        self.settings_effects(event_loop, effects);
        self.list_fonts();
    }

    fn redraw_settings(&mut self, event_loop: &ActiveEventLoop) {
        let Some(settings) = &mut self.settings else {
            return;
        };
        match settings.redraw(&mut self.shared) {
            Ok(_) => {}
            Err(RenderError::DeviceLost) => {
                if self.gpu_retry.is_none() {
                    self.recover_gpu(event_loop);
                }
            }
            Err(e) => log::error!("drawing the settings window failed: {e}"),
        }
    }

    /// The settings window's timers.
    pub(super) fn settings_timer(&mut self, event_loop: &ActiveEventLoop, now: Instant) {
        if let Some(settings) = &mut self.settings {
            let effects = settings.on_timer(now);
            self.settings_effects(event_loop, effects);
        }
    }

    /// A `MELTTY_DEBUG_ACTIONS` step for the settings window.
    pub(super) fn settings_step(&mut self, event_loop: &ActiveEventLoop, step: Step) {
        let effects = match &step {
            Step::Action(action) => {
                self.settings_action(event_loop, action);
                Vec::new()
            }
            other => match &mut self.settings {
                Some(settings) => settings.simulate(other, &mut self.shared),
                None => Vec::new(),
            },
        };
        self.settings_effects(event_loop, effects);
        self.list_fonts();
    }

    /// Carry out what the settings window asked for.
    fn settings_effects(&mut self, event_loop: &ActiveEventLoop, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                // Applied like an edit made in an editor (the watcher
                // sees the write too, and finds nothing new).
                Effect::Apply(loaded) => self.apply_config(*loaded),
                Effect::Preview(config) => self.preview_config(config.map(|c| *c)),
                Effect::OpenConfigFile => self.open_config_file(),
                Effect::Close => self.close_settings(event_loop),
                Effect::Perform(action) => self.settings_action(event_loop, &action),
            }
        }
    }

    /// Show `config` (a theme being picked) in the terminal windows
    /// without making it the configuration; `None`: back to the
    /// configuration in effect.
    fn preview_config(&mut self, config: Option<Config>) {
        let shown = match config {
            Some(config) => {
                if self.preview_base.is_none() {
                    self.preview_base = Some(self.shared.settings.config.clone());
                }
                config
            }
            None => match self.preview_base.take() {
                Some(base) => base,
                None => return,
            },
        };
        let old = std::mem::replace(&mut self.shared.settings.config, shown);
        let changes = Changes::between(&old, &self.shared.settings.config);
        log::debug!("settings: previewing {changes:?}");
        for window in self.windows.values_mut() {
            window.apply_config(&old, changes, &mut self.shared);
        }
    }

    /// An action while the settings window has the keyboard: what
    /// concerns the application runs as from a terminal window, window
    /// actions apply to the settings window.
    fn settings_action(&mut self, event_loop: &ActiveEventLoop, action: &Action) {
        match actions::command(action) {
            Command::App(Request::CloseWindow) => self.close_settings(event_loop),
            Command::App(Request::OpenSettings) => self.open_settings(event_loop),
            Command::App(request) => {
                let window = self
                    .active_window
                    .filter(|id| self.windows.contains_key(id))
                    .or_else(|| self.windows.keys().next().copied());
                match window {
                    Some(window) => self.request(event_loop, window, request),
                    None if request == Request::Quit => event_loop.exit(),
                    None => {}
                }
            }
            Command::Layout(crate::layout::LayoutCommand::ClosePane)
            | Command::Layout(crate::layout::LayoutCommand::CloseTab) => {
                self.close_settings(event_loop);
            }
            Command::Minimize => {
                if let Some(settings) = &self.settings {
                    settings.minimize();
                }
            }
            Command::ToggleFullscreen => {
                if let Some(settings) = &self.settings {
                    settings.toggle_fullscreen();
                }
            }
            _ => log::debug!("{action}: not an action of the settings window"),
        }
    }

    /// List the installed monospace families on a thread of their own
    /// when the font picker first asks for them (measuring the fonts
    /// takes tens of milliseconds).
    fn list_fonts(&mut self) {
        let Some(settings) = &mut self.settings else {
            return;
        };
        if !settings.take_families_request() {
            return;
        }
        let index = settings.font_index();
        let proxy = self.shared.proxy.clone();
        let spawned = std::thread::Builder::new()
            .name("meltty-font-list".into())
            .spawn(move || {
                let families: Vec<String> = index
                    .monospace_families()
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
                let _ = proxy.send_event(UserEvent::FontFamilies(families));
            });
        if let Err(e) = spawned {
            log::error!("cannot list the fonts: {e}");
        }
    }

    /// The installed monospace families arrived.
    pub(super) fn font_families(&mut self, families: Vec<String>) {
        if let Some(settings) = &mut self.settings {
            settings.set_families(families);
        }
    }
}
