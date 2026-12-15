//! The desktop's dark or light appearance, which programs can ask for
//! (`CSI ? 996 n`) or follow (mode 2031).
//!
//! winit tells the window's appearance on macOS (and Windows) and reports
//! changes; where it cannot (X11, Wayland), the configured background
//! decides.

use meltty_config::Rgb;
use meltty_term::ColorScheme;
use winit::window::Theme;

use super::TermWindow;
use crate::app::Shared;

/// The scheme for the window theme `theme`, or for the background colour
/// `background` when the theme is unknown.
fn scheme(theme: Option<Theme>, background: Rgb) -> ColorScheme {
    match theme {
        Some(Theme::Light) => ColorScheme::Light,
        Some(Theme::Dark) => ColorScheme::Dark,
        None => {
            let (white, black) = (Rgb::new(255, 255, 255), Rgb::new(0, 0, 0));
            if background.contrast_ratio(black) > background.contrast_ratio(white) {
                ColorScheme::Light
            } else {
                ColorScheme::Dark
            }
        }
    }
}

impl TermWindow {
    /// The colour scheme programs in this window are told.
    pub(super) fn color_scheme(&self, shared: &Shared) -> ColorScheme {
        scheme(
            self.window.theme(),
            shared.settings.config.colors.background,
        )
    }

    /// Tell every pane the current colour scheme (programs that follow it
    /// get a report when it changed).
    pub(super) fn refresh_color_scheme(&mut self, shared: &mut Shared) {
        let scheme = self.color_scheme(shared);
        let ids: Vec<_> = self.panes.keys().copied().collect();
        let mut events = Vec::new();
        for id in ids {
            if let Some(pane) = self.panes.get(&id) {
                pane.update(&mut events, |term| term.set_color_scheme(scheme));
                let events = std::mem::take(&mut events);
                self.on_term_events(id, events, shared);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_theme_decides_else_the_background() {
        let dark = Rgb::new(0x16, 0x18, 0x1d);
        let light = Rgb::new(0xfb, 0xfb, 0xfa);
        assert_eq!(scheme(Some(Theme::Light), dark), ColorScheme::Light);
        assert_eq!(scheme(Some(Theme::Dark), light), ColorScheme::Dark);
        assert_eq!(scheme(None, dark), ColorScheme::Dark);
        assert_eq!(scheme(None, light), ColorScheme::Light);
        assert_eq!(scheme(None, Rgb::new(0x40, 0x40, 0x40)), ColorScheme::Dark);
    }
}
