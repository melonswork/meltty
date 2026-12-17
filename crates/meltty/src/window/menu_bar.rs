//! The menu bar of a window (ADR 0008): what the macOS menu bar shows
//! about it, and on Linux, which has no menu bar, the same menus drawn
//! from the title row's menu button.

use meltty_config::Platform;

use super::TermWindow;
use crate::actions::Request;
use crate::app::Shared;
use crate::menu::Keys;
use crate::menu::bar::{BarState, linux_menu};
use crate::menu::drawn::Anchor;
use crate::menu::modes::TermState;

impl TermWindow {
    /// What the menu bar shows while this window is in front: which
    /// items can do something, which are on, the tabs and the focused
    /// pane's terminal modes.
    pub fn bar_state(&self, shared: &Shared) -> BarState {
        let (has_selection, terminal) = match self.focused_pane() {
            Some(pane) => {
                let term = pane.term().lock();
                (term.selection_range().is_some(), Some(TermState::of(&term)))
            }
            None => (false, None),
        };
        let tab = self.mux.active_tab();
        BarState {
            situation: Some(self.situation(has_selection, shared)),
            zoomed: tab.zoomed().is_some(),
            broadcasting: tab.is_broadcasting(),
            watch_activity: self.watching_activity(),
            watch_silence: self.watching_silence(),
            timestamps: self.timestamps.is_some(),
            fullscreen: self.fullscreen,
            copy_mode: self.copy_has_keyboard(),
            quick_select: self.quick_select_has_keyboard(),
            secure_input: shared.secure_input.is_on(),
            tabs: self.tab_bar.current_titles(&self.mux, &self.panes),
            terminal,
        }
    }

    /// The menus the menu button opens, built for now.
    pub(super) fn button_menu(&self, shared: &Shared) -> crate::menu::Menu {
        let keys = Keys {
            keybindings: &shared.settings.config.keybindings,
            platform: Platform::current(),
        };
        linux_menu(&keys, &self.bar_state(shared))
    }

    /// Open the menus of the menu button at `anchor` (below the button,
    /// or at the pointer for a right click on the title row), or close
    /// them if they are open.
    pub(super) fn open_bar_menu(&mut self, anchor: Anchor, shared: &Shared) {
        if self.bar_menu_open() {
            self.close_menu();
            return;
        }
        let menu = self.button_menu(shared);
        let pane = self.mux.focused_pane();
        self.open_drawn_menu(pane, menu, anchor, true);
    }

    /// Choose the item at `path` (titles) of the menus the Linux menu
    /// button opens (the application menu's items are at the top, with
    /// or without `meltty/` before them). `None`: no such item; `Some`
    /// with what the application should do.
    pub fn choose_menu_item(
        &mut self,
        path: &[&str],
        shared: &mut Shared,
    ) -> Option<Option<Request>> {
        let menu = self.button_menu(shared);
        let entry = menu
            .find_entry(path)
            .or_else(|| menu.find_entry(path.strip_prefix(&["meltty"])?))?;
        log::info!(
            "menu: {} (enabled: {}, checked: {:?})",
            path.join(" ▸ "),
            entry.enabled,
            entry.checked
        );
        let command = entry.enabled.then(|| entry.command.clone());
        Some(command.and_then(|command| self.run_menu_command(None, command, shared)))
    }
}
