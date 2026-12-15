//! Progress that programs report with OSC 9;4: keeping each pane's up to
//! date, removing it when the job that reported it is gone, and animating
//! indeterminate progress.
//!
//! The terminal removes progress itself when a new prompt starts (OSC 133
//! `A`). Shells without prompt marks are covered by watching the
//! foreground job: progress reported while a job was in the foreground
//! goes when that job leaves it (it exited or was stopped). A pane's
//! progress also goes with the pane when its program exits.

use std::time::Instant;

use meltty_config::Config;
use meltty_render::Rect;
use meltty_term::{Progress, TermEvent, Terminal};

use super::TermWindow;
use crate::layout;
use crate::paint::tab_bar::PaneBar;
use crate::pane::PaneId;
use crate::tabs::{bar, progress};

impl TermWindow {
    /// `pane`'s program reported `progress` (`None`: removed).
    pub(super) fn on_progress(&mut self, id: PaneId, progress: Option<Progress>) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        if progress.is_none() {
            pane.chrome.progress_job = None;
        } else if pane.chrome.progress.is_none() {
            pane.chrome.progress_job = pane.foreground_job();
        }
        if pane.chrome.progress != progress {
            pane.chrome.progress = progress;
            self.window.request_redraw();
        }
    }

    /// `pane` printed something: when the job that reported its progress
    /// has left the foreground, remove the progress.
    pub(super) fn check_progress_owner(&mut self, id: PaneId) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        if pane.chrome.progress_job.is_none()
            || !pane.chrome.progress_owner_gone(pane.foreground_job())
        {
            return;
        }
        log::debug!("{id}: the job that reported progress is gone");
        let mut events = Vec::new();
        pane.update(&mut events, Terminal::clear_progress);
        // Clearing only reports the progress change, handled here.
        for event in events {
            if let TermEvent::ProgressChanged(progress) = event {
                self.on_progress(id, progress);
            }
        }
    }

    /// The progress of all panes of the window, as one (for the Dock).
    pub fn progress(&self) -> Option<Progress> {
        progress::aggregate(self.panes.values().filter_map(|p| p.chrome.progress))
    }

    /// The progress of tab `index`'s panes, as one.
    pub(super) fn tab_progress(&self, index: usize) -> Option<Progress> {
        let tab = self.mux.tab(index)?;
        progress::aggregate(
            tab.panes()
                .into_iter()
                .filter_map(|id| self.panes.get(&id)?.chrome.progress),
        )
    }

    /// The progress bars along the top of the active tab's panes, drawn
    /// when there is no tab bar to show progress in.
    pub(super) fn pane_bars(
        &self,
        config: &Config,
        layout: &meltty_mux::Layout<PaneId>,
        tile: impl Fn(meltty_mux::Rect) -> Rect,
    ) -> Vec<PaneBar> {
        if !config.tabs.show_progress {
            return Vec::new();
        }
        let thickness = bar::progress_thickness(self.fonts.metrics().cell_height) as f32;
        // Below a transparent title bar, clear of the window buttons.
        let top = layout::px(self.titlebar_inset(), self.fonts.system().scale_factor()) as f32;
        layout
            .panes
            .iter()
            .filter_map(|place| {
                let progress = self.panes.get(&place.pane)?.chrome.progress?;
                let tile = tile(place.rect);
                Some(PaneBar {
                    rect: Rect::new(tile.x, tile.y.max(top), tile.width, thickness),
                    progress,
                })
            })
            .collect()
    }

    /// Where indeterminate progress is in its animation.
    pub(super) fn progress_phase(&self, now: Instant) -> f32 {
        progress::phase(now.saturating_duration_since(self.tab_bar.epoch))
    }

    /// When the next animation frame of indeterminate progress is due:
    /// only while the last frame drew some and the window is visible.
    pub(super) fn progress_deadline(&mut self, now: Instant) -> Option<Instant> {
        if self.tab_bar.animating && !self.occluded {
            Some(*self.tab_bar.next_frame.get_or_insert(now + progress::FRAME))
        } else {
            self.tab_bar.next_frame = None;
            None
        }
    }

    /// Draw the next animation frame when it is due.
    pub(super) fn progress_timer(&mut self, now: Instant) {
        if self.tab_bar.next_frame.is_some_and(|d| d <= now) {
            self.tab_bar.next_frame = None;
            self.window.request_redraw();
        }
    }
}
