//! Moving a pane out of its window into a window of its own
//! (`move_pane_to_new_window`, or dropping a dragged pane outside the
//! window), and its whole tab (`move_tab_to_new_window`), swapping it
//! with a pane of another window (`swap_pane_with`) and moving it beside
//! one (`move_pane_to`). The pane keeps running: its program,
//! scrollback, title, name, colour and watches go with it.
//!
//! The application opens the new window first, with the pane's id in its
//! layout ([`WindowSetup::for_pane`]), then takes the pane out of the old
//! window ([`TermWindow::take_pane`]) and gives it to the new one
//! ([`TermWindow::adopt_pane`]); a window that fails to open leaves the
//! pane where it was. Events of the pane find their window by asking
//! which one has it, so they follow it.
//!
//! [`WindowSetup::for_pane`]: crate::session::WindowSetup::for_pane

use meltty_mux::{Direction, LayoutParams, PaneClosed, Tab, TabClosed};

use super::TermWindow;
use crate::actions::Request;
use crate::app::Shared;
use crate::pane::{Pane, PaneId};

impl TermWindow {
    /// Whether `pane` can leave this window for one of its own: it is
    /// here and is not the window's only pane (that would only move the
    /// window).
    pub fn can_give_pane(&self, pane: PaneId) -> bool {
        self.panes.contains_key(&pane) && self.mux.tabs().iter().map(|t| t.len()).sum::<usize>() > 1
    }

    /// What `move_pane_to_new_window` asks of the application: to move
    /// the focused pane into a new window where new windows go. `None`
    /// when it is the window's only pane.
    pub(crate) fn move_focused_to_new_window(&self) -> Option<Request> {
        let pane = self.mux.focused_pane();
        if !self.can_give_pane(pane) {
            log::info!("{pane} is the window's only pane: it stays");
            return None;
        }
        Some(Request::MovePaneToNewWindow {
            pane,
            at: None,
            pointer: None,
        })
    }

    /// The pane a pane dropped at `screen` (on the desktop, physical
    /// pixels) lands beside: the one of the shown tab under it, else the
    /// focused one (the title row, the tab bar, a divider or the padding
    /// are this window too). `None` when `screen` is outside the window.
    pub fn pane_at_screen(&self, screen: (i32, i32), shared: &Shared) -> Option<PaneId> {
        let origin = self.window.inner_position().ok()?;
        let size = self.window.inner_size();
        let (x, y) = (
            i64::from(screen.0) - i64::from(origin.x),
            i64::from(screen.1) - i64::from(origin.y),
        );
        if x < 0 || y < 0 || x >= i64::from(size.width) || y >= i64::from(size.height) {
            return None;
        }
        let point = meltty_mux::Point::new(x as i32, y as i32);
        let params = self.layout_params(&shared.settings.config);
        let under = self.mux.active_tab().layout(&params).pane_at(point);
        Some(under.unwrap_or_else(|| self.mux.focused_pane()))
    }

    /// Take `pane` out of this window, for another one: its tab closes
    /// with it if it was the tab's last pane. `None` (changing nothing)
    /// when [`TermWindow::can_give_pane`] says no.
    pub fn take_pane(&mut self, pane: PaneId) -> Option<Pane> {
        if !self.can_give_pane(pane) {
            return None;
        }
        match self.mux.close_pane(pane) {
            Ok(PaneClosed::Pane { .. } | PaneClosed::Tab { .. }) => {}
            Ok(PaneClosed::Window) | Err(_) => return None,
        }
        let taken = self.let_go(pane);
        self.relayout();
        self.update_title();
        taken
    }

    /// The active tab and its name, for a new window to open with
    /// ([`WindowSetup::for_tab`]) before [`TermWindow::take_tab`] takes
    /// its panes there. `None` when it is the window's only tab.
    ///
    /// [`WindowSetup::for_tab`]: crate::session::WindowSetup::for_tab
    pub fn tab_to_give(&self) -> Option<(Tab<PaneId>, Option<String>)> {
        if self.mux.len() < 2 {
            log::info!("the window's only tab stays");
            return None;
        }
        let tab = self.mux.active_tab();
        let name = self.tab_bar.name(tab.id()).map(str::to_owned);
        Some((tab.clone(), name))
    }

