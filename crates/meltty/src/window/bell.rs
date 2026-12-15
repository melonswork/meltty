//! The bell (BEL), as `terminal.bell` says: `visual` flashes the pane
//! with an overlay that fades out over [`FLASH`], `audible` plays the
//! system alert sound. Either way the pane's tab is marked when it is in
//! the background, and a window without focus asks for the user's
//! attention (the Dock icon bounces once on macOS).

use std::time::{Duration, Instant};

use meltty_config::schema::Bell;
use winit::window::UserAttentionType;

use super::TermWindow;
use crate::app::Shared;
use crate::pane::PaneId;
use crate::platform;

/// How long a visual bell takes to fade out.
pub const FLASH: Duration = Duration::from_millis(180);

/// Bells closer together than this ring once (a program printing many
/// BELs makes one flash and one sound).
const MIN_GAP: Duration = Duration::from_millis(100);

/// How strong the flash is at `elapsed` after the bell: 1 at first, 0 when
/// it is over.
pub fn flash_level(elapsed: Duration) -> f32 {
    1.0 - (elapsed.as_secs_f32() / FLASH.as_secs_f32()).clamp(0.0, 1.0)
}

impl TermWindow {
    /// The program in `pane` rang the bell.
    pub(super) fn ring(&mut self, pane: PaneId, shared: &Shared) {
        let mode = shared.settings.config.terminal.bell;
        if mode == Bell::None {
            return;
        }
        self.mark_bell(pane);
        let now = Instant::now();
        if self
            .last_bell
            .is_some_and(|last| now.saturating_duration_since(last) < MIN_GAP)
        {
            return;
        }
        self.last_bell = Some(now);
        match mode {
            Bell::Visual => {
                self.flashes.insert(pane, now);
                self.window.request_redraw();
            }
            Bell::Audible => platform::beep(),
            Bell::None => {}
        }
        if !self.focused {
            self.window
                .request_user_attention(Some(UserAttentionType::Informational));
        }
    }

    /// Before a frame: set each flashing pane's overlay level and drop the
    /// flashes that are over. Returns whether a flash is still fading (the
    /// next frame must be drawn too).
    pub(super) fn animate_bell(&mut self, now: Instant) -> bool {
        if self.flashes.is_empty() {
            return false;
        }
        self.flashes
            .retain(|_, start| now.saturating_duration_since(*start) < FLASH);
        for (id, pane) in &mut self.panes {
            pane.render.decor.flash = self.flashes.get(id).map_or(0.0, |start| {
                flash_level(now.saturating_duration_since(*start))
            });
        }
        !self.flashes.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flashes_fade_out() {
        assert_eq!(flash_level(Duration::ZERO), 1.0);
        let half = flash_level(FLASH / 2);
        assert!((half - 0.5).abs() < 0.01, "{half}");
        assert_eq!(flash_level(FLASH), 0.0);
        assert_eq!(flash_level(FLASH * 3), 0.0);
    }
}
