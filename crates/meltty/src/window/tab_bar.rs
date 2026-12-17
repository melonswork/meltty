//! A window's tab bar (on its own, or in a unified title row, see
//! `title_row.rs`): whether it is shown and where, the titles it shows
//! (kept fresh along with the window title, see
//! [`TermWindow::update_title`]; a name given with `rename_tab` comes
//! first), and the mouse on it: a click activates a tab, a middle click
//! closes it, dragging a tab moves it.
//!
//! The pure parts (titles, geometry) are in [`crate::tabs`]; drawing is
//! `paint/tab_bar.rs`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use meltty_config::{Config, Platform};
use meltty_mux::TabId;
use meltty_term::{Progress, Rgb};
use winit::event::{ElementState, MouseButton};

use super::TermWindow;
use crate::actions::Request;
use crate::app::Shared;
use crate::input::mouse::{self, is_menu_click};
use crate::layout::{self, ChromeLayout, TopChrome};
use crate::menu::Keys;
use crate::menu::drawn::Anchor;
use crate::menu::tab::{TabEnv, tab_menu};
use crate::pane::{Pane, PaneId};
use crate::tabs::bar::{self, BarLayout};
use crate::tabs::title::tab_title;
use crate::tabs::{Mark, TabView, title};

/// The title of a tab (its id and focused pane): the name it was given,
/// else its focused pane's title.
fn title_of<'a>(
    names: &'a HashMap<TabId, String>,
    home: Option<&Path>,
    (tab, focused): (TabId, PaneId),
    panes: &'a HashMap<PaneId, Pane>,
) -> Cow<'a, str> {
    if let Some(name) = names.get(&tab) {
        return Cow::Borrowed(name);
    }
    panes
        .get(&focused)
        .map_or(Cow::Borrowed(title::FALLBACK), |pane| {
            tab_title(
                pane.named_title(),
                pane.process_name.as_deref(),
                pane.chrome.cwd.as_deref(),
                home,
            )
        })
}

/// What the window keeps for its tab bar between frames.
#[derive(Debug)]
pub(super) struct TabBarState {
    /// The home directory, titled `~`.
    home: Option<PathBuf>,
    /// The title of every tab, by index, as last drawn.
    titles: Vec<String>,
    /// Names given to tabs (`rename_tab`), shown instead of their titles.
    names: HashMap<TabId, String>,
    /// The progress of every tab, by index, as last drawn.
    progress: Vec<Option<Progress>>,
    /// The colour of every tab, by index, as last drawn.
    colors: Vec<Option<Rgb>>,
    /// The mark of every tab, by index, as last drawn.
    marks: Vec<Option<Mark>>,
    /// Whether a pane of every tab is watched, by index, as last drawn.
    watched: Vec<bool>,
    /// The shortcut labels of the first tabs, by index (empty: none).
    shortcuts: Vec<String>,
    /// Output in background tabs before this is not activity: panes
    /// redraw when they are resized.
    pub(super) quiet_until: Option<Instant>,
    /// The left button went down on a tab (the active one now).
    drag: Option<TabDrag>,
    /// When indeterminate progress animations start.
    pub(super) epoch: Instant,
    /// The last frame drew indeterminate progress.
    pub(super) animating: bool,
    /// The last frame drew pane title bars: their foreground programs are
    /// looked up too.
    pub(super) pane_titles: bool,
    /// When the next animation frame is due.
    pub(super) next_frame: Option<Instant>,
}

/// A press on a tab, which becomes a drag that moves the tab once the
/// pointer has moved far enough.
#[derive(Debug, Clone, Copy)]
struct TabDrag {
    /// Where the button went down.
    press_x: i32,
    /// The pointer moved past [`bar::DRAG_THRESHOLD`].
    moving: bool,
}

/// Whether a mouse button event was for the tab bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum BarInput {
    /// Not on the bar: the panes get it.
    Elsewhere,
    /// The bar took it; the application may have to act.
    Handled(Option<Request>),
}

impl Default for TabBarState {
    fn default() -> TabBarState {
        TabBarState {
            home: std::env::var_os("HOME")
                .filter(|h| !h.is_empty())
                .map(PathBuf::from),
            titles: Vec::new(),
            names: HashMap::new(),
            progress: Vec::new(),
            colors: Vec::new(),
            marks: Vec::new(),
            watched: Vec::new(),
            shortcuts: Vec::new(),
            quiet_until: None,
            drag: None,
            epoch: Instant::now(),
            animating: false,
            pane_titles: false,
            next_frame: None,
        }
    }
}

