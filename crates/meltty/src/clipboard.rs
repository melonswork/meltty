//! The system clipboard (and the primary selection on Linux), and the
//! paste history of what went through it.
//!
//! The clipboard is opened lazily on first use and reopened after an
//! error. Where it cannot be opened at all (a bare X server, a Wayland
//! compositor without the data-control protocol and without XWayland),
//! meltty keeps the text in memory instead, so copy and paste still work
//! within meltty, and says so once ([`Clipboard::take_notice`]).
//!
//! Tests and scripted runs can keep it in memory instead
//! ([`TEST_CLIPBOARD_ENV`]), so they never read or replace what the user
//! copied.

use crate::paste_history::PasteHistory;
use crate::platform;

/// Environment variable that keeps the clipboard in memory, for tests
/// and scripted runs only: `memory`. Nothing is kept after meltty quits,
/// and the system clipboard is never touched. Release builds ignore it.
pub const TEST_CLIPBOARD_ENV: &str = "MELTTY_TEST_CLIPBOARD";

/// The system clipboard.
pub struct Clipboard {
    inner: Backend,
    history: PasteHistory,
    /// Opens the system clipboard (a stand-in in tests).
    opener: fn() -> Result<arboard::Clipboard, arboard::Error>,
    /// What to tell the user about the clipboard, once.
    notice: Option<String>,
}

impl Default for Clipboard {
    fn default() -> Clipboard {
        Clipboard {
            inner: Backend::default(),
            history: PasteHistory::default(),
            opener: arboard::Clipboard::new,
            notice: None,
        }
    }
}

/// Where the text goes.
enum Backend {
    /// The system's, once opened.
    System(Option<arboard::Clipboard>),
    /// In memory, with a primary selection of its own on every platform.
    Memory {
        clipboard: Option<String>,
        primary: Option<String>,
    },
}

impl Default for Backend {
    fn default() -> Backend {
        Backend::System(None)
    }
}

impl Backend {
    /// An empty clipboard in memory.
    fn memory() -> Backend {
        Backend::Memory {
            clipboard: None,
            primary: None,
        }
    }
}

impl std::fmt::Debug for Clipboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let backend = match &self.inner {
            Backend::System(None) => "closed",
            Backend::System(Some(_)) => "open",
            Backend::Memory { .. } => "memory",
        };
        f.debug_struct("Clipboard")
            .field("backend", &backend)
            .field("history", &self.history.len())
            .finish()
    }
}

/// Which clipboard to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selection {
    /// The regular clipboard (copy and paste).
    Clipboard,
    /// The primary selection (select and middle-click). The clipboard on
    /// platforms without one.
    Primary,
}

impl Clipboard {
    /// A clipboard that connects on first use.
    pub fn new() -> Clipboard {
        Clipboard::default()
    }

    /// A clipboard in memory, which never touches the system's.
    pub fn in_memory() -> Clipboard {
        Clipboard {
            inner: Backend::memory(),
            ..Clipboard::default()
        }
    }

    /// The clipboard to use: in memory when [`TEST_CLIPBOARD_ENV`] says
    /// so in a debug build, else the system's.
    pub fn from_env() -> Clipboard {
        let spec = std::env::var(TEST_CLIPBOARD_ENV).unwrap_or_default();
        match test_clipboard(&spec, cfg!(debug_assertions)) {
            true => Clipboard::in_memory(),
            false => Clipboard::new(),
        }
    }

    /// The system clipboard, opened if it is not open yet. When it cannot
    /// be opened, the text stays in memory from now on, and the notice
    /// for the user says so.
    fn open(&mut self) -> Option<&mut arboard::Clipboard> {
        if matches!(self.inner, Backend::System(None)) {
            match (self.opener)() {
                Ok(clipboard) => self.inner = Backend::System(Some(clipboard)),
                Err(e) => {
                    log::warn!("cannot open the clipboard: {e}; copies stay within meltty");
                    self.inner = Backend::memory();
                    self.notice = Some(platform::no_clipboard_notice());
                }
            }
        }
        match &mut self.inner {
            Backend::System(inner) => inner.as_mut(),
            Backend::Memory { .. } => None,
        }
    }

