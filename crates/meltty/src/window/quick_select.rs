//! Quick select in a window: starting it on the focused pane, its keys,
//! what a chosen hint does (copy, open, paste) and ending it when the
//! pane loses the focus or its lines change (the password manager, the
//! paste history, the search bar and copy mode end it as they open).
//! The hints themselves are [`crate::quick_select`]'s.

use std::path::{Path, PathBuf};

use super::overlays::OverlayKey;
use super::{Remember, TermWindow};
use crate::actions::Request;
use crate::app::Shared;
use crate::clipboard::Selection;
use crate::editor::{Edit, Editor};
use crate::input::keyboard::Keystroke;
use crate::links::{self, Target};
use crate::menu::context::line_suffix;
use crate::pane::{PaneId, is_local_host};
use crate::quick_select::{QuickKey, QuickSelect, ScanEnv, Screen};

/// Quick select on a pane.
#[derive(Debug)]
pub(super) struct QuickSelectMode {
    /// The pane it is open on.
    pub(super) pane: PaneId,
    select: QuickSelect,
    /// The terminal's lines epoch and screen when it started: the hints
    /// name lines of those.
    epoch: u64,
    alt_screen: bool,
    /// The letters typed changed since the pane was told what to draw.
    dirty: bool,
}

impl TermWindow {
    /// Whether quick select on the focused pane takes the keys.
    pub(super) fn quick_select_has_keyboard(&self) -> bool {
        let focused = self.mux.focused_pane();
        self.overlays
            .quick_select
            .as_ref()
            .is_some_and(|q| q.pane == focused)
    }

    /// Start quick select on the focused pane (`quick_select`), or stop
    /// it. With nothing to pick a notice says so.
    pub fn quick_select(&mut self, shared: &mut Shared) {
        if self.quick_select_has_keyboard() {
            self.exit_quick_select();
            return;
        }
        self.exit_quick_select();
        let pane = self.mux.focused_pane();
        let Some(p) = self.panes.get(&pane) else {
            return;
        };
        let cwd = p.current_dir();
        let (screen, epoch, alt_screen) = {
            let term = p.term().lock();
            (
                Screen::read(&term),
                term.lines_epoch(),
                term.is_alt_screen(),
            )
        };
        // Files are looked for without the terminal's lock.
        let home = meltty_config::path::home_dir();
        let host = meltty_pty::host_name();
        let is_local = |h: &str| is_local_host(Some(h), host.as_deref());
        let config = &shared.settings.config.quick_select;
        let patterns = config.compile_patterns();
        let env = ScanEnv {
            cwd: cwd.as_deref(),
            home: home.as_deref(),
            is_local: &is_local,
            patterns: &patterns,
            alphabet: &config.alphabet,
        };
        let hints = screen.hints(&env);
        if hints.is_empty() {
            self.show_notice("Nothing to select on the screen".into());
            return;
        }
        self.close_passwords();
        self.close_history();
        self.exit_copy_mode(false);
        self.overlays.quick_select = Some(QuickSelectMode {
            pane,
            select: QuickSelect::new(hints),
            epoch,
            alt_screen,
            dirty: true,
        });
        self.window.request_redraw();
    }

    /// Stop quick select, wherever it is.
    pub(super) fn exit_quick_select(&mut self) {
        let Some(mode) = self.overlays.quick_select.take() else {
            return;
        };
        if let Some(p) = self.panes.get_mut(&mode.pane) {
            p.render.quick_select = None;
        }
        self.window.request_redraw();
    }

    /// A key in quick select.
    pub(super) fn quick_select_key(
        &mut self,
        stroke: &Keystroke,
        shared: &mut Shared,
    ) -> OverlayKey {
        let raw = self.mouse_mods() | stroke.key.mods;
        let Some(mode) = &mut self.overlays.quick_select else {
            return OverlayKey::Pass;
        };
        let result = mode.select.key(&stroke.key, raw);
        self.quick_select_result(result, shared)
    }

    /// Text an input method committed, in quick select: its letters.
    pub(super) fn quick_select_text(&mut self, text: &str, shared: &mut Shared) {
        let Some(mode) = &mut self.overlays.quick_select else {
            return;
        };
        let result = mode.select.text(text);
        self.quick_select_result(result, shared);
    }

