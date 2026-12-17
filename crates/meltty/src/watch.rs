//! Watching a pane for activity (`watch_activity`), as Terminator's
//! ActivityWatch and tmux's `monitor-activity` do: a pane that prints
//! while it is not the focused pane of the focused window marks its tab
//! and title bar and sends one notification, and stays marked until it
//! is looked at.
//!
//! Output in the second after the pane was resized is its program
//! redrawing, which is not activity.
//!
//! Pure, with the time passed in: the window says when the pane printed
//! and when it is looked at (`window/watch.rs`) and the pane when it was
//! resized; the window marks it and sends the notification. The state
//! belongs to the pane ([`PaneChrome`](crate::tabs::PaneChrome)), so it
//! moves with it to another tab or window; it is not saved in the
//! session or in layouts.

use std::time::{Duration, Instant};

/// How long after a pane is resized its output is the program redrawing
/// for the new size, not activity.
pub const REDRAW_TIME: Duration = Duration::from_secs(1);

/// What watching a pane noticed, for its notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alert {
    /// It printed while it was not the focused pane of the focused
    /// window.
    Activity,
}

/// What is watched in a pane, and what was seen there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Watch {
    /// Watching for activity.
    activity: bool,
    /// Activity was seen that has not been looked at.
    noticed: bool,
    /// Until when the pane's output is its redraw after a resize.
    redraw_until: Option<Instant>,
}

impl Watch {
    /// Whether the pane is watched for activity.
    pub fn watches_activity(&self) -> bool {
        self.activity
    }

    /// Whether anything is watched in the pane (its title bar and tab
    /// show it).
    pub fn is_watched(&self) -> bool {
        self.activity
    }

    /// Watch for activity, or stop (what was seen goes).
    pub fn set_activity(&mut self, on: bool) {
        self.activity = on;
        self.noticed &= on;
    }

    /// The pane was resized at `now`: its program redraws for a moment
    /// ([`REDRAW_TIME`]).
    pub fn resized(&mut self, now: Instant) {
        self.redraw_until = now.checked_add(REDRAW_TIME);
    }

    /// Whether output at `now` is the pane redrawing after a resize.
    fn redrawing(&self, now: Instant) -> bool {
        self.redraw_until.is_some_and(|until| now < until)
    }

    /// The pane printed at `now`; `looked_at`: it is the focused pane of
    /// the focused window. The first output not looked at is an alert;
    /// more is not until the pane has been looked at. Its redraw after a
    /// resize is not.
    pub fn output(&mut self, now: Instant, looked_at: bool) -> Option<Alert> {
        if !self.activity || looked_at || self.noticed || self.redrawing(now) {
            return None;
        }
        self.noticed = true;
        Some(Alert::Activity)
    }

    /// The pane is looked at: what was seen has been. Returns whether a
    /// mark goes.
    pub fn looked_at(&mut self) -> bool {
        std::mem::take(&mut self.noticed)
    }

    /// Whether activity was seen that has not been looked at: its tab
    /// and title bar are marked.
    pub fn noticed(&self) -> bool {
        self.noticed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unwatched_panes_notice_nothing() {
        let t0 = Instant::now();
        let mut watch = Watch::default();
        assert!(!watch.is_watched());
        assert_eq!(watch.output(t0, false), None);
        assert!(!watch.noticed());
    }

    #[test]
    fn activity_out_of_sight_alerts_once_until_looked_at() {
        let t0 = Instant::now();
        let mut watch = Watch::default();
        watch.set_activity(true);
        assert!(watch.is_watched() && watch.watches_activity());
        // Output while looked at is no activity.
        assert_eq!(watch.output(t0, true), None);
        assert!(!watch.noticed());
        // Out of sight: once.
        assert_eq!(watch.output(t0, false), Some(Alert::Activity));
        assert!(watch.noticed());
        assert_eq!(watch.output(t0, false), None);
        assert_eq!(watch.output(t0, true), None, "printing on while looked at");
        assert!(watch.noticed(), "the mark stays until looked at");
        // Looked at: the mark goes and the next output alerts again.
        assert!(watch.looked_at());
        assert!(!watch.looked_at(), "nothing more to take");
        assert!(!watch.noticed());
        assert_eq!(watch.output(t0, false), Some(Alert::Activity));
    }

    #[test]
    fn stopping_takes_the_mark() {
        let t0 = Instant::now();
        let mut watch = Watch::default();
        watch.set_activity(true);
        assert_eq!(watch.output(t0, false), Some(Alert::Activity));
        watch.set_activity(false);
        assert!(!watch.noticed() && !watch.is_watched());
        assert_eq!(watch.output(t0, false), None);
        // Watching again starts afresh.
        watch.set_activity(true);
        assert_eq!(watch.output(t0, false), Some(Alert::Activity));
    }

    #[test]
    fn output_right_after_a_resize_is_its_redraw() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut watch = Watch::default();
        watch.set_activity(true);
        watch.resized(t0);
        assert_eq!(watch.output(t0 + ms(50), false), None);
        assert_eq!(watch.output(t0 + REDRAW_TIME - ms(1), false), None);
        assert!(!watch.noticed());
        // After it, output is activity again.
        assert_eq!(watch.output(t0 + REDRAW_TIME, false), Some(Alert::Activity));
        // A pane that was not resized is not quiet.
        let mut other = Watch::default();
        other.set_activity(true);
        assert_eq!(other.output(t0 + ms(50), false), Some(Alert::Activity));
    }
}
