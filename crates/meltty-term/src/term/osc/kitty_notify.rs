//! kitty's desktop notification protocol, OSC 99
//! (<https://sw.kovidgoyal.net/kitty/desktop-notifications/>):
//! `OSC 99 ; key=value:key=value ; payload ST`.
//!
//! A notification can arrive in chunks: every chunk but the last has
//! `d=0`, and chunks with the same `i` are joined. Title, body and button
//! payloads may be base64 (`e=1`). Payload type `?` is answered with the
//! capabilities meltty forwards, `close` and `alive` become events, and
//! icon image data (`p=icon`) is accepted but dropped.

use std::time::Duration;

use super::notify::MAX_NOTIFICATION_TEXT;
use super::sanitize_text;
use crate::base64;
use crate::event::{NotificationQuery, TermEvent, Terminator};
use crate::notification::{Notification, NotificationTimeout, NotifyWhen, Urgency};
use crate::term::Terminal;

/// Most notifications being assembled at once; starting another drops
/// the oldest.
const MAX_PENDING: usize = 8;
/// Most raw payload bytes kept per field (base64 needs 4/3 the space).
const MAX_FIELD_BYTES: usize = MAX_NOTIFICATION_TEXT * 2;
/// Longest identifier kept.
const MAX_ID_LEN: usize = 128;
/// Longest name (app, icon, sound, type) kept.
const MAX_NAME_LEN: usize = 256;
/// Most icon names and types kept.
const MAX_NAMES: usize = 16;
/// Most buttons kept.
const MAX_BUTTONS: usize = 16;
/// Separator of button labels: U+2028 LINE SEPARATOR.
const BUTTON_SEPARATOR: char = '\u{2028}';

/// The capabilities answered to `p=?`.
const CAPABILITIES: &str = "a=focus,report:c=1:o=always,unfocused,invisible:\
    p=title,body,?,close,alive,buttons:s=system,silent:u=0,1,2:w=1";

/// A notification being assembled from chunks.
#[derive(Debug, Clone)]
pub(crate) struct PendingNotification {
    /// The `i` it is filed under (`""` without one).
    key: String,
    notification: Notification,
    title: Field,
    body: Field,
    buttons: Field,
}

/// The raw, possibly base64-encoded, text of one payload type.
#[derive(Debug, Clone, Default)]
struct Field {
    raw: Vec<u8>,
    encoded: bool,
}

impl Field {
    fn append(&mut self, data: &[u8], encoded: bool) {
        if self.raw.is_empty() {
            self.encoded = encoded;
        }
        let room = MAX_FIELD_BYTES.saturating_sub(self.raw.len());
        self.raw.extend_from_slice(&data[..data.len().min(room)]);
    }

    /// The decoded text, control characters removed.
    fn text(&self) -> String {
        let bytes = if self.encoded {
            base64::decode(&self.raw).unwrap_or_default()
        } else {
            self.raw.clone()
        };
        sanitize_text(&bytes, MAX_NOTIFICATION_TEXT)
    }
}

/// What an OSC 99 chunk carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PayloadType {
    Title,
    Body,
    Close,
    Icon,
    Query,
    Alive,
    Buttons,
    Unknown,
}

/// The parsed metadata of one chunk. Options that were not given are
/// `None` and leave the notification as it is.
#[derive(Debug, Default)]
struct Metadata {
    id: Option<String>,
    done: bool,
    encoded: bool,
    payload: Option<PayloadType>,
    actions: Vec<String>,
    report_close: Option<bool>,
    when: Option<NotifyWhen>,
    urgency: Option<Urgency>,
    timeout: Option<NotificationTimeout>,
    app_name: Option<String>,
    icon_cache_id: Option<String>,
    icon_names: Vec<String>,
    sound: Option<String>,
    types: Vec<String>,
}

