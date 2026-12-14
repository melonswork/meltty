//! A window's panes and tabs: starting and closing panes, and carrying out
//! [`LayoutCommand`]s on the window's mux model.

use anyhow::Context;
use meltty_config::{Config, NewPaneCwd};
use meltty_mux::PaneClosed;

use super::TermWindow;
use crate::actions::Request;
use crate::app::Shared;
use crate::layout::{self, LayoutCommand, Outcome};
use crate::pane::{Pane, PaneId, PaneLaunch};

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
        let config = &shared.settings.config;
        let params = self.layout_params(config);
        // Looked up before the command moves the focus to the new pane.
        let launch = matches!(command, LayoutCommand::Split(_) | LayoutCommand::NewTab)
            .then(|| self.new_pane_launch(config))
            .unwrap_or_default();
        match layout::apply(&mut self.mux, command, &params) {
            Outcome::Unchanged => {}
            Outcome::Changed => {
                self.relayout();
                self.update_title();
            }
            Outcome::Spawn(pane) => {
                if let Err(e) = self.spawn_pane(pane, &launch, shared) {
                    log::error!("{e:#}");
                    // The model has a pane without a program: take it out.
                    if self.close_pane(pane) {
                        return Some(Request::CloseWindow);
                    }
                }
                self.relayout();
                self.update_title();
            }
            Outcome::Close(panes) => {
                for pane in panes {
                    log::info!("{pane}: closed");
                    if self.close_pane(pane) {
                        return Some(Request::CloseWindow);
                    }
                }
            }
        }
        None
    }

    /// Remove `pane` (its PTY is hung up). Returns whether it was the
    /// window's last pane: the window must close then.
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
        self.update_title();
        false
    }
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
