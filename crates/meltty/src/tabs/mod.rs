//! Tabs as the user sees them: titles, the tab bar's geometry and hit
//! testing, progress bars (OSC 9;4), tab colours (OSC 6) and the
//! activity and bell marks of background tabs, and of panes watched for
//! activity.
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
//! - [`row`]: the unified title row, the title bar and the tab bar in one
//!   (`window.decorations = "unified"`): where its tabs and buttons are,
//!   what is under the pointer, double clicks on its empty space.

pub mod bar;
pub mod progress;
pub mod row;
pub mod title;

use std::path::PathBuf;

use meltty_config::Config;
use meltty_term::{Progress, Rgb, TermEvent};

use crate::config::term_rgb;
use crate::watch::Watch;

/// What a pane shows in the window chrome, from its terminal's events.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaneChrome {
    /// The directory its shell reported (OSC 7), for the title when there
    /// is nothing better.
    pub cwd: Option<PathBuf>,
    /// The progress its program reports (OSC 9;4).
    pub progress: Option<Progress>,
    /// Who reported the progress, as far as the window could tell when
    /// it appeared: when that is over the progress goes (see
    /// [`PaneChrome::progress_owner_gone`]).
    pub progress_owner: Option<ProgressOwner>,
    /// The name given with `rename_pane`: shown instead of its program's
    /// title (in its title bar, and the tab's and window's while it has
    /// the focus).
    pub name: Option<String>,
    /// The pane's colour: picked with `pane_color` or set by its program
    /// (OSC 6, OSC 1337 `SetColors=tab`), whichever came last. Its title
    /// bar or handle has it, and its tab while it is the tab's focused
    /// pane.
    pub tab_color: Option<Rgb>,
    /// It printed something while its tab was in the background.
    pub activity: bool,
    /// The bell rang while its tab was in the background.
    pub bell: bool,
    /// The bell rang while it was not the focused pane of its tab: its
    /// title bar marks it until it gets the focus.
    pub title_bell: bool,
    /// What is watched in it (`watch_activity`, `watch_silence`) and
    /// what was seen.
    pub watch: Watch,
}

/// Who reported a pane's progress (OSC 9;4), which says when it is over
/// for shells that do not mark their prompts (OSC 133 `A` removes it in
/// those that do) if the program never removes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressOwner {
    /// The job (process group) in the foreground: the progress goes when
    /// that job leaves the foreground.
    Job(u32),
    /// The shell was in the foreground, and it marks no prompts: a
    /// program that exited before the window looked, or a builtin. The
    /// progress goes once the shell, still in the foreground, printed
    /// after it (its next prompt).
    Shell,
}

/// A mark on a tab: something happened there since it was last active.
/// Later ones are stronger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mark {
    /// New output.
    Activity,
    /// The bell rang.
    Bell,
    /// A watched pane printed (or fell silent) and has not been looked
    /// at since; shown on the active tab too.
    Watched,
}

impl PaneChrome {
    /// Name the pane; a blank name goes back to its program's title.
    pub fn set_name(&mut self, name: &str) {
        let name = name.trim();
        self.name = (!name.is_empty()).then(|| name.to_owned());
    }

    /// Take the colour the pane's program set ([`TermEvent::TabColorChanged`]:
    /// OSC 6, OSC 1337 `SetColors=tab`) as the pane's colour, in place of
    /// one picked before. Returns whether `event` was that; other events
    /// change nothing.
    pub fn take_color(&mut self, event: &TermEvent) -> bool {
        match event {
            TermEvent::TabColorChanged(color) => {
                self.tab_color = *color;
                true
            }
            _ => false,
        }
    }

    /// The mark this pane puts on its tab.
    pub fn mark(&self) -> Option<Mark> {
        if self.watch.noticed() {
            Some(Mark::Watched)
        } else if self.bell {
            Some(Mark::Bell)
        } else if self.activity {
            Some(Mark::Activity)
        } else {
            None
        }
    }

    /// Its tab is active: the marks have been seen.
    pub fn clear_marks(&mut self) {
        self.activity = false;
        self.bell = false;
    }

