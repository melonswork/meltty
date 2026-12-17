//! Progress that programs report with OSC 9;4: keeping each pane's up to
//! date, removing it when what reported it is over, and animating
//! indeterminate progress.
//!
//! The terminal removes progress itself when a new prompt starts (OSC 133
//! `A`). Shells without prompt marks are covered by watching the
//! foreground job: progress reported while a job was in the foreground
//! goes when that job leaves it (it exited or was stopped); progress
//! that came while the shell was in the foreground (a program that
//! exited before the window looked, or a builtin) goes once the shell
//! printed after it, its prompt. A pane's progress also goes with the
//! pane when its program exits.

use std::time::Instant;

use meltty_config::Config;
use meltty_render::Rect;
use meltty_term::{Progress, TermEvent, Terminal};

use super::TermWindow;
use crate::paint::tab_bar::PaneBar;
use crate::pane::{Pane, PaneId};
use crate::tabs::{ProgressOwner, bar, progress};

/// Who reported the progress that just appeared in `pane`: the job in
/// the foreground; else, in a shell (not a program run without one) that
/// marks no prompts, the shell, whose prompt ends it; else nobody.
fn progress_owner(pane: &Pane) -> Option<ProgressOwner> {
    if let Some(job) = pane.foreground_job() {
        return Some(ProgressOwner::Job(job));
    }
    if pane.launched.is_some() {
        return None;
    }
    let term = pane.term().lock();
    let marks = term.current_command().is_some() || term.last_command().is_some();
    (!marks).then_some(ProgressOwner::Shell)
}

impl TermWindow {
    /// `pane`'s program reported `progress` (`None`: removed).
    pub(super) fn on_progress(&mut self, id: PaneId, progress: Option<Progress>) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        if progress.is_none() {
            pane.chrome.progress_owner = None;
        } else if pane.chrome.progress.is_none() {
            pane.chrome.progress_owner = progress_owner(pane);
        }
        if pane.chrome.progress != progress {
            pane.chrome.progress = progress;
            self.window.request_redraw();
        }
        if pane.chrome.progress_owner == Some(ProgressOwner::Shell) {
            // The prompt may have come with it, and with no wake-up of
            // its own: a wake-up still pending took it.
            self.check_progress_owner(id);
        }
    }

    /// `pane` printed something: when what reported its progress is over
    /// (see [`PaneChrome::progress_owner_gone`]), remove the progress.
    ///
    /// [`PaneChrome::progress_owner_gone`]: crate::tabs::PaneChrome::progress_owner_gone
    pub(super) fn check_progress_owner(&mut self, id: PaneId) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        if pane.chrome.progress_owner.is_none() {
            return;
        }
        let printed = matches!(pane.chrome.progress_owner, Some(ProgressOwner::Shell))
            && pane.term().lock().printed_since_progress();
        if !pane
            .chrome
            .progress_owner_gone(pane.foreground_job(), printed)
        {
            return;
        }
        log::debug!("{id}: what reported progress is over");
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
        let top = self.chrome_layout(config).top as f32;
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
