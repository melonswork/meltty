//! Events from the terminal to its owner.

use std::path::PathBuf;

use meltty_input::MouseModes;

use crate::color::Rgb;
use crate::cursor::CursorStyle;
use crate::notification::Notification;
use crate::pointer::PointerShape;

/// Something the owner of a [`Terminal`](crate::Terminal) must act on.
/// Drain them with [`Terminal::drain_events`](crate::Terminal::drain_events)
/// after each [`advance`](crate::Terminal::advance).
///
/// Consecutive replies are coalesced into one `PtyWrite`, and consecutive
/// state changes of the same kind (title, colours, modes, working
/// directory, bell) into the latest one, so the queue stays small under
/// floods. Requests (clipboard, notifications, …) are never coalesced.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TermEvent {
    /// Bytes to write back to the PTY: replies to queries (DA, DSR,
    /// DECRQM, XTVERSION, …) and reports (focus, colour scheme, in-band
    /// resize).
    PtyWrite(Vec<u8>),
    /// BEL was received.
    Bell,
    /// The window title changed; `None` resets it to the default.
    TitleChanged(Option<String>),
    /// Mouse reporting changed (protocol, encoding or alternate scroll):
    /// update the pointer shape and selection behaviour.
    MouseModesChanged(MouseModes),
    /// The alternate screen was entered (`true`) or left.
    AlternateScreen(bool),
    /// Cursor shape or blinking changed (restart the blink timer).
    CursorStyleChanged(CursorStyle),
    /// An application changed the palette or the default colours (OSC 4,
    /// 10, 11, 12, …, or a reset back to the configured ones);
    /// [`Terminal::palette`](crate::Terminal::palette) has the new
    /// colours. The screen is already marked for a full
    /// redraw; window-level colours (background, title bar) may need
    /// updating.
    ColorsChanged,
    /// The shell reported its working directory (OSC 7, OSC 1337
    /// `CurrentDir`). Sent only when it changes.
    CwdChanged(WorkingDirectory),
    /// An application asked to put text on a clipboard (OSC 52). Whether
    /// to allow it is the owner's policy.
    ClipboardStore {
        /// Which clipboard.
        clipboard: ClipboardKind,
        /// The text (decoded from base64; invalid UTF-8 is replaced).
        text: String,
    },
    /// An application asked to read a clipboard (OSC 52 `?`). If the
    /// owner allows it, it writes [`ClipboardRequest::response`] to the
    /// PTY.
    ClipboardLoad(ClipboardRequest),
    /// The progress an application reports (OSC 9;4) changed; `None`
    /// removes the progress indicator.
    ProgressChanged(Option<Progress>),
    /// An application asked for a desktop notification (OSC 9, 777, 99).
    Notification(Notification),
    /// An application asked to close the notification it sent with this
    /// id (OSC 99 `p=close`). Ignore it if no such notification is shown.
    CloseNotification(String),
    /// An application asked which of its notifications are still shown
    /// (OSC 99 `p=alive`); answer with [`NotificationQuery::response`].
    NotificationQuery(NotificationQuery),
    /// The pointer shape the application wants changed (OSC 22, or a
    /// screen switch); `None` hands the choice back to the terminal.
    PointerShapeChanged(Option<PointerShape>),
    /// The shell reported that a command finished (OSC 133 `D`).
    /// [`Terminal::last_command`](crate::Terminal::last_command) has the
    /// details.
    CommandFinished {
        /// The exit status, if the shell sent one.
        exit_code: Option<i32>,
    },
    /// An application set a user variable (OSC 1337 `SetUserVar`).
    UserVarChanged {
        /// The variable's name.
        name: String,
        /// Its new value.
        value: String,
    },
    /// An application asked for its window to be focused (OSC 1337
    /// `StealFocus`). Policy is the owner's.
    StealFocus,
    /// An application asked for the user's attention (OSC 1337
    /// `RequestAttention`), for example by bouncing the dock icon.
    RequestAttention(Attention),
    /// An application coloured the tab showing this terminal (OSC 6,
    /// OSC 1337 `SetColors=tab=`); `None` removes the colour.
    /// [`Terminal::tab_color`](crate::Terminal::tab_color) has it too.
    TabColorChanged(Option<Rgb>),
}

impl TermEvent {
    /// `true` for events that report a state, where only the latest of
    /// several consecutive ones matters.
    pub(crate) fn is_state(&self) -> bool {
        matches!(
            self,
            TermEvent::Bell
                | TermEvent::TitleChanged(_)
                | TermEvent::MouseModesChanged(_)
                | TermEvent::AlternateScreen(_)
                | TermEvent::CursorStyleChanged(_)
                | TermEvent::ColorsChanged
                | TermEvent::CwdChanged(_)
                | TermEvent::ProgressChanged(_)
                | TermEvent::PointerShapeChanged(_)
                | TermEvent::StealFocus
                | TermEvent::RequestAttention(_)
                | TermEvent::TabColorChanged(_)
        )
    }
}