impl TabBarState {
    /// The name given to `tab`, if any.
    pub(super) fn name(&self, tab: TabId) -> Option<&str> {
        self.names.get(&tab).map(String::as_str)
    }

    /// Name `tab`; a blank name goes back to the automatic title.
    pub(super) fn set_name(&mut self, tab: TabId, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            self.names.remove(&tab);
        } else {
            self.names.insert(tab, name.to_owned());
        }
    }

    /// Bring the titles, colours and marks up to date with the panes.
    pub(super) fn update_titles(
        &mut self,
        mux: &layout::Mux,
        panes: &std::collections::HashMap<PaneId, Pane>,
    ) {
        self.titles.resize_with(mux.len(), String::new);
        self.colors.clear();
        self.colors.extend(
            mux.tabs()
                .iter()
                .map(|tab| panes.get(&tab.focused()).and_then(|p| p.chrome.tab_color)),
        );
        self.marks.clear();
        self.marks.resize(mux.len(), None);
        self.watched.clear();
        self.watched.resize(mux.len(), false);
        for (id, pane) in panes {
            let Some(index) = mux.tab_of(*id) else {
                continue;
            };
            if let (Some(mark), Some(slot)) = (pane.chrome.mark(), self.marks.get_mut(index)) {
                *slot = (*slot).max(Some(mark));
            }
            if let Some(slot) = self.watched.get_mut(index) {
                *slot |= pane.chrome.watch.is_watched();
            }
        }
        if !self.names.is_empty() {
            // Closed tabs keep no names.
            self.names
                .retain(|id, _| mux.tabs().iter().any(|tab| tab.id() == *id));
        }
        for (tab, slot) in mux.tabs().iter().zip(&mut self.titles) {
            slot.clear();
            slot.push_str(&title_of(
                &self.names,
                self.home.as_deref(),
                (tab.id(), tab.focused()),
                panes,
            ));
        }
    }

    /// The tabs' titles now (whether the bar is shown or not).
    pub(super) fn current_titles(
        &self,
        mux: &layout::Mux,
        panes: &HashMap<PaneId, Pane>,
    ) -> Vec<String> {
        mux.tabs()
            .iter()
            .map(|tab| {
                let tab = (tab.id(), tab.focused());
                title_of(&self.names, self.home.as_deref(), tab, panes).into_owned()
            })
            .collect()
    }

    /// The tabs as the bar shows them (titles from the last
    /// [`TabBarState::update_titles`], progress from the last
    /// [`TabBarState::set_progress`]).
    pub(super) fn views(&self, active: usize) -> Vec<TabView<'_>> {
        self.titles
            .iter()
            .enumerate()
            .map(|(index, title)| TabView {
                title,
                active: index == active,
                progress: self.progress.get(index).copied().flatten(),
                color: self.colors.get(index).copied().flatten(),
                mark: self.marks.get(index).copied().flatten(),
                watched: self.watched.get(index).copied().unwrap_or(false),
                shortcut: self
                    .shortcuts
                    .get(index)
                    .filter(|s| !s.is_empty())
                    .map(String::as_str),
            })
            .collect()
    }

    /// Take the shortcut labels of the tabs from `config`'s keybindings,
    /// or none without `tabs.show_shortcuts`.
    pub(super) fn set_shortcuts(&mut self, config: &Config) {
        self.shortcuts = if config.tabs.show_shortcuts {
            title::tab_shortcuts(&config.keybindings, Platform::current())
        } else {
            Vec::new()
        };
    }

    /// Set the progress of every tab, by index.
    pub(super) fn set_progress(&mut self, progress: impl IntoIterator<Item = Option<Progress>>) {
        self.progress.clear();
        self.progress.extend(progress);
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

    /// What is over the content at the top: a transparent title bar or
    /// a unified title row, as fullscreen and the tabs leave them.
    pub(super) fn top_chrome(&self, config: &Config) -> TopChrome {
        self.title_bar.top(
            config,
            self.mux.len(),
            self.fullscreen,
            self.fonts.system().scale_factor(),
            self.fonts.metrics().cell_height,
        )
    }

    /// Where the window chrome is now.
    pub(super) fn chrome_layout(&self, config: &Config) -> ChromeLayout {
        ChromeLayout::new(
            config,
            self.surface.size(),
            self.fonts.system().scale_factor(),
            self.top_chrome(config),
            self.tab_bar_height(config),
        )
    }

    /// Where the tabs are while they are shown: in the tab bar, or in a
    /// unified title row.
    pub(super) fn tab_bar_layout(&self, config: &Config) -> Option<BarLayout> {
        let Some(rect) = self.chrome_layout(config).tab_bar else {
            return self.row_layout(config)?.tabs;
        };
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
    /// tabs and of those with title bars (the focused one is looked up for
    /// the window title). Returns whether a name changed.
    pub(super) fn refresh_tab_processes(&mut self) -> bool {
        let bars = self.tab_bar.pane_titles;
        if self.mux.len() < 2 && !bars {
            return false;
        }
        let focused = self.mux.focused_pane();
        let mut changed = false;
        // The panes that name tabs, and those with title bars.
        let shown = self.mux.active_tab().panes();
        let naming = self.mux.tabs().iter().map(|t| t.focused());
        let ids: Vec<PaneId> = naming.chain(shown.into_iter().filter(|_| bars)).collect();
        for id in ids {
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

impl TermWindow {
    /// A mouse button on the tab bar: a left press activates the tab
    /// under the pointer and may start dragging it, a middle press closes
    /// it with its panes (asking first while programs run in it, see
    /// `window.confirm_close`), a right press (or a Control-click on
    /// macOS) activates it and opens its menu; a right press beside the
    /// tabs opens the menus where meltty draws them (Linux).
    pub(super) fn tab_bar_button(
        &mut self,
        state: ElementState,
        button: MouseButton,
        shared: &Shared,
    ) -> BarInput {
        if state == ElementState::Released {
            if button == MouseButton::Left && self.tab_bar.drag.take().is_some() {
                return BarInput::Handled(None);
            }
            return BarInput::Elsewhere;
        }
        let (Some(point), Some(bar)) = (
            self.pointer.position(),
            self.tab_bar_layout(&shared.settings.config),
        ) else {
            return BarInput::Elsewhere;
        };
        if !bar.rect.contains(point) {
            return BarInput::Elsewhere;
        }
        let Some(index) = bar.tab_at(point) else {
            if button == MouseButton::Right && !crate::platform::native_menus() {
                let at = (point.x as f32, point.y as f32);
                self.open_bar_menu(Anchor::Point(at.0, at.1), shared);
            }
            return BarInput::Handled(None);
        };
        let control_click = crate::platform::CONTROL_CLICK_OPENS_MENU;
        if mouse::button(button).is_some_and(|b| is_menu_click(self.mouse_mods(), b, control_click))
        {
            if index != self.mux.active() && self.mux.select(index).is_ok() {
                self.relayout();
            }
            self.open_tab_menu((point.x as f32, point.y as f32), shared);
            return BarInput::Handled(None);
        }
        match button {
            MouseButton::Left => {
                if index != self.mux.active() && self.mux.select(index).is_ok() {
                    self.relayout();
                }
                self.tab_bar.drag = Some(TabDrag {
                    press_x: point.x,
                    moving: false,
                });
                BarInput::Handled(None)
            }
            MouseButton::Middle => {
                if self.ask_before_closing_tab(index, shared) {
                    return BarInput::Handled(None);
                }
                BarInput::Handled(self.close_tab(index, shared))
            }
            _ => BarInput::Handled(None),
        }
    }

    /// The menu of the active tab, at `at` (window pixels).
    fn open_tab_menu(&mut self, at: (f32, f32), shared: &Shared) {
        let index = self.mux.active();
        let titles = self.tab_bar.current_titles(&self.mux, &self.panes);
        let env = TabEnv {
            keys: Keys {
                keybindings: &shared.settings.config.keybindings,
                platform: Platform::current(),
            },
            title: titles.get(index).map_or("", String::as_str),
            index,
            tabs: self.mux.len(),
            menus: self.menus_without_button(shared),
        };
        let menu = tab_menu(&env);
        self.show_menu(self.mux.focused_pane(), menu, at);
    }

    /// The pointer moved: a tab being dragged takes the place of the tab
    /// under the pointer.
    pub(super) fn drag_tab(&mut self, shared: &Shared) {
        let (Some(drag), Some(point)) = (self.tab_bar.drag, self.pointer.position()) else {
            return;
        };
        if !drag.moving && (point.x - drag.press_x).abs() < bar::DRAG_THRESHOLD {
            return;
        }
        self.tab_bar.drag = Some(TabDrag {
            moving: true,
            ..drag
        });
        let Some(bar) = self.tab_bar_layout(&shared.settings.config) else {
            return;
        };
        let from = self.mux.active();
        if let Some(to) = bar.slot_at(point.x)
            && to != from
            && self.mux.move_tab(from, to).is_ok()
        {
            self.layout_changed = true;
            self.window.request_redraw();
        }
    }

    /// Close tab `index` with all its panes. Returns a request to close
    /// the window if it was the last tab.
    fn close_tab(&mut self, index: usize, shared: &Shared) -> Option<Request> {
        let panes = self.mux.tab(index)?.panes();
        self.close_by_user(panes, &shared.settings.config)
            .then_some(Request::CloseWindow)
    }
}

/// How long after panes are resized their output is not activity.
const RESIZE_QUIET: Duration = Duration::from_secs(1);

impl TermWindow {
    /// New output in a pane that is not drawn: mark its tab, unless the
    /// output is the pane redrawing after a resize.
    pub(super) fn mark_activity(&mut self, id: PaneId) {
        let now = Instant::now();
        if self.tab_bar.quiet_until.is_some_and(|q| now < q)
            || self.mux.tab_of(id) == Some(self.mux.active())
        {
            return;
        }
        if let Some(pane) = self.panes.get_mut(&id)
            && !pane.chrome.activity
        {
            pane.chrome.activity = true;
            self.window.request_redraw();
        }
    }

    /// The bell rang in `id`: mark its tab when it is in the background,
    /// and its title bar while it is not the focused pane of its tab.
    pub(super) fn mark_bell(&mut self, id: PaneId) {
        let Some(index) = self.mux.tab_of(id) else {
            return;
        };
        let background = index != self.mux.active();
        let unfocused = self.mux.tab(index).is_some_and(|t| t.focused() != id);
        if let Some(pane) = self.panes.get_mut(&id) {
            let chrome = &mut pane.chrome;
            if (background && !chrome.bell) || (unfocused && !chrome.title_bell) {
                chrome.bell |= background;
                chrome.title_bell |= unfocused;
                self.window.request_redraw();
            }
        }
    }

    /// Panes were resized: their redraws are not activity for a moment.
    pub(super) fn quiet_after_resize(&mut self) {
        self.tab_bar.quiet_until = Some(Instant::now() + RESIZE_QUIET);
    }

    /// The marks of the active tab's panes have been seen, and the bell
    /// of its focused pane.
    pub(super) fn clear_active_marks(&mut self) {
        let tab = self.mux.active_tab();
        for (id, pane) in &mut self.panes {
            if tab.contains(*id) {
                pane.chrome.clear_marks();
            }
            if *id == tab.focused() {
                pane.chrome.title_bell = false;
            }
        }
    }

    /// Give `pane` its own `color` (`None`: none), as its program can
    /// with OSC 6: its title bar or handle, and its tab while it has the
    /// focus, take it.
    pub(super) fn set_pane_color(&mut self, pane: PaneId, color: Option<Rgb>) {
        if let Some(pane) = self.panes.get_mut(&pane) {
            pane.chrome.tab_color = color;
        }
        self.layout_changed = true;
        self.window.request_redraw();
    }

    /// What `pane`'s title bar says (see [`title::pane_title`]).
    pub(super) fn pane_bar_title<'a>(&self, pane: &'a Pane) -> std::borrow::Cow<'a, str> {
        title::pane_title(
            pane.named_title(),
            pane.process_name.as_deref(),
            pane.chrome.cwd.as_deref(),
            self.tab_bar.home.as_deref(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_tab_names_go_back_to_the_title() {
        let mut bar = TabBarState::default();
        let tab = meltty_mux::Tab::new(PaneId::next()).id();
        assert_eq!(bar.name(tab), None);
        bar.set_name(tab, "  build  ");
        assert_eq!(bar.name(tab), Some("build"));
        bar.set_name(tab, " ");
        assert_eq!(bar.name(tab), None);
    }
}
