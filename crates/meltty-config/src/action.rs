//! Actions a keybinding can trigger.
//!
//! In TOML an action is a snake_case string (`"split_right"`) or, for the
//! actions that take an argument, a one-key inline table
//! (`{ goto_tab = 3 }`, `{ send_text = "\u001bb" }`).

use std::fmt;

use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde::{Deserialize, Serialize, Serializer};

use crate::util::{did_you_mean, toml_string};

macro_rules! actions {
    ($( $variant:ident = $name:literal : $desc:literal ),* $(,)?) => {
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
        }
    };
}

const GOTO_TAB: &str = "goto_tab";
const SEND_TEXT: &str = "send_text";

actions! {
    SplitRight = "split_right": "Split the focused pane, new pane on the right",
    SplitDown = "split_down": "Split the focused pane, new pane below",
    ClosePane = "close_pane": "Close the focused pane (its tab and window when it is the last one)",
    NewTab = "new_tab": "Open a new tab",
    CloseTab = "close_tab": "Close the current tab and all its panes",
    NewWindow = "new_window": "Open a new window",
    CloseWindow = "close_window": "Close the current window and all its tabs",
    Quit = "quit": "Quit meltty",
    Hide = "hide": "Hide meltty's windows until it is activated again (macOS)",
    HideOthers = "hide_others": "Hide the other applications (macOS)",
    FocusPaneLeft = "focus_pane_left": "Focus the pane to the left",
    FocusPaneRight = "focus_pane_right": "Focus the pane to the right",
    FocusPaneUp = "focus_pane_up": "Focus the pane above",
    FocusPaneDown = "focus_pane_down": "Focus the pane below",
    NextPane = "next_pane": "Focus the next pane in the tab",
    PreviousPane = "previous_pane": "Focus the previous pane in the tab",
    ResizePaneLeft = "resize_pane_left": "Move the focused pane's nearest vertical divider left",
    ResizePaneRight = "resize_pane_right": "Move the focused pane's nearest vertical divider right",
    ResizePaneUp = "resize_pane_up": "Move the focused pane's nearest horizontal divider up",
    ResizePaneDown = "resize_pane_down": "Move the focused pane's nearest horizontal divider down",
    ToggleZoom = "toggle_zoom": "Maximize the focused pane within its tab, or restore the layout",
    EqualizePanes = "equalize_panes": "Give all panes in the tab equal space",
    NextTab = "next_tab": "Go to the next tab",
    PreviousTab = "previous_tab": "Go to the previous tab",
    MoveTabLeft = "move_tab_left": "Move the current tab one position left",
    MoveTabRight = "move_tab_right": "Move the current tab one position right",
    RenameTab = "rename_tab": "Name the current tab (an empty name goes back to the automatic title)",
    Copy = "copy": "Copy the selection to the clipboard",
    Paste = "paste": "Paste from the clipboard",
    PasteSelection = "paste_selection": "Paste the primary selection (Linux; the clipboard elsewhere)",
    PasteHistory = "paste_history": "Choose a recently copied or pasted text to paste",
    SelectAll = "select_all": "Select the whole scrollback and screen",
    Find = "find": "Open the search bar",
    FindNext = "find_next": "Go to the next search match",
    FindPrevious = "find_previous": "Go to the previous search match",
    ClearScrollback = "clear_scrollback": "Clear the scrollback and the screen above the cursor line",
    ResetTerminal = "reset_terminal": "Reset terminal state (modes, colours, charsets), keep the text",
    ResetAndClear = "reset_and_clear": "Reset terminal state and clear the screen and scrollback",
    ScrollLineUp = "scroll_line_up": "Scroll the view up one line",
    ScrollLineDown = "scroll_line_down": "Scroll the view down one line",
    ScrollPageUp = "scroll_page_up": "Scroll the view up one page",
    ScrollPageDown = "scroll_page_down": "Scroll the view down one page",
    ScrollToTop = "scroll_to_top": "Scroll to the start of the scrollback",
    ScrollToBottom = "scroll_to_bottom": "Scroll to the bottom (live output)",
    JumpToPreviousPrompt = "jump_to_previous_prompt": "Scroll to the previous shell prompt or mark (OSC 133, OSC 1337 SetMark)",
    JumpToNextPrompt = "jump_to_next_prompt": "Scroll to the next shell prompt or mark (OSC 133, OSC 1337 SetMark)",
    SetMark = "set_mark": "Mark the cursor's line; the prompt jumps stop there (iTerm2's Set Mark)",
    SelectLastCommandOutput = "select_last_command_output": "Select the output of the last command and copy it to the clipboard (OSC 133 marks)",
    CopyMode = "copy_mode": "Select text with the keyboard, vi style (y copies, Escape leaves)",
    IncreaseFontSize = "increase_font_size": "Make the font bigger in this window",
    DecreaseFontSize = "decrease_font_size": "Make the font smaller in this window",
    ResetFontSize = "reset_font_size": "Restore the configured font size in this window",
    ToggleFullscreen = "toggle_fullscreen": "Enter or leave fullscreen",
    Minimize = "minimize": "Minimize the window to the Dock or task bar",
    ToggleBroadcastInput = "toggle_broadcast_input": "Send typed input to every pane in the tab, or stop",
    ToggleSecureInput = "toggle_secure_input": "Turn secure keyboard entry on or off (macOS)",
    ToggleTimestamps = "toggle_timestamps": "Show or hide when each line was written, at the right of the panes",
    UndoClose = "undo_close": "Bring back the pane or tab closed last, within window.undo_close_seconds",
    PasswordManager = "password_manager": "Pick a password from the Keychain (macOS) or Secret Service (Linux) and type it",
    ReloadConfig = "reload_config": "Re-read the config file now",
    OpenSettings = "open_settings": "Open the settings window, or bring it to the front",
    OpenConfigFile = "open_config_file": "Open the config file in the default editor (created if missing)",
}

impl Action {
    /// The action without an argument named `name`, if any.
    pub fn from_name(name: &str) -> Option<Action> {
        SIMPLE_ACTIONS
            .iter()
            .find(|(n, _, _)| *n == name)
            .map(|(_, a, _)| a.clone())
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
    fn every_action_has_a_description() {
        for (_, action, desc) in SIMPLE_ACTIONS {
            assert!(!desc.is_empty());
            assert_eq!(action.description(), *desc);
        }
        assert!(!Action::GotoTab(1).description().is_empty());
    }
}
