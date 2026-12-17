//! Actions a keybinding can trigger.
//!
//! In TOML an action is a snake_case string (`"split_right"`) or, for the
//! actions that take an argument, a one-key inline table
//! (`{ goto_tab = 3 }`, `{ send_text = "\u001bb" }`).
//!
//! Every action also has a title for people ("Split Pane Right"), shown
//! in the command palette with its search keywords, next to its name and
//! description in the table below.

use std::fmt;

use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde::{Deserialize, Serialize, Serializer};

use crate::util::{did_you_mean, toml_string};

macro_rules! actions {
    ($(
        $variant:ident = $name:literal : $desc:literal
            => $title:literal $([ $($keyword:literal),* $(,)? ])?
    ),* $(,)?) => {
        /// Something a keybinding can do.
        ///
        /// The binary dispatches these; this crate only names and parses
        /// them. Names are stable: they appear in user config files.
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Action {
            $(
                #[doc = $desc]
                $variant,
            )*
            /// Go to tab N, counting from 1 (`{ goto_tab = 3 }`). A number
            /// past the last tab does nothing.
            GotoTab(u16),
            /// Write text to the focused pane as if typed (bracketed paste
            /// is not applied): `{ send_text = "\u001bb" }`.
            SendText(String),
        }

        /// `(name, action, description)` for every action without an
        /// argument, in documentation order.
        pub(crate) const SIMPLE_ACTIONS: &[(&str, Action, &str)] = &[
            $( ($name, Action::$variant, $desc), )*
        ];

        impl Action {
            /// The action's config name (`"split_right"`, `"goto_tab"`).
            pub fn name(&self) -> &'static str {
                match self {
                    $( Action::$variant => $name, )*
                    Action::GotoTab(_) => GOTO_TAB,
                    Action::SendText(_) => SEND_TEXT,
                }
            }

            /// One-line description for documentation and help.
            pub fn description(&self) -> &'static str {
                match self {
                    $( Action::$variant => $desc, )*
                    Action::GotoTab(_) => "Go to tab N, counting from 1",
                    Action::SendText(_) => "Write text to the focused pane as if typed",
                }
            }

            /// The action's title for people, in title case, as the
            /// command palette lists it (`"Split Pane Right"`).
            pub fn title(&self) -> &'static str {
                match self {
                    $( Action::$variant => $title, )*
                    Action::GotoTab(_) => "Go to Tab",
                    Action::SendText(_) => "Send Text",
                }
            }

            /// Other words people may search for the action by, in lower
            /// case (`"vertical"` for `split_right`); often none.
            pub fn keywords(&self) -> &'static [&'static str] {
                match self {
                    $( Action::$variant => &[ $($($keyword),*)? ], )*
                    Action::GotoTab(_) | Action::SendText(_) => &[],
                }
            }
        }
    };
}

const GOTO_TAB: &str = "goto_tab";
const SEND_TEXT: &str = "send_text";

