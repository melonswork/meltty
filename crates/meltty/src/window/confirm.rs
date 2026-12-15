//! Inline questions: a bar over the bottom of the focused pane that
//! Enter or `y` answers yes and Escape or `n` answers no, with every other
//! key swallowed while it shows. Asked before closing panes, tabs and
//! windows (or quitting) while programs run in them
//! (`window.confirm_close`), before a program reads the clipboard (see
//! `osc52.rs`) and before a paste that could run commands
//! (`terminal.confirm_paste`).

use meltty_input::PasteDanger;
use meltty_term::ClipboardRequest;
use winit::event::{ElementState, KeyEvent};
use winit::keyboard::{Key, NamedKey};

use super::TermWindow;
use crate::actions::{Command, Request};
use crate::app::Shared;
use crate::layout::LayoutCommand;
use crate::pane::PaneId;

/// A question waiting for an answer.
#[derive(Debug)]
pub(super) struct Question {
    /// The pane it is shown in (the focused one when it was asked).
    pane: PaneId,
    /// What a yes does.
    on_yes: OnYes,
}

/// What answering yes does.
#[derive(Debug)]
enum OnYes {
    /// Run a layout command (closing the focused pane or tab).
    Layout(LayoutCommand),
    /// Hand a request to the application (closing the window, quitting).
    Request(Request),
    /// Answer a clipboard read of the pane with the clipboard, and let the
    /// pane read it from now on (a no answers with nothing, and keeps
    /// answering so).
    ClipboardRead(ClipboardRequest),
    /// Paste the text after all.
    Paste(String),
}

/// What a key does while a question shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Yes,
    No,
    /// Any other key: swallowed.
    Ignore,
}

/// The answer a key gives.
fn answer(key: &Key) -> Answer {
    match key {
        Key::Named(NamedKey::Enter) => Answer::Yes,
        Key::Named(NamedKey::Escape) => Answer::No,
        Key::Character(c) if c.eq_ignore_ascii_case("y") => Answer::Yes,
        Key::Character(c) if c.eq_ignore_ascii_case("n") => Answer::No,
        _ => Answer::Ignore,
    }
}

/// "vim", "vim and ssh", "vim, ssh and 2 more".
fn program_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first, second] => format!("{first} and {second}"),
        [first, second, rest @ ..] => format!("{first}, {second} and {} more", rest.len()),
    }
}

/// The question to ask before pasting `text`, which has `danger`.
fn paste_question(text: &str, danger: PasteDanger) -> String {
    let what = match danger {
        PasteDanger::ControlCharacter => {
            "Paste text with control characters? They may act as keys".to_owned()
        }
        PasteDanger::Newline => {
            let lines = text.lines().filter(|l| !l.trim().is_empty()).count();
            match lines {
                0 | 1 => "Paste a line ending in a line break? It may run".to_owned(),
                n => format!("Paste {n} lines? They may run as commands"),
            }
        }
    };
    format!("{what}.  Enter: yes  Esc: no")
}

/// The question to ask before closing what runs `busy`: `what` is
/// "Close this pane", "Quit meltty" …
fn close_question(what: &str, busy: &[String]) -> String {
    let verb = if busy.len() == 1 { "is" } else { "are" };
    format!(
        "{what}? {} {verb} still running.  Enter: yes  Esc: no",
        program_list(busy)
    )
}

impl TermWindow {
    /// The programs that closing `panes` would end: their foreground
    /// programs that are not the shell.
    fn busy_programs(&self, panes: impl IntoIterator<Item = PaneId>) -> Vec<String> {
        panes
            .into_iter()
            .filter_map(|id| self.panes.get(&id)?.busy_program())
            .collect()
    }

    /// The programs closing this window would end.
    pub fn busy_programs_in_window(&self) -> Vec<String> {
        self.busy_programs(self.panes.keys().copied())
    }

    /// Before `command` closes a pane or tab with a program running in it
    /// (and `window.confirm_close` is on), ask first. Returns whether it
    /// asked: the command must not run now.
    pub fn ask_before(&mut self, command: &Command, shared: &Shared) -> bool {
        if !shared.settings.config.window.confirm_close {
            return false;
        }
        let (what, panes) = match command {
            Command::Layout(LayoutCommand::ClosePane) => {
                ("Close this pane", vec![self.mux.focused_pane()])
            }
            Command::Layout(LayoutCommand::CloseTab) => {
                ("Close this tab", self.mux.active_tab().panes())
            }
            _ => return false,
        };
        let busy = self.busy_programs(panes);
        if busy.is_empty() {
            return false;
        }
        let Command::Layout(layout) = command else {
            return false; // Invariant: matched above.
        };
        self.ask(close_question(what, &busy), OnYes::Layout(*layout));
        true
    }

    /// Before a middle click on the tab bar closes tab `index` with a
    /// program running in it (and `window.confirm_close` is on), show the
    /// tab and ask in it, as the `close_tab` action does. Returns whether
    /// it asked: the tab must not be closed now.
    pub(super) fn ask_before_closing_tab(&mut self, index: usize, shared: &Shared) -> bool {
        if !shared.settings.config.window.confirm_close {
            return false;
        }
        let Some(tab) = self.mux.tab(index) else {
            return false;
        };
        if self.busy_programs(tab.panes()).is_empty() {
            return false;
        }
        if index != self.mux.active() {
            if self.mux.select(index).is_err() {
                return false;
            }
            self.relayout();
        }
        self.ask_before(&Command::Layout(LayoutCommand::CloseTab), shared)
    }