    /// What to tell the user about the clipboard (that there is no
    /// system clipboard), once.
    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }

    /// The text in `selection`, if any.
    pub fn text(&mut self, selection: Selection) -> Option<String> {
        let text = match self.open() {
            Some(clipboard) => match selection {
                Selection::Clipboard => clipboard
                    .get_text()
                    .map_err(|e| log::debug!("clipboard: {e}"))
                    .ok(),
                Selection::Primary => platform::primary_selection(clipboard),
            },
            None => match &self.inner {
                Backend::Memory { clipboard, primary } => match selection {
                    Selection::Clipboard => clipboard.clone(),
                    Selection::Primary => primary.clone(),
                },
                Backend::System(_) => None,
            },
        };
        text.filter(|t| !t.is_empty())
    }

    /// Put `text` in `selection`. Copies to the clipboard (not to the
    /// primary selection, which every selection sets on Linux) go in the
    /// paste history.
    pub fn set_text(&mut self, selection: Selection, text: &str) {
        if selection == Selection::Clipboard {
            self.history.record(text);
        }
        let Some(clipboard) = self.open() else {
            if let Backend::Memory { clipboard, primary } = &mut self.inner {
                match selection {
                    Selection::Clipboard => *clipboard = Some(text.to_owned()),
                    Selection::Primary => *primary = Some(text.to_owned()),
                }
            }
            return;
        };
        match selection {
            Selection::Clipboard => {
                if let Err(e) = clipboard.set_text(text) {
                    log::warn!("cannot copy to the clipboard: {e}");
                    self.inner = Backend::System(None);
                }
            }
            Selection::Primary => platform::set_primary_selection(clipboard, text),
        }
    }

    /// Put `text` on the clipboard with its colours: `html` (and `rtf`
    /// where the platform's clipboard takes it) for applications that
    /// read them, `text` for the others and the paste history. The
    /// memory clipboard keeps the plain text only.
    pub fn set_styled(&mut self, text: &str, html: &str, rtf: &str) {
        if self.open().is_none() {
            self.set_text(Selection::Clipboard, text);
            return;
        }
        self.history.record(text);
        let Some(clipboard) = self.open() else {
            return;
        };
        if !platform::set_styled_clipboard(clipboard, text, html, rtf) {
            self.inner = Backend::System(None);
        }
    }

    /// Put an image (`size`, straight RGBA, and the same as `png`) on the
    /// clipboard.
    pub fn set_image(&mut self, size: (u32, u32), rgba: &[u8], png: &[u8]) {
        let Some(clipboard) = self.open() else {
            return;
        };
        if !platform::set_clipboard_image(clipboard, size, rgba, png) {
            self.inner = Backend::System(None);
        }
    }

    /// Recently copied and pasted texts.
    pub fn history(&self) -> &PasteHistory {
        &self.history
    }

    /// Remember pasted `text` in the paste history.
    pub fn record_paste(&mut self, text: &str) {
        self.history.record(text);
    }

    /// Forget `text` in the paste history.
    pub fn forget_paste(&mut self, text: &str) {
        self.history.remove(text);
    }

    /// Forget the whole paste history.
    pub fn clear_history(&mut self) {
        self.history.clear();
    }
}

/// Whether [`TEST_CLIPBOARD_ENV`] (its value `spec`) asks for the
/// memory clipboard, in a `debug` build only.
fn test_clipboard(spec: &str, debug: bool) -> bool {
    match spec {
        "" => false,
        "memory" if debug => true,
        "memory" => {
            log::warn!("{TEST_CLIPBOARD_ENV} is ignored: it is for tests, in debug builds");
            false
        }
        other => {
            log::warn!("{TEST_CLIPBOARD_ENV}={other:?} is not `memory`: the system clipboard");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_memory_clipboard_keeps_both_selections_and_the_history() {
        let mut c = Clipboard::in_memory();
        assert_eq!(c.text(Selection::Clipboard), None);
        c.set_text(Selection::Clipboard, "copied");
        c.set_text(Selection::Primary, "selected");
        assert_eq!(c.text(Selection::Clipboard).as_deref(), Some("copied"));
        assert_eq!(c.text(Selection::Primary).as_deref(), Some("selected"));
        assert_eq!(c.history().len(), 1, "only copies go in the history");
        assert!(format!("{c:?}").contains("memory"));
    }

    #[test]
    fn the_memory_clipboard_keeps_the_text_of_a_styled_copy() {
        let mut c = Clipboard::in_memory();
        c.set_styled("red", "<b>red</b>", "{\\rtf1 red}");
        assert_eq!(c.text(Selection::Clipboard).as_deref(), Some("red"));
        assert_eq!(c.history().len(), 1);
    }

    #[test]
    fn without_a_system_clipboard_copies_stay_in_memory_and_the_user_is_told_once() {
        let mut c = Clipboard {
            opener: || Err(arboard::Error::ClipboardNotSupported),
            ..Clipboard::default()
        };
        assert_eq!(c.text(Selection::Clipboard), None);
        let notice = c.take_notice().expect("told that there is no clipboard");
        assert!(notice.contains("within meltty"), "{notice}");
        c.set_text(Selection::Clipboard, "copied");
        c.set_text(Selection::Primary, "selected");
        assert_eq!(c.text(Selection::Clipboard).as_deref(), Some("copied"));
        assert_eq!(c.text(Selection::Primary).as_deref(), Some("selected"));
        c.set_styled("styled", "<b>styled</b>", "");
        assert_eq!(c.text(Selection::Clipboard).as_deref(), Some("styled"));
        assert_eq!(c.take_notice(), None, "told once");
        assert_eq!(c.history().len(), 2);
    }

    #[test]
    fn only_debug_builds_take_the_memory_clipboard() {
        assert!(test_clipboard("memory", true));
        assert!(!test_clipboard("memory", false));
        assert!(!test_clipboard("", true));
        assert!(!test_clipboard("system", true));
    }
}
