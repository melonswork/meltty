//! Keybinding actions: every [`Action`] goes through one table.
//!
//! [`command`] maps an action to a [`Command`] (pure, tested below);
//! [`perform`] carries the command out on a window. Commands that concern
//! the application (windows, quitting, the config file) come back as a
//! [`Request`] for `app.rs`. Actions waiting for a terminal feature that
//! does not exist yet all go through [`not_available_yet`], so they are
//! easy to find.

use std::path::PathBuf;
use std::sync::Arc;

use meltty_config::Action;
use meltty_mux::Direction;
use meltty_term::{Direction as SearchDirection, Match, RegexSearch, Scroll};

use crate::app::Shared;
use crate::clipboard::Selection;
use crate::docs::Doc;
use crate::input::typed::LineEdge;
use crate::layout::LayoutCommand;
use crate::pane::PaneId;
use crate::prompts::Jump;
use crate::window::TermWindow;

/// What an action asks of the application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Close the window the action ran in, with all its panes.
    CloseWindow,
    /// Open a new window (in the focused pane's directory, see
    /// `panes.cwd`).
    NewWindow,
    /// Quit meltty.
    Quit,
    /// Hide meltty (macOS).
    Hide,
    /// Hide the other applications (macOS).
    HideOthers,
    /// Open the settings window, or bring it to the front.
    OpenSettings,
    /// Open the settings window on its keybindings page.
    OpenKeybindings,
    /// Open the config file in an editor (created if missing).
    OpenConfigFile,
    /// Read the config file again.
    ReloadConfig,
    /// Turn secure keyboard entry on or off.
    ToggleSecureInput,
    /// Write this theme (a built-in theme or a theme file's name) to the
    /// config file as the theme in effect, and apply it.
    SaveTheme(String),
    /// Save the window the request came from as the named layout, in
    /// the config file.
    SaveLayout(String),
    /// Open the windows of this named layout, its panes without a `cwd`
    /// in this directory.
    OpenLayout {
        /// The layout's name.
        name: String,
        /// Where its panes without a `cwd` start.
        cwd: Option<PathBuf>,
    },
    /// Open the jump-to-session picker on the panes of every window.
    JumpToSession,
    /// Go to this pane: its window to the front, its tab, the pane
    /// focused.
    FocusPane(PaneId),
    /// Open the session picker on every window's panes for the one to
    /// swap the focused pane with (`swap_pane_with`).
    SwapPaneWith,
    /// Swap the focused pane of the window the request came from with
    /// this pane, in that window or another, and go to it where it is
    /// now.
    SwapPanes(PaneId),
    /// Open the session picker on every window's panes for the one to
    /// move the focused pane beside (`move_pane_to`).
    MovePaneTo,
    /// Move the active tab of the window the request came from into a new
    /// window (`move_tab_to_new_window`).
    MoveTabToNewWindow,
    /// Move the focused pane of the window the request came from beside
    /// this pane, on its long side, in that window or another, and go to
    /// it there.
    MovePaneBeside(PaneId),
    /// Move `pane` out of the window the request came from into a new
    /// window of its own, with its top-left corner at `at` (physical
    /// pixels on the desktop; `None`: where new windows go). Dropped
    /// where another window of meltty is (`pointer`, on the desktop),
    /// it goes into that one instead, beside the pane it was dropped on.
    MovePaneToNewWindow {
        /// The pane to move.
        pane: PaneId,
        /// Where the new window goes.
        at: Option<(i32, i32)>,
        /// Where the pointer was when the pane was dropped, if known.
        pointer: Option<(i32, i32)>,
    },
    /// Open find in all panes in the window, or close it: it searches
    /// the panes of every window.
    FindInAllPanes,
    /// Go to a match find in all panes found: focus its pane (its tab,
    /// its window) and, if the match is still one (the search finds
    /// those cells), select it.
    GoToMatch {
        /// The pane.
        pane: PaneId,
        /// The match and the search that found it.
        found: Option<(Match, Arc<RegexSearch>)>,
    },
}

