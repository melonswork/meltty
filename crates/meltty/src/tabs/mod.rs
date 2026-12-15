//! Tabs as the user sees them: titles and the tab bar's geometry and hit
//! testing.
//!
//! Everything here is pure and tested below each module: `window/tabs.rs`
//! keeps [`PaneChrome`] up to date from terminal events and handles the
//! mouse on the bar, `paint/tab_bar.rs` draws it.
//!
//! - [`title`]: what a tab is called (the program's title, else the
//!   foreground program, else the directory) and ellipsizing.
//! - [`bar`]: where the bar and each tab are, which tab is under the
//!   pointer.

pub mod bar;
pub mod title;

use std::path::PathBuf;

use meltty_config::Config;
use meltty_term::Rgb;

use crate::config::term_rgb;

/// What a pane shows in the window chrome, from its terminal's events.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaneChrome {
    /// The directory its shell reported (OSC 7), for the title when there
    /// is nothing better.
    pub cwd: Option<PathBuf>,
}

/// Colours of the tab bar, from `[colors.tab_bar]`.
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
}

impl ChromeColors {
    /// The colours of `config`.
    pub fn new(config: &Config) -> ChromeColors {
        let bar = &config.colors.tab_bar;
        ChromeColors {
            background: term_rgb(bar.background),
            foreground: term_rgb(bar.foreground),
            active_background: term_rgb(bar.active_background),
            active_foreground: term_rgb(bar.active_foreground),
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
}