actions! {
    SplitRight = "split_right": "Split the focused pane, new pane on the right"
        => "Split Pane Right" ["vertical", "side by side", "new pane"],
    SplitDown = "split_down": "Split the focused pane, new pane below"
        => "Split Pane Down" ["horizontal", "below", "new pane"],
    ClosePane = "close_pane": "Close the focused pane (its tab and window when it is the last one)"
        => "Close Pane" ["kill", "exit"],
    NewTab = "new_tab": "Open a new tab"
        => "New Tab",
    CloseTab = "close_tab": "Close the current tab and all its panes"
        => "Close Tab",
    CloseOtherTabs = "close_other_tabs": "Close every tab of the window but the current one; undo_close brings them back one by one"
        => "Close Other Tabs" ["tabs", "keep", "only", "others"],
    NewWindow = "new_window": "Open a new window"
        => "New Window",
    OpenLayout = "open_layout": "Pick a named layout ([layouts] in the config file) from a list and open its windows"
        => "Open Layout…" ["arrangement", "workspace", "windows", "restore", "terminator"],
    SaveLayout = "save_layout": "Save the current window's tabs, splits, directories and programs as a named layout in the config file"
        => "Save Layout As…" ["arrangement", "workspace", "store", "remember", "terminator"],
    CloseWindow = "close_window": "Close the current window and all its tabs"
        => "Close Window",
    Quit = "quit": "Quit meltty"
        => "Quit meltty" ["exit"],
    Hide = "hide": "Hide meltty's windows until it is activated again (macOS)"
        => "Hide meltty",
    HideOthers = "hide_others": "Hide the other applications (macOS)"
        => "Hide Other Applications",
    FocusPaneLeft = "focus_pane_left": "Focus the pane to the left"
        => "Focus Pane Left" ["go to", "select", "move"],
    FocusPaneRight = "focus_pane_right": "Focus the pane to the right"
        => "Focus Pane Right" ["go to", "select", "move"],
    FocusPaneUp = "focus_pane_up": "Focus the pane above"
        => "Focus Pane Above" ["go to", "select", "move", "up"],
    FocusPaneDown = "focus_pane_down": "Focus the pane below"
        => "Focus Pane Below" ["go to", "select", "move", "down"],
    NextPane = "next_pane": "Focus the next pane in the tab"
        => "Next Pane" ["focus"],
    PreviousPane = "previous_pane": "Focus the previous pane in the tab"
        => "Previous Pane" ["focus"],
    ResizePaneLeft = "resize_pane_left": "Move the focused pane's nearest vertical divider left"
        => "Resize Pane Left" ["divider", "shrink", "grow"],
    ResizePaneRight = "resize_pane_right": "Move the focused pane's nearest vertical divider right"
        => "Resize Pane Right" ["divider", "shrink", "grow"],
    ResizePaneUp = "resize_pane_up": "Move the focused pane's nearest horizontal divider up"
        => "Resize Pane Up" ["divider", "shrink", "grow"],
    ResizePaneDown = "resize_pane_down": "Move the focused pane's nearest horizontal divider down"
        => "Resize Pane Down" ["divider", "shrink", "grow"],
    ToggleZoom = "toggle_zoom": "Maximize the focused pane within its tab, or restore the layout"
        => "Toggle Pane Zoom" ["maximize", "unzoom", "restore"],
    EqualizePanes = "equalize_panes": "Give all panes in the tab equal space"
        => "Equalize Panes" ["balance", "even", "same size"],
    SwapPaneLeft = "swap_pane_left": "Swap the focused pane with the pane to the left"
        => "Swap Pane Left" ["move", "exchange", "reorder"],
    SwapPaneRight = "swap_pane_right": "Swap the focused pane with the pane to the right"
        => "Swap Pane Right" ["move", "exchange", "reorder"],
    SwapPaneUp = "swap_pane_up": "Swap the focused pane with the pane above"
        => "Swap Pane Up" ["move", "exchange", "reorder", "above"],
    SwapPaneDown = "swap_pane_down": "Swap the focused pane with the pane below"
        => "Swap Pane Down" ["move", "exchange", "reorder", "below"],
    SwapPaneWith = "swap_pane_with": "Swap the focused pane with one picked from a list of every window's panes (the focus moves with it)"
        => "Swap Pane With…" ["move", "exchange", "reorder", "pick", "choose"],
    RotatePanes = "rotate_panes": "Turn the tab's layout a quarter turn clockwise: panes side by side end up stacked (Terminator's rotate)"
        => "Rotate Panes Clockwise" ["turn", "layout", "arrangement"],
    RotatePanesBack = "rotate_panes_back": "Turn the tab's layout a quarter turn counterclockwise"
        => "Rotate Panes Counterclockwise" ["turn", "layout", "arrangement", "anticlockwise"],
    MovePaneToNewTab = "move_pane_to_new_tab": "Move the focused pane into a new tab of its own, right of the current one"
        => "Move Pane to New Tab" ["break out", "detach", "tear off"],
    MovePaneToNewWindow = "move_pane_to_new_window": "Move the focused pane into a new window of its own"
        => "Move Pane to New Window" ["break out", "detach", "tear off"],
    MovePaneTo = "move_pane_to": "Move the focused pane beside one picked from a list of every window's panes, splitting that pane the long way (a window left without panes closes)"
        => "Move Pane To…" ["beside", "join", "next to", "pick", "choose", "window"],
    NextTab = "next_tab": "Go to the next tab"
        => "Next Tab",
    PreviousTab = "previous_tab": "Go to the previous tab"
        => "Previous Tab",
    MoveTabLeft = "move_tab_left": "Move the current tab one position left"
        => "Move Tab Left" ["reorder"],
    MoveTabRight = "move_tab_right": "Move the current tab one position right"
        => "Move Tab Right" ["reorder"],
    MoveTabToNewWindow = "move_tab_to_new_window": "Move the current tab into a new window of its own, with its splits; its panes keep running"
        => "Move Tab to New Window" ["tear off", "detach", "break out"],
    RenameTab = "rename_tab": "Name the current tab (an empty name goes back to the automatic title)"
        => "Rename Tab" ["name", "title", "label"],
    RenamePane = "rename_pane": "Name the focused pane, shown in its title bar and in the tab and window titles while it has the focus (an empty name goes back to its program's title)"
        => "Rename Pane" ["name", "title", "label"],
    PaneColor = "pane_color": "Pick a colour for the focused pane from a list: its title bar or handle has it, and its tab while it has the focus"
        => "Set Pane Colour…" ["colour", "color", "tint", "red", "terminator"],
    LineStart = "line_start": "Go to the start of the line being typed: Ctrl-A at a shell (the primary screen), the Home key in full-screen programs (the alternate screen)"
        => "Move to Start of Line" ["home", "beginning", "cursor", "readline"],
    LineEnd = "line_end": "Go to the end of the line being typed: Ctrl-E at a shell (the primary screen), the End key in full-screen programs (the alternate screen)"
        => "Move to End of Line" ["end", "cursor", "readline"],
    Copy = "copy": "Copy the selection to the clipboard"
        => "Copy" ["clipboard"],
    CopyWithColors = "copy_with_colors": "Copy the selection with its colours and styles (HTML and RTF on macOS, HTML on Linux)"
        => "Copy with Colours" ["clipboard", "html", "rtf", "styles", "formatted"],
    Paste = "paste": "Paste from the clipboard"
        => "Paste" ["clipboard"],
    PasteSelection = "paste_selection": "Paste the primary selection (Linux; the clipboard elsewhere)"
        => "Paste Primary Selection" ["middle click"],
    PasteHistory = "paste_history": "Choose a recently copied or pasted text to paste"
        => "Paste from History" ["clipboard", "recent"],
    ClearPasteHistory = "clear_paste_history": "Forget every recently copied or pasted text"
        => "Clear Paste History" ["clipboard", "recent", "forget", "delete"],
    SelectAll = "select_all": "Select the whole scrollback and screen"
        => "Select All",
    Find = "find": "Open the search bar"
        => "Find" ["search"],
    FindNext = "find_next": "Go to the next search match"
        => "Find Next" ["search", "match"],
    FindPrevious = "find_previous": "Go to the previous search match"
        => "Find Previous" ["search", "match"],
    UseSelectionForFind = "use_selection_for_find": "Make the selection's first line the search bar's query (and find in all panes' while it is open), for find_next and find_previous (iTerm2's Use Selection for Find)"
        => "Use Selection for Find" ["search", "query", "find next", "selected"],
    FindInAllPanes = "find_in_all_panes": "Search every pane of this tab, or of every tab, and go to a match"
        => "Find in All Panes" ["search", "global", "everywhere", "tabs"],
    ClearScrollback = "clear_scrollback": "Clear the scrollback and the screen above the cursor line"
        => "Clear Scrollback" ["clear screen", "history", "cls"],
    OpenScrollback = "open_scrollback": "Open the scrollback and screen of the pane in terminal.scrollback_pager (less) in a new tab, at the end"
        => "Open Scrollback in Pager" ["less", "pager", "editor", "history", "output", "show scrollback"],
    ResetTerminal = "reset_terminal": "Reset terminal state (modes, colours, charsets), keep the text"
        => "Reset Terminal",
    ResetAndClear = "reset_and_clear": "Reset terminal state and clear the screen and scrollback"
        => "Reset and Clear Terminal" ["clear screen", "scrollback"],
    ScrollLineUp = "scroll_line_up": "Scroll the view up one line"
        => "Scroll Up One Line",
    ScrollLineDown = "scroll_line_down": "Scroll the view down one line"
        => "Scroll Down One Line",
    ScrollPageUp = "scroll_page_up": "Scroll the view up one page"
        => "Scroll Up One Page",
    ScrollPageDown = "scroll_page_down": "Scroll the view down one page"
        => "Scroll Down One Page",
    ScrollToTop = "scroll_to_top": "Scroll to the start of the scrollback"
        => "Scroll to Top" ["start", "beginning", "scrollback"],
    ScrollToBottom = "scroll_to_bottom": "Scroll to the bottom (live output)"
        => "Scroll to Bottom" ["end", "live output"],
    JumpToPreviousPrompt = "jump_to_previous_prompt": "Scroll to the previous shell prompt or mark (OSC 133, OSC 1337 SetMark)"
        => "Jump to Previous Prompt" ["mark", "command"],
    JumpToNextPrompt = "jump_to_next_prompt": "Scroll to the next shell prompt or mark (OSC 133, OSC 1337 SetMark)"
        => "Jump to Next Prompt" ["mark", "command"],
    SetMark = "set_mark": "Mark the cursor's line; the prompt jumps stop there (iTerm2's Set Mark)"
        => "Set Mark" ["bookmark"],
    SelectLastCommandOutput = "select_last_command_output": "Select the output of the last command and copy it to the clipboard (OSC 133 marks)"
        => "Select Last Command Output" ["copy"],
    CopyMode = "copy_mode": "Select text with the keyboard, vi style (y copies, Escape leaves)"
        => "Toggle Copy Mode" ["vi", "keyboard selection", "visual"],
    QuickSelect = "quick_select": "Put a hint on every URL, file, hash, address and number on the screen: type one to copy it, with Shift to open or paste it"
        => "Quick Select" ["hints", "labels", "copy", "url", "link", "path", "hash", "keyboard"],
    IncreaseFontSize = "increase_font_size": "Make the font bigger in this window"
        => "Increase Font Size" ["zoom in", "bigger", "larger"],
    DecreaseFontSize = "decrease_font_size": "Make the font smaller in this window"
        => "Decrease Font Size" ["zoom out", "smaller"],
    ResetFontSize = "reset_font_size": "Restore the configured font size in this window"
        => "Reset Font Size" ["actual size", "zoom"],
    ToggleFullscreen = "toggle_fullscreen": "Enter or leave fullscreen"
        => "Toggle Full Screen" ["fullscreen", "maximize"],
    Minimize = "minimize": "Minimize the window to the Dock or task bar"
        => "Minimize Window" ["dock", "taskbar"],
    ToggleBroadcastInput = "toggle_broadcast_input": "Send typed input to every pane in the tab, or stop"
        => "Toggle Broadcast Input" ["all panes", "group", "synchronize"],
    ToggleBroadcastInputAllTabs = "toggle_broadcast_input_all_tabs": "Send typed input to every pane of every tab in the window, or stop"
        => "Toggle Broadcast Input to All Tabs" ["all panes", "all tabs", "synchronize"],
    WatchActivity = "watch_activity": "Watch the focused pane for activity: when it prints while you look elsewhere, mark its tab and title bar and notify once until you look at it; or stop"
        => "Toggle Watch for Activity" ["monitor", "alert", "notify", "output", "activitywatch"],
    WatchSilence = "watch_silence": "Watch the focused pane for silence: notify once when it printed and then printed nothing for terminal.silence_seconds; or stop"
        => "Toggle Watch for Silence" ["monitor", "quiet", "idle", "finished", "notify", "activitywatch"],
    ToggleSecureInput = "toggle_secure_input": "Turn secure keyboard entry on or off (macOS)"
        => "Toggle Secure Keyboard Entry" ["password", "keylogger"],
    ToggleTimestamps = "toggle_timestamps": "Show or hide when each line was written, at the right of the panes"
        => "Toggle Timestamps" ["time", "when", "show", "hide"],
    UndoClose = "undo_close": "Bring back the pane or tab closed last, within window.undo_close_seconds"
        => "Undo Close" ["reopen", "restore", "bring back", "closed pane", "closed tab"],
    PasswordManager = "password_manager": "Pick a password from the Keychain (macOS) or Secret Service (Linux) and type it"
        => "Open Password Manager" ["keychain", "secret", "login", "credentials"],
    CommandPalette = "command_palette": "Find a command by typing part of its name, and run it"
        => "Show Command Palette" ["commands", "actions", "run", "search"],
    JumpToSession = "jump_to_session": "Go to a pane of any window, chosen from a list of them all, the one focused before first"
        => "Jump to Session…" ["pane", "session", "switch", "window", "recent", "go to"],
    ContextMenu = "context_menu": "Open the context menu at the cursor, or at the selection"
        => "Show Context Menu" ["right click", "menu", "actions"],
    SelectTheme = "select_theme": "Pick the colour theme from a list that shows each theme in the windows as it is chosen"
        => "Select Theme…" ["colour", "color", "scheme", "appearance", "light", "dark"],
    ReloadConfig = "reload_config": "Re-read the config file now"
        => "Reload Config" ["configuration", "settings", "refresh"],
    OpenSettings = "open_settings": "Open the settings window, or bring it to the front"
        => "Open Settings" ["preferences", "options"],
    OpenConfigFile = "open_config_file": "Open the config file in the default editor (created if missing)"
        => "Open Config File" ["configuration", "settings", "preferences", "edit", "toml"],
    OpenReadme = "open_readme": "Show the README in a new tab, in the scrollback pager"
        => "Open README" ["help", "manual", "documentation", "guide"],
    OpenConfigReference = "open_config_reference": "Show the configuration reference in a new tab, in the scrollback pager"
        => "Open Configuration Reference" ["help", "manual", "documentation", "options", "settings", "config"],
    OpenFeatures = "open_features": "Show the list of features, and of those left out, in a new tab, in the scrollback pager"
        => "Open Feature List" ["help", "documentation", "iterm2", "parity", "features"],
}