    /// Take the active tab out of this window, for another one: its
    /// panes, still running. `None` (changing nothing) when it is the
    /// window's only tab.
    pub fn take_tab(&mut self) -> Option<Vec<Pane>> {
        let Ok(TabClosed::Tab(tab)) = self.mux.close_tab(self.mux.active()) else {
            return None;
        };
        let panes = tab
            .panes()
            .into_iter()
            .filter_map(|id| self.let_go(id))
            .collect();
        self.layout_changed = true;
        self.relayout();
        self.sync_focus();
        self.update_title();
        Some(panes)
    }

    /// Take in `pane`, moved from another window: this window was opened
    /// with its id in the layout. It gets this window's colours and is
    /// sized for it before the next frame.
    pub fn adopt_pane(&mut self, mut pane: Pane, shared: &Shared) {
        let id = pane.id();
        if !self.mux.contains(id) {
            log::warn!("{id}: not in the window it moved to");
            return;
        }
        // Cached glyph instances may come from other fonts.
        pane.render.snapshot.clear_caches();
        let scheme = self.color_scheme(shared);
        pane.update(&mut Vec::new(), |term| term.set_color_scheme(scheme));
        self.panes.insert(id, pane);
        log::info!("{id}: moved into this window");
        self.layout_changed = true;
        self.relayout();
        self.update_title();
    }

    /// Swap panes `a` and `b` of this window, in one tab or two (see
    /// `Window::swap_panes`). Returns whether they swapped.
    pub fn swap_panes(&mut self, a: PaneId, b: PaneId) -> bool {
        if !self.panes.contains_key(&a)
            || !self.panes.contains_key(&b)
            || self.mux.swap_panes(a, b).is_err()
        {
            return false;
        }
        log::info!("{a} and {b} swapped");
        self.layout_changed = true;
        self.relayout();
        self.update_title();
        true
    }

    /// The first half of swapping `pane` with `other` of another window:
    /// `pane` is taken out, for there ([`TermWindow::put_pane`]), and
    /// `other`'s id holds its place here until that window gives `other`
    /// up ([`TermWindow::adopt_pane`]). `None` (changing nothing) when
    /// `pane` is not here.
    pub fn lend_pane(&mut self, pane: PaneId, other: PaneId) -> Option<Pane> {
        if !self.panes.contains_key(&pane) || self.mux.replace_pane(pane, other).is_err() {
            return None;
        }
        self.let_go(pane)
    }

    /// Put `pane`, from another window, in the place of `place`: a pane
    /// of this window, given back for that window (`Ok(Some)`), or the id
    /// [`TermWindow::lend_pane`] left holding a place (`Ok(None)`). `Err`
    /// with `pane` (changing nothing) when `place` is not here.
    pub fn put_pane(
        &mut self,
        place: PaneId,
        pane: Pane,
        shared: &Shared,
    ) -> Result<Option<Pane>, Box<Pane>> {
        if self.mux.replace_pane(place, pane.id()).is_err() {
            return Err(Box::new(pane));
        }
        let given = self.let_go(place);
        self.adopt_pane(pane, shared);
        Ok(given)
    }

    /// The side of `pane` a pane moved beside it goes to: the long way,
    /// right of a pane wider than high, else below, its tab laid out
    /// without a zoom. `None` when `pane` is not here.
    pub fn long_side(&self, pane: PaneId, shared: &Shared) -> Option<Direction> {
        let tab = self.mux.tab(self.mux.tab_of(pane)?)?;
        long_side_in(tab, pane, &self.layout_params(&shared.settings.config))
    }

    /// Move `pane` of this window beside `target` of this window, on its
    /// long side (see [`TermWindow::long_side`]). Returns whether it
    /// moved.
    pub fn move_pane_beside(&mut self, pane: PaneId, target: PaneId, shared: &Shared) -> bool {
        let Some(side) = self.long_side(target, shared) else {
            return false;
        };
        if !self.panes.contains_key(&pane) || self.mux.move_pane(pane, target, side).is_err() {
            return false;
        }
        log::info!("{pane} moved beside {target}");
        self.layout_changed = true;
        self.relayout();
        self.update_title();
        true
    }

