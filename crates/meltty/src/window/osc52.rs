//! Clipboard access by programs (OSC 52), as `terminal.osc52` allows.
//!
//! Writing (`copy`, `copy-paste`) puts the text on the clipboard, up to
//! [`MAX_STORE`]. Reading (`copy-paste` only) asks the first time in each
//! pane, with an inline question in the focused pane; the answer holds for
//! the rest of the pane's life. A read that is not allowed (another
//! policy, a pane without focus, a "no", a question already showing) is
//! answered with an empty clipboard, so the program does not wait forever.

use meltty_config::schema::Osc52;
use meltty_term::{ClipboardKind, ClipboardRequest};

use super::TermWindow;
use crate::app::Shared;
use crate::clipboard::Selection;
use crate::pane::PaneId;

/// The most text a program may put on the clipboard.
pub const MAX_STORE: usize = 8 << 20;

/// What to do with a clipboard read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Read {
    /// Answer with the clipboard.
    Allow,
    /// Answer with nothing.
    Deny,
    /// Ask the user first.
    Ask,
}

/// What to do with a read under `policy`, given the pane's earlier answer
/// (`access`), whether it has the focus and whether a question already
/// shows.
fn read_decision(policy: Osc52, access: Option<bool>, focused: bool, asking: bool) -> Read {
    if !policy.allows_paste() {
        return Read::Deny;
    }
    match access {
        Some(true) => Read::Allow,
        Some(false) => Read::Deny,
        None if focused && !asking => Read::Ask,
        None => Read::Deny,
    }
}

/// The clipboard OSC 52 names: the primary selection for `p` and `s`.
fn selection(kind: ClipboardKind) -> Selection {
    match kind {
        ClipboardKind::Clipboard => Selection::Clipboard,
        ClipboardKind::Primary | ClipboardKind::Selection => Selection::Primary,
    }
}

impl TermWindow {
    /// The program in `pane` sets a clipboard.
    pub(super) fn clipboard_store(&mut self, kind: ClipboardKind, text: &str, shared: &mut Shared) {
        if !shared.settings.config.terminal.osc52.allows_copy() {
            log::debug!("OSC 52: setting the clipboard is off (terminal.osc52)");
            return;
        }
        if text.len() > MAX_STORE {
            log::info!("OSC 52: ignoring {} bytes for the clipboard", text.len());
            return;
        }
        shared.clipboard.set_text(selection(kind), text);
    }

    /// The program in `pane` asks for a clipboard's text.
    pub(super) fn clipboard_load(
        &mut self,
        pane: PaneId,
        request: ClipboardRequest,
        shared: &mut Shared,
    ) {
        let policy = shared.settings.config.terminal.osc52;
        let access = self.clipboard_access.get(&pane).copied();
        let focused = pane == self.mux.focused_pane() && self.focused;
        match read_decision(policy, access, focused, self.has_question()) {
            Read::Allow => self.answer_clipboard_read(pane, &request, Some(shared)),
            Read::Deny => self.answer_clipboard_read(pane, &request, None),
            Read::Ask => self.ask_clipboard_read(pane, request),
        }
    }

    /// Answer a read of `pane`'s program with the clipboard (`shared`) or,
    /// without it, with nothing.
    pub(super) fn answer_clipboard_read(
        &mut self,
        pane: PaneId,
        request: &ClipboardRequest,
        shared: Option<&mut Shared>,
    ) {
        let text = shared
            .and_then(|shared| shared.clipboard.text(selection(request.clipboard)))
            .unwrap_or_default();
        if let Some(pane) = self.panes.get(&pane) {
            pane.write(request.response(&text));
        }
    }

    /// Remember the answer to the question about `pane` reading the
    /// clipboard.
    pub(super) fn set_clipboard_access(&mut self, pane: PaneId, allowed: bool) {
        self.clipboard_access
            .retain(|id, _| self.panes.contains_key(id));
        self.clipboard_access.insert(pane, allowed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_needs_copy_paste_and_a_yes() {
        use Read::*;
        for policy in [Osc52::Copy, Osc52::None] {
            assert_eq!(read_decision(policy, Some(true), true, false), Deny);
        }
        let p = Osc52::CopyPaste;
        assert_eq!(read_decision(p, None, true, false), Ask, "first time");
        assert_eq!(read_decision(p, Some(true), false, true), Allow, "said yes");
        assert_eq!(read_decision(p, Some(false), true, false), Deny, "said no");
        assert_eq!(read_decision(p, None, false, false), Deny, "no focus");
        assert_eq!(read_decision(p, None, true, true), Deny, "already asking");
    }

    #[test]
    fn primary_and_select_are_the_primary_selection() {
        assert_eq!(selection(ClipboardKind::Clipboard), Selection::Clipboard);
        assert_eq!(selection(ClipboardKind::Primary), Selection::Primary);
        assert_eq!(selection(ClipboardKind::Selection), Selection::Primary);
    }
}