impl Action {
    /// The action without an argument named `name`, if any.
    pub fn from_name(name: &str) -> Option<Action> {
        SIMPLE_ACTIONS
            .iter()
            .find(|(n, _, _)| *n == name)
            .map(|(_, a, _)| a.clone())
    }

    /// Every action without an argument, in documentation order.
    pub fn simple() -> impl Iterator<Item = &'static Action> {
        SIMPLE_ACTIONS.iter().map(|(_, a, _)| a)
    }

    /// Whether the action writes to the focused pane as if typed
    /// (`send_text`, `line_start`, `line_end`). Overlays that have the
    /// keyboard (the search bar, copy mode, the lists) swallow the keys
    /// bound to such actions, so nothing typed there reaches a program.
    pub fn writes_to_pane(&self) -> bool {
        matches!(
            self,
            Action::SendText(_) | Action::LineStart | Action::LineEnd
        )
    }

    /// Every config name, including `goto_tab` and `send_text`.
    pub fn all_names() -> impl Iterator<Item = &'static str> {
        SIMPLE_ACTIONS
            .iter()
            .map(|(n, _, _)| *n)
            .chain([GOTO_TAB, SEND_TEXT])
    }

    /// The action as a TOML value: `"split_right"`, `{ goto_tab = 3 }`.
    pub fn to_toml(&self) -> String {
        match self {
            Action::GotoTab(n) => format!("{{ {GOTO_TAB} = {n} }}"),
            Action::SendText(s) => format!("{{ {SEND_TEXT} = {} }}", toml_string(s)),
            simple => format!("\"{}\"", simple.name()),
        }
    }
}

