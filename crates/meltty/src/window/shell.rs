//! What a window does with shell integration (OSC 133 marks): copying
//! the last command's output, and telling about long commands that
//! finish out of sight (`terminal.notify_command_after_ms`).

use std::time::Duration;

use meltty_term::{CommandInfo, Notification};

use super::TermWindow;
use crate::app::Shared;
use crate::clipboard::Selection;
use crate::notify::MAX_BODY;
use crate::pane::PaneId;
use crate::prompts;

/// `2h 5m`, `3m 12s`, `42s`.
fn human(duration: Duration) -> String {
    let s = duration.as_secs();
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m {s}s"),
        (h, m, _) => format!("{h}h {m}m"),
    }
}

/// The notification about `command` that ran `duration`.
fn finished_notification(command: &CommandInfo, duration: Duration) -> Option<Notification> {
    let title = match command.exit_code {
        Some(0) | None => "Command finished".to_owned(),
        Some(code) => format!("Command failed (exit {code})"),
    };
    let line = command.command_line.as_deref().unwrap_or("").trim();
    let line: String = line.chars().take(MAX_BODY / 2).collect();
    let took = human(duration);
    let body = if line.is_empty() {
        format!("after {took}")
    } else {
        format!("{line}, after {took}")
    };
    Notification::plain(title, body)
}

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

    /// A command finished in `pane`: notify if it ran long and the pane
    /// is out of sight (not the focused pane of a focused window).
    pub(super) fn command_finished(&mut self, pane: PaneId, shared: &mut Shared) {
        let config = &shared.settings.config.terminal;
        let threshold = Duration::from_millis(config.notify_command_after_ms);
        if threshold.is_zero() || !config.notifications {
            return;
        }
        if self.focused && pane == self.mux.focused_pane() {
            return;
        }
        let Some(target) = self.panes.get(&pane) else {
            return;
        };
        let notification = {
            let term = target.term().lock();
            let Some(command) = term.last_command() else {
                return;
            };
            match command.duration() {
                Some(took) if took >= threshold => finished_notification(command, took),
                _ => None,
            }
        };
        if let Some(notification) = notification {
            shared.notifier.show(pane, notification);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meltty_term::{TermConfig, TermSize, Terminal};

    #[test]
    fn durations_read_like_a_human_wrote_them() {
        assert_eq!(human(Duration::from_millis(42_900)), "42s");
        assert_eq!(human(Duration::from_secs(192)), "3m 12s");
        assert_eq!(human(Duration::from_secs(7500)), "2h 5m");
    }

    #[test]
    fn notifications_name_the_command_and_its_status() {
        let mut term = Terminal::new(TermSize::new(20, 4), TermConfig::default());
        term.advance(b"\x1b]133;A\x07$ \x1b]133;B\x07\x1b]133;C;cmdline_url=make%20test\x07");
        term.advance(b"\x1b]133;D;2\x07");
        let command = term.last_command().unwrap();
        let n = finished_notification(command, Duration::from_secs(75)).unwrap();
        assert_eq!(n.title, "Command failed (exit 2)");
        assert_eq!(n.body, "make test, after 1m 15s");
        let mut ok = command.clone();
        ok.exit_code = Some(0);
        ok.command_line = None;
        let n = finished_notification(&ok, Duration::from_secs(5)).unwrap();
        assert_eq!(
            (n.title.as_str(), n.body.as_str()),
            ("Command finished", "after 5s")
        );
    }
}
