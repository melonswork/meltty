//! The system clipboard (and the primary selection on Linux), and the
//! paste history of what went through it.
//!
//! The clipboard is opened lazily on first use and reopened after an
//! error, so a missing clipboard service (a bare X server, a headless
//! session) only disables copy and paste.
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
#[derive(Default)]
pub struct Clipboard {
    inner: Backend,
    history: PasteHistory,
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
            inner: Backend::Memory {
                clipboard: None,
                primary: None,
            },
            history: PasteHistory::default(),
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

    fn open(&mut self) -> Option<&mut arboard::Clipboard> {
        let Backend::System(inner) = &mut self.inner else {
            return None;
        };
        if inner.is_none() {
            match arboard::Clipboard::new() {
                Ok(clipboard) => *inner = Some(clipboard),
                Err(e) => log::warn!("cannot open the clipboard: {e}"),
            }
        }
        inner.as_mut()
    }

    /// The text in `selection`, if any.
    pub fn text(&mut self, selection: Selection) -> Option<String> {
        if let Backend::Memory { clipboard, primary } = &self.inner {
            let text = match selection {
                Selection::Clipboard => clipboard,
                Selection::Primary => primary,
            };
            return text.clone().filter(|t| !t.is_empty());
        }
        let clipboard = self.open()?;
        let text = match selection {
            Selection::Clipboard => clipboard.get_text().map_err(|e| {
                log::debug!("clipboard: {e}");
            }),
            Selection::Primary => platform::primary_selection(clipboard).ok_or(()),
        };
        text.ok().filter(|t| !t.is_empty())
    }

    /// Put `text` in `selection`. Copies to the clipboard (not to the
    /// primary selection, which every selection sets on Linux) go in the
    /// paste history.
    pub fn set_text(&mut self, selection: Selection, text: &str) {
        if selection == Selection::Clipboard {
            self.history.record(text);
        }
        if let Backend::Memory { clipboard, primary } = &mut self.inner {
            match selection {
                Selection::Clipboard => *clipboard = Some(text.to_owned()),
                Selection::Primary => *primary = Some(text.to_owned()),
            }
            return;
        }
        let Some(clipboard) = self.open() else {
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
        if matches!(self.inner, Backend::Memory { .. }) {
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
    fn only_debug_builds_take_the_memory_clipboard() {
        assert!(test_clipboard("memory", true));
        assert!(!test_clipboard("memory", false));
        assert!(!test_clipboard("", true));
        assert!(!test_clipboard("system", true));
    }
}
