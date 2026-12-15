//! Closing panes and tabs at the user's request so that `undo_close`
//! can bring them back (see [`crate::undo_close`]).

use std::time::{Duration, Instant};

use meltty_config::Config;
use meltty_mux::{PaneClosed, Tab};

use super::TermWindow;
use crate::pane::PaneId;
use crate::undo_close::Spot;

impl TermWindow {
    /// Close `panes` (a pane, or all panes of a tab) because the user
    /// asked to. With `window.undo_close_seconds` they stay alive, hidden,
    /// for that long; else, and when they are the window's last panes,
    /// their programs are hung up now. Returns whether the window has no
    /// panes left and must close.
    pub(super) fn close_by_user(&mut self, panes: Vec<PaneId>, config: &Config) -> bool {
        let keep = Duration::from_secs(u64::from(config.window.undo_close_seconds));
        let spot = (!keep.is_zero()).then(|| self.spot_of(&panes)).flatten();
        let Some(spot) = spot else {
            for pane in panes {
                log::info!("{pane}: closed");
                if self.close_pane(pane) {
                    return true;
                }
            }
            return false;
        };
        let mut kept = Vec::with_capacity(panes.len());
        for id in panes {
            match self.mux.close_pane(id) {
                Ok(PaneClosed::Pane { .. } | PaneClosed::Tab { .. }) => {}
                // Not undoable (see `spot_of`); hang it up.
                Ok(PaneClosed::Window) | Err(_) => {
                    log::warn!("{id}: cannot keep it for undo_close");
                    return self.close_pane(id);
                }
            }
            if let Some(pane) = self.panes.remove(&id) {
                log::info!("{id}: closed (undo_close brings it back)");
                kept.push((id, pane));
            }
        }
        self.closed.push(spot, kept, Instant::now(), keep);
        self.relayout();
        self.sync_focus();
        self.drop_stale_question();
        false
    }

    /// Where `panes` go back after they are closed: the place of a pane
    /// in its tab, or a whole tab. `None` when closing them closes the
    /// window (nothing to come back to) or they are not one of those.
    fn spot_of(&self, panes: &[PaneId]) -> Option<Spot> {
        let index = self.mux.tab_of(*panes.first()?)?;
        let tab = self.mux.tab(index)?;
        let whole_tab = tab.panes().iter().all(|p| panes.contains(p));
        if whole_tab {
            if self.mux.len() == 1 || tab.len() != panes.len() {
                return None;
            }
            return Some(Spot::Tab {
                tab: tab.clone(),
                index,
                name: self.tab_bar.name(tab.id()).map(str::to_owned),
            });
        }
        let [pane] = panes else {
            return None;
        };
        Some(Spot::Pane {
            pane: *pane,
            tab: tab.id(),
            place: tab.place_of(*pane)?,
        })
    }

    /// Bring back the pane or tab closed last (`undo_close`), if its
    /// programs are still kept: a pane where it was in its tab (next to
    /// what is left of its neighbours if the tab changed, in a tab of its
    /// own if the tab is gone), a tab where it was in the tab bar.
    pub fn undo_close(&mut self) {
        let Some(closed) = self.closed.pop() else {
            log::info!("undo_close: nothing closed to bring back");
            return;
        };
        let back = match closed.spot {
            Spot::Pane { pane, tab, place } => {
                let reopened = self.mux.index_of(tab).is_some_and(|index| {
                    self.mux.select(index).is_ok()
                        && self
                            .mux
                            .tab_mut(index)
                            .is_some_and(|tab| tab.reopen(pane, &place).is_ok())
                });
                reopened || self.mux.add_tab(Tab::new(pane)).is_ok()
            }
            Spot::Tab { tab, index, name } => {
                let id = tab.id();
                let back = self.mux.insert_tab(index, tab).is_ok();
                if let (true, Some(name)) = (back, name) {
                    self.tab_bar.set_name(id, &name);
                }
                back
            }
        };
        if !back {
            // Dropping the panes hangs them up.
            log::warn!("undo_close: no room for the closed panes; hung up");
            return;
        }
        for (id, pane) in closed.panes {
            log::info!("{id}: brought back");
            self.panes.insert(id, pane);
        }
        self.relayout();
        self.sync_focus();
        self.update_title();
    }

    /// Hang up the closed panes whose time for `undo_close` is over.
    pub(super) fn expire_closed(&mut self, now: Instant) {
        for pane in self.closed.expire(now) {
            log::info!("{pane}: hung up (undo_close time is over)");
        }
    }
}