impl fmt::Display for Action {
    /// `split_right`, `goto_tab = 3`, `send_text = "\u001bb"`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Action::GotoTab(n) => write!(f, "{GOTO_TAB} = {n}"),
            Action::SendText(s) => write!(f, "{SEND_TEXT} = {}", toml_string(s)),
            simple => f.write_str(simple.name()),
        }
    }
}

impl Serialize for Action {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self {
            Action::GotoTab(n) => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry(GOTO_TAB, n)?;
                map.end()
            }
            Action::SendText(s) => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry(SEND_TEXT, s)?;
                map.end()
            }
            simple => serializer.serialize_str(simple.name()),
        }
    }
}

/// Error text for an unknown action name, with a suggestion.
pub(crate) fn unknown_action_message(name: &str) -> String {
    format!(
        "unknown action `{name}`{}",
        did_you_mean(name, Action::all_names())
    )
}

impl<'de> Deserialize<'de> for Action {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Action, D::Error> {
        struct ActionVisitor;

        impl<'de> Visitor<'de> for ActionVisitor {
            type Value = Action;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(
                    "an action name such as \"split_right\", or a table such as \
                     { goto_tab = 3 } or { send_text = \"...\" }",
                )
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Action, E> {
                if let Some(action) = Action::from_name(v) {
                    return Ok(action);
                }
                if v == GOTO_TAB || v == SEND_TEXT {
                    return Err(E::custom(format!(
                        "`{v}` needs an argument, write it as {{ {v} = ... }}"
                    )));
                }
                Err(E::custom(unknown_action_message(v)))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Action, A::Error> {
                let Some(key) = map.next_key::<String>()? else {
                    return Err(de::Error::custom(
                        "empty table, expected { goto_tab = N } or { send_text = \"...\" }",
                    ));
                };
                let action = match key.as_str() {
                    GOTO_TAB => {
                        let n: i64 = map.next_value()?;
                        match u16::try_from(n) {
                            Ok(n) if n >= 1 => Action::GotoTab(n),
                            _ => {
                                return Err(de::Error::custom(format!(
                                    "tab number {n} out of range, expected 1 to {}",
                                    u16::MAX
                                )));
                            }
                        }
                    }
                    SEND_TEXT => Action::SendText(map.next_value()?),
                    other if Action::from_name(other).is_some() => {
                        return Err(de::Error::custom(format!(
                            "`{other}` takes no argument, write it as \"{other}\""
                        )));
                    }
                    other => return Err(de::Error::custom(unknown_action_message(other))),
                };
                if map.next_key::<de::IgnoredAny>()?.is_some() {
                    return Err(de::Error::custom(
                        "an action table must have exactly one key",
                    ));
                }
                Ok(action)
            }
        }