/// A clipboard named by OSC 52.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClipboardKind {
    /// `c`: the system clipboard (also used when no clipboard is named).
    Clipboard,
    /// `p`: the primary selection (X11 and Wayland).
    Primary,
    /// `s`: xterm's "select" target, usually the primary selection too.
    Selection,
}

impl ClipboardKind {
    /// The OSC 52 selection character.
    pub fn as_char(self) -> char {
        match self {
            ClipboardKind::Clipboard => 'c',
            ClipboardKind::Primary => 'p',
            ClipboardKind::Selection => 's',
        }
    }
}

/// A pending OSC 52 clipboard read.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ClipboardRequest {
    /// The clipboard to read.
    pub clipboard: ClipboardKind,
    /// How the query was terminated, for the reply.
    pub terminator: Terminator,
}

impl ClipboardRequest {
    /// The bytes to write to the PTY to answer the request with `text`:
    /// `OSC 52 ; c ; base64 ST`.
    pub fn response(&self, text: &str) -> Vec<u8> {
        format!(
            "\x1b]52;{};{}{}",
            self.clipboard.as_char(),
            crate::base64::encode(text.as_bytes()),
            self.terminator.as_str()
        )
        .into_bytes()
    }
}

/// A working directory reported by the shell.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WorkingDirectory {
    /// The host the directory is on, if the shell said (OSC 7 URLs carry
    /// one). Compare it with the local host name before using the path
    /// for new panes: over ssh the directory is on another machine.
    pub host: Option<String>,
    /// The absolute path.
    pub path: PathBuf,
}

/// How a string sequence (OSC, DCS) was terminated. Replies to a query
/// use the same terminator, like xterm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Terminator {
    /// BEL (`0x07`).
    Bel,
    /// ST (`ESC \`).
    #[default]
    St,
}

impl Terminator {
    /// The terminator's bytes.
    pub fn as_bytes(self) -> &'static [u8] {
        match self {
            Terminator::Bel => b"\x07",
            Terminator::St => b"\x1b\\",
        }
    }

    /// The terminator as a string.
    pub fn as_str(self) -> &'static str {
        match self {
            Terminator::Bel => "\x07",
            Terminator::St => "\x1b\\",
        }
    }
}

/// The state of a progress indicator (OSC 9;4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProgressState {
    /// Running normally (`9;4;1`).
    Normal,
    /// Failed (`9;4;2`).
    Error,
    /// Running, with no known percentage (`9;4;3`).
    Indeterminate,
    /// Paused or warning (`9;4;4`).
    Paused,
}

/// Progress reported by an application with `OSC 9 ; 4 ; state ; percent
/// ST` (ConEmu, Windows Terminal, iTerm2, ghostty, kitty).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Progress {
    /// What the indicator shows.
    pub state: ProgressState,
    /// Completion from 0 to 100; `None` when unknown (indeterminate, or
    /// an error or pause without a percentage).
    pub percent: Option<u8>,
}

/// An OSC 99 `p=alive` query: which notifications from this terminal
/// are still shown?
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NotificationQuery {
    /// The query's own identifier, echoed in the reply.
    pub id: Option<String>,
    /// How the query was terminated, for the reply.
    pub terminator: Terminator,
}

impl NotificationQuery {
    /// The reply listing the ids of the notifications from this terminal
    /// that are still shown: `OSC 99 ; i=id : p=alive ; id1,id2 ST`.
    /// Ids are filtered to the characters the protocol allows.
    pub fn response(&self, live: &[&str]) -> Vec<u8> {
        let clean = |s: &str| -> String {
            s.chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+' | '.'))
                .collect()
        };
        let ids: Vec<String> = live
            .iter()
            .map(|s| clean(s))
            .filter(|s| !s.is_empty())
            .collect();
        let id = self
            .id
            .as_deref()
            .map(|i| format!("i={}:", clean(i)))
            .unwrap_or_default();
        format!(
            "\x1b]99;{id}p=alive;{}{}",
            ids.join(","),
            self.terminator.as_str()
        )
        .into_bytes()
    }
}

/// What OSC 1337 `RequestAttention` asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Attention {
    /// `once`: get attention once (bounce the dock icon once).
    Once,
    /// `yes`: keep asking until the window is activated.
    Continuous,
    /// `no`: stop asking.
    Cancel,
    /// `fireworks`: iTerm2 shows fireworks at the cursor; treat it as
    /// `Once` if there is nothing better.
    Fireworks,
}
