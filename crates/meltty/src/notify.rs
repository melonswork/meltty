//! Desktop notifications that programs ask for (OSC 9, OSC 777, OSC 99)
//! and that meltty sends itself (a long command finished).
//!
//! The [`Notifier`] keeps track of what it showed for which pane, limits
//! how many notifications a pane may send, cleans up their text, and
//! hands them to a platform backend (`platform::notification_backend`):
//! the user notification centre or `osascript` on macOS, the desktop's
//! notification service over D-Bus on Linux. Backends report clicks and
//! closes as [`Feedback`], which reaches the event loop and is resolved
//! with [`Notifier::feedback`].

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use meltty_term::{Notification, NotificationTimeout, Urgency};

use crate::pane::PaneId;
use crate::platform;

/// Longest title shown, in characters.
pub const MAX_TITLE: usize = 256;

/// Longest body shown, in characters.
pub const MAX_BODY: usize = 1024;

/// A pane may show this many notifications per [`RATE_WINDOW`]; more are
/// dropped.
const RATE_BURST: usize = 5;

/// See [`RATE_BURST`].
const RATE_WINDOW: Duration = Duration::from_secs(10);

/// Notifications remembered for clicks, close requests and queries; the
/// oldest are forgotten first.
const MAX_SHOWN: usize = 256;

/// A notification as a backend shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    /// Identifies it in [`Feedback`] and [`Backend::close`].
    pub key: u64,
    /// The title (never empty).
    pub title: String,
    /// The body (may be empty).
    pub body: String,
    /// Urgency.
    pub urgency: Urgency,
    /// When it closes by itself.
    pub timeout: NotificationTimeout,
    /// Play the notification sound.
    pub sound: bool,
    /// Button labels, `1`-based in [`Feedback::Activated`].
    pub buttons: Vec<String>,
}

/// What happened to a shown notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feedback {
    /// The user clicked it (`button: None`) or one of its buttons.
    Activated {
        /// [`Toast::key`].
        key: u64,
        /// The button, `1`-based.
        button: Option<u32>,
    },
    /// It closed (dismissed, expired or closed by meltty).
    Closed {
        /// [`Toast::key`].
        key: u64,
    },
}

/// Shows notifications on the desktop.
pub trait Backend {
    /// Show `toast`.
    fn show(&mut self, toast: &Toast);
    /// Take down the notification shown as `key`, if it still shows.
    fn close(&mut self, key: u64);
    /// Whether [`Feedback::Closed`] is reported when notifications close.
    fn reports_close(&self) -> bool;
}

/// Hears about clicks and closes, on any thread.
pub type FeedbackSink = Arc<dyn Fn(Feedback) + Send + Sync>;

/// What a click or close concerns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// The pane whose program sent the notification.
    pub pane: PaneId,
    /// The notification, for its replies (`activation_response` …).
    pub notification: Notification,
}

/// A shown notification.
#[derive(Debug)]
struct Shown {
    pane: PaneId,
    notification: Notification,
}

/// Shows notifications for panes and remembers them.
pub struct Notifier {
    sink: FeedbackSink,
    /// Created on first use (a D-Bus connection, a permission prompt).
    backend: Option<Box<dyn Backend>>,
    shown: BTreeMap<u64, Shown>,
    next_key: u64,
    /// Times of each pane's recent notifications, for the rate limit.
    recent: HashMap<PaneId, VecDeque<Instant>>,
}

impl std::fmt::Debug for Notifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Notifier")
            .field("shown", &self.shown.len())
            .finish_non_exhaustive()
    }
}

impl Notifier {
    /// A notifier with the platform's backend (made on first use), which
    /// reports to `sink`.
    pub fn new(sink: FeedbackSink) -> Notifier {
        Notifier {
            sink,
            backend: None,
            shown: BTreeMap::new(),
            next_key: 1,
            recent: HashMap::new(),
        }
    }

    /// A notifier with its own backend (tests).
    pub fn with_backend(backend: Box<dyn Backend>) -> Notifier {
        Notifier {
            backend: Some(backend),
            ..Notifier::new(Arc::new(|_| {}))
        }
    }

