//! The jump-to-session picker in a window (`jump_to_session`): the
//! command palette's box listing every pane of every window
//! ([`crate::sessions`]). The application gathers the panes of all its
//! windows ([`TermWindow::list_sessions`]), opens the picker in the window
//! the key was pressed in ([`TermWindow::open_sessions`]) and sends what a
//! thread finds out about them after it ([`TermWindow::session_details`]).
//! Enter asks the application to go to the chosen pane
//! ([`Request::FocusPane`]): its window comes to the front with the pane's
//! tab and the pane focused ([`TermWindow::focus_session`]). In
//! [`PickerMode::Choose`] it asks for what the mode makes of the pane.
//!
//! Like the palette it takes the keys, input method text and pastes
//! before anything else while open: keys it does not use go to the
//! keybindings only (closing it first), and text a binding would send is
//! dropped.

use std::path::Path;

use meltty_config::{Action, Platform};
use meltty_mux::Tab;

use super::TermWindow;
use super::overlays::OverlayKey;
use crate::actions::Request;
use crate::app::Shared;
use crate::input::keyboard::Keystroke;
use crate::paint::sessions::{SessionColors, SessionsPaint};
use crate::pane::{PaneId, is_local_host};
use crate::sessions::layout::SessionLayout;
use crate::sessions::probe::Probe;
use crate::sessions::{
    Details, PickerMode, Session, SessionKey, SessionPicker, is_shell, pane_numbers, preview_lines,
    tilde,
};
use crate::settings::window::SystemClipboard;

/// The picker of a window.
#[derive(Debug)]
pub(super) struct Sessions {
    picker: SessionPicker,
    /// Which lookup's details it waits for.
    ticket: u64,
    /// Where it was drawn last, for the mouse.
    layout: Option<SessionLayout>,
    /// The row a left press went down on: releasing it there picks it.
    pressed: Option<usize>,
}

impl Sessions {
    /// What to draw, in `colors`, if the picker fits the window.
    pub(super) fn paint(&self, colors: SessionColors) -> Option<SessionsPaint<'_>> {
        Some(SessionsPaint {
            layout: self.layout?,
            view: self.picker.view(),
            colors,
        })
    }
}

/// What jump to session and find in all panes tell a pane apart by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PanePlace {
    /// The pane.
    pub(super) pane: PaneId,
    /// Its name (`rename_pane`), else the title its program set, else
    /// the name of the program in its foreground.
    pub(super) name: Option<String>,
    /// Its directory: the one its shell reports (OSC 7), else its
    /// foreground program's (or its shell's), the home directory as `~`.
    pub(super) cwd: Option<String>,
    /// Its place in the tab, from 1, when another pane of the tab has
    /// the same name and directory ([`pane_numbers`]).
    pub(super) number: Option<usize>,
}

impl TermWindow {
    /// The panes of `tab` as jump to session and find in all panes tell
    /// them apart, in the tab's order, the home directory `home` shown as
    /// `~`. A directory the shell does not report is asked of the kernel
    /// (as for a new split), which answers at once.
    pub(super) fn pane_places(&self, tab: &Tab<PaneId>, home: Option<&Path>) -> Vec<PanePlace> {
        let mut places: Vec<PanePlace> = tab
            .panes()
            .into_iter()
            .filter_map(|id| {
                let pane = self.panes.get(&id)?;
                let reported = pane
                    .term()
                    .lock()
                    .working_directory()
                    .map(|wd| wd.path.clone());
                let dir = reported.or_else(|| {
                    pane.foreground_job()
                        .or_else(|| pane.shell_pid())
                        .and_then(meltty_pty::process_cwd)
                });
                let name = pane
                    .named_title()
                    .or(pane.process_name.as_deref())
                    .map(str::trim)
                    .filter(|n| !n.is_empty());
                Some(PanePlace {
                    pane: id,
                    name: name.map(str::to_owned),
                    cwd: dir.map(|d| tilde(&d, home)),
                    number: None,
                })
            })
            .collect();
        let keys: Vec<_> = places.iter().map(|p| (&p.name, &p.cwd)).collect();
        let numbers = pane_numbers(&keys);
        for (place, number) in places.iter_mut().zip(numbers) {
            place.number = number;
        }
        places
    }

