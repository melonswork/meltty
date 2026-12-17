//! A window: an ordered row of tabs, one of them active.

use crate::error::MuxError;
use crate::geometry::Direction;
use crate::tab::{Closed, Tab, TabId};
use crate::tree::SplitId;

/// The result of [`Window::close_tab`].
#[derive(Clone, Debug)]
pub enum TabClosed<P> {
    /// The tab was removed from the window; here it is, with its panes, for
    /// the caller to end (or to add to another window).
    Tab(Tab<P>),
    /// It is the window's last tab. The window is left unchanged; the
    /// caller closes the whole window.
    LastTab,
}

/// The result of [`Window::close_pane`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneClosed<P> {
    /// The pane was removed from its tab, which lives on.
    Pane {
        /// The pane's tab.
        tab: TabId,
        /// That tab's focused pane now.
        focus: P,
    },
    /// The pane was its tab's last one, so the tab was removed too.
    Tab {
        /// The removed tab.
        tab: TabId,
    },
    /// The pane is the window's last one. The window is left unchanged; the
    /// caller closes the whole window.
    Window,
}

/// The result of [`Window::move_pane`] and [`Window::move_pane_to_new_tab`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Moved {
    /// The tab the pane is in now, which is active, with the pane focused.
    pub tab: TabId,
    /// The tab the pane left, if it was that tab's last pane: the tab is
    /// gone.
    pub closed: Option<TabId>,
}

/// A window's tabs, in tab bar order, one of them active.
///
/// Like a [`Tab`], a window is never empty: it starts with one tab and
/// refuses to close the last one (see [`TabClosed::LastTab`]). Pane ids
/// must be unique in the window; [`Window::add_tab`] and [`Window::split`]
/// check that, while splitting through [`Window::active_tab_mut`] only
/// checks the tab.
///
/// Closing the active tab activates the tab that was active before it
/// (like kitty), so opening a tab for a quick command and closing it
/// returns to where you were.
#[derive(Clone, Debug)]
pub struct Window<P> {
    tabs: Vec<Tab<P>>,
    /// Ids of all tabs, most recently active first: `history[0]` is active.
    history: Vec<TabId>,
    /// Keyboard input is broadcast to every pane of every tab.
    broadcast_all: bool,
}

impl<P: Copy + Eq> Window<P> {
    /// A window holding the single tab `tab`, active.
    pub fn new(tab: Tab<P>) -> Self {
        Self {
            history: vec![tab.id()],
            tabs: vec![tab],
            broadcast_all: false,
        }
    }

    /// Number of tabs.
    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    /// Always `false`: a window has at least one tab. Present for symmetry
    /// with [`Window::len`].
    pub fn is_empty(&self) -> bool {
        false
    }

    /// The tabs, in tab bar order.
    pub fn tabs(&self) -> &[Tab<P>] {
        &self.tabs
    }

    /// The tab at `index`.
    pub fn tab(&self, index: usize) -> Option<&Tab<P>> {
        self.tabs.get(index)
    }

    /// The tab at `index`, for changing it.
    pub fn tab_mut(&mut self, index: usize) -> Option<&mut Tab<P>> {
        self.tabs.get_mut(index)
    }

