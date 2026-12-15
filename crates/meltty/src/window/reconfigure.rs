//! Applying a reloaded configuration to an open window.
//!
//! Most options are read when they are used (colours of dividers and
//! dimming every frame, keybindings on every key press, the shell when a
//! pane starts); this re-applies the rest, as [`Changes`] lists them.

use meltty_config::Config;
use meltty_config::schema::Decorations;
use meltty_render::SurfaceOptions;

use super::{Blink, TermWindow};
use crate::app::Shared;
use crate::config::{self, Changes};
use crate::platform;
use crate::timestamps::TimeFormat;

impl TermWindow {
    /// Apply the configuration in `shared` that replaced `old`.
    pub fn apply_config(&mut self, old: &Config, changes: Changes, shared: &mut Shared) {
        let config = &shared.settings.config;
        // The cells or the chrome may change; the window keeps its size.
        self.config_size = None;
        if changes.fonts {
            let mut spec = config::font_spec(config);
            // A zoomed window keeps its zoom unless font.size changed.
            if old.font.size == config.font.size {
                spec.size = self.fonts.system().size();
            }
            if let Err(e) = self.fonts.reconfigure(&spec) {
                log::error!("fonts: {e}; keeping the previous fonts");
            }
        }
        if changes.terminal {
            let term_config = config::term_config(config);
            let mut events = Vec::new();
            let ids: Vec<_> = self.panes.keys().copied().collect();
            for id in ids {
                if let Some(pane) = self.panes.get(&id) {
                    events.clear();
                    pane.update(&mut events, |term| term.set_config(term_config.clone()));
                    let events = std::mem::take(&mut events);
                    self.on_term_events(id, events, shared);
                }
            }
            for pane in self.closed.panes() {
                events.clear();
                pane.update(&mut events, |term| term.set_config(term_config.clone()));
            }
        }
        let config = &shared.settings.config;
        if changes.blink {
            self.blink = Blink::new(config);
        }
        if changes.transparency {
            let transparent = config.window.opacity < 1.0;
            self.window.set_transparent(transparent);
            self.window.set_blur(config.window.blur && transparent);
            self.surface.set_options(SurfaceOptions {
                transparent,
                ..self.surface.options()
            });
        }
        if changes.decorations {
            let decorated = config.window.decorations != Decorations::None;
            if decorated != (old.window.decorations != Decorations::None) {
                // winit's switch leaves a plain title bar or none: the
                // content is no longer under a transparent one.
                self.window.set_decorations(decorated);
                self.titlebar = 0.0;
            }
            if (old.window.decorations == Decorations::Transparent)
                != (config.window.decorations == Decorations::Transparent)
            {
                log::info!("window.decorations: a transparent title bar applies to new windows");
            }
        }
        platform::configure_window(&self.window, config);
        if changes.layout {
            self.relayout();
        }
        if self.timestamps.is_some() {
            self.timestamps = Some(TimeFormat::new(
                config.terminal.timestamps_format.as_deref(),
            ));
        }
        // Without a desktop appearance, the background decides.
        self.refresh_color_scheme(shared);
        // Colours, dimming, dividers: drawn from the config every frame.
        self.window.request_redraw();
    }
}
