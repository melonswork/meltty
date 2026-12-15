//! A window's tab bar: whether it is shown and where, and the titles it
//! shows (kept fresh along with the window title, see
//! [`TermWindow::update_title`]).
//!
//! The pure parts (titles, geometry) are in [`crate::tabs`]; drawing is
//! `paint/tab_bar.rs`.

use std::path::PathBuf;

use meltty_config::Config;

use super::TermWindow;
use crate::layout;
use crate::pane::{Pane, PaneId};
use crate::tabs::bar::{self, BarLayout};
use crate::tabs::title::tab_title;
use crate::tabs::{TabView, title};

/// What the window keeps for its tab bar between frames.
#[derive(Debug)]
pub(super) struct TabBarState {
    /// The home directory, titled `~`.
    home: Option<PathBuf>,
    /// The title of every tab, by index, as last drawn.
    titles: Vec<String>,
}

impl Default for TabBarState {
    fn default() -> TabBarState {
        TabBarState {
            home: std::env::var_os("HOME")
                .filter(|h| !h.is_empty())
                .map(PathBuf::from),
            titles: Vec::new(),
        }
    }
}

impl TabBarState {
    /// Bring the titles up to date with the panes.
    pub(super) fn update_titles(
        &mut self,
        mux: &layout::Mux,
        panes: &std::collections::HashMap<PaneId, Pane>,
    ) {
        self.titles.resize_with(mux.len(), String::new);
        for (tab, slot) in mux.tabs().iter().zip(&mut self.titles) {
            slot.clear();
            let title = panes.get(&tab.focused()).map_or(
                std::borrow::Cow::Borrowed(title::FALLBACK),
                |pane| {
                    tab_title(
                        pane.title.as_deref(),
                        pane.process_name.as_deref(),
                        pane.chrome.cwd.as_deref(),
                        self.home.as_deref(),
                    )
                },
            );
            slot.push_str(&title);
        }
    }

    /// The tabs as the bar shows them (titles from the last
    /// [`TabBarState::update_titles`]).
    pub(super) fn views(&self, active: usize) -> Vec<TabView<'_>> {
        self.titles
            .iter()
            .enumerate()
            .map(|(index, title)| TabView {
                title,
                active: index == active,
            })
            .collect()
    }
}

impl TermWindow {
    /// Height of the tab bar in physical pixels; 0 while it is hidden
    /// (`tabs.visibility`).
    pub(super) fn tab_bar_height(&self, config: &Config) -> u32 {
        if config.tabs.visibility.is_visible(self.mux.len()) {
            bar::height(self.fonts.metrics().cell_height)
        } else {
            0
        }
    }

    /// The title bar over the content, in logical points (none in
    /// fullscreen, where it hides).
    pub(super) fn titlebar_inset(&self) -> f32 {
        if self.fullscreen { 0.0 } else { self.titlebar }
    }

    /// Where the tab bar and its tabs are, while it is shown.
    pub(super) fn tab_bar_layout(&self, config: &Config) -> Option<BarLayout> {
        let rect = layout::tab_bar_rect(
            config,
            self.surface.size(),
            self.fonts.system().scale_factor(),
            self.titlebar_inset(),
            self.tab_bar_height(config),
        )?;
        Some(BarLayout::new(
            rect,
            self.mux.len(),
            self.mux.active(),
            self.fonts.metrics().cell_width,
        ))
    }

    /// Whether `pane` names its tab in the tab bar: it is the focused pane
    /// of its tab and there is more than one tab.
    pub(super) fn names_a_tab(&self, pane: PaneId) -> bool {
        self.mux.len() > 1 && self.mux.tabs().iter().any(|t| t.focused() == pane)
    }

    /// Look up the foreground program of the panes that name background
    /// tabs (the focused one is looked up for the window title). Returns
    /// whether a name changed.
    pub(super) fn refresh_tab_processes(&mut self) -> bool {
        if self.mux.len() < 2 {
            return false;
        }
        let focused = self.mux.focused_pane();
        let mut changed = false;
        for tab in self.mux.tabs() {
            let id = tab.focused();
            if id == focused {
                continue;
            }
            if let Some(pane) = self.panes.get_mut(&id)
                && pane.title.is_none()
            {
                let name = pane.foreground_name();
                if name.is_some() && name != pane.process_name {
                    pane.process_name = name;
                    changed = true;
                }
            }
        }
        changed
    }
}