    /// Whether the jump-to-session picker is open (it takes the keys).
    pub(super) fn sessions_has_keyboard(&self) -> bool {
        self.overlays.sessions.is_some()
    }

    /// Whether the jump-to-session picker is open.
    pub fn sessions_open(&self) -> bool {
        self.sessions_has_keyboard()
    }

    /// This window's panes as the picker lists them, the window counted
    /// as `window`, the home directory `home` shown as `~`; and what a
    /// thread should look up about them. Panes kept for `undo_close` are
    /// not among them.
    pub fn list_sessions(
        &mut self,
        window: usize,
        home: Option<&Path>,
        local: Option<&str>,
    ) -> (Vec<Session>, Vec<Probe>) {
        self.tab_bar.update_titles(&self.mux, &self.panes);
        let views = self.tab_bar.views(self.mux.active());
        let mut sessions = Vec::new();
        let mut probes = Vec::new();
        for (tab_index, (tab, view)) in self.mux.tabs().iter().zip(&views).enumerate() {
            for place in self.pane_places(tab, home) {
                let id = place.pane;
                let Some(pane) = self.panes.get(&id) else {
                    continue;
                };
                let job = pane.foreground_job();
                // Without a job the pane's own process is in the
                // foreground: a program, unless it is a shell.
                let own_program = job.is_none()
                    && pane
                        .shell_pid()
                        .and_then(meltty_pty::process_name)
                        .is_some_and(|name| !is_shell(&name));
                let term = pane.term();
                let term = term.lock();
                let reported = term.working_directory();
                let remote = reported
                    .and_then(|wd| wd.host.as_deref())
                    .filter(|&host| !is_local_host(Some(host), local));
                let command = term.current_command().or(term.last_command());
                let running = job.is_some() || own_program || term.current_command().is_some();
                let failed = term
                    .last_command()
                    .and_then(|c| c.exit_code)
                    .filter(|&code| code != 0 && !running);
                sessions.push(Session {
                    pane: id,
                    window,
                    tab: view.title.to_owned(),
                    tab_index,
                    number: place.number,
                    title: pane.named_title().map(str::to_owned),
                    color: pane.chrome.tab_color,
                    process: pane
                        .process_name
                        .clone()
                        .unwrap_or_else(|| "shell".to_owned()),
                    cwd: place.cwd,
                    host: remote.map(str::to_owned),
                    branch: None,
                    command: command.and_then(|c| c.command_line.clone()),
                    running,
                    failed,
                    progress: pane.chrome.progress.and_then(|p| p.percent),
                    mark: pane.chrome.mark(),
                    preview: preview_lines(&term),
                    focused_at: pane.focused_at,
                });
                probes.push(Probe {
                    pane: id,
                    pid: job.or_else(|| pane.shell_pid()),
                    dir: reported
                        .filter(|_| remote.is_none())
                        .map(|wd| wd.path.clone()),
                    remote: remote.is_some(),
                });
            }
        }
        (sessions, probes)
    }

    /// Open the picker for `mode` on `sessions` (of `windows` windows),
    /// waiting for the details of lookup `ticket`. It replaces the command
    /// palette, find in all panes, the paste history and the password
    /// manager. Returns whether it opened: a window too short for a row
    /// does not open it.
    pub fn open_sessions(
        &mut self,
        sessions: Vec<Session>,
        windows: usize,
        ticket: u64,
        mode: PickerMode,
        shared: &Shared,
    ) -> bool {
        if !self.sessions_fit(shared) {
            return false;
        }
        self.close_palette();
        self.close_find_all();
        self.close_history();
        self.close_passwords();
        let mac = Platform::current() == Platform::MacOs;
        let current = Some(self.mux.focused_pane());
        let picker = SessionPicker::new(sessions, current, windows, mode, mac);
        self.overlays.sessions = Some(Sessions {
            picker,
            ticket,
            layout: None,
            pressed: None,
        });
        self.window.request_redraw();
        true
    }

