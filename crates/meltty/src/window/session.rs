//! The window as the session saves it (see [`crate::session`]).

use meltty_config::layouts::{self, LayoutPane, LayoutTab, LayoutWindow};
use meltty_config::{Colors, Rgb};

use crate::named_layouts;
use crate::pane::Pane;
use crate::session::{self, Frame, Layout, SavedPane, TabState, WindowState};

use super::TermWindow;

impl TermWindow {
    /// The window as the session saves it: where it is, its tabs with
    /// their names, splits and focus, and each pane's working directory,
    /// name and colour.
    /// Closed panes kept for `undo_close` are not part of it, nor panes
    /// showing a temporary file (the scrollback pager's: the file is gone
    /// when meltty starts again), nor tabs left without panes.
    pub fn session_state(&self) -> WindowState {
        let scale = self.window.scale_factor();
        let size = self.window.inner_size().to_logical::<f64>(scale);
        let frame = Frame {
            position: self.window.outer_position().ok().map(|p| (p.x, p.y)),
            size: Some((size.width, size.height)),
            maximized: self.window.is_maximized(),
            fullscreen: self.window.fullscreen().is_some(),
        };
        let shows_temp_file = |id: &_| self.panes.get(id).is_some_and(|p| p.temp_file.is_some());
        let mut tabs = Vec::new();
        let mut active_tab = 0;
        for (i, tab) in self.mux.tabs().iter().enumerate() {
            if let Some(tree) = session::prune(tab.split_tree(), &mut |id| !shows_temp_file(id)) {
                let focused = tree
                    .panes()
                    .iter()
                    .position(|&&p| p == tab.focused())
                    .unwrap_or(0);
                let layout = Layout::from_tree(tree, &mut |id| {
                    let pane = self.panes.get(&id);
                    SavedPane {
                        cwd: pane.and_then(Pane::current_dir),
                        name: pane.and_then(|p| p.chrome.name.clone()),
                        color: pane.and_then(|p| p.chrome.tab_color),
                    }
                });
                tabs.push(TabState {
                    name: self.tab_bar.name(tab.id()).map(str::to_owned),
                    layout,
                    focused,
                });
            }
            if i == self.mux.active() {
                // A tab left out is active: the one before it is.
                active_tab = tabs.len().saturating_sub(1);
            }
        }
        WindowState {
            frame,
            tabs,
            active_tab,
        }
    }

    /// The window as a named layout (Save Layout As…): its tabs with
    /// their names, splits, sizes and focus, and each pane's directory,
    /// name, colour (by the theme's name for it, from `colors`) and the
    /// program it runs when that is not the shell: the job in its
    /// foreground, else what it was started with. Panes showing a
    /// temporary file (the scrollback pager's: the file is gone when the
    /// layout opens) are left out, as from the session.
    pub fn as_layout(&self, colors: &Colors) -> layouts::Layout {
        let shows_temp_file = |id: &_| self.panes.get(id).is_some_and(|p| p.temp_file.is_some());
        let mut tabs = Vec::new();
        let mut active = 0;
        for (i, tab) in self.mux.tabs().iter().enumerate() {
            if let Some(tree) = session::prune(tab.split_tree(), &mut |id| !shows_temp_file(id)) {
                let focused = tree
                    .panes()
                    .iter()
                    .position(|&&p| p == tab.focused())
                    .unwrap_or(0);
                let root = named_layouts::node_from_tree(tree, &mut |id| {
                    let Some(pane) = self.panes.get(&id) else {
                        return LayoutPane::default();
                    };
                    let foreground = pane.foreground_job().and_then(meltty_pty::process_args);
                    let color = pane
                        .chrome
                        .tab_color
                        .map(|c| named_layouts::pane_color(Rgb::new(c.r, c.g, c.b), colors));
                    LayoutPane {
                        cwd: pane.current_dir(),
                        command: named_layouts::saved_command(pane.launched.as_deref(), foreground),
                        name: pane.chrome.name.clone(),
                        color,
                    }
                });
                tabs.push(LayoutTab {
                    name: self.tab_bar.name(tab.id()).map(str::to_owned),
                    root,
                    focused,
                });
            }
            if i == self.mux.active() {
                // A tab left out is active: the one before it is.
                active = tabs.len().saturating_sub(1);
            }
        }
        layouts::Layout {
            windows: vec![LayoutWindow { tabs, active }],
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
