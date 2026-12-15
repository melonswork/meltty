//! What a window does with shell integration (OSC 133 marks): copying
//! the last command's output.

use super::TermWindow;
use crate::app::Shared;
use crate::clipboard::Selection;
use crate::prompts;

impl TermWindow {
    /// Copy the output of the focused pane's last finished command to the
    /// clipboard.
    // TODO(term): select it instead, once the terminal has a selection.
    pub fn copy_last_output(&mut self, shared: &mut Shared) {
        let Some(pane) = self.focused_pane() else {
            return;
        };
        let text = {
            let term = pane.term().lock();
            term.last_command().and_then(|command| {
                prompts::output_text(term.primary_grid(), command, prompts::MAX_OUTPUT_TEXT)
            })
        };
        match text {
            Some(text) => shared.clipboard.set_text(Selection::Clipboard, &text),
            None => log::info!("no output of a last command (needs shell integration)"),
        }
    }
}