    /// Whether the picker waits for the details of lookup `ticket`.
    pub fn waits_for_sessions(&self, ticket: u64) -> bool {
        self.overlays
            .sessions
            .as_ref()
            .is_some_and(|s| s.ticket == ticket)
    }

    /// What lookup `ticket` found out about the panes.
    pub fn session_details(&mut self, ticket: u64, details: Vec<(PaneId, Details)>) {
        let Some(open) = self
            .overlays
            .sessions
            .as_mut()
            .filter(|s| s.ticket == ticket)
        else {
            return;
        };
        for (pane, details) in details {
            open.picker.add_details(pane, details);
        }
        self.window.request_redraw();
    }

    /// Go to `pane` if it is one of this window's: its tab, the pane
    /// focused (out of a zoom that hides it), the window in front.
    /// Returns whether it is (a pane closed and kept for `undo_close` is
    /// not).
    pub fn focus_session(&mut self, pane: PaneId) -> bool {
        if !self.panes.contains_key(&pane) || self.mux.focus_pane(pane).is_err() {
            return false;
        }
        log::debug!("jump to session: {pane}");
        self.relayout();
        self.sync_focus();
        self.focus();
        true
    }

    /// Close the picker.
    pub fn close_sessions(&mut self) {
        if self.overlays.sessions.take().is_some() {
            self.window.request_redraw();
        }
    }

    /// A key while the picker is open.
    pub(super) fn sessions_key(&mut self, stroke: &Keystroke, shared: &mut Shared) -> OverlayKey {
        let key = &stroke.key;
        let raw = self.mouse_mods() | key.mods;
        let Some(open) = &mut self.overlays.sessions else {
            return OverlayKey::Pass;
        };
        let mut clipboard = SystemClipboard(&mut shared.clipboard);
        match open.picker.key(key, raw, &mut clipboard) {
            SessionKey::Redraw => self.window.request_redraw(),
            SessionKey::Swallowed => {}
            SessionKey::Close => self.close_sessions(),
            SessionKey::Pick(pane) => return OverlayKey::Handled(self.pick_session(pane)),
            SessionKey::Bindings => {
                let binding = shared.settings.config.keybindings.lookup(&stroke.bind);
                match binding.map(|b| &b.action) {
                    // Nothing typed in the picker reaches a program.
                    None => {}
                    Some(action) if action.writes_to_pane() => {}
                    // Its own key closes it.
                    Some(Action::JumpToSession) => self.close_sessions(),
                    // Into the query.
                    Some(Action::Paste | Action::PasteSelection) => {
                        return OverlayKey::BindingsOnly;
                    }
                    Some(_) => {
                        self.close_sessions();
                        return OverlayKey::BindingsOnly;
                    }
                }
            }
        }
        OverlayKey::Handled(None)
    }

    /// Close the picker on chosen `pane`: what its mode asks of the
    /// application for it (going there, for `jump_to_session`).
    fn pick_session(&mut self, pane: PaneId) -> Option<Request> {
        let open = self.overlays.sessions.take()?;
        self.window.request_redraw();
        Some(open.picker.mode().request(pane))
    }

    /// Text an input method committed (`Some`) or is composing, for the
    /// query.
    pub(super) fn sessions_ime(&mut self, commit: Option<&str>, preedit: Option<&str>) {
        let Some(open) = &mut self.overlays.sessions else {
            return;
        };
        match commit {
            Some(text) => {
                open.picker.insert(text);
            }
            None => open.picker.set_preedit(preedit),
        }
        self.window.request_redraw();
    }

    /// Pasted text, for the query.
    pub(super) fn sessions_paste(&mut self, text: &str) {
        if let Some(open) = &mut self.overlays.sessions
            && open.picker.insert(text)
        {
            self.window.request_redraw();
        }
    }

