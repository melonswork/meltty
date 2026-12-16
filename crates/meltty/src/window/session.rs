//! The window as the session saves it (see [`crate::session`]).

use crate::pane::Pane;
use crate::session::{Frame, Layout, SavedPane, TabState, WindowState};

use super::TermWindow;

impl TermWindow {
    /// The window as the session saves it: where it is, its tabs with
    /// their names, splits and focus, and each pane's working directory,
    /// name and colour.
    /// Closed panes kept for `undo_close` are not part of it.
    pub fn session_state(&self) -> WindowState {
        let scale = self.window.scale_factor();
        let size = self.window.inner_size().to_logical::<f64>(scale);
        let frame = Frame {
            position: self.window.outer_position().ok().map(|p| (p.x, p.y)),
            size: Some((size.width, size.height)),
            maximized: self.window.is_maximized(),
            fullscreen: self.window.fullscreen().is_some(),
        };
        let tabs = self
            .mux
            .tabs()
            .iter()
            .map(|tab| {
                let focused = tab
                    .panes()
                    .iter()
                    .position(|&p| p == tab.focused())
                    .unwrap_or(0);
                let layout = Layout::from_tree(tab.split_tree(), &mut |id| {
                    let pane = self.panes.get(&id);
                    SavedPane {
                        cwd: pane.and_then(Pane::current_dir),
                        name: pane.and_then(|p| p.chrome.name.clone()),
                        color: pane.and_then(|p| p.chrome.tab_color),
                    }
                });
                TabState {
                    name: self.tab_bar.name(tab.id()).map(str::to_owned),
                    layout,
                    focused,
                }
            })
            .collect();
        WindowState {
            frame,
            tabs,
            active_tab: self.mux.active(),
        }
    }

    /// Whether any pane is open (not only closed ones kept for
    /// `undo_close`).
    pub fn has_panes(&self) -> bool {
        !self.panes.is_empty()
    }

    /// Whether the tabs, splits, tab names or the window's size changed
    /// since the last call: the session must be saved.
    pub fn take_layout_changed(&mut self) -> bool {
        std::mem::take(&mut self.layout_changed)
    }
}