    /// Whether what reported the progress is over (`foreground` is the
    /// foreground job now, `None` for the shell; `printed`: the pane
    /// printed after the progress was reported): its job left the
    /// foreground (exited or stopped) without removing its progress, or
    /// the shell that had it printed on (its prompt). Progress without
    /// an owner (a shell's that marks prompts, a program run without a
    /// shell) is never taken for gone.
    pub fn progress_owner_gone(&self, foreground: Option<u32>, printed: bool) -> bool {
        if self.progress.is_none() {
            return false;
        }
        match self.progress_owner {
            Some(ProgressOwner::Job(job)) => foreground != Some(job),
            Some(ProgressOwner::Shell) => foreground.is_none() && printed,
            None => false,
        }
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
    /// Paused progress, and the bell mark.
    pub paused: Rgb,
}

/// How much a coloured tab that is not active fades into the bar.
const INACTIVE_FADE: f32 = 0.45;

/// How much the titles in the unified row of a window that is not active
/// fade into their background.
const INACTIVE_WINDOW_FADE: f32 = 0.4;

impl ChromeColors {
    /// The colours of a unified title row while its window is not the
    /// active one: the titles fade, as the system's title bars do.
    #[must_use]
    pub fn dimmed(&self) -> ChromeColors {
        ChromeColors {
            foreground: self.foreground.mix(self.background, INACTIVE_WINDOW_FADE),
            active_foreground: self
                .active_foreground
                .mix(self.active_background, INACTIVE_WINDOW_FADE),
            ..*self
        }
    }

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
pub(crate) fn readable_on(fill: Rgb, candidates: [Rgb; 2]) -> Rgb {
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
    /// Activity or bell in its panes since it was last active, or
    /// activity in a watched one not looked at yet.
    pub mark: Option<Mark>,
    /// A pane of it is watched (`watch_activity`, `watch_silence`): a
    /// ring after the title.
    pub watched: bool,
    /// The key combo that goes to it (`tabs.show_shortcuts`), drawn
    /// dimmed at its right where there is room.
    pub shortcut: Option<&'a str>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use meltty_term::ProgressState;

    #[test]
    fn a_blank_pane_name_goes_back_to_the_title() {
        let mut chrome = PaneChrome::default();
        chrome.set_name("  logs ");
        assert_eq!(chrome.name.as_deref(), Some("logs"));
        chrome.set_name(" \t");
        assert_eq!(chrome.name, None);
    }

    #[test]
    fn progress_goes_when_its_job_leaves_the_foreground() {
        let progress = Some(Progress {
            state: ProgressState::Normal,
            percent: Some(10),
        });
        let chrome = PaneChrome {
            progress,
            progress_owner: Some(ProgressOwner::Job(42)),
            ..PaneChrome::default()
        };
        assert!(!chrome.progress_owner_gone(Some(42), true), "still running");
        assert!(chrome.progress_owner_gone(None, false), "back at the shell");
        assert!(chrome.progress_owner_gone(Some(43), false), "another job");
        let unowned = PaneChrome {
            progress,
            ..PaneChrome::default()
        };
        assert!(
            !unowned.progress_owner_gone(None, true),
            "a shell with prompt marks, or a program without a shell"
        );
        let none = PaneChrome {
            progress_owner: Some(ProgressOwner::Job(42)),
            ..PaneChrome::default()
        };
        assert!(!none.progress_owner_gone(None, true), "nothing to clear");
    }

    #[test]
    fn progress_the_shell_had_goes_when_it_prints_its_prompt() {
        // `/usr/bin/printf '\e]9;4;1;55\a'` exited before the window
        // looked, or a builtin printed it, in a shell without prompt
        // marks.
        let chrome = PaneChrome {
            progress: Some(Progress {
                state: ProgressState::Normal,
                percent: Some(55),
            }),
            progress_owner: Some(ProgressOwner::Shell),
            ..PaneChrome::default()
        };
        assert!(!chrome.progress_owner_gone(None, false), "nothing after it");
        assert!(chrome.progress_owner_gone(None, true), "the prompt");
        assert!(
            !chrome.progress_owner_gone(Some(42), true),
            "a job in the foreground prints"
        );
    }

    #[test]
    fn the_bell_mark_wins_over_activity() {
        let mut chrome = PaneChrome::default();
        assert_eq!(chrome.mark(), None);
        chrome.activity = true;
        assert_eq!(chrome.mark(), Some(Mark::Activity));
        chrome.bell = true;
        assert_eq!(chrome.mark(), Some(Mark::Bell));
        assert!(
            Mark::Bell > Mark::Activity,
            "a tab shows its strongest mark"
        );
        chrome.clear_marks();
        assert_eq!(chrome.mark(), None);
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

    #[test]
    fn an_inactive_windows_row_fades_its_titles() {
        let colors = ChromeColors::new(&Config::default());
        let dim = colors.dimmed();
        assert_eq!(
            (dim.background, dim.active_background),
            (colors.background, colors.active_background),
            "the fills stay"
        );
        assert_eq!(
            dim.foreground,
            colors
                .foreground
                .mix(colors.background, INACTIVE_WINDOW_FADE)
        );
        assert_eq!(
            dim.active_foreground,
            colors
                .active_foreground
                .mix(colors.active_background, INACTIVE_WINDOW_FADE)
        );
        assert_eq!(dim.normal, colors.normal, "progress keeps its colours");
    }
}