    /// Before a frame: where the picker goes in a window `size` big whose
    /// panes start `top` pixels down, and how many rows it shows. A
    /// window made too short for a row closes it: it would take the keys
    /// unseen.
    pub(super) fn place_sessions(&mut self, size: (u32, u32), top: f32) {
        let Some(open) = &self.overlays.sessions else {
            return;
        };
        let layout = self.sessions_layout(size, top, open.picker.len().max(1));
        let Some(open) = &mut self.overlays.sessions else {
            return;
        };
        match layout {
            Some(layout) => {
                open.layout = Some(layout);
                open.picker.set_shown(layout.palette.rows);
            }
            None => {
                log::debug!("jump to session: no room for a row, closed");
                self.overlays.sessions = None;
            }
        }
    }

    /// Where the picker goes in a window `size` big whose panes start
    /// `top` pixels down, for `wanted` rows.
    fn sessions_layout(&self, size: (u32, u32), top: f32, wanted: usize) -> Option<SessionLayout> {
        let m = self.fonts.metrics();
        let scale = self.fonts.system().scale_factor();
        SessionLayout::new(size, top, (m.cell_width, m.cell_height), scale, wanted)
    }

    /// Whether the window has room for the picker with a row.
    fn sessions_fit(&self, shared: &Shared) -> bool {
        let top = self.chrome_layout(&shared.settings.config).bounds.y as f32;
        let fits = self.sessions_layout(self.surface.size(), top, 1).is_some();
        if !fits {
            log::info!("jump to session: the window is too small for it");
        }
        fits
    }

    /// Where the query's caret is, for the input method's candidate
    /// window: the start of the query field.
    pub(super) fn sessions_ime_area(&self) -> Option<(i32, i32, u32, u32)> {
        let layout = self.overlays.sessions.as_ref()?.layout?.palette;
        let (cw, ch) = layout.cell;
        let y = layout.field.y + (layout.field.height - ch) / 2.0;
        Some((layout.text_x as i32, y as i32, cw as u32, ch as u32))
    }

    /// The pointer moved to `(x, y)`. Returns whether the picker is under
    /// it (the panes below must not see it).
    pub(super) fn sessions_pointer(&mut self, x: f32, y: f32) -> bool {
        let Some(open) = &mut self.overlays.sessions else {
            return false;
        };
        let Some(layout) = open.layout else {
            return false;
        };
        if open.picker.hover(layout.palette.row_at(x, y)) {
            self.window.request_redraw();
        }
        layout.contains(x, y)
    }

    /// The pointer left the window.
    pub(super) fn sessions_pointer_left(&mut self) {
        if let Some(open) = &mut self.overlays.sessions
            && open.picker.hover(None)
        {
            self.window.request_redraw();
        }
    }

    /// A button press (`pressed`) or release at `(x, y)` while the picker
    /// is open; `left` for the left button, which picks the row it is
    /// pressed and released on. Returns `None` when it is not the
    /// picker's (a press outside closes it, and goes on to what is under
    /// it), else what picking a row asks of the application.
    pub(super) fn sessions_button(
        &mut self,
        left: bool,
        pressed: bool,
        (x, y): (f32, f32),
    ) -> Option<Option<Request>> {
        let open = self.overlays.sessions.as_mut()?;
        let layout = open.layout?;
        if !layout.contains(x, y) {
            if pressed {
                self.close_sessions();
            }
            return None;
        }
        if !left {
            return Some(None);
        }
        let row = layout.palette.row_at(x, y);
        if pressed {
            open.pressed = row;
            return Some(None);
        }
        let Some(row) = row.filter(|&r| open.pressed.take() == Some(r)) else {
            return Some(None);
        };
        match open.picker.click(row) {
            Some(SessionKey::Pick(pane)) => Some(self.pick_session(pane)),
            _ => Some(None),
        }
    }

    /// The wheel turned `lines` (positive is up) over `(x, y)`. Returns
    /// whether the picker took it.
    pub(super) fn sessions_wheel(&mut self, lines: i32, x: f32, y: f32) -> bool {
        let Some(open) = &mut self.overlays.sessions else {
            return false;
        };
        let Some(layout) = open.layout.filter(|l| l.contains(x, y)) else {
            return false;
        };
        if open.picker.scroll(lines) {
            open.picker.hover(layout.palette.row_at(x, y));
            self.window.request_redraw();
        }
        true
    }
}