    fn backend(&mut self) -> &mut dyn Backend {
        let sink = &self.sink;
        self.backend
            .get_or_insert_with(|| platform::notification_backend(sink.clone()))
            .as_mut()
    }

    /// Show `notification` from `pane` (the caller has checked
    /// `terminal.notifications` and the notification's `when`). Returns
    /// a reply for the program, if it asked to hear when the notification
    /// closes and the backend cannot tell. Dropped (`None`) beyond the
    /// pane's rate limit.
    pub fn show(&mut self, pane: PaneId, notification: Notification) -> Option<Vec<u8>> {
        if !self.allow(pane, Instant::now()) {
            log::info!("{pane}: too many notifications, dropping one");
            return None;
        }
        // The same id replaces the notification still shown.
        if let Some(id) = &notification.id
            && let Some(old) = self.find(pane, id)
        {
            self.shown.remove(&old);
            self.backend().close(old);
        }
        let key = self.next_key;
        self.next_key += 1;
        let toast = Toast {
            key,
            title: clean(&notification.title, MAX_TITLE),
            body: clean(&notification.body, MAX_BODY),
            urgency: notification.urgency,
            timeout: notification.timeout,
            sound: notification.sound.as_deref() != Some("silent"),
            buttons: notification
                .buttons
                .iter()
                .map(|b| clean(b, MAX_TITLE))
                .collect(),
        };
        log::debug!("{pane}: notification {key}: {:?}", toast.title);
        self.backend().show(&toast);
        let reply = if self.backend().reports_close() {
            None
        } else {
            notification.untracked_close_response()
        };
        self.shown.insert(key, Shown { pane, notification });
        while self.shown.len() > MAX_SHOWN {
            self.shown.pop_first();
        }
        reply
    }

    /// Whether `pane` may show one more notification at `now`.
    fn allow(&mut self, pane: PaneId, now: Instant) -> bool {
        let times = self.recent.entry(pane).or_default();
        while times
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= RATE_WINDOW)
        {
            times.pop_front();
        }
        if times.len() >= RATE_BURST {
            return false;
        }
        times.push_back(now);
        true
    }

    /// The notification `pane` showed with the program's `id`.
    fn find(&self, pane: PaneId, id: &str) -> Option<u64> {
        self.shown
            .iter()
            .find(|(_, s)| s.pane == pane && s.notification.id.as_deref() == Some(id))
            .map(|(&key, _)| key)
    }

    /// The program in `pane` asks to close its notification `id` (OSC 99
    /// `p=close`).
    pub fn close(&mut self, pane: PaneId, id: &str) {
        if let Some(key) = self.find(pane, id) {
            self.backend().close(key);
            if !self.backend().reports_close() {
                self.shown.remove(&key);
            }
        }
    }

    /// The program ids of `pane`'s notifications that may still show (OSC
    /// 99 `p=alive`).
    pub fn live_ids(&self, pane: PaneId) -> Vec<&str> {
        self.shown
            .values()
            .filter(|s| s.pane == pane)
            .filter_map(|s| s.notification.id.as_deref())
            .collect()
    }

    /// What a click or close concerns; a closed notification is
    /// forgotten. `None` for one that is forgotten already.
    pub fn feedback(&mut self, feedback: Feedback) -> Option<Resolved> {
        let resolve = |s: &Shown| Resolved {
            pane: s.pane,
            notification: s.notification.clone(),
        };
        match feedback {
            Feedback::Activated { key, .. } => self.shown.get(&key).map(resolve),
            Feedback::Closed { key } => self.shown.remove(&key).as_ref().map(resolve),
        }
    }
}