/// Font zoom steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontStep {
    /// One step bigger.
    Increase,
    /// One step smaller.
    Decrease,
    /// The configured size.
    Reset,
}

/// What an action does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Change the window's tabs and splits.
    Layout(LayoutCommand),
    /// Write text to the focused pane (every pane while broadcasting).
    SendText(String),
    /// Go to the start or end of the line being typed in the focused
    /// pane (every pane while broadcasting), each pane's way.
    Line(LineEdge),
    /// Paste from the clipboard or the primary selection.
    Paste(Selection),
    /// Copy the selection to the clipboard.
    Copy,
    /// Copy the selection with its colours (HTML, RTF).
    CopyWithColors,
    /// Select everything.
    SelectAll,
    /// Select the output of the focused pane's last command and copy it
    /// to the clipboard (OSC 133 marks).
    SelectLastCommandOutput,
    /// Open the search bar (or select its query).
    Find,
    /// Go to the next match up (`Backward`) or down (`Forward`).
    FindNext(SearchDirection),
    /// Make the selection the search's query.
    UseSelectionForFind,
    /// Enter or leave copy mode.
    CopyMode,
    /// Start or stop quick select.
    QuickSelect,
    /// Open the focused pane's scrollback in the pager, in a new tab.
    OpenScrollback,
    /// Show a document of Help in the pager, in a new tab.
    OpenDoc(Doc),
    /// Show or close the paste history.
    PasteHistory,
    /// Forget the paste history.
    ClearPasteHistory,
    /// Ask for a name for the current tab.
    RenameTab,
    /// Ask for a name for the focused pane.
    RenamePane,
    /// Open the palette on colours for the focused pane.
    PaneColor,
    /// Watch the focused pane for activity, or stop.
    WatchActivity,
    /// Watch the focused pane for silence, or stop.
    WatchSilence,
    /// Scroll the focused pane's view.
    Scroll(Scroll),
    /// Scroll the focused pane's view to a shell prompt (OSC 133 marks).
    JumpToPrompt(Jump),
    /// Mark the focused pane's cursor line for the prompt jumps.
    SetMark,
    /// Drop the focused pane's scrollback and the screen above the cursor line.
    ClearScrollback,
    /// Soft reset (DECSTR): modes, colours and charsets, but not the text.
    ResetTerminal,
    /// Full reset, clear the scrollback and let the program redraw.
    ResetAndClear,
    /// Font zoom of the window.
    FontSize(FontStep),
    /// Enter or leave fullscreen.
    ToggleFullscreen,
    /// Minimize the window.
    Minimize,
    /// Show or hide when each line was written.
    ToggleTimestamps,
    /// Bring back the pane or tab closed last.
    UndoClose,
    /// Open or close the password manager.
    PasswordManager,
    /// Open or close the command palette.
    CommandPalette,
    /// Open or close the command palette's theme list.
    SelectTheme,
    /// Open or close the palette's list of named layouts.
    OpenLayout,
    /// Open or close the palette's field naming the layout to save the
    /// window as.
    SaveLayout,
    /// Move the focused pane into a new window.
    MovePaneToNewWindow,
    /// Open the context menu at the cursor or the selection.
    ContextMenu,
    /// Something for the application.
    App(Request),
    /// Needs a terminal feature that does not exist yet (named here).
    Unavailable(&'static str),
}

