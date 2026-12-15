//! Desktop notifications requested by applications.
//!
//! Three protocols produce a [`Notification`]:
//!
//! - iTerm2's `OSC 9 ; text ST`: the text only.
//! - rxvt-unicode's `OSC 777 ; notify ; title ; body ST`.
//! - kitty's `OSC 99 ; metadata ; payload ST`
//!   (<https://sw.kovidgoyal.net/kitty/desktop-notifications/>): ids,
//!   chunking, base64 payloads, urgency, buttons, close and activation
//!   reports.
//!
//! Showing the notification is the owner's job. When the user clicks
//! one or it closes, the owner writes
//! [`Notification::activation_response`] or
//! [`Notification::close_response`] to the PTY (they are `None` when
//! the application did not ask for a report).

use std::time::Duration;

use crate::event::Terminator;

/// How urgent a notification is (OSC 99 `u`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Urgency {
    /// `u=0`.
    Low,
    /// `u=1`, and the default.
    #[default]
    Normal,
    /// `u=2`.
    Critical,
}

/// When to show a notification (OSC 99 `o`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NotifyWhen {
    /// Always (the default).
    #[default]
    Always,
    /// Only if the window does not have keyboard focus.
    Unfocused,
    /// Only if the window is unfocused and not visible to the user.
    Invisible,
}

/// When a notification closes by itself (OSC 99 `w`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NotificationTimeout {
    /// The desktop's default policy (`w=-1`, and the default).
    #[default]
    System,
    /// Never (`w=0`; best effort, not every desktop allows it).
    Never,
    /// After this long (`w` > 0, milliseconds). The terminal is expected
    /// to close it by then.
    After(Duration),
}

/// A desktop notification. Show it if the owner's policy allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    /// The application's identifier (OSC 99 `i`), already restricted to
    /// `a-zA-Z0-9_-+.`. A notification with the same id as one still
    /// shown replaces it. `None` for OSC 9 and 777.
    pub id: Option<String>,
    /// The title; never empty (when an application sends only a body,
    /// it becomes the title).
    pub title: String,
    /// The body; may be empty.
    pub body: String,
    /// Urgency.
    pub urgency: Urgency,
    /// When to show it.
    pub when: NotifyWhen,
    /// Focus the window the notification came from when it is clicked
    /// (OSC 99 `a=focus`, the default).
    pub focus_on_click: bool,
    /// The application wants to hear about clicks (OSC 99 `a=report`):
    /// write [`activation_response`](Notification::activation_response).
    pub report_click: bool,
    /// The application wants to hear when it closes (OSC 99 `c=1`):
    /// write [`close_response`](Notification::close_response).
    pub report_close: bool,
    /// When it closes by itself.
    pub timeout: NotificationTimeout,
    /// The sending application's name (OSC 99 `f`), for filtering.
    pub app_name: Option<String>,
    /// Notification types (OSC 99 `t`), for filtering.
    pub types: Vec<String>,
    /// Icon names to try in order (OSC 99 `n`): standard names such as
    /// `error`, `warning`, `info`, or application names.
    pub icon_names: Vec<String>,
    /// Icon cache key (OSC 99 `g`). Icon image data is not supported.
    pub icon_cache_id: Option<String>,
    /// Sound name (OSC 99 `s`); `None` is the system sound, `silent`
    /// means none.
    pub sound: Option<String>,
    /// Button labels (OSC 99 `p=buttons`); a click on button `n`
    /// (1-based) is reported with
    /// [`activation_response`](Notification::activation_response).
    pub buttons: Vec<String>,
    /// How the request was terminated, for replies.
    pub(crate) terminator: Terminator,
}

impl Notification {
    /// A plain notification (OSC 9, OSC 777) with defaults for
    /// everything else. `None` if both texts are empty. Also for owners
    /// that notify on their own (a long command finished).
    pub fn plain(title: String, body: String) -> Option<Notification> {
        let mut n = Notification {
            title,
            body,
            ..Notification::blank()
        };
        n.normalize().then_some(n)
    }

    /// A notification without text, with every option at its default.
    pub(crate) fn blank() -> Notification {
        Notification {
            id: None,
            title: String::new(),
            body: String::new(),
            urgency: Urgency::Normal,
            when: NotifyWhen::Always,
            focus_on_click: true,
            report_click: false,
            report_close: false,
            timeout: NotificationTimeout::System,
            app_name: None,
            types: Vec::new(),
            icon_names: Vec::new(),
            icon_cache_id: None,
            sound: None,
            buttons: Vec::new(),
            terminator: Terminator::St,
        }
    }

    /// Move a lone body into the title. `false` if there is no text.
    pub(crate) fn normalize(&mut self) -> bool {
        if self.title.is_empty() {
            std::mem::swap(&mut self.title, &mut self.body);
        }
        !self.title.is_empty()
    }

    /// The reply to write to the PTY when the user clicks the
    /// notification (`button: None`) or its button `n` (1-based), if the
    /// application asked for one: `OSC 99 ; i=id ; [n] ST`.
    pub fn activation_response(&self, button: Option<u32>) -> Option<Vec<u8>> {
        if !self.report_click {
            return None;
        }
        let button = button.map(|b| b.to_string()).unwrap_or_default();
        Some(
            format!(
                "\x1b]99;i={};{button}{}",
                self.reply_id(),
                self.terminator.as_str()
            )
            .into_bytes(),
        )
    }

    /// The reply to write to the PTY when the notification closed, if the
    /// application asked for one: `OSC 99 ; i=id : p=close ; ST`.
    pub fn close_response(&self) -> Option<Vec<u8>> {
        self.report_close.then(|| self.close_reply(""))
    }

    /// The reply to write right after showing the notification on a
    /// desktop that cannot report when notifications close (macOS), if
    /// the application asked for close reports: `OSC 99 ; i=id : p=close
    /// ; untracked ST`.
    pub fn untracked_close_response(&self) -> Option<Vec<u8>> {
        self.report_close.then(|| self.close_reply("untracked"))
    }

    fn close_reply(&self, payload: &str) -> Vec<u8> {
        format!(
            "\x1b]99;i={}:p=close;{payload}{}",
            self.reply_id(),
            self.terminator.as_str()
        )
        .into_bytes()
    }

    /// The id echoed in replies: `0` when the application gave none.
    fn reply_id(&self) -> &str {
        self.id.as_deref().unwrap_or("0")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_moves_a_lone_body_into_the_title() {
        let n = Notification::plain(String::new(), "body".into()).unwrap();
        assert_eq!((n.title.as_str(), n.body.as_str()), ("body", ""));
        assert!(Notification::plain(String::new(), String::new()).is_none());
    }

    #[test]
    fn responses_only_when_asked() {
        let mut n = Notification::plain("t".into(), String::new()).unwrap();
        assert_eq!(n.activation_response(None), None);
        assert_eq!(n.close_response(), None);
        n.report_click = true;
        n.report_close = true;
        assert_eq!(n.activation_response(None).unwrap(), b"\x1b]99;i=0;\x1b\\");
        n.id = Some("x".into());
        n.terminator = Terminator::Bel;
        assert_eq!(
            n.activation_response(Some(2)).unwrap(),
            b"\x1b]99;i=x;2\x07"
        );
        assert_eq!(n.close_response().unwrap(), b"\x1b]99;i=x:p=close;\x07");
        assert_eq!(
            n.untracked_close_response().unwrap(),
            b"\x1b]99;i=x:p=close;untracked\x07"
        );
    }
}
