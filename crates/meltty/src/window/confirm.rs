//! Inline questions: a bar over the bottom of the focused pane that
//! Enter or `y` answers yes and Escape or `n` answers no, with every other
//! key swallowed while it shows. Asked before closing panes, tabs and
//! windows (or quitting) while programs run in them
//! (`window.confirm_close`), before a program reads the clipboard (see
//! `osc52.rs`) and before a paste that could run commands, as
//! `terminal.confirm_paste` says.
//!
//! The bar also asks for a tab's or a pane's name (`rename_tab`,
//! `rename_pane`): typing, input method text and pastes go into it,
//! Backspace deletes, Enter sets the name and Escape keeps the old one.

use meltty_input::{Modifiers, PasteDanger};
use meltty_mux::TabId;
use meltty_term::ClipboardRequest;
use unicode_segmentation::UnicodeSegmentation;
use winit::event::{ElementState, KeyEvent};
use winit::keyboard::{Key, NamedKey};

use super::TermWindow;
use crate::actions::{Command, Request};
use crate::app::Shared;
use crate::layout::LayoutCommand;
use crate::pane::PaneId;
use crate::paste_preview::{self, PastePreview};

/// A question waiting for an answer.
#[derive(Debug)]
pub(super) struct Question {
    /// The pane it is shown in (the focused one when it was asked).
    pane: PaneId,
    /// What a yes does.
    on_yes: OnYes,
    /// The text typed so far, when the question asks for text.
    input: Option<String>,
}

impl Question {
    /// Whether the question no longer applies: its pane (which `exists`
    /// or not) is not the `focused` one. Its yes would act on whatever
    /// has the focus now (closing the focused pane or tab), not on what
    /// it asked about.
    fn is_stale(&self, focused: PaneId, exists: bool) -> bool {
        !exists || self.pane != focused
    }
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
    /// Paste the text after all, and put it in the paste history if
    /// `remember`.
    Paste { text: String, remember: bool },
    /// Give the tab the typed name.
    NameTab(TabId),
    /// Give the pane the typed name.
    NamePane(PaneId),
    /// Forget the whole paste history.
    ClearPasteHistory,
    /// Reset the focused pane's terminal and clear its scrollback.
    ResetAndClear,
}

impl OnYes {
    /// What a question for a name names.
    fn named(&self) -> &'static str {
        match self {
            OnYes::NamePane(_) => "Pane",
            _ => "Tab",
        }
    }
}

/// A key pressed while a question shows, as the question sees it: from
/// the keyboard (winit's) or from a script (`key=` steps).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pressed<'a> {
    /// Enter (yes, or set the name).
    Enter,
    /// Escape (no, or keep the old name).
    Escape,
    /// Backspace (delete the last character typed).
    Backspace,
    /// A key that types `text` (`y`, `n` or anything else).
    Char(&'a str),
    /// Any other key.
    Other,
}

impl<'a> Pressed<'a> {
    /// The key winit reports.
    fn from_winit(key: &'a Key) -> Pressed<'a> {
        match key {
            Key::Named(NamedKey::Enter) => Pressed::Enter,
            Key::Named(NamedKey::Escape) => Pressed::Escape,
            Key::Named(NamedKey::Backspace) => Pressed::Backspace,
            Key::Character(c) => Pressed::Char(c.as_str()),
            _ => Pressed::Other,
        }
    }

    /// The key of a simulated key event; `buf` holds its character.
    pub(super) fn from_input(key: &meltty_input::Key, buf: &'a mut [u8; 4]) -> Pressed<'a> {
        use meltty_input::{Key as K, NamedKey as N};
        match key {
            K::Named(N::Enter) => Pressed::Enter,
            K::Named(N::Escape) => Pressed::Escape,
            K::Named(N::Backspace) => Pressed::Backspace,
            K::Char(c) => Pressed::Char(c.encode_utf8(buf)),
            K::Named(_) => Pressed::Other,
        }
    }
}

/// A key press for a question: the key, the text it types, whether it
/// repeats and whether Ctrl or Cmd (Super) is held (a shortcut, which
/// types nothing).
#[derive(Debug, Clone, Copy)]
pub(super) struct QuestionKey<'a> {
    pub(super) key: Pressed<'a>,
    pub(super) text: Option<&'a str>,
    pub(super) repeat: bool,
    pub(super) shortcut: bool,
}

impl QuestionKey<'_> {
    /// Whether `mods` make a key a shortcut.
    pub(super) fn is_shortcut(mods: Modifiers) -> bool {
        mods.intersects(Modifiers::CTRL | Modifiers::SUPER)
    }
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
fn answer(key: Pressed<'_>) -> Answer {
    match key {
        Pressed::Enter => Answer::Yes,
        Pressed::Escape => Answer::No,
        Pressed::Char(c) if c.eq_ignore_ascii_case("y") => Answer::Yes,
        Pressed::Char(c) if c.eq_ignore_ascii_case("n") => Answer::No,
        _ => Answer::Ignore,
    }
}

/// Longest text typed in the bar (a tab name), in characters.
const MAX_INPUT: usize = 128;

/// What a key does to the text typed in the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edit {
    /// Enter: use the text.
    Done,
    /// Escape: drop it.
    Cancel,
    /// The text changed.
    Edited,
    /// Nothing (swallowed).
    Ignored,
}

