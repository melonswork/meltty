//! Undo close: the panes and tabs the user closes stay alive, hidden, for
//! `window.undo_close_seconds`, so `undo_close` can bring them back where
//! they were. When the time is over they are dropped, which hangs up
//! their programs (SIGHUP) as any close does.
//!
//! This is the bookkeeping, generic over what a pane is so it is tested
//! without programs; the window (`window/undo.rs`) does the closing and
//! reopening.

use std::time::{Duration, Instant};

use meltty_mux::{Place, Tab, TabId};

use crate::pane::PaneId;

/// Closes kept per window at most: closing more hangs up the oldest.
pub const MAX_CLOSED: usize = 16;

/// Where closed panes go back.
#[derive(Debug, Clone)]
pub enum Spot {
    /// A pane of a tab that lives on.
    Pane {
        /// The pane.
        pane: PaneId,
        /// Its tab.
        tab: TabId,
        /// Where it was in the tab.
        place: Place<PaneId>,
    },
    /// A whole tab.
    Tab {
        /// The tab as it was (without the panes whose programs exited
        /// since).
        tab: Tab<PaneId>,
        /// Its index in the tab bar.
        index: usize,
        /// The name it was given (`rename_tab`).
        name: Option<String>,
    },
}

/// Panes closed together: a pane, or a tab with its panes.
#[derive(Debug)]
pub struct Closed<T> {
    /// Where they go back.
    pub spot: Spot,
    /// The panes, still running. Dropping one hangs up its program.
    pub panes: Vec<(PaneId, T)>,
    /// When their programs are hung up.
    pub deadline: Instant,
}

/// A window's closed panes, oldest first.
#[derive(Debug)]
pub struct ClosedPanes<T> {
    entries: Vec<Closed<T>>,
}

impl<T> Default for ClosedPanes<T> {
    fn default() -> ClosedPanes<T> {
        ClosedPanes {
            entries: Vec::new(),
        }
    }
}

impl<T> ClosedPanes<T> {
    /// Keep `panes`, closed from `spot` at `now`, for `keep`. Past
    /// [`MAX_CLOSED`] the oldest close is dropped (hung up) right away.
    pub fn push(&mut self, spot: Spot, panes: Vec<(PaneId, T)>, now: Instant, keep: Duration) {
        if panes.is_empty() {
            return;
        }
        if self.entries.len() >= MAX_CLOSED {
            self.entries.remove(0);
        }
        self.entries.push(Closed {
            spot,
            panes,
            deadline: now + keep,
        });
    }

    /// The close made last, taken out to be undone.
    pub fn pop(&mut self) -> Option<Closed<T>> {
        self.entries.pop()
    }

    /// Whether `pane` is closed and kept here.
    pub fn contains(&self, pane: PaneId) -> bool {
        self.get(pane).is_some()
    }

    /// The closed pane `pane`.
    pub fn get(&self, pane: PaneId) -> Option<&T> {
        self.entries
            .iter()
            .flat_map(|entry| &entry.panes)
            .find(|(id, _)| *id == pane)
            .map(|(_, pane)| pane)
    }

    /// Every closed pane.
    pub fn panes(&self) -> impl Iterator<Item = &T> {
        self.entries
            .iter()
            .flat_map(|entry| &entry.panes)
            .map(|(_, pane)| pane)
    }

    /// The program of the closed pane `pane` exited: forget the pane (a
    /// close left without panes goes too). Returns whether it was here.
    pub fn exited(&mut self, pane: PaneId) -> bool {
        let mut found = false;
        for entry in &mut self.entries {
            let before = entry.panes.len();
            entry.panes.retain(|(id, _)| *id != pane);
            if entry.panes.len() == before {
                continue;
            }
            found = true;
            if let Spot::Tab { tab, .. } = &mut entry.spot {
                // A tab's last pane cannot be closed; the entry goes then.
                let _ = tab.close(pane);
            }
        }
        self.entries.retain(|entry| !entry.panes.is_empty());
        found
    }

    /// Drop the closes whose time is over at `now` (hanging up their
    /// programs). Returns their panes.
    pub fn expire(&mut self, now: Instant) -> Vec<PaneId> {
        let mut gone = Vec::new();
        self.entries.retain(|entry| {
            let over = entry.deadline <= now;
            if over {
                gone.extend(entry.panes.iter().map(|(id, _)| *id));
            }
            !over
        });
        gone
    }

    /// When the next close is over.
    pub fn deadline(&self) -> Option<Instant> {
        self.entries.iter().map(|entry| entry.deadline).min()
    }

    /// Number of closes kept.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no close is kept.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use meltty_mux::Direction;

    use super::*;

