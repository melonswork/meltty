//! The dark or light appearance: the system's, which a theme with
//! `mode = "system"` follows, and the terminal's, which programs can ask
//! for (`CSI ? 996 n`) or follow (mode 2031).
//!
//! Programs are told the appearance of the colours in effect (the
//! background), so that a program picking its own colours matches the
//! terminal's whatever the system's appearance is.

use meltty_config::{Appearance, Rgb};
use meltty_term::ColorScheme;
use winit::window::Theme;

use super::TermWindow;
use crate::app::Shared;

/// The system appearance winit reports as `theme`.
pub(crate) fn of_theme(theme: Theme) -> Appearance {
    match theme {
        Theme::Light => Appearance::Light,
        Theme::Dark => Appearance::Dark,
    }
}

/// The scheme programs are told for the background colour `background`.
fn scheme(background: Rgb) -> ColorScheme {
    match Appearance::of_background(background) {
        Appearance::Light => ColorScheme::Light,
        Appearance::Dark => ColorScheme::Dark,
    }
}

impl TermWindow {
    /// The colour scheme programs in this window are told.
    pub(super) fn color_scheme(&self, shared: &Shared) -> ColorScheme {
        scheme(shared.settings.config.colors.background)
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
    fn the_background_decides_the_scheme() {
        assert_eq!(scheme(Rgb::new(0x16, 0x18, 0x1d)), ColorScheme::Dark);
        assert_eq!(scheme(Rgb::new(0xfb, 0xfb, 0xfa)), ColorScheme::Light);
        assert_eq!(scheme(Rgb::new(0x40, 0x40, 0x40)), ColorScheme::Dark);
        assert_eq!(of_theme(Theme::Light), Appearance::Light);
        assert_eq!(of_theme(Theme::Dark), Appearance::Dark);
    }
}