    /// Make room for `pane`, coming from another window, beside `target`
    /// on its long side: its id goes in the layout, and the pane itself
    /// with [`TermWindow::adopt_pane`] (or the room goes again with
    /// [`TermWindow::unreserve`]). Returns whether there is room.
    pub fn reserve_beside(&mut self, target: PaneId, pane: PaneId, shared: &Shared) -> bool {
        let Some(side) = self.long_side(target, shared) else {
            return false;
        };
        self.panes.contains_key(&target) && self.mux.split(target, side, pane).is_ok()
    }

    /// Give up the room [`TermWindow::reserve_beside`] made for `pane`,
    /// which did not come.
    pub fn unreserve(&mut self, pane: PaneId) {
        if !self.panes.contains_key(&pane) && self.mux.close_pane(pane).is_ok() {
            self.relayout();
        }
    }

    /// Take `pane` out of this window for another one, even when it is
    /// the window's only pane: then the window is left without panes
    /// (`true`), for the application to close.
    pub fn give_pane(&mut self, pane: PaneId) -> Option<(Pane, bool)> {
        if self.can_give_pane(pane) {
            return self.take_pane(pane).map(|p| (p, false));
        }
        let only = self.panes.len() == 1 && self.mux.panes() == [pane];
        if !only {
            return None;
        }
        self.let_go(pane).map(|p| (p, true))
    }

    /// Take `pane` (out of the layout already) out of this window for
    /// another one. A question or notice in its banner, and the search
    /// bar or another overlay open on it, are this window's: they are
    /// taken down, not carried along over the pane.
    fn let_go(&mut self, pane: PaneId) -> Option<Pane> {
        self.drop_question_in(pane);
        self.hide_notice_in(pane);
        self.close_overlays_on(pane);
        self.panes.remove(&pane)
    }
}

/// The side of `pane` in `tab` a pane moved beside it goes to: the long
/// way, right of a pane wider than high, else below, as the tab is laid
/// out without a zoom (which shows one pane only, and which the move
/// ends). `None` when `pane` is not in `tab`.
fn long_side_in(tab: &Tab<PaneId>, pane: PaneId, params: &LayoutParams) -> Option<Direction> {
    let mut unzoomed = tab.clone();
    unzoomed.unzoom();
    let rect = unzoomed.layout(params).pane(pane)?.rect;
    Some(if rect.width >= rect.height {
        Direction::Right
    } else {
        Direction::Down
    })
}

#[cfg(test)]
mod tests {
    use meltty_mux::Rect;

    use super::*;

    #[test]
    fn a_pane_hidden_by_a_zoom_still_has_a_long_side() {
        let (a, b, c) = (PaneId::next(), PaneId::next(), PaneId::next());
        // a | (b / c), 160 × 90: a is higher than wide, b and c wider.
        let mut tab = Tab::new(a);
        tab.split(a, Direction::Right, b).unwrap();
        tab.split(b, Direction::Down, c).unwrap();
        let params = LayoutParams::new(Rect::new(0, 0, 160, 90));
        assert_eq!(long_side_in(&tab, a, &params), Some(Direction::Down));
        assert_eq!(long_side_in(&tab, b, &params), Some(Direction::Right));
        // c zoomed: a and b are not laid out, but go where they would.
        assert!(tab.toggle_zoom());
        assert_eq!(tab.layout(&params).pane(a), None);
        assert_eq!(long_side_in(&tab, a, &params), Some(Direction::Down));
        assert_eq!(long_side_in(&tab, b, &params), Some(Direction::Right));
        assert_eq!(long_side_in(&tab, c, &params), Some(Direction::Right));
        assert_eq!(tab.zoomed(), Some(c), "only looked at");
        assert_eq!(long_side_in(&tab, PaneId::next(), &params), None);
    }
}