        deserializer.deserialize_any(ActionVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Deserialize)]
    struct Wrapper {
        a: Action,
    }

    fn parse(value: &str) -> Result<Action, String> {
        toml::from_str::<Wrapper>(&format!("a = {value}"))
            .map(|w| w.a)
            .map_err(|e| e.message().to_owned())
    }

    #[test]
    fn names_round_trip() {
        for (name, action, _) in SIMPLE_ACTIONS {
            assert_eq!(action.name(), *name);
            assert_eq!(Action::from_name(name).as_ref(), Some(action));
            assert_eq!(parse(&action.to_toml()).as_ref(), Ok(action));
        }
    }

    #[test]
    fn names_are_unique_snake_case() {
        let mut names: Vec<_> = Action::all_names().collect();
        assert!(
            names
                .iter()
                .all(|n| n.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
        );
        let len = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), len, "duplicate action name");
    }

    #[test]
    fn parses_simple_actions() {
        assert_eq!(parse("\"split_right\""), Ok(Action::SplitRight));
        assert_eq!(parse("\"focus_pane_left\""), Ok(Action::FocusPaneLeft));
        assert_eq!(parse("\"open_config_file\""), Ok(Action::OpenConfigFile));
        assert_eq!(parse("\"open_settings\""), Ok(Action::OpenSettings));
    }