impl Terminal {
    /// OSC 99.
    pub(super) fn osc_99(&mut self, rest: &[u8], terminator: Terminator) {
        let (meta, payload) = match rest.iter().position(|&b| b == b';') {
            Some(i) => (&rest[..i], &rest[i + 1..]),
            None => {
                log::debug!("malformed OSC 99");
                return;
            }
        };
        let meta = parse_metadata(meta);
        match meta.payload.unwrap_or(PayloadType::Title) {
            PayloadType::Query => {
                let id = meta
                    .id
                    .as_deref()
                    .map(|i| format!("i={i}:"))
                    .unwrap_or_default();
                self.reply(format!(
                    "\x1b]99;{id}p=?;{CAPABILITIES}{}",
                    terminator.as_str()
                ));
            }
            PayloadType::Close => {
                if let Some(id) = meta.id {
                    self.pending_notifications.retain(|p| p.key != id);
                    self.push_event(TermEvent::CloseNotification(id));
                }
            }
            PayloadType::Alive => {
                self.push_event(TermEvent::NotificationQuery(NotificationQuery {
                    id: meta.id,
                    terminator,
                }))
            }
            PayloadType::Unknown => log::trace!("ignoring unknown OSC 99 payload type"),
            kind @ (PayloadType::Title
            | PayloadType::Body
            | PayloadType::Buttons
            | PayloadType::Icon) => self.notification_chunk(meta, kind, payload, terminator),
        }
    }

    /// Add a title, body, buttons or icon chunk to its notification, and
    /// queue the notification if it is complete.
    fn notification_chunk(
        &mut self,
        meta: Metadata,
        kind: PayloadType,
        payload: &[u8],
        terminator: Terminator,
    ) {
        let key = meta.id.clone().unwrap_or_default();
        let index = match self.pending_notifications.iter().position(|p| p.key == key) {
            Some(i) => i,
            None => {
                if self.pending_notifications.len() >= MAX_PENDING {
                    self.pending_notifications.remove(0);
                }
                self.pending_notifications.push(PendingNotification {
                    key,
                    notification: Notification::blank(),
                    title: Field::default(),
                    body: Field::default(),
                    buttons: Field::default(),
                });
                self.pending_notifications.len() - 1
            }
        };
        let pending = &mut self.pending_notifications[index];
        apply_metadata(&mut pending.notification, &meta);
        pending.notification.terminator = terminator;
        match kind {
            PayloadType::Title => pending.title.append(payload, meta.encoded),
            PayloadType::Body => pending.body.append(payload, meta.encoded),
            PayloadType::Buttons => pending.buttons.append(payload, meta.encoded),
            // Icon images are not supported; the names and cache key in
            // the metadata still apply.
            _ => {}
        }
        if !meta.done {
            return;
        }
        let pending = self.pending_notifications.remove(index);
        let mut n = pending.notification;
        n.title = pending.title.text();
        n.body = pending.body.text();
        n.buttons = pending
            .buttons
            .text()
            .split(BUTTON_SEPARATOR)
            .filter(|b| !b.is_empty())
            .take(MAX_BUTTONS)
            .map(str::to_owned)
            .collect();
        if n.normalize() {
            self.push_event(TermEvent::Notification(n));
        }
    }
}

/// Parse `key=value:key=value`. Unknown keys and malformed values are
/// ignored.
fn parse_metadata(meta: &[u8]) -> Metadata {
    let mut m = Metadata {
        done: true,
        ..Metadata::default()
    };
    for item in meta.split(|&b| b == b':') {
        let Some((&key, value)) = item.split_first() else {
            continue;
        };
        let Some(value) = value.strip_prefix(b"=") else {
            continue;
        };
        let Ok(value) = std::str::from_utf8(value) else {
            continue;
        };
        match key {
            b'a' => m.actions.extend(value.split(',').map(str::to_owned)),
            b'c' => m.report_close = Some(value == "1"),
            b'd' => m.done = value != "0",
            b'e' => m.encoded = value == "1",
            b'f' => m.app_name = decode_name(value),
            b'g' => m.icon_cache_id = sanitize_id(value),
            b'i' => m.id = sanitize_id(value),
            b'n' if m.icon_names.len() < MAX_NAMES => m.icon_names.extend(decode_name(value)),
            b'o' => {
                m.when = match value {
                    "always" => Some(NotifyWhen::Always),
                    "unfocused" => Some(NotifyWhen::Unfocused),
                    "invisible" => Some(NotifyWhen::Invisible),
                    _ => None,
                }
            }
            b'p' => {
                m.payload = Some(match value {
                    "title" => PayloadType::Title,
                    "body" => PayloadType::Body,
                    "close" => PayloadType::Close,
                    "icon" => PayloadType::Icon,
                    "?" => PayloadType::Query,
                    "alive" => PayloadType::Alive,
                    "buttons" => PayloadType::Buttons,
                    _ => PayloadType::Unknown,
                })
            }
            b's' => m.sound = decode_name(value),
            b't' if m.types.len() < MAX_NAMES => m.types.extend(decode_name(value)),
            b'u' => {
                m.urgency = match value {
                    "0" => Some(Urgency::Low),
                    "1" => Some(Urgency::Normal),
                    "2" => Some(Urgency::Critical),
                    _ => None,
                }
            }
            b'w' => {
                m.timeout = match value.parse::<i64>() {
                    Ok(-1) => Some(NotificationTimeout::System),
                    Ok(0) => Some(NotificationTimeout::Never),
                    Ok(ms) if ms > 0 => Some(NotificationTimeout::After(Duration::from_millis(
                        ms.unsigned_abs(),
                    ))),
                    _ => None,
                }
            }
            _ => {}
        }
    }
    m
}