    /// Before handling `request` (closing the window or quitting), ask if
    /// it would end `busy` programs and `window.confirm_close` is on.
    /// Returns whether it asked. A request the user just said yes to goes
    /// through.
    pub fn ask_before_request(
        &mut self,
        request: Request,
        busy: &[String],
        shared: &Shared,
    ) -> bool {
        if self.confirmed.take() == Some(request) {
            return false;
        }
        if !shared.settings.config.window.confirm_close || busy.is_empty() {
            return false;
        }
        let what = match request {
            Request::Quit => "Quit meltty",
            _ => "Close this window",
        };
        self.ask(close_question(what, busy), OnYes::Request(request));
        true
    }

    /// Ask before pasting `text`, which has `danger`, into the focused
    /// pane.
    pub(super) fn ask_before_paste(&mut self, text: &str, danger: PasteDanger) {
        self.ask(paste_question(text, danger), OnYes::Paste(text.to_owned()));
    }

    /// Ask whether the program in `pane` may read the clipboard.
    pub(super) fn ask_clipboard_read(&mut self, pane: PaneId, request: ClipboardRequest) {
        let text = "Let the program read the clipboard?  Enter: yes  Esc: no";
        self.ask_in(pane, text.to_owned(), OnYes::ClipboardRead(request));
    }

    /// Show a question in the focused pane, replacing one that shows.
    fn ask(&mut self, text: String, on_yes: OnYes) {
        let pane = self.mux.focused_pane();
        self.ask_in(pane, text, on_yes);
    }

    fn ask_in(&mut self, pane: PaneId, text: String, on_yes: OnYes) {
        if let Some(old) = self.clear_question() {
            self.dismiss(old);
        }
        let Some(target) = self.panes.get_mut(&pane) else {
            return;
        };
        log::info!("{pane}: asking: {text}");
        target.render.decor.banner = Some(text);
        self.question = Some(Question { pane, on_yes });
        self.window.request_redraw();
    }

    /// Take the question down (and its banner). Returns it.
    fn clear_question(&mut self) -> Option<Question> {
        let question = self.question.take()?;
        if let Some(pane) = self.panes.get_mut(&question.pane) {
            pane.render.decor.banner = None;
        }
        self.window.request_redraw();
        Some(question)
    }

    /// A key while a question shows: answers it or is swallowed. Returns
    /// a request for the application (yes to closing the window or
    /// quitting).
    pub(super) fn question_key(
        &mut self,
        event: &KeyEvent,
        shared: &mut Shared,
    ) -> Option<Request> {
        if event.state == ElementState::Released {
            self.swallowed.take(event.physical_key);
            return None;
        }
        self.swallowed.swallow(event.physical_key);
        if event.repeat {
            return None;
        }
        let yes = match answer(&event.logical_key) {
            Answer::Ignore => return None,
            Answer::Yes => true,
            Answer::No => false,
        };
        let question = self.clear_question()?;
        match question.on_yes {
            OnYes::ClipboardRead(request) => {
                self.set_clipboard_access(question.pane, yes);
                let shared = yes.then_some(shared);
                self.answer_clipboard_read(question.pane, &request, shared);
                None
            }
            _ if !yes => None,
            OnYes::Layout(command) => self.run_layout(command, shared),
            OnYes::Paste(text) => {
                self.paste_unasked(&text);
                None
            }
            OnYes::Request(request) => {
                self.confirmed = Some(request);
                Some(request)
            }
        }
    }

    /// Whether a question shows.
    pub(super) fn has_question(&self) -> bool {
        self.question.is_some()
    }

    /// A question belongs to the pane that had the focus: when that
    /// changes (a click) or the pane is gone, the question is dropped.
    pub(super) fn drop_stale_question(&mut self) {
        let Some(question) = &self.question else {
            return;
        };
        let gone = !self.panes.contains_key(&question.pane);
        if (gone || question.pane != self.mux.focused_pane())
            && let Some(question) = self.clear_question()
        {
            self.dismiss(question);
        }
    }

    /// A question taken down without an answer: a program waiting for the
    /// clipboard gets nothing (and may ask again).
    fn dismiss(&mut self, question: Question) {
        if let OnYes::ClipboardRead(request) = question.on_yes {
            self.answer_clipboard_read(question.pane, &request, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_answer_questions() {
        assert_eq!(answer(&Key::Named(NamedKey::Enter)), Answer::Yes);
        assert_eq!(answer(&Key::Character("y".into())), Answer::Yes);
        assert_eq!(answer(&Key::Character("Y".into())), Answer::Yes);
        assert_eq!(answer(&Key::Named(NamedKey::Escape)), Answer::No);
        assert_eq!(answer(&Key::Character("n".into())), Answer::No);
        assert_eq!(answer(&Key::Character("q".into())), Answer::Ignore);
        assert_eq!(answer(&Key::Named(NamedKey::Space)), Answer::Ignore);
    }

    #[test]
    fn paste_questions_say_what_could_happen() {
        assert_eq!(
            paste_question("rm -rf build\n", PasteDanger::Newline),
            "Paste a line ending in a line break? It may run.  Enter: yes  Esc: no"
        );
        assert!(
            paste_question("make\nmake install\n\n", PasteDanger::Newline)
                .starts_with("Paste 2 lines? They may run as commands.")
        );
        assert!(
            paste_question("a\x1b[31m", PasteDanger::ControlCharacter)
                .starts_with("Paste text with control characters?")
        );
    }

    #[test]
    fn questions_name_the_running_programs() {
        assert_eq!(
            close_question("Close this pane", &["vim".into()]),
            "Close this pane? vim is still running.  Enter: yes  Esc: no"
        );
        let busy: Vec<String> = ["vim", "ssh", "cargo", "top"].map(String::from).into();
        assert_eq!(program_list(&busy[..2]), "vim and ssh");
        assert_eq!(program_list(&busy), "vim, ssh and 2 more");
        assert!(close_question("Quit meltty", &busy).contains("are still running"));
    }
}
