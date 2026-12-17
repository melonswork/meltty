//! `open_scrollback`: the focused pane's scrollback written to a file on
//! a thread of its own, then shown in `terminal.scrollback_pager` in a
//! new tab named after the pane; the file goes with that tab's pane (a
//! notice says why when the pager does not start).

use std::path::Path;
use std::sync::Arc;

use super::TermWindow;
use crate::actions::Request;
use crate::app::{Shared, UserEvent};
use crate::docs::{self, Doc};
use crate::layout::LayoutCommand;
use crate::pane::PaneLaunch;
use crate::scrollback::{self, MAX_DUMP_BYTES, PagerTab};

impl TermWindow {
    /// Write the focused pane's scrollback and screen to a file, off the
    /// event loop; [`open_pager`](Self::open_pager) shows it when it is
    /// written.
    pub fn open_scrollback(&mut self, shared: &Shared) {
        let Some(pane) = self.focused_pane() else {
            return;
        };
        let term = Arc::clone(pane.term());
        let name = match pane.display_title() {
            Some(title) => format!("{} (scrollback)", title.trim()),
            None => "Scrollback".to_owned(),
        };
        let cwd = pane.current_dir();
        let pager = shared.settings.config.terminal.scrollback_pager.clone();
        let colors = scrollback::shows_colors(&pager);
        let window = self.id();
        let proxy = shared.event_sender();
        let spawned = std::thread::Builder::new()
            .name("meltty-scrollback".into())
            .spawn(move || {
                let dir = std::env::temp_dir();
                let tab = scrollback::write_scrollback(&term, colors, &dir, MAX_DUMP_BYTES)
                    .map(|dump| {
                        Box::new(PagerTab {
                            command: scrollback::pager_argv(&pager, dump.file.path()),
                            dump,
                            name,
                            cwd,
                        })
                    })
                    .map_err(|e| e.to_string());
                // Fails only when meltty is quitting: the file goes with it.
                let _ = proxy.send_event(UserEvent::Scrollback(window, tab));
            });
        if let Err(e) = spawned {
            log::error!("open scrollback: cannot start a thread: {e}");
        }
    }

    /// Show `doc` of Help in `terminal.scrollback_pager` in a new tab,
    /// read from its top; a notice says so when it is not installed.
    pub fn open_doc(&mut self, doc: Doc, shared: &mut Shared) -> Option<Request> {
        let Some(path) = doc.path() else {
            self.show_notice(format!(
                "The {} is not installed with this meltty",
                doc.title()
            ));
            return None;
        };
        let pager = docs::from_the_top(&shared.settings.config.terminal.scrollback_pager);
        let command = scrollback::pager_argv(&pager, &path);
        let program = command
            .first()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let launch = PaneLaunch {
            command: Some(command),
            cwd: path.parent().map(Path::to_path_buf),
        };
        let (request, spawned) =
            self.try_run_layout_with(LayoutCommand::NewTab, Some(launch), shared);
        match spawned {
            Ok(_) => {
                let tab = self.mux.active_tab().id();
                self.tab_bar.set_name(tab, doc.title());
            }
            Err(e) => {
                log::error!("open {}: {e:#}", doc.title());
                self.show_notice(scrollback::pager_failed(&program, e.root_cause()));
            }
        }
        self.sync_focus();
        request
    }

    /// Open the written scrollback in the pager in a new tab, which
    /// keeps the file until its pane closes.
    pub fn open_pager(
        &mut self,
        tab: Result<Box<PagerTab>, String>,
        shared: &mut Shared,
    ) -> Option<Request> {
        let tab = match tab {
            Ok(tab) => tab,
            Err(e) => {
                log::error!("open scrollback: {e}");
                self.show_notice(format!("Cannot open the scrollback: {e}"));
                return None;
            }
        };
        let PagerTab {
            dump,
            command,
            name,
            cwd,
        } = *tab;
        log::debug!(
            "scrollback: {} bytes in {}{}",
            dump.bytes,
            dump.file.path().display(),
            if dump.cut {
                ", older lines left out"
            } else {
                ""
            }
        );
        let program = command
            .first()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let launch = PaneLaunch {
            command: Some(command),
            cwd,
        };
        let (request, spawned) =
            self.try_run_layout_with(LayoutCommand::NewTab, Some(launch), shared);
        match spawned {
            Ok(pane) => {
                if let Some(pane) = pane.and_then(|id| self.panes.get_mut(&id)) {
                    pane.temp_file = Some(dump.file);
                    let tab = self.mux.active_tab().id();
                    self.tab_bar.set_name(tab, &name);
                }
            }
            // The file goes now.
            Err(e) => {
                log::error!("open scrollback: {e:#}");
                self.show_notice(scrollback::pager_failed(&program, e.root_cause()));
            }
        }
        // As after a key: the focus moved to the new tab (the title, focus
        // reports, the pane that had it when the pager's pane closes).
        self.sync_focus();
        request
    }
}