/// The command for `action`.
pub fn command(action: &Action) -> Command {
    use Command as C;
    use LayoutCommand as L;
    match action {
        Action::SplitRight => C::Layout(L::Split(Direction::Right)),
        Action::SplitDown => C::Layout(L::Split(Direction::Down)),
        Action::ClosePane => C::Layout(L::ClosePane),
        Action::NewTab => C::Layout(L::NewTab),
        Action::CloseTab => C::Layout(L::CloseTab),
        Action::CloseOtherTabs => C::Layout(L::CloseOtherTabs),
        Action::NewWindow => C::App(Request::NewWindow),
        Action::CloseWindow => C::App(Request::CloseWindow),
        Action::Quit => C::App(Request::Quit),
        Action::Hide => C::App(Request::Hide),
        Action::HideOthers => C::App(Request::HideOthers),
        Action::FocusPaneLeft => C::Layout(L::Focus(Direction::Left)),
        Action::FocusPaneRight => C::Layout(L::Focus(Direction::Right)),
        Action::FocusPaneUp => C::Layout(L::Focus(Direction::Up)),
        Action::FocusPaneDown => C::Layout(L::Focus(Direction::Down)),
        Action::NextPane => C::Layout(L::FocusNext),
        Action::PreviousPane => C::Layout(L::FocusPrevious),
        Action::ResizePaneLeft => C::Layout(L::Resize(Direction::Left)),
        Action::ResizePaneRight => C::Layout(L::Resize(Direction::Right)),
        Action::ResizePaneUp => C::Layout(L::Resize(Direction::Up)),
        Action::ResizePaneDown => C::Layout(L::Resize(Direction::Down)),
        Action::ToggleZoom => C::Layout(L::ToggleZoom),
        Action::EqualizePanes => C::Layout(L::Equalize),
        Action::SwapPaneLeft => C::Layout(L::Swap(Direction::Left)),
        Action::SwapPaneRight => C::Layout(L::Swap(Direction::Right)),
        Action::SwapPaneUp => C::Layout(L::Swap(Direction::Up)),
        Action::SwapPaneDown => C::Layout(L::Swap(Direction::Down)),
        Action::SwapPaneWith => C::App(Request::SwapPaneWith),
        Action::RotatePanes => C::Layout(L::Rotate { clockwise: true }),
        Action::RotatePanesBack => C::Layout(L::Rotate { clockwise: false }),
        Action::MovePaneToNewTab => C::Layout(L::MovePaneToNewTab),
        Action::MovePaneToNewWindow => C::MovePaneToNewWindow,
        Action::MovePaneTo => C::App(Request::MovePaneTo),
        Action::ToggleBroadcastInput => C::Layout(L::ToggleBroadcast),
        Action::ToggleBroadcastInputAllTabs => C::Layout(L::ToggleBroadcastAll),
        Action::NextTab => C::Layout(L::NextTab),
        Action::PreviousTab => C::Layout(L::PreviousTab),
        Action::GotoTab(n) => C::Layout(L::GotoTab(*n)),
        Action::MoveTabLeft => C::Layout(L::MoveTabLeft),
        Action::MoveTabRight => C::Layout(L::MoveTabRight),
        Action::MoveTabToNewWindow => C::App(Request::MoveTabToNewWindow),
        Action::Copy => C::Copy,
        Action::CopyWithColors => C::CopyWithColors,
        Action::Paste => C::Paste(Selection::Clipboard),
        Action::PasteSelection => C::Paste(Selection::Primary),
        Action::SelectAll => C::SelectAll,
        Action::ClearScrollback => C::ClearScrollback,
        Action::ResetTerminal => C::ResetTerminal,
        Action::ResetAndClear => C::ResetAndClear,
        Action::ScrollLineUp => C::Scroll(Scroll::Delta(1)),
        Action::ScrollLineDown => C::Scroll(Scroll::Delta(-1)),
        Action::ScrollPageUp => C::Scroll(Scroll::PageUp),
        Action::ScrollPageDown => C::Scroll(Scroll::PageDown),
        Action::ScrollToTop => C::Scroll(Scroll::Top),
        Action::ScrollToBottom => C::Scroll(Scroll::Bottom),
        Action::IncreaseFontSize => C::FontSize(FontStep::Increase),
        Action::DecreaseFontSize => C::FontSize(FontStep::Decrease),
        Action::ResetFontSize => C::FontSize(FontStep::Reset),
        Action::ToggleFullscreen => C::ToggleFullscreen,
        Action::Minimize => C::Minimize,
        Action::ReloadConfig => C::App(Request::ReloadConfig),
        Action::OpenSettings => C::App(Request::OpenSettings),
        Action::OpenConfigFile => C::App(Request::OpenConfigFile),
        Action::ToggleSecureInput => C::App(Request::ToggleSecureInput),
        Action::ToggleTimestamps => C::ToggleTimestamps,
        Action::UndoClose => C::UndoClose,
        Action::PasswordManager => C::PasswordManager,
        Action::CommandPalette => C::CommandPalette,
        Action::JumpToSession => C::App(Request::JumpToSession),
        Action::SelectTheme => C::SelectTheme,
        Action::OpenLayout => C::OpenLayout,
        Action::SaveLayout => C::SaveLayout,
        Action::ContextMenu => C::ContextMenu,
        Action::SendText(text) => C::SendText(text.clone()),
        Action::LineStart => C::Line(LineEdge::Start),
        Action::LineEnd => C::Line(LineEdge::End),
        Action::JumpToPreviousPrompt => C::JumpToPrompt(Jump::Previous),
        Action::JumpToNextPrompt => C::JumpToPrompt(Jump::Next),
        Action::SetMark => C::SetMark,
        Action::SelectLastCommandOutput => C::SelectLastCommandOutput,
        Action::Find => C::Find,
        Action::FindNext => C::FindNext(SearchDirection::Backward),
        Action::FindPrevious => C::FindNext(SearchDirection::Forward),
        Action::UseSelectionForFind => C::UseSelectionForFind,
        Action::FindInAllPanes => C::App(Request::FindInAllPanes),
        Action::CopyMode => C::CopyMode,
        Action::QuickSelect => C::QuickSelect,
        Action::OpenScrollback => C::OpenScrollback,
        Action::OpenReadme => C::OpenDoc(Doc::Readme),
        Action::OpenConfigReference => C::OpenDoc(Doc::Config),
        Action::OpenFeatures => C::OpenDoc(Doc::Features),
        Action::PasteHistory => C::PasteHistory,
        Action::ClearPasteHistory => C::ClearPasteHistory,
        Action::RenameTab => C::RenameTab,
        Action::RenamePane => C::RenamePane,
        Action::PaneColor => C::PaneColor,
        Action::WatchActivity => C::WatchActivity,
        Action::WatchSilence => C::WatchSilence,
    }
}