    /// A pane that records when it is dropped (hung up).
    struct Fake {
        id: PaneId,
        hung_up: Rc<RefCell<Vec<PaneId>>>,
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.hung_up.borrow_mut().push(self.id);
        }
    }

    struct Setup {
        hung_up: Rc<RefCell<Vec<PaneId>>>,
        now: Instant,
    }

    impl Setup {
        fn new() -> Setup {
            Setup {
                hung_up: Rc::default(),
                now: Instant::now(),
            }
        }

        fn pane(&self, id: PaneId) -> (PaneId, Fake) {
            let hung_up = self.hung_up.clone();
            (id, Fake { id, hung_up })
        }

        fn hung_up(&self) -> Vec<PaneId> {
            self.hung_up.borrow().clone()
        }
    }

    /// A pane closed out of a two-pane tab.
    fn pane_spot(pane: PaneId) -> Spot {
        let mut tab = Tab::new(PaneId::next());
        tab.split(tab.focused(), Direction::Right, pane).unwrap();
        Spot::Pane {
            pane,
            tab: tab.id(),
            place: tab.place_of(pane).unwrap(),
        }
    }

    #[test]
    fn the_last_close_is_undone_first() {
        let s = Setup::new();
        let mut closed = ClosedPanes::default();
        let (a, b) = (PaneId::next(), PaneId::next());
        let keep = Duration::from_secs(5);
        closed.push(pane_spot(a), vec![s.pane(a)], s.now, keep);
        closed.push(pane_spot(b), vec![s.pane(b)], s.now, keep);
        assert!(closed.contains(a) && closed.contains(b));
        assert_eq!(closed.len(), 2);
        let last = closed.pop().unwrap();
        assert!(matches!(last.spot, Spot::Pane { pane, .. } if pane == b));
        assert_eq!(last.panes[0].0, b);
        assert!(s.hung_up().is_empty(), "undone panes keep running");
        assert!(!closed.contains(b));
    }

    #[test]
    fn closes_are_hung_up_when_their_time_is_over() {
        let s = Setup::new();
        let mut closed = ClosedPanes::default();
        let (a, b) = (PaneId::next(), PaneId::next());
        closed.push(pane_spot(a), vec![s.pane(a)], s.now, Duration::from_secs(5));
        closed.push(pane_spot(b), vec![s.pane(b)], s.now, Duration::from_secs(2));
        assert_eq!(closed.deadline(), Some(s.now + Duration::from_secs(2)));
        assert!(closed.expire(s.now + Duration::from_secs(1)).is_empty());
        assert_eq!(closed.expire(s.now + Duration::from_secs(2)), [b]);
        assert_eq!(s.hung_up(), [b]);
        assert_eq!(closed.deadline(), Some(s.now + Duration::from_secs(5)));
        assert_eq!(closed.expire(s.now + Duration::from_secs(9)), [a]);
        assert_eq!(s.hung_up(), [b, a]);
        assert!(closed.is_empty() && closed.deadline().is_none());
        assert!(closed.pop().is_none());
    }

    #[test]
    fn a_program_that_exits_while_closed_is_forgotten() {
        let s = Setup::new();
        let mut closed = ClosedPanes::default();
        // A tab of three panes, closed together.
        let ids = [PaneId::next(), PaneId::next(), PaneId::next()];
        let mut tab = Tab::new(ids[0]);
        tab.split(ids[0], Direction::Right, ids[1]).unwrap();
        tab.split(ids[1], Direction::Down, ids[2]).unwrap();
        let spot = Spot::Tab {
            tab,
            index: 1,
            name: Some("logs".into()),
        };
        let panes = ids.iter().map(|&id| s.pane(id)).collect();
        closed.push(spot, panes, s.now, Duration::from_secs(5));
        assert!(closed.exited(ids[1]));
        assert!(!closed.exited(ids[1]), "only once");
        assert!(!closed.exited(PaneId::next()));
        assert_eq!(s.hung_up(), [ids[1]]);
        assert!(closed.panes().count() == 2);
        // The stored tab lost the pane too.
        let Some(Closed {
            spot: Spot::Tab { tab, .. },
            ..
        }) = closed.pop()
        else {
            panic!("a tab");
        };
        assert_eq!(tab.panes(), [ids[0], ids[2]]);
        // A close whose panes all exited is gone.
        let a = PaneId::next();
        closed.push(pane_spot(a), vec![s.pane(a)], s.now, Duration::from_secs(5));
        assert!(closed.exited(a));
        assert!(closed.is_empty());
    }

    #[test]
    fn too_many_closes_hang_up_the_oldest() {
        let s = Setup::new();
        let mut closed = ClosedPanes::default();
        let ids: Vec<_> = (0..=MAX_CLOSED).map(|_| PaneId::next()).collect();
        for &id in &ids {
            closed.push(
                pane_spot(id),
                vec![s.pane(id)],
                s.now,
                Duration::from_secs(5),
            );
        }
        assert_eq!(closed.len(), MAX_CLOSED);
        assert_eq!(s.hung_up(), [ids[0]]);
        assert!(closed.get(ids[MAX_CLOSED]).is_some());
        // Nothing to keep: nothing kept.
        closed.push(pane_spot(ids[0]), Vec::new(), s.now, Duration::ZERO);
        assert_eq!(closed.len(), MAX_CLOSED);
    }
}
