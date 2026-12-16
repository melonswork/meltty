//! The system clipboard (and the primary selection on Linux), and the
//! paste history of what went through it.
//!
//! The clipboard is opened lazily on first use and reopened after an
//! error, so a missing clipboard service (a bare X server, a headless
//! session) only disables copy and paste.

use crate::paste_history::PasteHistory;
use crate::platform;

/// The system clipboard.
#[derive(Default)]
pub struct Clipboard {
    inner: Option<arboard::Clipboard>,
    history: PasteHistory,
}

impl std::fmt::Debug for Clipboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Clipboard")
            .field("open", &self.inner.is_some())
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

    fn open(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.inner.is_none() {
            match arboard::Clipboard::new() {
                Ok(clipboard) => self.inner = Some(clipboard),
                Err(e) => log::warn!("cannot open the clipboard: {e}"),
            }
        }
        self.inner.as_mut()
    }

    /// The text in `selection`, if any.
    pub fn text(&mut self, selection: Selection) -> Option<String> {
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
        let Some(clipboard) = self.open() else {
            return;
        };
        match selection {
            Selection::Clipboard => {
                if let Err(e) = clipboard.set_text(text) {
                    log::warn!("cannot copy to the clipboard: {e}");
                    self.inner = None;
                }
            }
            Selection::Primary => platform::set_primary_selection(clipboard, text),
        }
    }

    /// Put `text` on the clipboard with its colours: `html` (and `rtf`
    /// where the platform's clipboard takes it) for applications that
    /// read them, `text` for the others and the paste history.
    pub fn set_styled(&mut self, text: &str, html: &str, rtf: &str) {
        self.history.record(text);
        let Some(clipboard) = self.open() else {
            return;
        };
        if !platform::set_styled_clipboard(clipboard, text, html, rtf) {
            self.inner = None;
        }
    }

    /// Put an image (`size`, straight RGBA, and the same as `png`) on the
    /// clipboard.
    pub fn set_image(&mut self, size: (u32, u32), rgba: &[u8], png: &[u8]) {
        let Some(clipboard) = self.open() else {
            return;
        };
        if !platform::set_clipboard_image(clipboard, size, rgba, png) {
            self.inner = None;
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
}