/// Perform `action` in `window`.
pub fn perform(action: &Action, window: &mut TermWindow, shared: &mut Shared) -> Option<Request> {
    let command = command(action);
    if window.ask_before(&command, shared) {
        return None;
    }
    match command {
        Command::Layout(command) => return window.run_layout(command, shared),
        Command::SendText(text) => window.write_input(text.as_bytes()),
        Command::Line(edge) => window.write_line_edge(edge),
        Command::Paste(selection) => window.paste(shared, selection),
        Command::Copy => {
            // In copy mode, as `y`: copied, and copy mode ends.
            if !window.copy_in_copy_mode(shared) {
                window.copy_selection(shared);
            }
        }
        Command::CopyWithColors => {
            window.copy_with_colors(shared);
        }
        Command::SelectAll => window.select_all(shared),
        Command::SelectLastCommandOutput => {
            window.select_last_command_output(shared);
            window.copy_last_output(shared);
        }
        Command::Find => window.find(),
        Command::FindNext(direction) => window.find_next(direction),
        Command::UseSelectionForFind => window.use_selection_for_find(),
        Command::CopyMode => window.copy_mode(),
        Command::QuickSelect => window.quick_select(shared),
        Command::OpenScrollback => window.open_scrollback(shared),
        Command::OpenDoc(doc) => return window.open_doc(doc, shared),
        Command::PasteHistory => window.paste_history(shared),
        Command::ClearPasteHistory => window.clear_paste_history(shared),
        Command::RenameTab => window.rename_tab(),
        Command::RenamePane => window.rename_pane(),
        Command::PaneColor => window.pane_color(shared),
        Command::WatchActivity => window.toggle_watch_activity(),
        Command::WatchSilence => window.toggle_watch_silence(),
        Command::Scroll(scroll) => window.scroll(scroll),
        Command::JumpToPrompt(jump) => window.jump_to_prompt(jump),
        Command::SetMark => window.update_focused(shared, |term| term.set_mark()),
        Command::ClearScrollback => window.update_focused(shared, |term| term.clear_above_cursor()),
        // DECSTR: modes, colours and charsets, but not the text.
        Command::ResetTerminal => window.update_focused(shared, |term| term.advance(b"\x1b[!p")),
        Command::ResetAndClear => window.reset_and_clear(shared),
        Command::FontSize(FontStep::Increase) => window.zoom(1.0),
        Command::FontSize(FontStep::Decrease) => window.zoom(-1.0),
        Command::FontSize(FontStep::Reset) => {
            let size = shared.settings.config.font.size;
            window.set_font_size(size);
        }
        Command::ToggleFullscreen => window.toggle_fullscreen(),
        Command::Minimize => window.minimize(),
        Command::ToggleTimestamps => window.toggle_timestamps(&shared.settings.config),
        Command::UndoClose => window.undo_close(),
        Command::PasswordManager => window.password_manager(shared),
        Command::CommandPalette => window.command_palette(shared),
        Command::SelectTheme => window.select_theme(shared),
        Command::OpenLayout => window.open_layout(shared),
        Command::SaveLayout => window.save_layout(shared),
        Command::MovePaneToNewWindow => return window.move_focused_to_new_window(),
        Command::ContextMenu => window.context_menu_at_cursor(shared),
        Command::App(request) => return Some(request),
        Command::Unavailable(needs) => not_available_yet(action, needs),
    }
    None
}