    #[test]
    fn parses_actions_with_arguments() {
        assert_eq!(parse("{ goto_tab = 3 }"), Ok(Action::GotoTab(3)));
        assert_eq!(
            parse(r#"{ send_text = "\u001bb" }"#),
            Ok(Action::SendText("\u{1b}b".into()))
        );
    }

    #[test]
    fn argument_actions_round_trip_through_toml() {
        for action in [
            Action::GotoTab(9),
            Action::SendText("\u{1b}\u{7f}".into()),
            Action::SendText("say \"hi\"\\\n".into()),
        ] {
            assert_eq!(parse(&action.to_toml()), Ok(action));
        }
    }

    #[test]
    fn unknown_action_suggests_a_name() {
        assert_eq!(
            parse("\"split_rigth\""),
            Err("unknown action `split_rigth` (did you mean `split_right`?)".into())
        );
        assert_eq!(
            parse("\"frobnicate\""),
            Err("unknown action `frobnicate`".into())
        );
    }

    #[test]
    fn rejects_bad_arguments() {
        assert!(
            parse("{ goto_tab = 0 }")
                .unwrap_err()
                .contains("out of range")
        );
        assert!(
            parse("{ goto_tab = -2 }")
                .unwrap_err()
                .contains("out of range")
        );
        assert!(parse("{ goto_tab = \"x\" }").is_err());
        assert!(parse("{ send_text = 5 }").is_err());
        assert!(
            parse("\"goto_tab\"")
                .unwrap_err()
                .contains("needs an argument")
        );
        assert!(
            parse("{ copy = 1 }")
                .unwrap_err()
                .contains("takes no argument")
        );
        assert!(
            parse("{ goto_tab = 1, send_text = \"a\" }")
                .unwrap_err()
                .contains("exactly one key")
        );
        assert!(parse("{}").unwrap_err().contains("empty table"));
        assert!(parse("3").is_err());
    }

    #[test]
    fn display_is_readable() {
        assert_eq!(Action::SplitDown.to_string(), "split_down");
        assert_eq!(Action::GotoTab(2).to_string(), "goto_tab = 2");
        assert_eq!(
            Action::SendText("\u{1}".into()).to_string(),
            "send_text = \"\\u0001\""
        );
    }

    #[test]
    fn every_action_has_a_unique_title() {
        let mut titles = std::collections::HashSet::new();
        for action in Action::simple() {
            let title = action.title();
            assert!(!title.trim().is_empty(), "{action}");
            assert_eq!(title, title.trim(), "{action}");
            assert!(titles.insert(title), "{action}: title `{title}` twice");
            assert!(
                title.starts_with(|c: char| c.is_ascii_uppercase()),
                "{action}: `{title}`"
            );
        }
        assert_eq!(titles.len(), SIMPLE_ACTIONS.len());
        assert_eq!(Action::SplitRight.title(), "Split Pane Right");
        assert_eq!(Action::CopyMode.title(), "Toggle Copy Mode");
        assert!(!Action::GotoTab(2).title().is_empty());
    }

    #[test]
    fn keywords_are_lower_case_words() {
        for action in Action::simple() {
            for keyword in action.keywords() {
                assert!(!keyword.trim().is_empty(), "{action}");
                assert_eq!(*keyword, keyword.trim(), "{action}");
                assert_eq!(*keyword, keyword.to_lowercase(), "{action}");
            }
        }
        assert!(Action::SplitRight.keywords().contains(&"vertical"));
        assert!(Action::NewTab.keywords().is_empty());
        assert!(Action::SendText("x".into()).keywords().is_empty());
    }

    #[test]
    fn typing_actions_write_to_the_pane() {
        for action in [
            Action::SendText("x".into()),
            Action::LineStart,
            Action::LineEnd,
        ] {
            assert!(action.writes_to_pane(), "{action}");
        }
        for action in [Action::Paste, Action::Copy, Action::GotoTab(1)] {
            assert!(!action.writes_to_pane(), "{action}");
        }
    }

    #[test]
    fn every_action_has_a_description() {
        for (_, action, desc) in SIMPLE_ACTIONS {
            assert!(!desc.is_empty());
            assert_eq!(action.description(), *desc);
        }
        assert!(!Action::GotoTab(1).description().is_empty());
    }
}
