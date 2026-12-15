//! The system clipboard (and the primary selection on Linux).
//!
//! The clipboard is opened lazily on first use and reopened after an
//! error, so a missing clipboard service (a bare X server, a headless
//! session) only disables copy and paste.

use crate::platform;

/// The system clipboard.
#[derive(Default)]
pub struct Clipboard {
    inner: Option<arboard::Clipboard>,
}

impl std::fmt::Debug for Clipboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Clipboard")
            .field("open", &self.inner.is_some())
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

    /// Put `text` in `selection`.
    pub fn set_text(&mut self, selection: Selection, text: &str) {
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
}