/// Apply the options given in a chunk.
fn apply_metadata(n: &mut Notification, m: &Metadata) {
    n.id.clone_from(&m.id);
    for action in &m.actions {
        match action.as_str() {
            "focus" => n.focus_on_click = true,
            "-focus" => n.focus_on_click = false,
            "report" => n.report_click = true,
            "-report" => n.report_click = false,
            _ => {}
        }
    }
    if let Some(c) = m.report_close {
        n.report_close = c;
    }
    if let Some(w) = m.when {
        n.when = w;
    }
    if let Some(u) = m.urgency {
        n.urgency = u;
    }
    if let Some(t) = m.timeout {
        n.timeout = t;
    }
    if m.app_name.is_some() {
        n.app_name.clone_from(&m.app_name);
    }
    if m.icon_cache_id.is_some() {
        n.icon_cache_id.clone_from(&m.icon_cache_id);
    }
    if m.sound.is_some() {
        n.sound.clone_from(&m.sound);
    }
    for name in &m.icon_names {
        if n.icon_names.len() < MAX_NAMES {
            n.icon_names.push(name.clone());
        }
    }
    for t in &m.types {
        if n.types.len() < MAX_NAMES {
            n.types.push(t.clone());
        }
    }
}

/// An identifier restricted to `a-zA-Z0-9_-+.`, as the protocol
/// requires before echoing it back. `None` if nothing is left.
fn sanitize_id(value: &str) -> Option<String> {
    let id: String = value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+' | '.'))
        .take(MAX_ID_LEN)
        .collect();
    (!id.is_empty()).then_some(id)
}

/// A base64 encoded name.
fn decode_name(value: &str) -> Option<String> {
    let bytes = base64::decode(value.as_bytes())?;
    let name = sanitize_text(&bytes, MAX_NAME_LEN);
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_sanitized() {
        assert_eq!(sanitize_id("abc-1_2+3.4").as_deref(), Some("abc-1_2+3.4"));
        assert_eq!(sanitize_id("a;b\x1bc d").as_deref(), Some("abcd"));
        assert_eq!(sanitize_id("$$$"), None);
        assert_eq!(sanitize_id(&"x".repeat(500)).map(|s| s.len()), Some(128));
    }

    #[test]
    fn metadata() {
        let m = parse_metadata(b"i=7:d=0:e=1:p=body:u=2:o=unfocused:w=1500:c=1:a=report,-focus");
        assert_eq!(m.id.as_deref(), Some("7"));
        assert!(!m.done && m.encoded);
        assert_eq!(m.payload, Some(PayloadType::Body));
        assert_eq!(m.urgency, Some(Urgency::Critical));
        assert_eq!(m.when, Some(NotifyWhen::Unfocused));
        assert_eq!(
            m.timeout,
            Some(NotificationTimeout::After(Duration::from_millis(1500)))
        );
        assert_eq!(m.report_close, Some(true));
        assert_eq!(m.actions, ["report", "-focus"]);
        let m = parse_metadata(b"x=1:i:=:u=9:w=-2:p=weird:f=!!");
        assert!(m.done);
        assert_eq!(m.id, None);
        assert_eq!(m.urgency, None);
        assert_eq!(m.timeout, None);
        assert_eq!(m.payload, Some(PayloadType::Unknown));
        assert_eq!(m.app_name, None);
    }
}
