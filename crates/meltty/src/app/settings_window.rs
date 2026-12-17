//! The application's side of the settings window: opening it (one per
//! application), routing its events, and carrying out what it asks for
//! (applying the file it wrote, opening the file, application actions).

use std::time::Instant;

use meltty_config::options::Page;
use meltty_config::{Action, Appearance, Config};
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

    /// Open the settings window (or bring it to the front) on `page`.
    pub(super) fn open_settings_page(&mut self, event_loop: &ActiveEventLoop, page: Page) {
        self.open_settings(event_loop);
        if let Some(settings) = &mut self.settings {
            let effects = settings.show_page(page);
            self.settings_effects(event_loop, effects);
        }
    }

    /// Whether the settings window has the keyboard.
    pub(super) fn settings_has_focus(&self) -> bool {
        self.settings
            .as_ref()
            .is_some_and(SettingsWindow::has_focus)
    }

    /// Whether the settings window is in front for the menu bar: it has
    /// the keyboard, or a scripted run plays its steps there (its windows
    /// never take the keyboard).
    pub(super) fn settings_in_front(&self) -> bool {
        self.settings_has_focus()
            || (self.shared.background && self.script_settings && self.settings.is_some())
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
    pub(super) fn preview_config(&mut self, config: Option<Config>) {
        let Some(shown) =
            self.preview
                .show(config, &self.shared.settings.config, self.shared.appearance)
        else {
            return;
        };
        let old = std::mem::replace(&mut self.shared.settings.config, shown);
        let changes = Changes::between(&old, &self.shared.settings.config);
        log::debug!("settings: previewing {changes:?}");
        for window in self.windows.values_mut() {
            window.apply_config(&old, changes, &mut self.shared);
        }
    }

    /// An action while the settings window has the keyboard (a key, a
    /// menu bar item, a script's step), as [`settings_route`] sends it:
    /// window actions and editing apply to the settings window, what
    /// concerns the application runs as from a terminal window, and the
    /// rest runs in the terminal window in front, which comes to the
    /// front to show it.
    pub(super) fn settings_action(&mut self, event_loop: &ActiveEventLoop, action: &Action) {
        let front = self.front_window();
        match (settings_route(action), actions::command(action)) {
            (_, Command::App(Request::CloseWindow)) => self.close_settings(event_loop),
            (_, Command::App(Request::OpenSettings)) => self.open_settings(event_loop),
            (SettingsRoute::Settings, Command::Layout(_)) => self.close_settings(event_loop),
            (SettingsRoute::Settings, Command::Minimize) => {
                if let Some(settings) = &self.settings {
                    settings.minimize();
                }
            }
            (SettingsRoute::Settings, Command::ToggleFullscreen) => {
                if let Some(settings) = &self.settings {
                    settings.toggle_fullscreen();
                }
            }
            (SettingsRoute::Settings, _) => {
                let effects = match &mut self.settings {
                    Some(settings) => settings.edit_action(action, &mut self.shared),
                    None => None,
                };
                self.settings_effects(event_loop, effects.unwrap_or_default());
            }
            (SettingsRoute::App, Command::App(request)) => match front {
                Some(window) => self.request(event_loop, window, request),
                None if request == Request::Quit => event_loop.exit(),
                None => {}
            },
            (_, _) => {
                // A scripted run's windows never take the keyboard (it
                // stays with the app in front): its next steps go there.
                let scripted = self.shared.background;
                self.script_settings &= !scripted;
                let Some(window) = front.and_then(|id| self.windows.get_mut(&id)) else {
                    log::debug!("{action}: no terminal window to run it in");
                    return;
                };
                if !scripted {
                    window.focus();
                }
                let request = window.perform(action, &mut self.shared);
                if let (Some(id), Some(request)) = (front, request) {
                    self.request(event_loop, id, request);
                }
            }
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

/// Where an action goes while the settings window has the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsRoute {
    /// The settings window's: closing it (also `close_pane` and
    /// `close_tab`, whose keys close windows that have no panes),
    /// minimizing it, full screen, and Copy, Paste, Select All and
    /// Find… for its text fields.
    Settings,
    /// The application's, the same from any window.
    App,
    /// A terminal window's (New Tab, Split Pane Right, Increase Font
    /// Size …): the one in front runs it.
    Terminal,
}

/// Where `action` goes while the settings window has the keyboard.
pub(super) fn settings_route(action: &Action) -> SettingsRoute {
    use crate::layout::LayoutCommand as L;
    if crate::menu::is_app_action(action) {
        return SettingsRoute::App;
    }
    match actions::command(action) {
        Command::App(Request::CloseWindow)
        | Command::Layout(L::ClosePane | L::CloseTab)
        | Command::Minimize
        | Command::ToggleFullscreen
        | Command::Copy
        | Command::Paste(crate::clipboard::Selection::Clipboard)
        | Command::SelectAll
        | Command::Find => SettingsRoute::Settings,
        _ => SettingsRoute::Terminal,
    }
}

/// A theme the settings window previews in the terminal windows. While
/// it is shown, the configuration they show is not the one in effect,
/// which is kept here to go back to.
#[derive(Debug, Default)]
pub(super) struct ThemePreview {
    /// The configuration in effect, while a preview is shown.
    base: Option<Config>,
}

impl ThemePreview {
    /// Show `preview` (`None`: go back) where the terminal windows show
    /// `shown`, on the system `appearance`. Returns what they show now,
    /// `None` when that does not change.
    pub(super) fn show(
        &mut self,
        preview: Option<Config>,
        shown: &Config,
        appearance: Appearance,
    ) -> Option<Config> {
        match preview {
            Some(mut config) => {
                config.set_system_appearance(appearance);
                if self.base.is_none() {
                    self.base = Some(shown.clone());
                }
                Some(config)
            }
            None => self.base.take(),
        }
    }

    /// The configuration in effect: the one under a preview, else
    /// `shown`, what the terminal windows show.
    pub(super) fn in_effect<'a>(&'a self, shown: &'a Config) -> &'a Config {
        self.base.as_ref().unwrap_or(shown)
    }

    /// The system appearance is now `appearance`: going back shows the
    /// colours of the configuration in effect for it.
    pub(super) fn set_system_appearance(&mut self, appearance: Appearance) {
        if let Some(base) = &mut self.base {
            base.set_system_appearance(appearance);
        }
    }

    /// A configuration was loaded and put in effect: it replaces the
    /// preview.
    pub(super) fn end(&mut self) {
        self.base = None;
    }
}

#[cfg(test)]
mod tests {
    use meltty_config::{Platform, parse_for};

    use super::*;

    fn config(src: &str) -> Config {
        let mut config = parse_for(src, Platform::Linux).unwrap().config;
        config.set_system_appearance(Appearance::Dark);
        config
    }

    #[test]
    fn every_action_goes_somewhere_while_the_settings_window_is_in_front() {
        use SettingsRoute as R;
        let route = |action: Action| settings_route(&action);
        assert_eq!(route(Action::Paste), R::Settings, "into its text field");
        assert_eq!(route(Action::Copy), R::Settings);
        assert_eq!(route(Action::SelectAll), R::Settings);
        assert_eq!(route(Action::Find), R::Settings, "its search field");
        assert_eq!(route(Action::ClosePane), R::Settings, "closes it");
        assert_eq!(route(Action::CloseWindow), R::Settings);
        assert_eq!(route(Action::Minimize), R::Settings);
        assert_eq!(route(Action::Quit), R::App);
        assert_eq!(route(Action::NewWindow), R::App);
        assert_eq!(route(Action::OpenConfigFile), R::App);
        // The rest runs in the terminal window in front: nothing the
        // menu bar offers is dropped.
        for action in [
            Action::NewTab,
            Action::SplitRight,
            Action::IncreaseFontSize,
            Action::FindNext,
            Action::JumpToSession,
            Action::ToggleBroadcastInput,
            Action::PasteHistory,
        ] {
            assert_eq!(route(action.clone()), R::Terminal, "{action}");
        }
    }

    #[test]
    fn a_preview_goes_back_to_the_configuration_in_effect() {
        let mut preview = ThemePreview::default();
        let in_effect = config("");
        let nord = config("theme = \"Nord\"");
        let dracula = config("theme = \"Dracula\"");
        assert_eq!(preview.show(None, &in_effect, Appearance::Dark), None);
        let shown = preview.show(Some(nord.clone()), &in_effect, Appearance::Dark);
        assert_eq!(shown.as_ref(), Some(&nord));
        assert_eq!(preview.in_effect(&nord), &in_effect);
        // Another theme: still the same one to go back to.
        let shown = preview.show(Some(dracula.clone()), &nord, Appearance::Dark);
        assert_eq!(shown.as_ref(), Some(&dracula));
        assert_eq!(
            preview.show(None, &dracula, Appearance::Dark),
            Some(in_effect)
        );
        assert_eq!(preview.show(None, &dracula, Appearance::Dark), None);
        assert_eq!(preview.in_effect(&dracula), &dracula);
        // A loaded configuration replaces it.
        preview.show(Some(nord.clone()), &dracula, Appearance::Dark);
        preview.end();
        assert_eq!(preview.show(None, &nord, Appearance::Dark), None);
    }

    #[test]
    fn a_preview_goes_back_to_the_colours_of_the_system_appearance() {
        let mut preview = ThemePreview::default();
        let in_effect = config("");
        let nord = config("theme = \"Nord\"");
        let light = meltty_config::builtin_theme("meltty Light").unwrap();
        let dark = meltty_config::builtin_theme("meltty Dark").unwrap();
        assert_eq!(in_effect.colors.background, dark.background);
        preview.show(Some(nord.clone()), &in_effect, Appearance::Dark);
        // The system switches to light while the preview is shown.
        preview.set_system_appearance(Appearance::Light);
        assert_eq!(
            preview.in_effect(&nord).colors.background,
            light.background,
            "the settings window shows the light one"
        );
        let back = preview.show(None, &nord, Appearance::Light).unwrap();
        assert_eq!(back.colors.background, light.background);
        // The preview itself takes the system appearance it is shown on.
        let followed = config("theme = { dark = \"Nord\" }");
        let shown = preview
            .show(Some(followed), &in_effect, Appearance::Light)
            .unwrap();
        assert_eq!(shown.colors.background, light.background);
    }
}
