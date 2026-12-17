//! Watching panes for activity and silence (`watch_activity`,
//! `watch_silence`, see [`crate::watch`]): the window switches them,
//! tells a pane's watch when the pane prints, when it is looked at (the
//! focused pane of the focused window) and when time passed, and sends
//! the notification (when `terminal.notifications` is on).
//!
//! Where a watch shows: its tab and the pane's title bar have a ring
//! and, once something was seen, a dot (`window/tab_bar.rs`,
//! `title_bars.rs`); the unified title row has them while it shows the
//! window title instead of tabs; a watched pane without a title bar has
//! a ring in its top-right corner ([`badge_panes`]), so one tab of
//! several panes shows which is watched, in any `panes.handles` mode.

use std::time::{Duration, Instant};

use meltty_config::Config;
use meltty_mux::{Layout, PaneLayout, Rect};
use meltty_term::Notification;

use super::TermWindow;
use super::shell::human;
use crate::app::Shared;
use crate::config::term_rgb;
use crate::layout;
use crate::paint::ui::WatchBadgePaint;
use crate::pane::PaneId;
use crate::pane_title::{TitleColors, TitleState, watch_badge};
use crate::watch::{Alert, Watch};

/// The panes of `layout` (the layout of a tab of `tab_panes` panes) that
/// show their watch with a ring in their corner, and whether they have
/// something to show: watched panes without a title bar, unless the
/// pane is its tab's only one and the tab bar or the title row shows the
/// tab's marks (`marks_shown`).
pub(super) fn badge_panes<'a, 'w>(
    layout: &'a Layout<PaneId>,
    tab_panes: usize,
    marks_shown: bool,
    watch: impl Fn(PaneId) -> Option<&'w Watch> + 'a,
) -> impl Iterator<Item = (&'a PaneLayout<PaneId>, bool)> + 'a {
    let elsewhere = tab_panes < 2 && marks_shown;
    layout
        .panes
        .iter()
        .filter(move |place| place.title_bar.is_none() && !elsewhere)
        .filter_map(move |place| {
            let watch = watch(place.pane).filter(|w| w.is_watched())?;
            Some((place, watch.noticed()))
        })
}

impl TermWindow {
    /// Watch the focused pane for activity, or stop (`watch_activity`).
    pub fn toggle_watch_activity(&mut self) {
        let id = self.mux.focused_pane();
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let on = !pane.chrome.watch.watches_activity();
        pane.chrome.watch.set_activity(on);
        log::info!("{id}: watching for activity {}", on_off(on));
        self.window.request_redraw();
    }

    /// Watch the focused pane for silence, or stop (`watch_silence`).
    pub fn toggle_watch_silence(&mut self) {
        let id = self.mux.focused_pane();
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let on = !pane.chrome.watch.watches_silence();
        pane.chrome.watch.set_silence(on);
        log::info!("{id}: watching for silence {}", on_off(on));
        self.window.request_redraw();
    }

    /// Whether a pane of the active tab is watched, and whether one saw
    /// something not looked at yet: the marks of the unified title row
    /// while it shows the window title.
    pub(super) fn active_tab_watch(&self) -> (bool, bool) {
        let watches = self
            .mux
            .active_tab()
            .panes()
            .into_iter()
            .filter_map(|id| Some(&self.panes.get(&id)?.chrome.watch));
        watches.fold((false, false), |(watched, alert), w| {
            (watched || w.is_watched(), alert || w.noticed())
        })
    }

    /// The rings in the corners of the watched panes of `layout` (the
    /// active tab's, its panes' area `area` in `bounds`) that have no
    /// title bar (see [`badge_panes`]), left of the corner handle of the
    /// pane `handle` shows it on.
    pub(super) fn watch_badges(
        &self,
        layout: &Layout<PaneId>,
        (area, bounds): (Rect, Rect),
        marks_shown: bool,
        handle: Option<PaneId>,
        config: &Config,
    ) -> Vec<WatchBadgePaint> {
        let tab = self.mux.active_tab();
        let colors = TitleColors::new(config);
        let alert = term_rgb(config.colors.progress.normal);
        let cell = self.cell_size();
        let watch = |id| self.panes.get(&id).map(|p| &p.chrome.watch);
        badge_panes(layout, tab.len(), marks_shown, watch)
            .map(|(place, noticed)| {
                let tile = layout::tile_rect(place.rect, area, bounds);
                let state = TitleState::of(place.pane == tab.focused(), tab.is_broadcasting());
                let color = self.panes.get(&place.pane).and_then(|p| p.chrome.tab_color);
                let (background, ring) = colors.tinted(state, color);
                let beside = handle == Some(place.pane);
                WatchBadgePaint {
                    rect: layout::rect(watch_badge(tile, cell, beside)),
                    background,
                    ring,
                    alert: noticed.then_some(alert),
                }
            })
            .collect()
    }

    /// Whether the focused pane is watched for activity (the menus'
    /// check mark).
    pub(crate) fn watching_activity(&self) -> bool {
        self.focused_pane()
            .is_some_and(|p| p.chrome.watch.watches_activity())
    }

    /// Whether the focused pane is watched for silence (the menus' check
    /// mark).
    pub(crate) fn watching_silence(&self) -> bool {
        self.focused_pane()
            .is_some_and(|p| p.chrome.watch.watches_silence())
    }

    /// `id` printed: its watch may see activity, and waits for silence
    /// from now (not after its redraw when it was resized: see
    /// [`crate::watch::REDRAW_TIME`]).
    pub(super) fn watch_output(&mut self, id: PaneId, shared: &mut Shared) {
        let now = Instant::now();
        let looked_at = self.focused && id == self.mux.focused_pane();
        let quiet = silence_time(shared);
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let reads = pane.io().reads();
        if let Some(alert) = pane.chrome.watch.output(now, reads, looked_at, quiet) {
            self.window.request_redraw();
            self.send_alert(id, alert, shared);
        }
    }

    /// `id` is looked at: what its watch saw has been seen.
    pub(super) fn watch_looked_at(&mut self, id: PaneId) {
        if let Some(pane) = self.panes.get_mut(&id)
            && pane.chrome.watch.looked_at()
        {
            self.window.request_redraw();
        }
    }

    /// When the next pane's silence is due.
    pub(super) fn watch_deadline(&self) -> Option<Instant> {
        self.panes
            .values()
            .filter_map(|p| p.chrome.watch.deadline())
            .min()
    }

    /// Time passed to `now`: panes quiet long enough notify.
    pub(super) fn watch_timer(&mut self, now: Instant, shared: &mut Shared) {
        if self.watch_deadline().is_none_or(|due| now < due) {
            return;
        }
        let quiet = silence_time(shared);
        let looked_at = self.focused.then(|| self.mux.focused_pane());
        let mut alerts = Vec::new();
        for (id, pane) in &mut self.panes {
            let reads = pane.io().reads();
            let seen = looked_at == Some(*id);
            if let Some(alert) = pane.chrome.watch.tick(now, reads, seen, quiet) {
                alerts.push((*id, alert));
            }
        }
        if !alerts.is_empty() {
            // The marks of silences out of sight.
            self.window.request_redraw();
        }
        for (id, alert) in alerts {
            self.send_alert(id, alert, shared);
        }
    }

    /// The notification about what watching `id` noticed.
    fn send_alert(&mut self, id: PaneId, alert: Alert, shared: &mut Shared) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let title = self.pane_bar_title(pane);
        let (title, body) = match alert {
            Alert::Activity => (format!("Activity in {title}"), "New output".to_owned()),
            Alert::Silence(quiet) => (
                format!("Silence in {title}"),
                format!("No output for {}", human(quiet)),
            ),
        };
        log::info!("{id}: {title}");
        if !shared.settings.config.terminal.notifications {
            return;
        }
        if let Some(notification) = Notification::plain(title, body) {
            shared.notifier.show(id, notification);
        }
    }
}