/// `text` without control characters, at most `max` characters (an
/// ellipsis marks a cut).
pub fn clean(text: &str, max: usize) -> String {
    let mut out = String::with_capacity(text.len().min(max * 4));
    for (i, c) in text.chars().enumerate() {
        if i == max {
            out.pop();
            out.push('…');
            break;
        }
        out.push(if c.is_control() { ' ' } else { c });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;

    #[derive(Default)]
    struct Log {
        shown: Vec<Toast>,
        closed: Vec<u64>,
    }

    struct Fake(Arc<Mutex<Log>>, bool);

    impl Backend for Fake {
        fn show(&mut self, toast: &Toast) {
            self.0.lock().shown.push(toast.clone());
        }
        fn close(&mut self, key: u64) {
            self.0.lock().closed.push(key);
        }
        fn reports_close(&self) -> bool {
            self.1
        }
    }

    fn notifier(reports_close: bool) -> (Notifier, Arc<Mutex<Log>>) {
        let log = Arc::new(Mutex::new(Log::default()));
        let notifier = Notifier::with_backend(Box::new(Fake(log.clone(), reports_close)));
        (notifier, log)
    }

    fn note(title: &str, id: Option<&str>) -> Notification {
        let mut n = Notification::plain(title.into(), String::new()).unwrap();
        n.id = id.map(Into::into);
        n
    }

    #[test]
    fn text_is_cleaned_and_cut() {
        assert_eq!(clean("a\x1b[31mb\nc", 100), "a [31mb c");
        assert_eq!(clean("abcdef", 4), "abc…");
        assert_eq!(clean("abcd", 4), "abcd");
        assert_eq!(clean("ąćęł", 2), "ą…");
    }

    #[test]
    fn panes_are_rate_limited() {
        let (mut n, log) = notifier(true);
        let (a, b) = (PaneId::next(), PaneId::next());
        for i in 0..RATE_BURST + 3 {
            n.show(a, note(&format!("{i}"), None));
        }
        n.show(b, note("other pane", None));
        assert_eq!(log.lock().shown.len(), RATE_BURST + 1);
        let start = Instant::now();
        assert!(!n.allow(a, start));
        assert!(n.allow(a, start + RATE_WINDOW), "the window passed");
    }

    #[test]
    fn clicks_and_closes_resolve_to_the_pane() {
        let (mut n, log) = notifier(true);
        let pane = PaneId::next();
        n.show(pane, note("hello", Some("x")));
        let key = log.lock().shown[0].key;
        let clicked = n
            .feedback(Feedback::Activated { key, button: None })
            .unwrap();
        assert_eq!(clicked.pane, pane);
        assert_eq!(n.live_ids(pane), ["x"]);
        assert!(n.feedback(Feedback::Closed { key }).is_some());
        assert!(n.live_ids(pane).is_empty(), "forgotten once closed");
        assert_eq!(n.feedback(Feedback::Closed { key }), None);
    }

    #[test]
    fn the_same_id_replaces_and_close_requests_close() {
        let (mut n, log) = notifier(true);
        let pane = PaneId::next();
        n.show(pane, note("one", Some("x")));
        n.show(pane, note("two", Some("x")));
        let first = log.lock().shown[0].key;
        assert_eq!(log.lock().closed, [first], "replaced");
        assert_eq!(n.live_ids(pane), ["x"]);
        n.close(pane, "x");
        let second = log.lock().shown[1].key;
        assert_eq!(log.lock().closed, [first, second]);
        n.close(PaneId::next(), "x");
        assert_eq!(log.lock().closed.len(), 2, "another pane's id");
    }

    #[test]
    fn untracked_closes_are_reported_right_away() {
        let (mut n, _) = notifier(false);
        let mut asks = note("t", Some("x"));
        asks.report_close = true;
        let reply = n.show(PaneId::next(), asks).unwrap();
        assert!(reply.ends_with(b"untracked\x1b\\"), "{reply:?}");
        let (mut n, _) = notifier(true);
        let mut asks = note("t", Some("x"));
        asks.report_close = true;
        assert_eq!(n.show(PaneId::next(), asks), None);
    }

    #[test]
    fn silent_sound_and_buttons_reach_the_backend() {
        let (mut n, log) = notifier(true);
        let mut quiet = note("t", None);
        quiet.sound = Some("silent".into());
        quiet.buttons = vec!["Yes".into(), "No\x07".into()];
        n.show(PaneId::next(), quiet);
        let toast = log.lock().shown[0].clone();
        assert!(!toast.sound);
        assert_eq!(toast.buttons, ["Yes", "No "]);
    }
}
