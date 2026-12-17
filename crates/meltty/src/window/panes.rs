//! A window's panes and tabs: starting and closing panes, and carrying out
//! [`LayoutCommand`]s on the window's mux model.

use std::time::Instant;

use anyhow::Context;
use meltty_config::{Config, NewPaneCwd};
use meltty_input::encode_focus;
use meltty_mux::PaneClosed;
use meltty_term::TermModes;

use super::TermWindow;
use crate::actions::Request;
use crate::app::Shared;
use crate::layout::{self, LayoutCommand, Outcome};
use crate::pane::{Pane, PaneId, PaneLaunch};
use crate::sessions;

impl TermWindow {
    /// Start `launch` in `pane`, which the mux model already has.
    pub(super) fn spawn_pane(
        &mut self,
        pane: PaneId,
        launch: &PaneLaunch,
        shared: &Shared,
    ) -> anyhow::Result<()> {
        let config = &shared.settings.config;
        let size = self.pane_size(config, pane);
        let new = Pane::spawn(pane, launch, config, size, shared.notify(pane))
            .with_context(|| format!("starting {}", describe(launch)))?;
        let scheme = self.color_scheme(shared);
        new.update(&mut Vec::new(), |term| term.set_color_scheme(scheme));
        self.panes.insert(pane, new);
        Ok(())
    }

    /// What a new pane, tab or window started from this window runs: the
    /// shell, in the focused pane's directory (`panes.cwd = "inherit"`)
    /// or the configured one.
    pub fn new_pane_launch(&self, config: &Config) -> PaneLaunch {
        let cwd = match config.panes.cwd {
            NewPaneCwd::Inherit => self.focused_pane().and_then(Pane::current_dir),
            NewPaneCwd::Home => None,
        };
        PaneLaunch { command: None, cwd }
    }

    /// Carry out a layout command.
    pub fn run_layout(&mut self, command: LayoutCommand, shared: &mut Shared) -> Option<Request> {
        self.run_layout_with(command, None, shared).0
    }

    /// Carry out a layout command; a new pane runs `launch` (`None`: as
    /// configured, see `panes.cwd`). Also returns the pane spawned; a
    /// notice says why when its program did not start.
    pub(super) fn run_layout_with(
        &mut self,
        command: LayoutCommand,
        launch: Option<PaneLaunch>,
        shared: &mut Shared,
    ) -> (Option<Request>, Option<PaneId>) {
        // For the notice: a pane without a command runs the shell either way.
        let described = launch.clone().unwrap_or_default();
        let (request, spawned) = self.try_run_layout_with(command, launch, shared);
        let spawned = spawned.unwrap_or_else(|e| {
            log::error!("{e:#}");
            if !matches!(request, Some(Request::CloseWindow)) {
                self.show_notice(start_failure(&described, &e));
            }
            None
        });
        (request, spawned)
    }

    /// [`run_layout_with`](Self::run_layout_with), with why the new
    /// pane's program did not start (the pane is taken out again).
    pub(super) fn try_run_layout_with(
        &mut self,
        command: LayoutCommand,
        launch: Option<PaneLaunch>,
        shared: &mut Shared,
    ) -> (Option<Request>, anyhow::Result<Option<PaneId>>) {
        let config = &shared.settings.config;
        let params = self.layout_params(config);
        // Looked up before the command moves the focus to the new pane.
        let launch = match launch {
            Some(launch) => launch,
            None => matches!(command, LayoutCommand::Split(_) | LayoutCommand::NewTab)
                .then(|| self.new_pane_launch(config))
                .unwrap_or_default(),
        };
        match layout::apply(&mut self.mux, command, &params) {
            Outcome::Unchanged => {}
            Outcome::Changed => self.relayout(),
            Outcome::Spawn(pane) => {
                let spawned = match self.spawn_pane(pane, &launch, shared) {
                    Ok(()) => Ok(Some(pane)),
                    Err(e) => {
                        // The model has a pane without a program: take it out.
                        if self.close_pane(pane) {
                            return (Some(Request::CloseWindow), Err(e));
                        }
                        Err(e)
                    }
                };
                self.relayout();
                return (None, spawned);
            }
            Outcome::Close(panes) => {
                if self.close_by_user(panes, &shared.settings.config) {
                    return (Some(Request::CloseWindow), Ok(None));
                }
            }
            Outcome::CloseTabs(tabs) => {
                for panes in tabs {
                    if self.close_by_user(panes, &shared.settings.config) {
                        return (Some(Request::CloseWindow), Ok(None));
                    }
                }
            }
        }
        (None, Ok(None))
    }