    fn quick_select_result(&mut self, result: QuickKey, shared: &mut Shared) -> OverlayKey {
        match result {
            QuickKey::Typed => {
                if let Some(mode) = &mut self.overlays.quick_select {
                    mode.dirty = true;
                }
                self.window.request_redraw();
            }
            QuickKey::Chosen { hint, shift } => {
                return OverlayKey::Handled(self.choose_hint(hint, shift, shared));
            }
            QuickKey::Exit => self.exit_quick_select(),
            QuickKey::Swallowed => {}
            QuickKey::NotMine => return OverlayKey::BindingsOnly,
        }
        OverlayKey::Handled(None)
    }

    /// Hint `index` was typed: copy its text, or with `shift` open it (a
    /// link, a file; a `file:line` in the editor at that line, in a
    /// split, when there is one) or paste it into the pane. Quick select
    /// ends.
    fn choose_hint(&mut self, index: usize, shift: bool, shared: &mut Shared) -> Option<Request> {
        let mode = self.overlays.quick_select.as_ref()?;
        let hint = mode.select.hints().get(index).cloned()?;
        self.exit_quick_select();
        match (shift, &hint.opens) {
            (false, _) => {
                shared.clipboard.set_text(Selection::Clipboard, &hint.text);
                shared.clipboard.set_text(Selection::Primary, &hint.text);
            }
            (true, Some(target)) => {
                let editor = Editor::of(&shared.settings.config);
                if let Some((edit, dir)) = editor_at_line(editor.as_ref(), &hint.text, target) {
                    log::debug!("quick select edits {target:?}");
                    return self.run_edit(edit, dir, shared);
                }
                log::debug!("quick select opens {target:?}");
                if let Err(e) = links::open(target) {
                    log::warn!("cannot open {target:?}: {e}");
                }
            }
            (true, None) => {
                self.paste_text(&hint.text, shared, Remember::Yes);
            }
        }
        None
    }

    /// Before a frame: end quick select when its pane lost the focus or
    /// its lines changed, else tell the pane what to draw.
    pub(super) fn update_quick_select(&mut self) {
        let Some(mode) = &self.overlays.quick_select else {
            return;
        };
        let focused = self.mux.focused_pane() == mode.pane;
        let same = self.panes.get(&mode.pane).is_some_and(|p| {
            let term = p.term().lock();
            term.lines_epoch() == mode.epoch && term.is_alt_screen() == mode.alt_screen
        });
        if !focused || !same {
            self.exit_quick_select();
            return;
        }
        let Some(mode) = &mut self.overlays.quick_select else {
            return;
        };
        if std::mem::take(&mut mode.dirty)
            && let Some(p) = self.panes.get_mut(&mode.pane)
        {
            p.render.quick_select = Some(mode.select.view());
        }
    }
}

/// `editor` opening the file `target` at the line (and column) that
/// `text`, the hint's text, ends in (`src/main.rs:12:5`), and the
/// directory to run it in: `None` for links, files without a line or
/// without an editor.
fn editor_at_line(
    editor: Option<&Editor>,
    text: &str,
    target: &Target,
) -> Option<(Edit, Option<PathBuf>)> {
    let Target::Open(path) = target else {
        return None;
    };
    let (Some(line), column) = line_suffix(text) else {
        return None;
    };
    let edit = editor?.open(path, Some(line), column);
    Some((edit, path.parent().map(Path::to_path_buf)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_on_a_file_with_a_line_opens_the_editor_there() {
        let file = Target::Open(PathBuf::from("/src/main.rs"));
        let nvim = Editor::from_command_line("nvim");
        let (edit, dir) = editor_at_line(nvim.as_ref(), "src/main.rs:12:5", &file).unwrap();
        assert_eq!(edit.argv, ["nvim", "+12", "/src/main.rs"]);
        assert!(!edit.windowed);
        assert_eq!(dir, Some(PathBuf::from("/src")));
        // No line, no editor, not a file: opened as before.
        assert!(editor_at_line(nvim.as_ref(), "src/main.rs", &file).is_none());
        assert!(editor_at_line(None, "src/main.rs:12", &file).is_none());
        let url = Target::Url("https://example.com:8080".into());
        assert!(editor_at_line(nvim.as_ref(), "https://example.com:8080", &url).is_none());
    }
}