/// The one place that reports actions waiting for a terminal feature.
pub fn not_available_yet(action: &Action, needs: &str) {
    log::info!("{action}: not available yet (needs {needs} in the terminal)");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every action, the ones with arguments included.
    fn all_actions() -> Vec<Action> {
        let mut actions: Vec<Action> = Action::all_names().filter_map(Action::from_name).collect();
        actions.push(Action::GotoTab(3));
        actions.push(Action::SendText("x".into()));
        actions
    }

    #[test]
    fn only_actions_waiting_for_the_terminal_are_unavailable() {
        let waiting: [Action; 0] = [];
        let actions = all_actions();
        assert!(actions.len() > 50, "{}", actions.len());
        for action in actions {
            let unavailable = matches!(command(&action), Command::Unavailable(_));
            assert_eq!(unavailable, waiting.contains(&action), "{action}");
        }
    }

    #[test]
    fn pane_and_tab_actions_are_layout_commands() {
        let cases = [
            (Action::SplitRight, LayoutCommand::Split(Direction::Right)),
            (Action::SplitDown, LayoutCommand::Split(Direction::Down)),
            (Action::FocusPaneUp, LayoutCommand::Focus(Direction::Up)),
            (
                Action::ResizePaneLeft,
                LayoutCommand::Resize(Direction::Left),
            ),
            (Action::ToggleZoom, LayoutCommand::ToggleZoom),
            (Action::ToggleBroadcastInput, LayoutCommand::ToggleBroadcast),
            (
                Action::ToggleBroadcastInputAllTabs,
                LayoutCommand::ToggleBroadcastAll,
            ),
            (Action::SwapPaneUp, LayoutCommand::Swap(Direction::Up)),
            (
                Action::RotatePanesBack,
                LayoutCommand::Rotate { clockwise: false },
            ),
            (Action::MovePaneToNewTab, LayoutCommand::MovePaneToNewTab),
            (Action::GotoTab(4), LayoutCommand::GotoTab(4)),
            (Action::CloseTab, LayoutCommand::CloseTab),
            (Action::CloseOtherTabs, LayoutCommand::CloseOtherTabs),
        ];
        for (action, layout) in cases {
            assert_eq!(command(&action), Command::Layout(layout), "{action}");
        }
    }

    #[test]
    fn application_and_terminal_actions() {
        let cases = [
            (Action::NewWindow, Command::App(Request::NewWindow)),
            (Action::Quit, Command::App(Request::Quit)),
            (Action::Hide, Command::App(Request::Hide)),
            (Action::HideOthers, Command::App(Request::HideOthers)),
            (Action::ReloadConfig, Command::App(Request::ReloadConfig)),
            (
                Action::OpenConfigFile,
                Command::App(Request::OpenConfigFile),
            ),
            (Action::OpenSettings, Command::App(Request::OpenSettings)),
            (Action::JumpToSession, Command::App(Request::JumpToSession)),
            (Action::SwapPaneWith, Command::App(Request::SwapPaneWith)),
            (Action::MovePaneTo, Command::App(Request::MovePaneTo)),
            (
                Action::MoveTabToNewWindow,
                Command::App(Request::MoveTabToNewWindow),
            ),
            (
                Action::FindInAllPanes,
                Command::App(Request::FindInAllPanes),
            ),
            (Action::ScrollLineUp, Command::Scroll(Scroll::Delta(1))),
            (Action::ScrollPageDown, Command::Scroll(Scroll::PageDown)),
            (Action::PasteSelection, Command::Paste(Selection::Primary)),
            (Action::ResetFontSize, Command::FontSize(FontStep::Reset)),
            (Action::Copy, Command::Copy),
            (Action::CopyWithColors, Command::CopyWithColors),
            (Action::SelectAll, Command::SelectAll),
            (Action::Minimize, Command::Minimize),
            (Action::ToggleTimestamps, Command::ToggleTimestamps),
            (Action::UndoClose, Command::UndoClose),
            (Action::PasswordManager, Command::PasswordManager),
            (Action::CommandPalette, Command::CommandPalette),
            (Action::ContextMenu, Command::ContextMenu),
            (Action::SelectTheme, Command::SelectTheme),
            (Action::OpenLayout, Command::OpenLayout),
            (Action::SaveLayout, Command::SaveLayout),
            (Action::SetMark, Command::SetMark),
            (Action::Find, Command::Find),
            (Action::UseSelectionForFind, Command::UseSelectionForFind),
            (Action::CopyMode, Command::CopyMode),
            (Action::QuickSelect, Command::QuickSelect),
            (Action::OpenScrollback, Command::OpenScrollback),
            (Action::OpenReadme, Command::OpenDoc(Doc::Readme)),
            (Action::OpenConfigReference, Command::OpenDoc(Doc::Config)),
            (Action::OpenFeatures, Command::OpenDoc(Doc::Features)),
            (Action::PasteHistory, Command::PasteHistory),
            (Action::ClearPasteHistory, Command::ClearPasteHistory),
            (Action::RenameTab, Command::RenameTab),
            (Action::RenamePane, Command::RenamePane),
            (Action::PaneColor, Command::PaneColor),
            (Action::WatchActivity, Command::WatchActivity),
            (Action::WatchSilence, Command::WatchSilence),
            (Action::MovePaneToNewWindow, Command::MovePaneToNewWindow),
            (
                Action::FindNext,
                Command::FindNext(SearchDirection::Backward),
            ),
            (
                Action::FindPrevious,
                Command::FindNext(SearchDirection::Forward),
            ),
            (
                Action::SelectLastCommandOutput,
                Command::SelectLastCommandOutput,
            ),
            (
                Action::SendText("\x01".into()),
                Command::SendText("\x01".into()),
            ),
            (Action::LineStart, Command::Line(LineEdge::Start)),
            (Action::LineEnd, Command::Line(LineEdge::End)),
        ];
        for (action, expected) in cases {
            assert_eq!(command(&action), expected, "{action}");
        }
    }
}