    /// Remove `pane` (its PTY is hung up now, see also
    /// [`TermWindow::close_by_user`]). Returns whether it was the window's
    /// last pane: the window must close then.
    pub fn close_pane(&mut self, pane: PaneId) -> bool {
        match self.mux.close_pane(pane) {
            Ok(PaneClosed::Window) => {
                self.panes.remove(&pane);
                return true;
            }
            Ok(PaneClosed::Pane { .. } | PaneClosed::Tab { .. }) => {}
            Err(e) => log::debug!("{pane}: {e}"),
        }
        self.panes.remove(&pane);
        self.relayout();
        false
    }

    /// Bring what follows the keyboard focus up to date after the window
    /// focus or the focused pane may have changed: focus reports (mode
    /// 1004) to the pane that lost and the one that got the focus, when
    /// it got it (for the jump-to-session picker), the title, the cursor
    /// blink, the input method.
    pub(super) fn sync_focus(&mut self) {
        let now = (self.focused, self.mux.focused_pane());
        if now == self.synced_focus {
            return;
        }
        let (was_focused, was_pane) = std::mem::replace(&mut self.synced_focus, now);
        let before = was_focused.then_some(was_pane);
        let after = now.0.then_some(now.1);
        if before != after {
            if let Some(pane) = before {
                self.report_focus(pane, false);
            }
            if let Some(pane) = after {
                self.report_focus(pane, true);
                self.watch_looked_at(pane);
            }
        }
        // For the jump-to-session picker's order: the pane got the focus
        // in a focused window, or it moved there from a pane still open
        // (a key, a click or a script; not a pane in the background
        // closing).
        let moved = was_pane != now.1 && self.panes.contains_key(&was_pane);
        let gained = after.is_some() && before != after;
        if (gained || moved)
            && let Some(pane) = self.panes.get_mut(&now.1)
        {
            pane.focused_at = sessions::focus_stamp();
        }
        if was_pane != now.1 {
            // Text being composed belongs to the pane that had the focus.
            if let Some(pane) = self.panes.get_mut(&was_pane) {
                pane.preedit = None;
            }
            self.update_title();
        }
        self.blink.reset(Instant::now());
        self.window.request_redraw();
    }

    /// Tell `pane` it got or lost the focus, if it asked (mode 1004).
    fn report_focus(&mut self, pane: PaneId, focused: bool) {
        let Some(pane) = self.panes.get(&pane) else {
            return;
        };
        let reporting = pane
            .term()
            .lock()
            .modes()
            .contains(TermModes::FOCUS_REPORTING);
        self.input.clear();
        if encode_focus(focused, reporting, &mut self.input) {
            pane.write(self.input.as_slice());
        }
    }
}

/// What the window says when the program of a pane (`launch`) did not
/// start (`error`), as the pane closes.
pub(super) fn start_failure(launch: &PaneLaunch, error: &anyhow::Error) -> String {
    format!("Cannot start {}: {}", describe(launch), error.root_cause())
}

/// Several panes did not start: what the window says, the first's
/// problem (`failures`, as [`start_failure`] says them).
pub(super) fn start_failures(failures: &[String]) -> Option<String> {
    let (first, rest) = failures.split_first()?;
    Some(match rest.len() {
        0 => first.clone(),
        1 => format!("{first} (and 1 more pane)"),
        n => format!("{first} (and {n} more panes)"),
    })
}

/// What a pane runs, for messages.
fn describe(launch: &PaneLaunch) -> String {
    match &launch.command {
        Some(command) => command
            .iter()
            .map(|a| a.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" "),
        None => "the shell".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;

    #[test]
    fn a_pane_that_does_not_start_says_what_and_why() {
        let launch = PaneLaunch {
            command: Some(vec!["/no/such/program".into(), "x".into()]),
            cwd: None,
        };
        let source = io::Error::new(io::ErrorKind::NotFound, "No such file or directory");
        let error = anyhow::Error::new(meltty_pty::SpawnError::Spawn {
            command: "/no/such/program x".into(),
            source,
        })
        .context("starting /no/such/program x");
        let text = start_failure(&launch, &error);
        assert_eq!(
            text,
            "Cannot start /no/such/program x: No such file or directory"
        );
        assert_eq!(start_failures(&[]), None);
        assert_eq!(
            start_failures(std::slice::from_ref(&text)),
            Some(text.clone())
        );
        assert_eq!(
            start_failures(&[text.clone(), "b".into(), "c".into()]),
            Some(format!("{text} (and 2 more panes)"))
        );
        let shell = start_failure(&PaneLaunch::default(), &anyhow::anyhow!("gone"));
        assert_eq!(shell, "Cannot start the shell: gone");
    }
}