/// Apply `key`, which types `text`, to `input`. A `shortcut` (Ctrl or
/// Cmd held) types nothing.
fn edit_input(input: &mut String, key: Pressed<'_>, text: Option<&str>, shortcut: bool) -> Edit {
    match key {
        Pressed::Enter => Edit::Done,
        Pressed::Escape => Edit::Cancel,
        Pressed::Backspace => match input.grapheme_indices(true).next_back() {
            Some((at, _)) => {
                input.truncate(at);
                Edit::Edited
            }
            None => Edit::Ignored,
        },
        _ if shortcut => Edit::Ignored,
        _ => insert_input(input, text.unwrap_or_default()),
    }
}

/// Add `text` to `input`, without control characters and up to
/// [`MAX_INPUT`] characters.
fn insert_input(input: &mut String, text: &str) -> Edit {
    let room = MAX_INPUT.saturating_sub(input.chars().count());
    let before = input.len();
    input.extend(text.chars().filter(|c| !c.is_control()).take(room));
    if input.len() == before {
        Edit::Ignored
    } else {
        Edit::Edited
    }
}

/// The bar asking for a tab's name, with `input` typed so far.
fn name_prompt(named: &str, input: &str) -> String {
    format!("{named} name: {input}_  Enter: set  Esc: cancel")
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

/// The panes a paste goes to: the focused one, or every pane of the tab
/// while input is broadcast.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Receivers {
    /// How many.
    pub(super) panes: usize,
    /// Whether every one's program turned on bracketed paste: it decides
    /// what a line break does, and control characters are removed. One
    /// without it is enough for a paste to run commands.
    pub(super) bracketed: bool,
}

impl Receivers {
    /// The receivers whose programs turned bracketed paste on or not, as
    /// `bracketed` says for each; `None` without any.
    pub(super) fn of(bracketed: impl IntoIterator<Item = bool>) -> Option<Receivers> {
        let mut receivers = Receivers {
            panes: 0,
            bracketed: true,
        };
        for on in bracketed {
            receivers.panes += 1;
            receivers.bracketed &= on;
        }
        (receivers.panes > 0).then_some(receivers)
    }
}

/// The question to ask before pasting `text`, which has `danger`, into
/// `to`.
fn paste_question(text: &str, danger: PasteDanger, to: Receivers) -> String {
    let into = match to.panes {
        0 | 1 => String::new(),
        n => format!(" into {n} panes"),
    };
    let what = match danger {
        PasteDanger::ControlCharacter => {
            format!("Paste text with control characters{into}? They may act as keys.")
        }
        PasteDanger::Newline => {
            // Counted as the preview under the question counts them.
            let lines = paste_preview::count_lines(text);
            let n = paste_preview::grouped(lines);
            match (lines, to.bracketed) {
                (0 | 1, false) => format!("Paste a line ending in a line break{into}? It may run."),
                (_, false) => format!("Paste {n} lines{into}? They may run as commands."),
                (0 | 1, true) => format!("Paste a line ending in a line break{into}?"),
                (_, true) => format!("Paste {n} lines{into}?"),
            }
        }
    };
    format!("{what}  Enter: yes  Esc: no")
}

