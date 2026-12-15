//! Notifications on Linux: the desktop's notification service over D-Bus
//! (`org.freedesktop.Notifications`, through `notify-rust`).
//!
//! Servers that advertise `body-markup` (GNOME Shell, Plasma, dunst, mako)
//! parse the body as markup, so its text is escaped for them: bodies come
//! from programs' output and command lines (`a && b`, `grep <x>`), never
//! from meltty's own markup.
//!
//! D-Bus calls block, so a worker thread shows and closes notifications.
//! Clicks, button presses and closes are awaited on a thread per
//! notification, at most [`MAX_WAITERS`] at a time; notifications beyond
//! that are shown without reporting them.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};

use meltty_term::{NotificationTimeout, Urgency};
use notify_rust::{ActionResponse, Hint, NotificationHandle, Timeout};

use crate::notify::{Backend, Feedback, FeedbackSink, Toast};

/// Requests waiting for the worker; more are dropped.
const QUEUE: usize = 32;

/// Notifications whose clicks and closes are awaited at the same time.
const MAX_WAITERS: usize = 16;

/// Shown notifications kept for closing; the oldest are forgotten.
const MAX_HANDLES: usize = 256;

/// What the worker does.
enum Job {
    Show(Toast),
    Close(u64),
}

/// The platform's notification backend.
pub fn notification_backend(sink: FeedbackSink) -> Box<dyn Backend> {
    let (queue, jobs) = mpsc::sync_channel::<Job>(QUEUE);
    let worker = std::thread::Builder::new()
        .name("notifications".into())
        .spawn(move || run(&jobs, &sink));
    if let Err(e) = worker {
        log::warn!("notifications: no thread: {e}");
    }
    Box::new(DbusBackend { queue })
}

/// The worker: shows and closes notifications in order.
fn run(jobs: &mpsc::Receiver<Job>, sink: &FeedbackSink) {
    let waiters = Arc::new(AtomicUsize::new(0));
    let mut handles: BTreeMap<u64, NotificationHandle> = BTreeMap::new();
    let mut markup = None;
    for job in jobs {
        match job {
            Job::Show(toast) => {
                let markup = *markup.get_or_insert_with(body_markup);
                let Some(handle) = show(&toast, markup) else {
                    continue;
                };
                watch(handle.id(), toast.key, sink, &waiters);
                handles.insert(toast.key, handle);
                while handles.len() > MAX_HANDLES {
                    handles.pop_first();
                }
            }
            Job::Close(key) => {
                if let Some(handle) = handles.remove(&key) {
                    handle.close();
                }
            }
        }
    }
}

/// Whether the notification service parses markup in bodies; assumed
/// when it cannot be asked (all the common ones do).
fn body_markup() -> bool {
    match notify_rust::get_capabilities() {
        Ok(caps) => caps.iter().any(|c| c == "body-markup"),
        Err(e) => {
            log::debug!("notifications: no capabilities: {e}");
            true
        }
    }
}

/// `text` with the characters markup gives a meaning escaped.
fn escape_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

/// Send `toast` to the notification service, its body escaped if the
/// service parses `markup`. The summary is always plain text.
fn show(toast: &Toast, markup: bool) -> Option<NotificationHandle> {
    let body = if markup {
        escape_markup(&toast.body)
    } else {
        toast.body.clone()
    };
    let mut n = notify_rust::Notification::new();
    n.appname("meltty")
        // `meltty.desktop`: the server shows its icon and files the
        // notification under the app (GNOME, KDE).
        .hint(Hint::DesktopEntry("meltty".into()))
        .summary(&toast.title)
        .body(&body)
        .urgency(match toast.urgency {
            Urgency::Low => notify_rust::Urgency::Low,
            Urgency::Normal => notify_rust::Urgency::Normal,
            Urgency::Critical => notify_rust::Urgency::Critical,
        })
        .timeout(match toast.timeout {
            NotificationTimeout::System => Timeout::Default,
            NotificationTimeout::Never => Timeout::Never,
            NotificationTimeout::After(after) => {
                Timeout::Milliseconds(u32::try_from(after.as_millis()).unwrap_or(u32::MAX))
            }
        })
        .action("default", "Show");
    if !toast.sound {
        n.hint(Hint::SuppressSound(true));
    }
    for (i, label) in toast.buttons.iter().enumerate() {
        n.action(&(i + 1).to_string(), label);
    }
    match n.show() {
        Ok(handle) => Some(handle),
        Err(e) => {
            log::warn!("notification not shown: {e}");
            None
        }
    }
}

/// Report what happens to notification `id` (shown as `key`) on a thread
/// of its own, if fewer than [`MAX_WAITERS`] are waiting.
fn watch(id: u32, key: u64, sink: &FeedbackSink, waiters: &Arc<AtomicUsize>) {
    if waiters.fetch_add(1, Ordering::Relaxed) >= MAX_WAITERS {
        waiters.fetch_sub(1, Ordering::Relaxed);
        return;
    }
    let (sink, count) = (sink.clone(), waiters.clone());
    let spawned = std::thread::Builder::new()
        .name("notification".into())
        .spawn(move || {
            let result = notify_rust::handle_action(id, |response| {
                let feedback = match response {
                    ActionResponse::Custom("default") => Feedback::Activated { key, button: None },
                    ActionResponse::Custom(action) => match action.parse() {
                        Ok(n) => Feedback::Activated {
                            key,
                            button: Some(n),
                        },
                        Err(_) => return,
                    },
                    ActionResponse::Closed(_) => Feedback::Closed { key },
                };
                sink(feedback);
            });
            if let Err(e) = result {
                log::debug!("notification {key}: {e}");
            }
            count.fetch_sub(1, Ordering::Relaxed);
        });
    if spawned.is_err() {
        waiters.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Hands requests to the worker.
struct DbusBackend {
    queue: SyncSender<Job>,
}

impl DbusBackend {
    fn send(&self, job: Job) {
        match self.queue.try_send(job) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => log::info!("notifications: queue full, dropping one"),
            Err(TrySendError::Disconnected(_)) => {}
        }
    }
}

impl Backend for DbusBackend {
    fn show(&mut self, toast: &Toast) {
        self.send(Job::Show(toast.clone()));
    }

    fn close(&mut self, key: u64) {
        self.send(Job::Close(key));
    }

    fn reports_close(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_characters_are_escaped() {
        assert_eq!(
            escape_markup("make 2>&1 | grep <x> && echo ok"),
            "make 2&gt;&amp;1 | grep &lt;x&gt; &amp;&amp; echo ok"
        );
        assert_eq!(
            escape_markup(r#"<a href="https://example.com">Update</a>"#),
            r#"&lt;a href="https://example.com"&gt;Update&lt;/a&gt;"#
        );
        assert_eq!(escape_markup("plain text, ünïcödé"), "plain text, ünïcödé");
        assert_eq!(escape_markup("&amp;"), "&amp;amp;");
    }
}
