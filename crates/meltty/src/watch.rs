//! Watching a pane for activity (`watch_activity`) or silence
//! (`watch_silence`), as Terminator's ActivityWatch and tmux's
//! `monitor-activity` and `monitor-silence` do:
//!
//! - activity: a pane that prints while it is not the focused pane of
//!   the focused window is marked and sends one notification, and stays
//!   marked until it is looked at;
//! - silence: a pane that printed and then printed nothing for
//!   `terminal.silence_seconds` sends one notification, looked at or
//!   not, and is marked until it is looked at unless it was; its next
//!   output arms it again.
//!
//! The marks are on its tab, its title bar, the unified title row while
//! that shows the window title, and the ring in the corner of a watched
//! pane without a title bar (`window/watch.rs`).
//!
//! Output in the second after the pane was resized is its program
//! redrawing, and output in the second after keys were typed into it is
//! their echo (or what they ran answering at once, as `ls` does): that
//! is neither activity nor output that ends or starts a silence, so
//! silence measures the program's own output and a pane that gets
//! broadcast input is not active for echoing it.
//!
//! Pure, with the time passed in: the window says when the pane printed,
//! how many reads of output it has had (output that came without a
//! wake-up, in a window that does not draw, still counts), when it is
//! looked at and when time passed (`window/watch.rs`), and the pane when
//! it was resized; the window marks it and sends the notification. The
//! state belongs to the pane ([`PaneChrome`](crate::tabs::PaneChrome)),
//! so it moves with it to another tab or window; it is not saved in the
//! session or in layouts.

use std::time::{Duration, Instant};

/// How long after a pane is resized its output is the program redrawing
/// for the new size, not activity.
pub const REDRAW_TIME: Duration = Duration::from_secs(1);

/// How long after keys are typed into a pane its output is their echo
/// (or what they ran answering at once), not the program's own output;
/// over ssh the echo takes a round trip.
pub const ECHO_TIME: Duration = Duration::from_secs(1);

/// What watching a pane noticed, for its notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alert {
    /// It printed while it was not the focused pane of the focused
    /// window.
    Activity,
    /// It printed, then nothing for this long.
    Silence(Duration),
}

/// What is watched in a pane, and what was seen there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Watch {
    /// Watching for activity.
    activity: bool,
    /// Activity was seen that has not been looked at.
    noticed: bool,
    /// A silence set in that has not been looked at.
    quiet_noticed: bool,
    /// Watching for silence.
    silence: bool,
    /// When silence sets in, if the pane printed since the last alert.
    due: Option<Instant>,
    /// The reads of output the pane had when `due` was set (or since,
    /// its redraws).
    reads: u64,
    /// Until when the pane's output is its redraw after a resize.
    redraw_until: Option<Instant>,
    /// Until when the pane's output is the echo of keys typed into it.
    echo_until: Option<Instant>,
}

impl Watch {
    /// Whether the pane is watched for activity.
    pub fn watches_activity(&self) -> bool {
        self.activity
    }

    /// Whether the pane is watched for silence.
    pub fn watches_silence(&self) -> bool {
        self.silence
    }

    /// Whether anything is watched in the pane (its title bar and tab
    /// show it).
    pub fn is_watched(&self) -> bool {
        self.activity || self.silence
    }