/// The question to ask before resetting a terminal and clearing its
/// scrollback (`reset_and_clear`).
const RESET_AND_CLEAR_QUESTION: &str =
    "Reset the terminal and clear its scrollback? It cannot be undone.  Enter: yes  Esc: no";

/// The question to ask before forgetting the `texts` of the paste history.
fn clear_history_question(texts: usize) -> String {
    let what = match texts {
        1 => "the text".to_owned(),
        n => format!("all {n} texts"),
    };
    format!("Forget {what} of the paste history? It cannot be undone.  Enter: yes  Esc: no")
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
    ///
    /// What cannot be undone asks first too: clearing the paste history
    /// (kept in memory only) and resetting a terminal with its scrollback.
    pub fn ask_before(&mut self, command: &Command, shared: &Shared) -> bool {
        match command {
            Command::ClearPasteHistory => return self.ask_before_clearing_history(shared),
            Command::ResetAndClear => {
                self.ask(RESET_AND_CLEAR_QUESTION.into(), OnYes::ResetAndClear);
                return true;
            }
            _ => {}
        }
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
            Command::Layout(LayoutCommand::CloseOtherTabs) => (
                "Close the other tabs",
                crate::layout::other_tabs(&self.mux).concat(),
            ),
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

    /// Before the paste history is forgotten, ask, unless it is empty.
    /// Returns whether it asked: it must not be cleared now.
    pub(super) fn ask_before_clearing_history(&mut self, shared: &Shared) -> bool {
        let texts = shared.clipboard.history().len();
        if texts == 0 {
            return false;
        }
        self.ask(clear_history_question(texts), OnYes::ClearPasteHistory);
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
        if self.confirmed.take().as_ref() == Some(&request) {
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

    /// Ask in the focused pane before pasting `text`, which has `danger`,
    /// into `to`. A yes puts it in the paste history if `remember`.
    pub(super) fn ask_before_paste(
        &mut self,
        text: &str,
        danger: PasteDanger,
        to: Receivers,
        remember: bool,
    ) {
        let question = paste_question(text, danger, to);
        let on_yes = OnYes::Paste {
            text: text.to_owned(),
            remember,
        };
        self.ask(question, on_yes);
        let Some(question) = &self.question else {
            return;
        };
        if let Some(pane) = self.panes.get_mut(&question.pane) {
            pane.render.decor.paste_preview = Some(PastePreview::new(text));
        }
    }

    /// Ask whether the program in `pane` may read the clipboard.
    pub(super) fn ask_clipboard_read(&mut self, pane: PaneId, request: ClipboardRequest) {
        let text = "Let the program read the clipboard?  Enter: yes  Esc: no";
        self.ask_in(pane, text.to_owned(), OnYes::ClipboardRead(request), None);
    }

    /// Ask for a name for the current tab (`rename_tab`), starting with
    /// the name it has.
    pub fn rename_tab(&mut self) {
        let tab = self.mux.active_tab().id();
        let input = self.tab_bar.name(tab).unwrap_or_default().to_owned();
        let pane = self.mux.focused_pane();
        let prompt = name_prompt("Tab", &input);
        self.ask_in(pane, prompt, OnYes::NameTab(tab), Some(input));
    }

    /// Ask for a name for the focused pane (`rename_pane`), starting with
    /// the name it has.
    pub fn rename_pane(&mut self) {
        let pane = self.mux.focused_pane();
        let input = self
            .panes
            .get(&pane)
            .and_then(|p| p.chrome.name.clone())
            .unwrap_or_default();
        let prompt = name_prompt("Pane", &input);
        self.ask_in(pane, prompt, OnYes::NamePane(pane), Some(input));
    }

    /// Whether the question asks for text: typing goes into it.
    pub(super) fn question_takes_text(&self) -> bool {
        self.question.as_ref().is_some_and(|q| q.input.is_some())
    }

    /// Type `text` (input method text, a paste) into the question.
    /// Returns whether it asks for text.
    pub(super) fn question_text(&mut self, text: &str) -> bool {
        let Some(input) = self.question.as_mut().and_then(|q| q.input.as_mut()) else {
            return false;
        };
        if insert_input(input, text) == Edit::Edited {
            self.show_input();
        }
        true
    }

    /// Show the text typed so far in the question's bar.
    fn show_input(&mut self) {
        let Some(question) = &self.question else {
            return;
        };
        let Some(input) = &question.input else {
            return;
        };
        let named = question.on_yes.named();
        if let Some(pane) = self.panes.get_mut(&question.pane) {
            pane.render.decor.banner = Some(name_prompt(named, input));
        }
        self.window.request_redraw();
    }

    /// Show a question in the focused pane, replacing one that shows.
    fn ask(&mut self, text: String, on_yes: OnYes) {
        let pane = self.mux.focused_pane();
        self.ask_in(pane, text, on_yes, None);
    }

    fn ask_in(&mut self, pane: PaneId, text: String, on_yes: OnYes, input: Option<String>) {
        if let Some(old) = self.clear_question() {
            self.dismiss(old);
        }
        self.hide_notice();
        let Some(target) = self.panes.get_mut(&pane) else {
            return;
        };
        log::info!("{pane}: asking: {text}");
        target.render.decor.banner = Some(text);
        self.question = Some(Question {
            pane,
            on_yes,
            input,
        });
        self.window.request_redraw();
    }

    /// Take the question down (and its banner). Returns it.
    fn clear_question(&mut self) -> Option<Question> {
        let question = self.question.take()?;
        if let Some(pane) = self.panes.get_mut(&question.pane) {
            pane.render.decor.banner = None;
            pane.render.decor.paste_preview = None;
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
        let mods = self.modifiers.state();
        let key = QuestionKey {
            key: Pressed::from_winit(&event.logical_key),
            text: event.text.as_deref(),
            repeat: event.repeat,
            shortcut: mods.control_key() || mods.super_key(),
        };
        self.answer_question(key, shared)
    }

    /// A key press for the question: answers it, edits the text typed,
    /// or is swallowed.
    pub(super) fn answer_question(
        &mut self,
        key: QuestionKey<'_>,
        shared: &mut Shared,
    ) -> Option<Request> {
        let QuestionKey {
            key,
            text,
            repeat,
            shortcut,
        } = key;
        let yes = if let Some(input) = self.question.as_mut().and_then(|q| q.input.as_mut()) {
            match edit_input(input, key, text, shortcut) {
                Edit::Done | Edit::Cancel if repeat => return None,
                Edit::Done => true,
                Edit::Cancel => false,
                Edit::Edited => {
                    self.show_input();
                    return None;
                }
                Edit::Ignored => return None,
            }
        } else {
            if repeat {
                return None;
            }
            match answer(key) {
                Answer::Ignore => return None,
                Answer::Yes => true,
                Answer::No => false,
            }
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
            OnYes::Paste { text, remember } => {
                self.paste_unasked(&text, remember, shared);
                None
            }
            OnYes::NameTab(tab) => {
                self.tab_bar
                    .set_name(tab, question.input.as_deref().unwrap_or_default());
                self.layout_changed = true;
                self.update_title();
                self.window.request_redraw();
                None
            }
            OnYes::NamePane(pane) => {
                if let Some(pane) = self.panes.get_mut(&pane) {
                    pane.chrome
                        .set_name(question.input.as_deref().unwrap_or_default());
                }
                self.layout_changed = true;
                self.update_title();
                self.window.request_redraw();
                None
            }
            OnYes::Request(request) => {
                self.confirmed = Some(request.clone());
                Some(request)
            }
            OnYes::ClearPasteHistory => {
                self.clear_paste_history(shared);
                None
            }
            OnYes::ResetAndClear => {
                self.reset_and_clear(shared);
                None
            }
        }
    }

    /// Whether a question shows.
    pub(super) fn has_question(&self) -> bool {
        self.question.is_some()
    }

    /// A question belongs to the pane that had the focus: when that
    /// changes (a click, the pane's program exiting) or the pane is gone,
    /// the question is dropped.
    pub(super) fn drop_stale_question(&mut self) {
        let Some(question) = &self.question else {
            return;
        };
        let exists = self.panes.contains_key(&question.pane);
        if question.is_stale(self.mux.focused_pane(), exists)
            && let Some(question) = self.clear_question()
        {
            self.dismiss(question);
        }
    }

    /// Take the question in `pane`'s banner down, unanswered, if one
    /// shows there.
    pub(super) fn drop_question_in(&mut self, pane: PaneId) {
        if self.question.as_ref().is_some_and(|q| q.pane == pane)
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
        let key = |k: Key| answer(Pressed::from_winit(&k));
        assert_eq!(key(Key::Named(NamedKey::Enter)), Answer::Yes);
        assert_eq!(key(Key::Character("y".into())), Answer::Yes);
        assert_eq!(key(Key::Character("Y".into())), Answer::Yes);
        assert_eq!(key(Key::Named(NamedKey::Escape)), Answer::No);
        assert_eq!(key(Key::Character("n".into())), Answer::No);
        assert_eq!(key(Key::Character("q".into())), Answer::Ignore);
        assert_eq!(key(Key::Named(NamedKey::Space)), Answer::Ignore);
    }

    #[test]
    fn scripted_keys_answer_questions_as_real_ones() {
        use meltty_input::{Key as K, NamedKey as N};
        let mut buf = [0; 4];
        let mut key = |k: K| answer(Pressed::from_input(&k, &mut buf));
        assert_eq!(key(K::Named(N::Enter)), Answer::Yes);
        assert_eq!(key(K::Char('y')), Answer::Yes);
        assert_eq!(key(K::Named(N::Escape)), Answer::No);
        assert_eq!(key(K::Char('n')), Answer::No);
        assert_eq!(key(K::Named(N::Tab)), Answer::Ignore);
        let mut input = String::from("ab");
        let mut buf = [0; 4];
        let backspace = Pressed::from_input(&K::Named(N::Backspace), &mut buf);
        assert_eq!(edit_input(&mut input, backspace, None, false), Edit::Edited);
        assert_eq!(input, "a");
        let mut buf = [0; 4];
        let enter = Pressed::from_input(&K::Named(N::Enter), &mut buf);
        assert_eq!(edit_input(&mut input, enter, None, false), Edit::Done);
        assert!(QuestionKey::is_shortcut(Modifiers::SUPER));
        assert!(QuestionKey::is_shortcut(Modifiers::CTRL | Modifiers::SHIFT));
        assert!(!QuestionKey::is_shortcut(Modifiers::SHIFT));
    }

    #[test]
    fn typing_a_tab_name() {
        let mut input = String::from("ab");
        let typed = |c: &'static str| Pressed::Char(c);
        let named = |k: NamedKey| match k {
            NamedKey::Enter => Pressed::Enter,
            NamedKey::Escape => Pressed::Escape,
            NamedKey::Backspace => Pressed::Backspace,
            _ => Pressed::Other,
        };
        assert_eq!(
            edit_input(&mut input, typed("é"), Some("é"), false),
            Edit::Edited
        );
        assert_eq!(input, "abé");
        assert_eq!(
            edit_input(&mut input, typed("v"), Some("v"), true),
            Edit::Ignored,
            "cmd+v types nothing"
        );
        let backspace = named(NamedKey::Backspace);
        assert_eq!(edit_input(&mut input, backspace, None, false), Edit::Edited);
        assert_eq!(input, "ab");
        assert_eq!(
            edit_input(&mut input, named(NamedKey::Tab), Some("\t"), false),
            Edit::Ignored,
            "no control characters"
        );
        let enter = named(NamedKey::Enter);
        assert_eq!(edit_input(&mut input, enter, Some("\r"), false), Edit::Done);
        let escape = named(NamedKey::Escape);
        assert_eq!(edit_input(&mut input, escape, None, false), Edit::Cancel);
        let mut empty = String::new();
        assert_eq!(
            edit_input(&mut empty, backspace, None, false),
            Edit::Ignored
        );
        // A family emoji is one grapheme: one Backspace deletes it.
        let mut family = String::from("x\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}");
        edit_input(&mut family, backspace, None, false);
        assert_eq!(family, "x");
    }

    #[test]
    fn tab_names_are_capped() {
        let mut input = String::new();
        assert_eq!(insert_input(&mut input, &"x".repeat(500)), Edit::Edited);
        assert_eq!(input.len(), MAX_INPUT);
        assert_eq!(insert_input(&mut input, "y"), Edit::Ignored);
        assert_eq!(
            name_prompt("Tab", "build"),
            "Tab name: build_  Enter: set  Esc: cancel"
        );
        assert_eq!(OnYes::NamePane(PaneId::next()).named(), "Pane");
    }

    #[test]
    fn what_cannot_be_undone_says_so() {
        assert_eq!(
            clear_history_question(1),
            "Forget the text of the paste history? It cannot be undone.  Enter: yes  Esc: no"
        );
        assert!(
            clear_history_question(20).starts_with("Forget all 20 texts of the paste history?")
        );
        assert!(RESET_AND_CLEAR_QUESTION.contains("cannot be undone"));
    }

    #[test]
    fn paste_questions_say_what_could_happen() {
        let shell = Receivers::of([false]).unwrap();
        assert_eq!(
            paste_question("rm -rf build\n", PasteDanger::Newline, shell),
            "Paste a line ending in a line break? It may run.  Enter: yes  Esc: no"
        );
        assert!(
            paste_question("make\nmake install\n\n", PasteDanger::Newline, shell)
                .starts_with("Paste 2 lines? They may run as commands.")
        );
        // Lines as the preview counts them: CR breaks too, blank ones not.
        assert!(
            paste_question("make\r\rmake install\r", PasteDanger::Newline, shell)
                .starts_with("Paste 2 lines?")
        );
        assert!(
            paste_question(&"ls\n".repeat(1500), PasteDanger::Newline, shell)
                .starts_with("Paste 1,500 lines?")
        );
        assert!(
            paste_question("a\x1b[31m", PasteDanger::ControlCharacter, shell)
                .starts_with("Paste text with control characters?")
        );
        // With bracketed paste (confirm_paste = "always") the program
        // decides what a line break does.
        let editor = Receivers::of([true]).unwrap();
        assert_eq!(
            paste_question("make\nmake install\n", PasteDanger::Newline, editor),
            "Paste 2 lines?  Enter: yes  Esc: no"
        );
    }

    #[test]
    fn a_broadcast_paste_asks_for_every_pane_it_goes_to() {
        assert_eq!(Receivers::of([]), None);
        // One pane without bracketed paste runs what the others would
        // not: the paste is as risky as there.
        let mixed = Receivers::of([true, false, true]).unwrap();
        assert_eq!((mixed.panes, mixed.bracketed), (3, false));
        let all = Receivers::of([true, true]).unwrap();
        assert_eq!((all.panes, all.bracketed), (2, true));
        let auto = meltty_config::ConfirmPaste::Auto;
        assert_eq!(auto.danger("ls\n", all.bracketed), None);
        assert_eq!(
            auto.danger("ls\n", mixed.bracketed),
            Some(PasteDanger::Newline)
        );
        assert_eq!(
            paste_question("make\nmake test\n", PasteDanger::Newline, mixed),
            "Paste 2 lines into 3 panes? They may run as commands.  Enter: yes  Esc: no"
        );
        assert!(
            paste_question("\x03", PasteDanger::ControlCharacter, mixed)
                .starts_with("Paste text with control characters into 3 panes?")
        );
        assert_eq!(
            paste_question("ls\n", PasteDanger::Newline, all),
            "Paste a line ending in a line break into 2 panes?  Enter: yes  Esc: no"
        );
    }

    #[test]
    fn questions_go_stale_with_their_pane() {
        let (a, b) = (PaneId::next(), PaneId::next());
        let question = Question {
            pane: a,
            on_yes: OnYes::Layout(LayoutCommand::ClosePane),
            input: None,
        };
        assert!(!question.is_stale(a, true));
        // Its pane exited: another pane got the focus.
        assert!(question.is_stale(b, true));
        assert!(question.is_stale(a, false));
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
