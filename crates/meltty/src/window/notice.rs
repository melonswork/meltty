//! Notices: a one-line message in the banner of the focused pane that
//! needs no answer, such as a problem in the configuration file. Unlike
//! a question (`confirm.rs`) it takes no keys: it goes away at the next
//! key press (which still reaches the program), after [`NOTICE_TIME`],
//! or when a question takes the banner.

use std::time::{Duration, Instant};

use super::TermWindow;
use crate::pane::PaneId;

/// How long a notice shows at most.
const NOTICE_TIME: Duration = Duration::from_secs(15);

/// A notice showing.
#[derive(Debug)]
pub(super) struct Notice {
    /// The pane whose banner shows it.
    pane: PaneId,
    /// When it goes away.
    until: Instant,
    /// Whether it is about the config file, for the next load to take
    /// down.
    config: bool,
}

impl TermWindow {
    /// Show `text` in the focused pane, replacing a notice that shows. A
    /// question showing keeps the banner: the notice is only logged then.
    pub fn show_notice(&mut self, text: String) {
        self.show(text, false);
    }

    /// Show a problem with the config file as [`TermWindow::show_notice`]
    /// does; the next load of the file takes it down
    /// ([`TermWindow::hide_config_notice`]).
    pub fn show_config_notice(&mut self, text: String) {
        self.show(text, true);
    }

    fn show(&mut self, text: String, config: bool) {
        self.hide_notice();
        if self.has_question() {
            return;
        }
        let pane = self.mux.focused_pane();
        let Some(target) = self.panes.get_mut(&pane) else {
            return;
        };
        target.render.decor.banner = Some(text);
        self.notice = Some(Notice {
            pane,
            until: Instant::now() + NOTICE_TIME,
            config,
        });
        self.window.request_redraw();
    }

    /// Take the notice down, if one shows.
    pub fn hide_notice(&mut self) {
        let Some(notice) = self.notice.take() else {
            return;
        };
        if let Some(pane) = self.panes.get_mut(&notice.pane) {
            pane.render.decor.banner = None;
        }
        self.window.request_redraw();
    }

    /// Take the notice in `pane`'s banner down, if one shows there.
    pub(super) fn hide_notice_in(&mut self, pane: PaneId) {
        if self.notice.as_ref().is_some_and(|n| n.pane == pane) {
            self.hide_notice();
        }
    }

    /// Take a notice about the config file down, if one shows; other
    /// notices stay.
    pub fn hide_config_notice(&mut self) {
        if self.notice.as_ref().is_some_and(|n| n.config) {
            self.hide_notice();
        }
    }

    /// When the notice goes away, if one shows.
    pub(super) fn notice_deadline(&self) -> Option<Instant> {
        self.notice.as_ref().map(|n| n.until)
    }

    /// Take the notice down if its time is up at `now`.
    pub(super) fn notice_timer(&mut self, now: Instant) {
        if self.notice_deadline().is_some_and(|until| until <= now) {
            self.hide_notice();
        }
    }
}