    /// Watch for silence, or stop (a silence seen goes). It starts with
    /// the next output.
    pub fn set_silence(&mut self, on: bool) {
        self.silence = on;
        self.due = None;
        self.quiet_noticed &= on;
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

    /// Keys were typed into the pane at `now` (also pasted, or broadcast
    /// to it): its output for a moment is their echo ([`ECHO_TIME`]).
    pub fn typed(&mut self, now: Instant) {
        self.echo_until = now.checked_add(ECHO_TIME);
    }

    /// Whether output at `now` is not the program's own: the pane
    /// redrawing after a resize, or echoing what was typed.
    fn echoing(&self, now: Instant) -> bool {
        let before = |until: Option<Instant>| until.is_some_and(|until| now < until);
        before(self.redraw_until) || before(self.echo_until)
    }

    /// The pane printed at `now` (its reads of output now `reads`);
    /// `looked_at`: it is the focused pane of the focused window; `quiet`:
    /// how long silence takes. The first output not looked at is an
    /// activity alert; more is not until the pane has been looked at.
    /// Silence is due `quiet` after the last output. Its redraw after a
    /// resize and the echo of what was typed are neither activity nor
    /// the end or start of a silence.
    pub fn output(
        &mut self,
        now: Instant,
        reads: u64,
        looked_at: bool,
        quiet: Duration,
    ) -> Option<Alert> {
        let echo = self.echoing(now);
        if self.silence {
            if !echo {
                self.arm(now, reads, quiet);
            } else if self.due.is_some() {
                // The silence goes on: its reads are not output.
                self.reads = reads;
            }
        }
        if !self.activity || looked_at || self.noticed || echo {
            return None;
        }
        self.noticed = true;
        Some(Alert::Activity)
    }

    /// The pane is looked at: what was seen has been. Returns whether a
    /// mark goes.
    pub fn looked_at(&mut self) -> bool {
        let activity = std::mem::take(&mut self.noticed);
        let silence = std::mem::take(&mut self.quiet_noticed);
        activity || silence
    }

    /// Whether activity or a silence was seen that has not been looked
    /// at: the pane is marked.
    pub fn noticed(&self) -> bool {
        self.noticed || self.quiet_noticed
    }

    /// When silence is due, if it is.
    pub fn deadline(&self) -> Option<Instant> {
        self.due
    }

    /// Time passed to `now`, the pane's reads of output now `reads`: once
    /// silence is due, a silence alert, unless the pane printed since
    /// (more reads than when it was armed), which arms it again for
    /// `quiet` from now. A silence not `looked_at` marks the pane until
    /// it is.
    pub fn tick(
        &mut self,
        now: Instant,
        reads: u64,
        looked_at: bool,
        quiet: Duration,
    ) -> Option<Alert> {
        let due = self.due?;
        if now < due {
            return None;
        }
        if reads != self.reads {
            if !self.echoing(now) {
                self.arm(now, reads, quiet);
                return None;
            }
            // Echo read since: the silence goes on.
            self.reads = reads;
        }
        self.due = None;
        self.quiet_noticed |= !looked_at;
        Some(Alert::Silence(quiet))
    }

    fn arm(&mut self, now: Instant, reads: u64, quiet: Duration) {
        // A time too far to reach is no silence to wait for.
        self.due = now.checked_add(quiet);
        self.reads = reads;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUIET: Duration = Duration::from_secs(30);

    /// A fake clock: `t(5)` is five seconds after the start.
    fn clock() -> impl Fn(u64) -> Instant {
        let start = Instant::now();
        move |s| start + Duration::from_secs(s)
    }

    /// Output at `now`, not looked at.
    fn print(watch: &mut Watch, now: Instant, reads: u64) -> Option<Alert> {
        watch.output(now, reads, false, QUIET)
    }

    #[test]
    fn unwatched_panes_notice_nothing() {
        let t = clock();
        let mut watch = Watch::default();
        assert!(!watch.is_watched());
        assert_eq!(print(&mut watch, t(0), 1), None);
        assert!(!watch.noticed());
        assert_eq!(watch.deadline(), None);
        assert_eq!(watch.tick(t(100), 1, false, QUIET), None);
    }

    #[test]
    fn activity_out_of_sight_alerts_once_until_looked_at() {
        let t = clock();
        let mut watch = Watch::default();
        watch.set_activity(true);
        assert!(watch.is_watched() && watch.watches_activity());
        // Output while looked at is no activity.
        assert_eq!(watch.output(t(0), 1, true, QUIET), None);
        assert!(!watch.noticed());
        // Out of sight: once.
        assert_eq!(print(&mut watch, t(1), 2), Some(Alert::Activity));
        assert!(watch.noticed());
        assert_eq!(print(&mut watch, t(2), 3), None);
        let looked_at = watch.output(t(3), 4, true, QUIET);
        assert_eq!(looked_at, None, "printing on while looked at");
        assert!(watch.noticed(), "the mark stays until looked at");
        // Looked at: the mark goes and the next output alerts again.
        assert!(watch.looked_at());
        assert!(!watch.looked_at(), "nothing more to take");
        assert!(!watch.noticed());
        assert_eq!(print(&mut watch, t(4), 5), Some(Alert::Activity));
        // Activity alone waits for no silence.
        assert_eq!(watch.deadline(), None);
    }

    #[test]
    fn stopping_takes_the_mark() {
        let t = clock();
        let mut watch = Watch::default();
        watch.set_activity(true);
        assert_eq!(print(&mut watch, t(0), 1), Some(Alert::Activity));
        watch.set_activity(false);
        assert!(!watch.noticed() && !watch.is_watched());
        assert_eq!(print(&mut watch, t(1), 2), None);
        // Watching again starts afresh.
        watch.set_activity(true);
        assert_eq!(print(&mut watch, t(2), 3), Some(Alert::Activity));
    }

    #[test]
    fn silence_after_output_alerts_once_and_output_rearms_it() {
        let t = clock();
        let mut watch = Watch::default();
        watch.set_silence(true);
        assert!(watch.is_watched() && watch.watches_silence());
        // Nothing printed yet: no silence to wait for.
        assert_eq!(watch.deadline(), None);
        assert_eq!(watch.tick(t(100), 0, false, QUIET), None);
        // Output, looked at or not, makes it due 30 s later.
        assert_eq!(watch.output(t(100), 1, true, QUIET), None);
        assert_eq!(watch.deadline(), Some(t(130)));
        assert_eq!(watch.tick(t(129), 1, false, QUIET), None);
        // More output moves it.
        assert_eq!(print(&mut watch, t(120), 2), None);
        assert_eq!(watch.tick(t(130), 2, false, QUIET), None);
        assert_eq!(watch.deadline(), Some(t(150)));
        // Quiet for 30 s: once.
        assert_eq!(
            watch.tick(t(150), 2, false, QUIET),
            Some(Alert::Silence(QUIET))
        );
        assert_eq!(watch.deadline(), None);
        assert_eq!(watch.tick(t(500), 2, false, QUIET), None, "once");
        // The next output arms it again.
        assert_eq!(print(&mut watch, t(600), 3), None);
        assert_eq!(
            watch.tick(t(630), 3, false, QUIET),
            Some(Alert::Silence(QUIET))
        );
    }

    #[test]
    fn a_silence_not_looked_at_marks_the_pane_until_it_is() {
        let t = clock();
        let mut watch = Watch::default();
        watch.set_silence(true);
        assert_eq!(print(&mut watch, t(0), 1), None);
        assert!(!watch.noticed(), "printing is no mark of silence");
        assert_eq!(
            watch.tick(t(30), 1, false, QUIET),
            Some(Alert::Silence(QUIET))
        );
        assert!(watch.noticed(), "marked while out of sight");
        assert!(watch.looked_at());
        assert!(!watch.noticed());
        // A silence that sets in while the pane is looked at leaves no
        // mark: it was seen.
        assert_eq!(print(&mut watch, t(40), 2), None);
        assert_eq!(
            watch.tick(t(70), 2, true, QUIET),
            Some(Alert::Silence(QUIET))
        );
        assert!(!watch.noticed());
        // Stopping takes the mark.
        assert_eq!(print(&mut watch, t(80), 3), None);
        assert!(watch.tick(t(110), 3, false, QUIET).is_some());
        assert!(watch.noticed());
        watch.set_silence(false);
        assert!(!watch.noticed());
    }

    #[test]
    fn output_without_a_wake_up_still_breaks_the_silence() {
        let t = clock();
        let mut watch = Watch::default();
        watch.set_silence(true);
        assert_eq!(print(&mut watch, t(0), 1), None);
        // Printing on in a window that does not draw: no wake-ups, but
        // the reads go up; due again 30 s from when that was seen.
        assert_eq!(watch.tick(t(30), 7, false, QUIET), None);
        assert_eq!(watch.deadline(), Some(t(60)));
        assert_eq!(
            watch.tick(t(60), 7, false, QUIET),
            Some(Alert::Silence(QUIET))
        );
    }

    #[test]
    fn stopping_silence_drops_what_is_due() {
        let t = clock();
        let mut watch = Watch::default();
        watch.set_silence(true);
        assert_eq!(print(&mut watch, t(0), 1), None);
        watch.set_silence(false);
        assert_eq!(watch.deadline(), None);
        assert!(!watch.is_watched());
        assert_eq!(watch.tick(t(100), 1, false, QUIET), None);
        assert_eq!(print(&mut watch, t(100), 2), None);
        assert_eq!(watch.deadline(), None, "not watched: nothing armed");
        // Both at once.
        watch.set_silence(true);
        watch.set_activity(true);
        assert_eq!(print(&mut watch, t(200), 3), Some(Alert::Activity));
        assert_eq!(
            watch.tick(t(230), 3, false, QUIET),
            Some(Alert::Silence(QUIET))
        );
    }

    #[test]
    fn a_silence_too_far_to_reach_is_never_due() {
        let t = clock();
        let mut watch = Watch::default();
        watch.set_silence(true);
        assert_eq!(watch.output(t(0), 1, false, Duration::MAX), None);
        assert_eq!(watch.deadline(), None);
    }

    #[test]
    fn output_right_after_a_resize_is_its_redraw() {
        let t = clock();
        let ms = Duration::from_millis;
        let mut watch = Watch::default();
        watch.set_activity(true);
        watch.resized(t(0));
        assert_eq!(print(&mut watch, t(0) + ms(50), 1), None);
        assert_eq!(print(&mut watch, t(0) + REDRAW_TIME - ms(1), 2), None);
        assert!(!watch.noticed());
        // After it, output is activity again.
        assert_eq!(
            print(&mut watch, t(0) + REDRAW_TIME, 3),
            Some(Alert::Activity)
        );
        // A pane that was not resized is not quiet.
        let mut other = Watch::default();
        other.set_activity(true);
        assert_eq!(print(&mut other, t(0) + ms(50), 1), Some(Alert::Activity));
    }

    #[test]
    fn the_echo_of_typing_neither_starts_nor_ends_a_silence() {
        let t = clock();
        let ms = Duration::from_millis;
        let mut watch = Watch::default();
        watch.set_silence(true);
        // Typing at a quiet prompt: its echo is no output to fall
        // silent after.
        watch.typed(t(0));
        assert_eq!(watch.output(t(0) + ms(5), 1, true, QUIET), None);
        watch.typed(t(1));
        assert_eq!(watch.output(t(1) + ms(5), 2, true, QUIET), None);
        assert_eq!(watch.deadline(), None, "nothing to wait for");
        assert_eq!(watch.tick(t(100), 2, true, QUIET), None);
        // The program's own output, a while after the key that ran it.
        assert_eq!(watch.output(t(10), 3, true, QUIET), None);
        assert_eq!(watch.deadline(), Some(t(40)));
        // Typing on the way neither moves the silence nor breaks it.
        watch.typed(t(20));
        assert_eq!(watch.output(t(20) + ms(5), 4, true, QUIET), None);
        assert_eq!(watch.deadline(), Some(t(40)));
        assert_eq!(
            watch.tick(t(40), 4, true, QUIET),
            Some(Alert::Silence(QUIET))
        );
        // Echo the window saw no wake-up for: read while echoing.
        assert_eq!(watch.output(t(50), 5, true, QUIET), None);
        watch.typed(t(79) + ms(500));
        assert_eq!(
            watch.tick(t(80), 6, true, QUIET),
            Some(Alert::Silence(QUIET))
        );
        // After the echo, output is the program's again.
        assert_eq!(watch.output(t(90), 7, true, QUIET), None);
        assert_eq!(watch.deadline(), Some(t(120)));
    }

    #[test]
    fn echoing_broadcast_input_is_no_activity() {
        let t = clock();
        let ms = Duration::from_millis;
        let mut watch = Watch::default();
        watch.set_activity(true);
        watch.typed(t(0));
        assert_eq!(print(&mut watch, t(0) + ms(20), 1), None);
        assert!(!watch.noticed());
        assert_eq!(
            print(&mut watch, t(0) + ECHO_TIME, 2),
            Some(Alert::Activity)
        );
    }

    #[test]
    fn a_redraw_neither_starts_nor_ends_a_silence() {
        let t = clock();
        let mut watch = Watch::default();
        watch.set_silence(true);
        // An idle shell redrawing its prompt: no silence to wait for.
        watch.resized(t(0));
        assert_eq!(watch.output(t(0), 1, true, QUIET), None);
        assert_eq!(watch.deadline(), None);
        // Output after it starts one.
        assert_eq!(print(&mut watch, t(2), 2), None);
        assert_eq!(watch.deadline(), Some(t(32)));
        // A redraw on the way neither moves it nor counts as output.
        watch.resized(t(20));
        assert_eq!(print(&mut watch, t(20), 5), None);
        assert_eq!(watch.deadline(), Some(t(32)));
        assert_eq!(
            watch.tick(t(32), 5, false, QUIET),
            Some(Alert::Silence(QUIET))
        );
        // After the alert, output after a redraw arms it again.
        watch.resized(t(40));
        assert_eq!(print(&mut watch, t(40), 6), None);
        assert_eq!(watch.deadline(), None);
        assert_eq!(print(&mut watch, t(42), 7), None);
        assert_eq!(
            watch.tick(t(72), 7, false, QUIET),
            Some(Alert::Silence(QUIET))
        );
    }
}
