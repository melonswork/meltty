//! The selection in a window: copying it and the keyboard actions that
//! select (everything, the last command's output).

use super::TermWindow;
use crate::app::Shared;
use crate::clipboard::Selection;

impl TermWindow {
    /// The focused pane's selected text, if anything is selected.
    pub fn selected_text(&self) -> Option<String> {
        let text = self.focused_pane()?.term().lock().selection_text()?;
        (!text.is_empty()).then_some(text)
    }

    /// Copy the focused pane's selection to the clipboard. Returns
    /// whether there was anything to copy.
    pub fn copy_selection(&mut self, shared: &mut Shared) -> bool {
        let Some(text) = self.selected_text() else {
            return false;
        };
        shared.clipboard.set_text(Selection::Clipboard, &text);
        true
    }

    /// Select everything in the focused pane: the scrollback and the
    /// screen, up to the last line with text.
    pub fn select_all(&mut self, shared: &mut Shared) {
        self.update_focused(shared, |term| {
            term.select_all();
        });
    }

    /// Select the output of the last command (OSC 133 marks) in the
    /// focused pane and scroll it into view.
    pub fn select_last_command_output(&mut self, shared: &mut Shared) {
        self.update_focused(shared, |term| {
            if term.select_last_command_output()
                && let Some(range) = term.selection_range()
            {
                term.reveal_line(range.start.line);
            }
        });
    }
}
