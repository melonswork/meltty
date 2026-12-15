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
    /// The tab colour its program set (OSC 6, OSC 1337 `SetColors=tab`).
    pub tab_color: Option<Rgb>,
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

/// How much a coloured tab that is not active fades into the bar.
const INACTIVE_FADE: f32 = 0.45;

impl ChromeColors {
    /// Background and title colours of a tab: the bar's, or, for a tab
    /// with its own `color`, that colour (faded into the bar while the tab
    /// is not active) with whichever title colour reads better on it.
    pub fn tab(&self, active: bool, color: Option<Rgb>) -> (Rgb, Rgb) {
        match (color, active) {
            (None, true) => (self.active_background, self.active_foreground),
            (None, false) => (self.background, self.foreground),
            (Some(color), active) => {
                let fill = if active {
                    color
                } else {
                    color.mix(self.background, INACTIVE_FADE)
                };
                (
                    fill,
                    readable_on(fill, [self.active_foreground, self.background]),
                )
            }
        }
    }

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

/// Relative luminance (sRGB, WCAG).
fn luminance(c: Rgb) -> f32 {
    let channel = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
}

/// The candidate with the most contrast against `fill`.
fn readable_on(fill: Rgb, candidates: [Rgb; 2]) -> Rgb {
    let contrast = |c: Rgb| {
        let (a, b) = (luminance(fill), luminance(c));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    };
    let [a, b] = candidates;
    if contrast(b) > contrast(a) { b } else { a }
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
    /// The tab colour of its focused pane.
    pub color: Option<Rgb>,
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

    #[test]
    fn coloured_tabs_get_a_readable_title() {
        let colors = ChromeColors::new(&Config::default());
        assert_eq!(
            colors.tab(true, None),
            (colors.active_background, colors.active_foreground)
        );
        assert_eq!(
            colors.tab(false, None),
            (colors.background, colors.foreground)
        );

        let yellow = Rgb::new(250, 220, 60);
        let (fill, title) = colors.tab(true, Some(yellow));
        assert_eq!(fill, yellow);
        assert_eq!(title, colors.background, "dark text on a light tab");

        let navy = Rgb::new(20, 30, 110);
        let (fill, title) = colors.tab(true, Some(navy));
        assert_eq!(fill, navy);
        assert_eq!(title, colors.active_foreground, "light text on a dark tab");

        let (fill, _) = colors.tab(false, Some(yellow));
        assert_eq!(fill, yellow.mix(colors.background, INACTIVE_FADE));
        assert_ne!(fill, yellow, "inactive coloured tabs fade");
    }
}
