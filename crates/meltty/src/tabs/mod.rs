//! Tabs as the user sees them: titles, the tab bar's geometry and hit
//! testing, and progress bars (OSC 9;4).
//!
//! Everything here is pure and tested below each module: the window
//! keeps [`PaneChrome`] up to date from terminal events and handles the
//! mouse on the bar (`window/tab_bar.rs`, `window/progress.rs`),
//! `paint/tab_bar.rs` draws it.
//!
//! - [`title`]: what a tab is called (the program's title, else the
//!   foreground program, else the directory) and ellipsizing.
//! - [`bar`]: where the bar and each tab are, which tab is under the
//!   pointer.
//! - [`progress`]: aggregating the progress of several panes, the part of
//!   a bar that is filled, the indeterminate animation.

pub mod bar;
pub mod progress;
pub mod title;

use std::path::PathBuf;

use meltty_config::Config;
use meltty_term::{Progress, Rgb};

use crate::config::term_rgb;

/// What a pane shows in the window chrome, from its terminal's events.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaneChrome {
    /// The directory its shell reported (OSC 7), for the title when there
    /// is nothing better.
    pub cwd: Option<PathBuf>,
    /// The progress its program reports (OSC 9;4).
    pub progress: Option<Progress>,
    /// The foreground job (process group) when the progress appeared, if
    /// it was not the shell: when that job leaves the foreground the
    /// progress goes (see [`PaneChrome::progress_owner_gone`]).
    pub progress_job: Option<u32>,
}

impl PaneChrome {
    /// Whether the job that reported the progress is no longer in the
    /// foreground (`foreground` is the foreground job now, `None` for the
    /// shell): it exited or was stopped without removing its progress.
    /// Progress the shell itself reported is never taken for gone.
    pub fn progress_owner_gone(&self, foreground: Option<u32>) -> bool {
        self.progress.is_some() && self.progress_job.is_some() && foreground != self.progress_job
    }
}

/// Colours of the tab bar and progress bars, from `[colors.tab_bar]` and
/// `[colors.progress]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChromeColors {
    /// Bar background and inactive tabs.
    pub background: Rgb,
    /// Inactive tab titles.
    pub foreground: Rgb,
    /// The active tab.
    pub active_background: Rgb,
    /// The active tab's title.
    pub active_foreground: Rgb,
    /// Normal and indeterminate progress.
    pub normal: Rgb,
    /// Error progress.
    pub error: Rgb,
    /// Paused progress.
    pub paused: Rgb,
}

impl ChromeColors {
    /// The colours of `config`.
    pub fn new(config: &Config) -> ChromeColors {
        let bar = &config.colors.tab_bar;
        let progress = &config.colors.progress;
        ChromeColors {
            background: term_rgb(bar.background),
            foreground: term_rgb(bar.foreground),
            active_background: term_rgb(bar.active_background),
            active_foreground: term_rgb(bar.active_foreground),
            normal: term_rgb(progress.normal),
            error: term_rgb(progress.error),
            paused: term_rgb(progress.paused),
        }
    }
}

/// One tab as the bar shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabView<'a> {
    /// The title (not yet ellipsized).
    pub title: &'a str,
    /// The tab is the active one.
    pub active: bool,
    /// Progress of its panes, aggregated.
    pub progress: Option<Progress>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use meltty_term::ProgressState;

    #[test]
    fn progress_goes_when_its_job_leaves_the_foreground() {
        let progress = Some(Progress {
            state: ProgressState::Normal,
            percent: Some(10),
        });
        let chrome = PaneChrome {
            progress,
            progress_job: Some(42),
            ..PaneChrome::default()
        };
        assert!(!chrome.progress_owner_gone(Some(42)), "still running");
        assert!(chrome.progress_owner_gone(None), "back at the shell");
        assert!(chrome.progress_owner_gone(Some(43)), "another job");
        let shell = PaneChrome {
            progress,
            ..PaneChrome::default()
        };
        assert!(
            !shell.progress_owner_gone(Some(7)),
            "the shell's own progress"
        );
        let none = PaneChrome {
            progress_job: Some(42),
            ..PaneChrome::default()
        };
        assert!(!none.progress_owner_gone(None), "nothing to clear");
    }
}