    /// The index of the tab with id `id`.
    pub fn index_of(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id() == id)
    }

    /// The index of the active tab.
    pub fn active(&self) -> usize {
        // The history holds exactly the ids of `tabs`.
        self.index_of(self.history[0]).unwrap_or(0)
    }

    /// The active tab.
    pub fn active_tab(&self) -> &Tab<P> {
        &self.tabs[self.active()]
    }

    /// The active tab, for changing it.
    pub fn active_tab_mut(&mut self) -> &mut Tab<P> {
        let active = self.active();
        &mut self.tabs[active]
    }

    /// The focused pane of the active tab: the one that gets keyboard
    /// input.
    pub fn focused_pane(&self) -> P {
        self.active_tab().focused()
    }

    /// All panes of all tabs, tab by tab in tree order.
    pub fn panes(&self) -> Vec<P> {
        self.tabs.iter().flat_map(Tab::panes).collect()
    }

    /// Whether keyboard input is broadcast to every pane of every tab.
    pub fn is_broadcasting_all(&self) -> bool {
        self.broadcast_all
    }

    /// Starts or stops broadcasting keyboard input to every pane of every
    /// tab. Returns whether it is broadcast now.
    pub fn toggle_broadcast_all(&mut self) -> bool {
        self.broadcast_all = !self.broadcast_all;
        self.broadcast_all
    }

    /// Whether `tab`'s panes get broadcast input: its own broadcast, or
    /// that of the window.
    pub fn is_receiving(&self, tab: &Tab<P>) -> bool {
        self.broadcast_all || tab.is_broadcasting()
    }

    /// The panes keyboard input goes to: those of every tab while
    /// broadcasting to all of them, else the active tab's
    /// ([`Tab::input_panes`]).
    pub fn input_panes(&self) -> Vec<P> {
        if self.broadcast_all {
            self.panes()
        } else {
            self.active_tab().input_panes()
        }
    }

    /// Whether `pane` is in one of the tabs.
    pub fn contains(&self, pane: P) -> bool {
        self.tab_of(pane).is_some()
    }

    /// The index of the tab holding `pane`.
    pub fn tab_of(&self, pane: P) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.contains(pane))
    }

    /// Appends `tab` after the last tab and activates it. Returns its
    /// index. Refused if one of its panes is already in the window.
    pub fn add_tab(&mut self, tab: Tab<P>) -> Result<usize, MuxError> {
        self.insert_tab(self.tabs.len(), tab)
    }

    /// Inserts `tab` at `index` (at the end if `index` is past it) and
    /// activates it. Returns its index. Refused if one of its panes is
    /// already in the window.
    pub fn insert_tab(&mut self, index: usize, tab: Tab<P>) -> Result<usize, MuxError> {
        if tab.panes().into_iter().any(|pane| self.contains(pane)) {
            return Err(MuxError::DuplicatePane);
        }
        let index = index.min(self.tabs.len());
        self.history.retain(|&id| id != tab.id());
        self.history.insert(0, tab.id());
        self.tabs.insert(index, tab);
        Ok(index)
    }

    /// Removes the tab at `index`. If it was active, the tab active before
    /// it becomes active.
    pub fn close_tab(&mut self, index: usize) -> Result<TabClosed<P>, MuxError> {
        if index >= self.tabs.len() {
            return Err(MuxError::NoSuchTab);
        }
        if self.tabs.len() == 1 {
            return Ok(TabClosed::LastTab);
        }
        let tab = self.tabs.remove(index);
        self.history.retain(|&id| id != tab.id());
        Ok(TabClosed::Tab(tab))
    }

    /// Activates the tab at `index`.
    pub fn select(&mut self, index: usize) -> Result<(), MuxError> {
        let id = self.tabs.get(index).ok_or(MuxError::NoSuchTab)?.id();
        self.history.retain(|&other| other != id);
        self.history.insert(0, id);
        Ok(())
    }

    /// Activates the tab right of the active one, wrapping around to the
    /// first. Returns the new active index.
    pub fn select_next(&mut self) -> usize {
        let index = (self.active() + 1) % self.tabs.len();
        let _ = self.select(index);
        index
    }

    /// Activates the tab left of the active one, wrapping around to the
    /// last. Returns the new active index.
    pub fn select_previous(&mut self) -> usize {
        let len = self.tabs.len();
        let index = (self.active() + len - 1) % len;
        let _ = self.select(index);
        index
    }

    /// Moves the tab at `from` to position `to`, shifting the tabs in
    /// between. The active tab stays active wherever it ends up.
    pub fn move_tab(&mut self, from: usize, to: usize) -> Result<(), MuxError> {
        if from >= self.tabs.len() || to >= self.tabs.len() {
            return Err(MuxError::NoSuchTab);
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        Ok(())
    }

    /// Moves the active tab one place right; the last tab wraps around to
    /// the first place. Returns its new index.
    pub fn move_active_right(&mut self) -> usize {
        let from = self.active();
        let to = (from + 1) % self.tabs.len();
        let _ = self.move_tab(from, to);
        to
    }

    /// Moves the active tab one place left; the first tab wraps around to
    /// the last place. Returns its new index.
    pub fn move_active_left(&mut self) -> usize {
        let len = self.tabs.len();
        let from = self.active();
        let to = (from + len - 1) % len;
        let _ = self.move_tab(from, to);
        to
    }

    /// Activates the tab holding `pane` and focuses `pane` in it (for
    /// jumping to a pane from a notification, say).
    pub fn focus_pane(&mut self, pane: P) -> Result<(), MuxError> {
        let index = self.tab_of(pane).ok_or(MuxError::NoSuchPane)?;
        self.select(index)?;
        self.tabs[index].focus(pane)
    }

    /// Splits `target` (in whichever tab it is) like [`Tab::split`],
    /// refusing a `new` pane id that is already used anywhere in the
    /// window. Does not change the active tab.
    pub fn split(&mut self, target: P, direction: Direction, new: P) -> Result<SplitId, MuxError> {
        if self.contains(new) {
            return Err(MuxError::DuplicatePane);
        }
        let index = self.tab_of(target).ok_or(MuxError::NoSuchPane)?;
        self.tabs[index].split(target, direction, new)
    }

    /// Moves `pane` to the `side` of `target`, in the same tab or another
    /// one, like [`Tab::move_pane`]: the two share `target`'s space. A
    /// tab left without panes closes. The tab `pane` ends up in is
    /// activated and unzoomed, with `pane` focused.
    pub fn move_pane(&mut self, pane: P, target: P, side: Direction) -> Result<Moved, MuxError> {
        let from = self.tab_of(pane).ok_or(MuxError::NoSuchPane)?;
        let to = self.tab_of(target).ok_or(MuxError::NoSuchPane)?;
        let tab = self.tabs[to].id();
        if from == to {
            self.tabs[to].move_pane(pane, target, side)?;
            self.select(to)?;
            return Ok(Moved { tab, closed: None });
        }
        let closed = self.take_out(from, pane)?;
        let to = self.index_of(tab).ok_or(MuxError::NoSuchTab)?;
        self.tabs[to].split(target, side, pane)?;
        self.select(to)?;
        Ok(Moved { tab, closed })
    }

    /// Exchanges the places of panes `a` and `b`, in one tab or two:
    /// each takes over the other's tile and place in its tab's focus
    /// order (in one tab, like [`Tab::swap`], the focus stays on the pane
    /// that had it, which moves with it). The active tab stays.
    pub fn swap_panes(&mut self, a: P, b: P) -> Result<(), MuxError> {
        let from = self.tab_of(a).ok_or(MuxError::NoSuchPane)?;
        let to = self.tab_of(b).ok_or(MuxError::NoSuchPane)?;
        if from == to {
            return self.tabs[from].swap(a, b);
        }
        // Each tab holds one of them, so neither replace can refuse.
        self.tabs[from].replace(a, b)?;
        self.tabs[to].replace(b, a)
    }

    /// Puts the pane `new`, from another window, where `old` is (see
    /// [`Tab::replace`]); `old` leaves the window, for that other one.
    /// Refuses a `new` already in the window.
    pub fn replace_pane(&mut self, old: P, new: P) -> Result<(), MuxError> {
        if self.contains(new) {
            return Err(MuxError::DuplicatePane);
        }
        let index = self.tab_of(old).ok_or(MuxError::NoSuchPane)?;
        self.tabs[index].replace(old, new)
    }

    /// Moves `pane` into a tab of its own, inserted before the tab at
    /// `index` as the tabs are now (after the last one if `index` is
    /// past it), and activates that tab. A pane alone in its tab moves
    /// with the tab, which keeps its id (so no tab closes).
    pub fn move_pane_to_new_tab(&mut self, pane: P, index: usize) -> Result<Moved, MuxError> {
        let from = self.tab_of(pane).ok_or(MuxError::NoSuchPane)?;
        if self.tabs[from].len() == 1 {
            let to = if index > from { index - 1 } else { index };
            let to = to.min(self.tabs.len() - 1);
            self.move_tab(from, to)?;
            self.select(to)?;
            let tab = self.tabs[to].id();
            return Ok(Moved { tab, closed: None });
        }
        self.take_out(from, pane)?;
        let tab = Tab::new(pane);
        let id = tab.id();
        self.insert_tab(index, tab)?;
        Ok(Moved {
            tab: id,
            closed: None,
        })
    }

    /// Takes `pane` out of the tab at `index`, closing the tab if it was
    /// its last pane (the window has other tabs). Returns the closed
    /// tab's id.
    fn take_out(&mut self, index: usize, pane: P) -> Result<Option<TabId>, MuxError> {
        let id = self.tabs[index].id();
        match self.tabs[index].close(pane)? {
            Closed::Pane { .. } => Ok(None),
            Closed::LastPane => match self.close_tab(index)? {
                TabClosed::Tab(_) => Ok(Some(id)),
                // Invariant: only called with another tab to go to.
                TabClosed::LastTab => Err(MuxError::NoSuchTab),
            },
        }
    }

    /// Closes `pane`, and its tab with it if it was the tab's last pane
    /// (see [`Window::close_tab`] for which tab becomes active then).
    pub fn close_pane(&mut self, pane: P) -> Result<PaneClosed<P>, MuxError> {
        let index = self.tab_of(pane).ok_or(MuxError::NoSuchPane)?;
        let tab = self.tabs[index].id();
        match self.tabs[index].close(pane)? {
            Closed::Pane { focus } => Ok(PaneClosed::Pane { tab, focus }),
            Closed::LastPane => match self.close_tab(index)? {
                TabClosed::Tab(_) => Ok(PaneClosed::Tab { tab }),
                TabClosed::LastTab => Ok(PaneClosed::Window),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window with tabs holding panes 10, 20, 30, the last one active.
    fn window() -> Window<u32> {
        let mut window = Window::new(Tab::new(10));
        window.add_tab(Tab::new(20)).unwrap();
        window.add_tab(Tab::new(30)).unwrap();
        window
    }

    fn order(window: &Window<u32>) -> Vec<u32> {
        window.tabs().iter().map(Tab::focused).collect()
    }

    #[test]
    fn broadcast_to_all_tabs_reaches_every_pane() {
        let mut window = window();
        window.split(10, Direction::Right, 11).unwrap();
        assert_eq!(window.input_panes(), [30]);
        assert!(window.toggle_broadcast_all());
        assert_eq!(window.input_panes(), [10, 11, 20, 30]);
        assert!(window.is_receiving(window.tab(0).unwrap()));
        assert!(!window.toggle_broadcast_all());
        assert_eq!(window.input_panes(), [30]);
        assert!(!window.is_receiving(window.tab(0).unwrap()));
        // The tab's own broadcast stays with its tab.
        window.active_tab_mut().toggle_broadcast();
        assert!(window.is_receiving(window.active_tab()));
        assert!(!window.is_receiving(window.tab(1).unwrap()));
    }

    #[test]
    fn panes_swap_within_a_tab_and_between_tabs() {
        let mut window = window();
        window.split(10, Direction::Right, 11).unwrap();
        // In one tab: the panes change tiles, the focus stays with 11.
        window.focus_pane(11).unwrap();
        window.swap_panes(11, 10).unwrap();
        assert_eq!(window.tab(0).unwrap().panes(), [11, 10]);
        assert_eq!(window.tab(0).unwrap().focused(), 11);
        // Between tabs: each takes the other's place, the active tab
        // stays.
        window.select(2).unwrap();
        window.swap_panes(11, 30).unwrap();
        assert_eq!(window.tab(0).unwrap().panes(), [30, 10]);
        assert_eq!(window.tab(0).unwrap().focused(), 30);
        assert_eq!(window.tab(2).unwrap().panes(), [11]);
        assert_eq!(window.active(), 2);
        assert_eq!(window.focused_pane(), 11);
        assert_eq!(window.swap_panes(11, 99), Err(MuxError::NoSuchPane));
    }

    #[test]
    fn a_pane_from_another_window_replaces_one() {
        let mut window = window();
        window.replace_pane(20, 25).unwrap();
        assert_eq!(order(&window), [10, 25, 30]);
        assert!(!window.contains(20));
        assert_eq!(window.replace_pane(10, 30), Err(MuxError::DuplicatePane));
        assert_eq!(window.replace_pane(99, 98), Err(MuxError::NoSuchPane));
        assert_eq!(order(&window), [10, 25, 30]);
    }

    #[test]
    fn new_window_has_one_active_tab() {
        let window = Window::new(Tab::new(1));
        assert_eq!(window.len(), 1);
        assert!(!window.is_empty());
        assert_eq!(window.active(), 0);
        assert_eq!(window.focused_pane(), 1);
        assert_eq!(window.panes(), [1]);
    }

    #[test]
    fn added_tabs_are_appended_and_activated() {
        let mut window = window();
        assert_eq!(order(&window), [10, 20, 30]);
        assert_eq!(window.active(), 2);
        assert_eq!(window.focused_pane(), 30);
        assert_eq!(window.insert_tab(1, Tab::new(15)), Ok(1));
        assert_eq!(order(&window), [10, 15, 20, 30]);
        assert_eq!(window.active(), 1);
        assert_eq!(window.insert_tab(99, Tab::new(40)), Ok(4));
        assert_eq!(window.active_tab().focused(), 40);
    }

    #[test]
    fn duplicate_panes_are_refused() {
        let mut window = window();
        let mut tab = Tab::new(50);
        tab.split(50, Direction::Right, 20).unwrap();
        assert_eq!(window.add_tab(tab), Err(MuxError::DuplicatePane));
        assert_eq!(
            window.split(10, Direction::Down, 30),
            Err(MuxError::DuplicatePane)
        );
        assert_eq!(
            window.split(99, Direction::Down, 31),
            Err(MuxError::NoSuchPane)
        );
        assert_eq!(window.len(), 3);
    }

    #[test]
    fn split_finds_the_tab_and_keeps_the_active_one() {
        let mut window = window();
        window.split(10, Direction::Right, 11).unwrap();
        assert_eq!(window.tab(0).unwrap().panes(), [10, 11]);
        assert_eq!(window.tab(0).unwrap().focused(), 11);
        assert_eq!(window.active(), 2);
        assert_eq!(window.tab_of(11), Some(0));
        assert_eq!(window.panes(), [10, 11, 20, 30]);
    }

    #[test]
    fn select_and_wrap() {
        let mut window = window();
        assert_eq!(window.select_next(), 0);
        assert_eq!(window.select_next(), 1);
        assert_eq!(window.select_previous(), 0);
        assert_eq!(window.select_previous(), 2);
        assert_eq!(window.select(1), Ok(()));
        assert_eq!(window.focused_pane(), 20);
        assert_eq!(window.select(3), Err(MuxError::NoSuchTab));
        assert_eq!(window.active(), 1);
    }

    #[test]
    fn move_tabs_keeps_the_active_one() {
        let mut window = window();
        window.select(0).unwrap();
        assert_eq!(window.move_tab(0, 2), Ok(()));
        assert_eq!(order(&window), [20, 30, 10]);
        assert_eq!(window.active(), 2);
        assert_eq!(window.move_tab(2, 1), Ok(()));
        assert_eq!(order(&window), [20, 10, 30]);
        assert_eq!(window.active(), 1);
        assert_eq!(window.move_tab(3, 0), Err(MuxError::NoSuchTab));
        assert_eq!(window.move_tab(0, 3), Err(MuxError::NoSuchTab));
    }

    #[test]
    fn move_active_wraps_around() {
        let mut window = window();
        assert_eq!(window.move_active_right(), 0);
        assert_eq!(order(&window), [30, 10, 20]);
        assert_eq!(window.move_active_left(), 2);
        assert_eq!(order(&window), [10, 20, 30]);
        assert_eq!(window.move_active_left(), 1);
        assert_eq!(order(&window), [10, 30, 20]);
        assert_eq!(window.focused_pane(), 30);
        let mut single = Window::new(Tab::new(1));
        assert_eq!(single.move_active_right(), 0);
        assert_eq!(single.move_active_left(), 0);
        assert_eq!(single.select_next(), 0);
    }

    #[test]
    fn closing_the_active_tab_returns_to_the_previous_one() {
        let mut window = window();
        window.select(0).unwrap();
        window.select(2).unwrap();
        let TabClosed::Tab(tab) = window.close_tab(2).unwrap() else {
            panic!("tab not closed");
        };
        assert_eq!(tab.panes(), [30]);
        assert_eq!(window.focused_pane(), 10);
        // Closing an inactive tab keeps the active one, whose index shifts.
        window.select(1).unwrap();
        assert!(matches!(window.close_tab(0), Ok(TabClosed::Tab(_))));
        assert_eq!(window.active(), 0);
        assert_eq!(window.focused_pane(), 20);
        assert!(matches!(window.close_tab(0), Ok(TabClosed::LastTab)));
        assert_eq!(window.len(), 1);
        assert!(matches!(window.close_tab(1), Err(MuxError::NoSuchTab)));
    }

    #[test]
    fn tab_ids_survive_moves() {
        let mut window = window();
        let id = window.tab(0).unwrap().id();
        window.move_tab(0, 2).unwrap();
        assert_eq!(window.index_of(id), Some(2));
        let TabClosed::Tab(tab) = window.close_tab(2).unwrap() else {
            panic!("tab not closed");
        };
        let mut other = Window::new(Tab::new(1));
        other.add_tab(tab).unwrap();
        assert_eq!(other.index_of(id), Some(1));
        assert_eq!(window.index_of(id), None);
    }

    #[test]
    fn focus_pane_activates_its_tab() {
        let mut window = window();
        window.split(10, Direction::Right, 11).unwrap();
        window.tab_mut(0).unwrap().focus(10).unwrap();
        assert_eq!(window.focus_pane(11), Ok(()));
        assert_eq!(window.active(), 0);
        assert_eq!(window.focused_pane(), 11);
        assert_eq!(window.focus_pane(99), Err(MuxError::NoSuchPane));
    }

    #[test]
    fn close_pane_closes_empty_tabs() {
        let mut window = window();
        let first = window.tab(0).unwrap().id();
        let second = window.tab(1).unwrap().id();
        window.split(10, Direction::Right, 11).unwrap();
        assert_eq!(
            window.close_pane(11),
            Ok(PaneClosed::Pane {
                tab: first,
                focus: 10
            })
        );
        assert_eq!(window.close_pane(20), Ok(PaneClosed::Tab { tab: second }));
        assert_eq!(order(&window), [10, 30]);
        // 30 was active and stays so.
        assert_eq!(window.focused_pane(), 30);
        let third = window.tab(1).unwrap().id();
        assert_eq!(window.close_pane(30), Ok(PaneClosed::Tab { tab: third }));
        assert_eq!(window.focused_pane(), 10);
        assert_eq!(window.close_pane(10), Ok(PaneClosed::Window));
        assert_eq!(window.panes(), [10]);
        assert_eq!(window.close_pane(10), Ok(PaneClosed::Window));
        assert_eq!(window.close_pane(99), Err(MuxError::NoSuchPane));
    }

    #[test]
    fn move_pane_into_another_tab() {
        let mut window = window();
        let (first, second) = (window.tab(0).unwrap().id(), window.tab(1).unwrap().id());
        window.split(10, Direction::Right, 11).unwrap();
        let moved = window.move_pane(11, 20, Direction::Down).unwrap();
        assert_eq!(
            moved,
            Moved {
                tab: second,
                closed: None
            }
        );
        assert_eq!(window.tab(0).unwrap().panes(), [10]);
        assert_eq!(window.tab(1).unwrap().panes(), [20, 11]);
        assert_eq!(window.active(), 1);
        assert_eq!(window.focused_pane(), 11);
        // The last pane of a tab takes the tab with it.
        let moved = window.move_pane(10, 11, Direction::Left).unwrap();
        assert_eq!(
            moved,
            Moved {
                tab: second,
                closed: Some(first)
            }
        );
        assert_eq!(window.len(), 2);
        assert_eq!(window.tab(0).unwrap().panes(), [20, 10, 11]);
        assert_eq!(window.active(), 0);
        assert_eq!(window.focused_pane(), 10);
        assert_eq!(order(&window), [10, 30]);
    }

    #[test]
    fn move_pane_within_its_tab_activates_it() {
        let mut window = window();
        window.split(10, Direction::Right, 11).unwrap();
        let tab = window.tab(0).unwrap().id();
        assert_eq!(window.active(), 2);
        let moved = window.move_pane(10, 11, Direction::Right).unwrap();
        assert_eq!(moved, Moved { tab, closed: None });
        assert_eq!(window.tab(0).unwrap().panes(), [11, 10]);
        assert_eq!(window.active(), 0);
        assert_eq!(window.focused_pane(), 10);
    }

    #[test]
    fn move_pane_refuses_unknown_panes() {
        let mut window = window();
        assert_eq!(
            window.move_pane(99, 10, Direction::Left),
            Err(MuxError::NoSuchPane)
        );
        assert_eq!(
            window.move_pane(10, 99, Direction::Left),
            Err(MuxError::NoSuchPane)
        );
        assert_eq!(
            window.move_pane(10, 10, Direction::Left),
            Err(MuxError::SamePane)
        );
        assert_eq!(
            window.move_pane_to_new_tab(99, 0),
            Err(MuxError::NoSuchPane)
        );
        assert_eq!(order(&window), [10, 20, 30]);
    }

    #[test]
    fn move_pane_to_a_new_tab() {
        let mut window = window();
        window.split(10, Direction::Right, 11).unwrap();
        window.split(11, Direction::Down, 12).unwrap();
        let moved = window.move_pane_to_new_tab(11, 1).unwrap();
        assert_eq!(moved.closed, None);
        assert_eq!(window.index_of(moved.tab), Some(1));
        assert_eq!(window.active(), 1);
        assert_eq!(order(&window), [12, 11, 20, 30]);
        assert_eq!(window.tab(0).unwrap().panes(), [10, 12]);
        // Past the end: after the last tab.
        let moved = window.move_pane_to_new_tab(12, 99).unwrap();
        assert_eq!(window.index_of(moved.tab), Some(4));
        assert_eq!(window.focused_pane(), 12);
        assert_eq!(order(&window), [10, 11, 20, 30, 12]);
    }

    #[test]
    fn a_lone_pane_moves_with_its_tab() {
        let mut window = window();
        let id = window.tab(0).unwrap().id();
        // Before the tab at 2 (30): between 20 and 30.
        let moved = window.move_pane_to_new_tab(10, 2).unwrap();
        assert_eq!(
            moved,
            Moved {
                tab: id,
                closed: None
            }
        );
        assert_eq!(order(&window), [20, 10, 30]);
        assert_eq!(window.active(), 1);
        let moved = window.move_pane_to_new_tab(30, 0).unwrap();
        assert_eq!(window.index_of(moved.tab), Some(0));
        assert_eq!(order(&window), [30, 20, 10]);
        window.move_pane_to_new_tab(30, 3).unwrap();
        assert_eq!(order(&window), [20, 10, 30]);
        let mut single = Window::new(Tab::new(1));
        let moved = single.move_pane_to_new_tab(1, 5).unwrap();
        assert_eq!(single.index_of(moved.tab), Some(0));
    }
}