/// How long a pane watched for silence must print nothing
/// (`terminal.silence_seconds`).
fn silence_time(shared: &Shared) -> Duration {
    Duration::from_secs(shared.settings.config.terminal.silence_seconds.into())
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::time::Duration;

    use meltty_mux::{Direction, LayoutParams, Tab};

    use super::*;

    /// The panes of `tab` with a ring in their corner, and whether it is
    /// filled, laid out in a 400×300 area with title bars `title_bar`
    /// high (0: none).
    fn badges(
        tab: &Tab<PaneId>,
        watches: &HashMap<PaneId, Watch>,
        title_bar: u32,
        marks_shown: bool,
    ) -> Vec<(PaneId, bool)> {
        let params = LayoutParams {
            title_bar,
            ..LayoutParams::new(Rect::new(0, 0, 400, 300))
        };
        let layout = tab.layout(&params);
        badge_panes(&layout, tab.len(), marks_shown, |id| watches.get(&id))
            .map(|(place, noticed)| (place.pane, noticed))
            .collect()
    }

    #[test]
    fn watched_panes_without_title_bars_get_a_ring_in_their_corner() {
        let (left, right) = (PaneId::next(), PaneId::next());
        let mut tab = Tab::new(left);
        let mut watches: HashMap<PaneId, Watch> = HashMap::new();
        watches.insert(left, Watch::default());
        // Alone in a window without a tab bar or title row: its ring is
        // the only mark there is.
        watches.get_mut(&left).unwrap().set_activity(true);
        assert_eq!(badges(&tab, &watches, 0, false), [(left, false)]);
        // The title row or the tab bar shows a lone pane's watch.
        assert!(badges(&tab, &watches, 0, true).is_empty());
        // In a split, the ring says which pane is watched, wherever the
        // tab's marks are.
        tab.split(left, Direction::Right, right).unwrap();
        watches.insert(right, Watch::default());
        assert_eq!(badges(&tab, &watches, 0, true), [(left, false)]);
        // Filled once it saw something out of sight.
        let quiet = Duration::from_secs(30);
        let now = std::time::Instant::now();
        let alert = watches.get_mut(&left).unwrap().output(now, 1, false, quiet);
        assert_eq!(alert, Some(Alert::Activity));
        assert_eq!(badges(&tab, &watches, 0, true), [(left, true)]);
        // Title bars show it themselves.
        assert!(badges(&tab, &watches, 24, true).is_empty());
        // Zoomed: no title bar, so the ring comes back.
        tab.focus(left).unwrap();
        assert!(tab.toggle_zoom());
        assert_eq!(badges(&tab, &watches, 24, true), [(left, true)]);
        // Not watched: nothing.
        watches.get_mut(&left).unwrap().set_activity(false);
        assert!(badges(&tab, &watches, 0, false).is_empty());
    }
}
