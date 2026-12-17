//! The menu bar: every action in menus, so each can be found (and run
//! when nothing is bound to it), with the keys bound to it. macOS shows
//! it as the application's menu bar (with the system's About, Services,
//! window list and Help search); Linux has no menu bar, so the unified
//! title row's menu button opens the same menus, drawn by meltty
//! ([`linux_menu`]).
//!
//! The tree is data: [`BAR`] lists the menus and their [`Node`]s, so a
//! new action goes in with one line. Tests check that every action is
//! somewhere.

use std::time::{Duration, Instant};

use meltty_config::{Action, Platform};

use super::modes::{TermState, terminal_state_menu};
use super::{Entry, Item, Keys, Menu, MenuCommand, Role, Standard, Submenu, is_app_action};
use crate::command_palette::{Situation, is_useful};

/// A node of the menu bar's tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    /// An action, with its title and keys.
    Action(Action),
    /// An action under a title of its own.
    Named(&'static str, Action),
    /// A macOS item AppKit carries out (left out elsewhere).
    Standard(Standard),
    /// Help ▸ Keyboard Shortcuts.
    KeyboardShortcuts,
    /// A line between groups.
    Separator,
    /// A submenu.
    Submenu(&'static str, &'static [Node]),
    /// The focused pane's terminal modes ([`terminal_state_menu`]).
    TerminalState,
    /// Go to each tab of the window, by title.
    Tabs,
}

use Action as A;
use Node::{Action as N, Separator as S, Standard as Std};

/// The application menu (macOS), named after the app.
pub const APP: &[Node] = &[
    Std(Standard::About),
    S,
    N(A::OpenSettings),
    N(A::OpenConfigFile),
    N(A::ReloadConfig),
    S,
    N(A::ToggleSecureInput),
    S,
    Std(Standard::Services),
    S,
    N(A::Hide),
    N(A::HideOthers),
    Std(Standard::ShowAll),
    S,
    N(A::Quit),
];

/// Shell: windows, tabs and panes come and go.
pub const SHELL: &[Node] = &[
    N(A::NewWindow),
    N(A::NewTab),
    S,
    N(A::SplitRight),
    N(A::SplitDown),
    S,
    N(A::ClosePane),
    N(A::CloseTab),
    N(A::CloseOtherTabs),
    N(A::CloseWindow),
    S,
    N(A::UndoClose),
    S,
    N(A::OpenLayout),
    N(A::SaveLayout),
];

/// Edit: the clipboard, the selection, the typed line, search and
/// clearing.
pub const EDIT: &[Node] = &[
    N(A::Copy),
    N(A::CopyWithColors),
    N(A::Paste),
    N(A::PasteSelection),
    N(A::PasteHistory),
    N(A::ClearPasteHistory),
    S,
    N(A::SelectAll),
    N(A::SelectLastCommandOutput),
    S,
    N(A::LineStart),
    N(A::LineEnd),
    S,
    N(A::Find),
    N(A::FindNext),
    N(A::FindPrevious),
    N(A::UseSelectionForFind),
    N(A::FindInAllPanes),
    S,
    N(A::ClearScrollback),
    N(A::ResetTerminal),
    N(A::ResetAndClear),
    S,
    N(A::PasswordManager),
];

/// View: what the window shows and how.
pub const VIEW: &[Node] = &[
    N(A::CommandPalette),
    N(A::JumpToSession),
    N(A::ContextMenu),
    S,
    N(A::ToggleZoom),
    N(A::ToggleFullscreen),
    S,
    N(A::IncreaseFontSize),
    N(A::DecreaseFontSize),
    N(A::ResetFontSize),
    S,
    N(A::ToggleTimestamps),
    N(A::CopyMode),
    N(A::QuickSelect),
    N(A::OpenScrollback),
    S,
    N(A::SelectTheme),
    S,
    Node::Submenu("Scroll", SCROLL),
];

/// View ▸ Scroll.
pub const SCROLL: &[Node] = &[
    N(A::ScrollLineUp),
    N(A::ScrollLineDown),
    N(A::ScrollPageUp),
    N(A::ScrollPageDown),
    S,
    N(A::ScrollToTop),
    N(A::ScrollToBottom),
];

/// Pane: the focused pane.
pub const PANE: &[Node] = &[
    N(A::ToggleBroadcastInput),
    N(A::ToggleBroadcastInputAllTabs),
    N(A::WatchActivity),
    N(A::WatchSilence),
    S,
    N(A::RenamePane),
    N(A::PaneColor),
    S,
    Node::Submenu("Focus", FOCUS),
    Node::Submenu("Resize", RESIZE),
    Node::Submenu("Swap", SWAP),
    N(A::RotatePanes),
    N(A::RotatePanesBack),
    S,
    N(A::MovePaneToNewTab),
    N(A::MovePaneToNewWindow),
    N(A::MovePaneTo),
    S,
    N(A::JumpToPreviousPrompt),
    N(A::JumpToNextPrompt),
    N(A::SetMark),
    S,
    Node::TerminalState,
];

/// Pane ▸ Focus.
pub const FOCUS: &[Node] = &[
    N(A::FocusPaneLeft),
    N(A::FocusPaneRight),
    N(A::FocusPaneUp),
    N(A::FocusPaneDown),
    S,
    N(A::NextPane),
    N(A::PreviousPane),
];

/// Pane ▸ Resize.
pub const RESIZE: &[Node] = &[
    N(A::ResizePaneLeft),
    N(A::ResizePaneRight),
    N(A::ResizePaneUp),
    N(A::ResizePaneDown),
    S,
    N(A::EqualizePanes),
];

/// Pane ▸ Swap.
pub const SWAP: &[Node] = &[
    N(A::SwapPaneLeft),
    N(A::SwapPaneRight),
    N(A::SwapPaneUp),
    N(A::SwapPaneDown),
    S,
    N(A::SwapPaneWith),
];

/// Window: the window and its tabs (macOS lists the windows after it).
pub const WINDOW: &[Node] = &[
    N(A::Minimize),
    Std(Standard::ZoomWindow),
    S,
    N(A::NextTab),
    N(A::PreviousTab),
    N(A::MoveTabLeft),
    N(A::MoveTabRight),
    N(A::MoveTabToNewWindow),
    N(A::RenameTab),
    Node::Tabs,
    S,
    Std(Standard::BringAllToFront),
];

/// Help: the documents that ship with meltty, shown in the pager in a new
/// tab, and the keyboard shortcuts (macOS adds its search field, which
/// finds any item).
pub const HELP: &[Node] = &[
    N(A::OpenReadme),
    N(A::OpenConfigReference),
    N(A::OpenFeatures),
    S,
    Node::KeyboardShortcuts,
];

/// The menus of the bar, left to right.
pub const BAR: &[(&str, Option<Role>, &[Node])] = &[
    ("meltty", Some(Role::App), APP),
    ("Shell", None, SHELL),
    ("Edit", None, EDIT),
    ("View", None, VIEW),
    ("Pane", None, PANE),
    ("Window", Some(Role::Window), WINDOW),
    ("Help", Some(Role::Help), HELP),
];

/// The most tabs Window ▸ Go to Tab lists (the number keys go to 9).
const MAX_TABS: usize = 9;

/// What the menus show about the window in front: what is useful there,
/// what is on, its tabs, its focused pane's modes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BarState {
    /// The terminal window in front, if one is (else the items about a
    /// window are disabled).
    pub situation: Option<Situation>,
    /// The focused pane is zoomed.
    pub zoomed: bool,
    /// Typed input goes to every pane of the tab.
    pub broadcasting: bool,
    /// Typed input goes to every pane of every tab.
    pub broadcasting_all: bool,
    /// The focused pane is watched for activity.
    pub watch_activity: bool,
    /// The focused pane is watched for silence.
    pub watch_silence: bool,
    /// Timestamps are shown.
    pub timestamps: bool,
    /// The window is fullscreen.
    pub fullscreen: bool,
    /// Copy mode is on in the focused pane.
    pub copy_mode: bool,
    /// Quick select is on in the focused pane.
    pub quick_select: bool,
    /// Secure keyboard entry is on.
    pub secure_input: bool,
    /// The window's tab titles.
    pub tabs: Vec<String>,
    /// The focused pane's terminal modes.
    pub terminal: Option<TermState>,
    /// The settings window has the keyboard: Copy, Paste, Select All and
    /// Find… act on its text fields (the rest on the terminal window in
    /// front).
    pub settings: bool,
}

impl BarState {
    /// Whether `action` is checked, for actions that switch something.
    fn checked(&self, action: &Action) -> Option<bool> {
        Some(match action {
            A::ToggleZoom => self.zoomed,
            A::ToggleBroadcastInput => self.broadcasting,
            A::ToggleBroadcastInputAllTabs => self.broadcasting_all,
            A::WatchActivity => self.watch_activity,
            A::WatchSilence => self.watch_silence,
            A::ToggleTimestamps => self.timestamps,
            A::ToggleFullscreen => self.fullscreen,
            A::CopyMode => self.copy_mode,
            A::QuickSelect => self.quick_select,
            A::ToggleSecureInput => self.secure_input,
            _ => return None,
        })
    }

    /// Whether `action` can do something now.
    fn enabled(&self, action: &Action) -> bool {
        match (action, &self.situation) {
            // The application's own, with or without a window.
            (action, _) if is_app_action(action) => true,
            // The settings window's text fields.
            (A::Copy | A::Paste | A::SelectAll | A::Find, _) if self.settings => true,
            // The palette opens even though it lists nothing about
            // itself.
            (A::CommandPalette, Some(_)) => true,
            (_, Some(situation)) => is_useful(action, situation),
            (_, None) => false,
        }
    }
}

/// How long a pane's output may wait before the macOS menu bar shows
/// what it changed (the tab titles, Terminal State).
pub const OUTPUT_REFRESH: Duration = Duration::from_millis(250);

/// When the menu bar's [`BarState`] is worth gathering again (macOS):
/// at once after anything but a pane's output, and while only output
/// arrives at most every [`OUTPUT_REFRESH`]. Gathering it locks the
/// focused pane's terminal and collects the tab titles, which a burst
/// of output would otherwise do on every wakeup of the event loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refresh {
    /// Something other than output happened.
    now: bool,
    /// Output arrived: when it is shown at the latest.
    output: Option<Instant>,
}

impl Refresh {
    /// Due at once (nothing gathered yet).
    pub fn new() -> Refresh {
        Refresh {
            now: true,
            output: None,
        }
    }

    /// Something happened that may change what the bar shows: an input
    /// event, an action, a window or a tab coming or going.
    pub fn changed(&mut self) {
        self.now = true;
    }

    /// A pane's output arrived at `at`.
    pub fn output(&mut self, at: Instant) {
        self.output.get_or_insert(at + OUTPUT_REFRESH);
    }

    /// Whether to gather the state at `now`; once it is, nothing is due
    /// until something happens again.
    pub fn due(&mut self, now: Instant) -> bool {
        let due = self.now || self.output.is_some_and(|at| at <= now);
        if due {
            *self = Refresh {
                now: false,
                output: None,
            };
        }
        due
    }

    /// When output waits to be shown, for the event loop to wake then.
    pub fn deadline(&self) -> Option<Instant> {
        self.output
    }
}

impl Default for Refresh {
    fn default() -> Refresh {
        Refresh::new()
    }
}

/// Whether `action` exists on `platform` (macOS has no primary
/// selection; only macOS hides apps and has secure keyboard entry).
pub fn on_platform(action: &Action, platform: Platform) -> bool {
    let mac = platform == Platform::MacOs;
    match action {
        A::Hide | A::HideOthers | A::ToggleSecureInput => mac,
        A::PasteSelection => !mac,
        _ => true,
    }
}

/// The menu bar of `platform` with `keys`, in `state`: a submenu per
/// menu of [`BAR`].
pub fn menu_bar(keys: &Keys<'_>, state: &BarState) -> Menu {
    let mut bar = Menu::new();
    for &(title, role, nodes) in BAR {
        bar.push(Item::Submenu(Submenu {
            title: title.to_owned(),
            menu: build(nodes, keys, state),
            role,
        }));
    }
    bar
}

/// The menu the Linux menu button opens: the menus of the bar as
/// submenus, then the application menu's items (Settings…, Quit), which
/// have no menu of their own there. Drawn by meltty, so without the
/// items AppKit carries out (on macOS, where `MELTTY_DRAWN_MENU` shows
/// it for checks).
pub fn linux_menu(keys: &Keys<'_>, state: &BarState) -> Menu {
    let mut menu = Menu::new();
    let mut app = Menu::new();
    for &(title, role, nodes) in BAR {
        let built = build_with(nodes, keys, state, false);
        if role == Some(Role::App) {
            app = built;
            continue;
        }
        menu.push(Item::Submenu(Submenu {
            title: title.to_owned(),
            menu: built,
            role,
        }));
    }
    menu.section(app.items);
    menu
}

/// The items of `nodes`, separators only between groups that have items.
pub fn build(nodes: &[Node], keys: &Keys<'_>, state: &BarState) -> Menu {
    build_with(nodes, keys, state, keys.platform == Platform::MacOs)
}

/// [`build`], with the items AppKit carries out or without them.
fn build_with(nodes: &[Node], keys: &Keys<'_>, state: &BarState, standard: bool) -> Menu {
    let mut menu = Menu::new();
    let mut group = Vec::new();
    for node in nodes {
        match node {
            Node::Separator => menu.section(std::mem::take(&mut group)),
            Node::Action(action) | Node::Named(_, action) => {
                if on_platform(action, keys.platform) {
                    let mut entry = keys.entry(action.clone());
                    if let Node::Named(title, _) = node {
                        (*title).clone_into(&mut entry.title);
                    }
                    entry.checked = state.checked(action);
                    entry.enabled = state.enabled(action);
                    group.push(Item::Entry(entry));
                }
            }
            &Node::Standard(item) => {
                if standard {
                    group.push(Item::Entry(Entry::new(
                        item.title(),
                        MenuCommand::Standard(item),
                    )));
                }
            }
            Node::KeyboardShortcuts => group.push(Item::Entry(Entry::new(
                "Keyboard Shortcuts",
                MenuCommand::KeyboardShortcuts,
            ))),
            &Node::Submenu(title, nodes) => group.push(Item::Submenu(Submenu {
                title: title.to_owned(),
                menu: build_with(nodes, keys, state, standard),
                role: None,
            })),
            Node::TerminalState => {
                let menu = state
                    .terminal
                    .as_ref()
                    .map(|terminal| terminal_state_menu(terminal, keys))
                    .unwrap_or_default();
                group.push(Item::Submenu(Submenu {
                    title: "Terminal State".to_owned(),
                    menu,
                    role: None,
                }));
            }
            Node::Tabs => group.push(Item::Submenu(Submenu {
                title: "Go to Tab".to_owned(),
                menu: tabs_menu(keys, state),
                role: None,
            })),
        }
    }
    menu.section(group);
    menu
}

/// Window ▸ Go to Tab: the tabs by title, with their keys (`goto_tab`),
/// the active one checked.
fn tabs_menu(keys: &Keys<'_>, state: &BarState) -> Menu {
    let mut menu = Menu::new();
    let active = state.situation.map(|s| s.active_tab);
    for (i, title) in state.tabs.iter().take(MAX_TABS).enumerate() {
        let Ok(n) = u16::try_from(i + 1) else {
            break;
        };
        let mut entry = keys.entry(Action::GotoTab(n));
        entry.title = if title.trim().is_empty() {
            format!("Tab {n}")
        } else {
            super::shorten(title, super::MAX_TITLE)
        };
        entry.checked = Some(active == Some(i));
        menu.push(Item::Entry(entry));
    }
    menu
}

/// Every action a node of `nodes` (and its submenus) runs.
pub fn actions_in(nodes: &[Node], out: &mut Vec<Action>) {
    for node in nodes {
        match node {
            Node::Action(action) | Node::Named(_, action) => out.push(action.clone()),
            Node::Submenu(_, nodes) => actions_in(nodes, out),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use meltty_config::Keybindings;

    use super::*;

    fn situation() -> Situation {
        Situation {
            panes: 2,
            tabs: 3,
            windows: 1,
            active_tab: 1,
            font_size: 13.0,
            configured_font_size: 13.0,
            font_sizes: (4.0, 256.0),
            mac: true,
            ..Situation::default()
        }
    }

    fn state() -> BarState {
        BarState {
            situation: Some(situation()),
            broadcasting: true,
            tabs: vec!["zsh".into(), "vim notes.md".into(), "htop".into()],
            ..BarState::default()
        }
    }

    #[test]
    fn every_action_is_in_the_menu_bar() {
        let mut listed = Vec::new();
        for (_, _, nodes) in BAR {
            actions_in(nodes, &mut listed);
        }
        for action in Action::simple() {
            assert!(listed.contains(action), "{action} is in no menu");
        }
        for platform in Platform::ALL {
            let table = Keybindings::defaults(platform);
            let keys = Keys {
                keybindings: &table,
                platform,
            };
            let bar = match platform {
                Platform::MacOs => menu_bar(&keys, &state()),
                Platform::Linux => linux_menu(&keys, &state()),
            };
            let entries = bar.entries();
            for action in Action::simple().filter(|a| on_platform(a, platform)) {
                let found = entries
                    .iter()
                    .any(|e| e.command == MenuCommand::Action(action.clone()));
                assert!(found, "{platform}: {action} is in no menu");
            }
            // And the tabs, by number.
            for n in 1..=3 {
                let goto = MenuCommand::Action(Action::GotoTab(n));
                assert!(entries.iter().any(|e| e.command == goto), "tab {n}");
            }
        }
    }

    /// A new window: one pane in one tab, nothing selected, copied,
    /// searched for or closed yet, no shell integration marks.
    fn fresh() -> BarState {
        BarState {
            situation: Some(Situation {
                panes: 1,
                tabs: 1,
                windows: 1,
                ..situation()
            }),
            tabs: vec!["zsh".into()],
            ..BarState::default()
        }
    }

    #[test]
    fn items_that_could_do_nothing_are_disabled() {
        let table = Keybindings::defaults(Platform::MacOs);
        let keys = Keys {
            keybindings: &table,
            platform: Platform::MacOs,
        };
        let bar = menu_bar(&keys, &fresh());
        let enabled = |title: &str| {
            let found: Vec<bool> = bar
                .entries()
                .into_iter()
                .filter(|e| e.title == title)
                .map(|e| e.enabled)
                .collect();
            assert!(!found.is_empty(), "no {title}");
            found.iter().any(|&on| on)
        };
        for title in [
            "Copy",
            "Copy with Colours",
            "Paste from History",
            "Clear Paste History",
            "Select Last Command Output",
            "Find Next",
            "Find Previous",
            "Use Selection for Find",
            "Undo Close",
            "Jump to Previous Prompt",
            "Jump to Next Prompt",
            "Zoom Pane",
            "Broadcast Input",
            "Next Tab",
            "Close Other Tabs",
        ] {
            assert!(!enabled(title), "{title} could do nothing");
        }
        for title in [
            "Paste",
            "Find…",
            "Select All",
            "New Tab",
            "Split Pane Right",
            "Set Mark",
            "Clear Scrollback",
        ] {
            assert!(enabled(title), "{title}");
        }
        // The settings window's text fields take Copy and Paste.
        let settings = BarState {
            settings: true,
            ..fresh()
        };
        let bar = menu_bar(&keys, &settings);
        for title in ["Copy", "Paste", "Select All", "Find…"] {
            let entry = bar.entries().into_iter().find(|e| e.title == title);
            assert!(entry.is_some_and(|e| e.enabled), "{title}");
        }
        // Once there is something to do.
        let mut busy = fresh();
        if let Some(s) = &mut busy.situation {
            s.paste_history = true;
            s.search = true;
            s.prompt_above = true;
            s.last_output = true;
        }
        let bar = menu_bar(&keys, &busy);
        for title in [
            "Paste from History",
            "Clear Paste History",
            "Find Next",
            "Jump to Previous Prompt",
            "Select Last Command Output",
        ] {
            let entry = bar.entries().into_iter().find(|e| e.title == title);
            assert!(entry.is_some_and(|e| e.enabled), "{title}");
        }
    }

    #[test]
    fn every_item_of_the_menu_bar_runs_something() {
        for platform in Platform::ALL {
            let table = Keybindings::defaults(platform);
            let keys = Keys {
                keybindings: &table,
                platform,
            };
            let bar = match platform {
                Platform::MacOs => menu_bar(&keys, &state()),
                Platform::Linux => linux_menu(&keys, &state()),
            };
            for entry in bar.entries() {
                if let MenuCommand::Action(action) = &entry.command {
                    let command = crate::actions::command(action);
                    assert!(
                        !matches!(command, crate::actions::Command::Unavailable(_)),
                        "{platform}: {} runs {command:?}",
                        entry.title
                    );
                }
            }
        }
    }

    #[test]
    fn the_bar_state_is_gathered_after_events_and_seldom_for_output() {
        let start = Instant::now();
        let ms = |n| start + Duration::from_millis(n);
        let mut refresh = Refresh::new();
        assert!(refresh.due(start), "nothing gathered yet");
        assert!(!refresh.due(ms(1)), "nothing happened");
        assert_eq!(refresh.deadline(), None);
        // A burst of output: once, OUTPUT_REFRESH after its start.
        for n in 0..100 {
            refresh.output(ms(10 + n));
            assert!(!refresh.due(ms(10 + n)), "output {n}");
        }
        let at = ms(10) + OUTPUT_REFRESH;
        assert_eq!(refresh.deadline(), Some(at));
        assert!(refresh.due(at));
        assert!(!refresh.due(at), "once");
        assert_eq!(refresh.deadline(), None);
        // Anything else: at once, output waiting or not.
        refresh.output(ms(1000));
        refresh.changed();
        assert!(refresh.due(ms(1001)));
        assert_eq!(refresh.deadline(), None, "the output is shown too");
    }

    #[test]
    fn the_macos_bar_has_the_system_menus() {
        let table = Keybindings::defaults(Platform::MacOs);
        let keys = Keys {
            keybindings: &table,
            platform: Platform::MacOs,
        };
        let bar = menu_bar(&keys, &state());
        let titles: Vec<String> = bar.outline();
        assert_eq!(
            titles,
            [
                "meltty ▸",
                "Shell ▸",
                "Edit ▸",
                "View ▸",
                "Pane ▸",
                "Window ▸",
                "Help ▸"
            ]
        );
        let Item::Submenu(app) = &bar.items[0] else {
            panic!()
        };
        assert_eq!(app.role, Some(Role::App));
        assert_eq!(app.menu.outline()[0], "About meltty");
        assert!(app.menu.outline().contains(&"Quit meltty".to_owned()));
        let help = bar.submenu(&[6]).unwrap();
        assert_eq!(
            help.outline(),
            [
                "Open README",
                "Open Configuration Reference",
                "Open Feature List",
                "---",
                "Keyboard Shortcuts",
            ]
        );
        // Live keys and states.
        let pane = bar.submenu(&[4]).unwrap();
        let broadcast = pane
            .entries()
            .into_iter()
            .find(|e| e.command == MenuCommand::Action(Action::ToggleBroadcastInput))
            .unwrap();
        assert_eq!(broadcast.checked, Some(true));
        assert_eq!(broadcast.keys, ["⌥", "⌘", "I"]);
        let watch = pane
            .entries()
            .into_iter()
            .find(|e| e.command == MenuCommand::Action(Action::WatchActivity))
            .unwrap();
        assert_eq!(watch.title, "Watch for Activity");
        assert_eq!(watch.checked, Some(false), "a check mark, off");
        let silence = pane
            .entries()
            .into_iter()
            .find(|e| e.command == MenuCommand::Action(Action::WatchSilence))
            .unwrap();
        assert_eq!(silence.title, "Watch for Silence");
        assert_eq!(silence.checked, Some(false));
        let shell = bar.submenu(&[1]).unwrap();
        let undo = shell
            .entries()
            .into_iter()
            .find(|e| e.command == MenuCommand::Action(Action::UndoClose))
            .unwrap();
        assert!(!undo.enabled, "nothing to bring back");
        // Go to Tab lists the tabs by title, the active one checked.
        let window = bar.submenu(&[5]).unwrap();
        let goto = window
            .items
            .iter()
            .position(|i| i.title() == Some("Go to Tab"))
            .unwrap();
        let tabs = window.submenu(&[goto]).unwrap();
        assert_eq!(tabs.outline(), ["zsh", "✓ vim notes.md", "htop"]);
        assert_eq!(tabs.entries()[0].keys, ["⌘", "1"]);
    }

    #[test]
    fn without_a_terminal_window_only_the_application_items_work() {
        let table = Keybindings::defaults(Platform::MacOs);
        let keys = Keys {
            keybindings: &table,
            platform: Platform::MacOs,
        };
        let bar = menu_bar(&keys, &BarState::default());
        for entry in bar.entries() {
            let app = matches!(
                &entry.command,
                MenuCommand::Action(
                    A::Quit
                        | A::Hide
                        | A::HideOthers
                        | A::OpenSettings
                        | A::OpenConfigFile
                        | A::ReloadConfig
                        | A::ToggleSecureInput
                        | A::NewWindow
                ) | MenuCommand::Standard(_)
                    | MenuCommand::KeyboardShortcuts
            );
            assert_eq!(entry.enabled, app, "{}", entry.title);
        }
    }

    #[test]
    fn the_linux_menu_has_no_macos_items() {
        let table = Keybindings::defaults(Platform::Linux);
        let keys = Keys {
            keybindings: &table,
            platform: Platform::Linux,
        };
        let menu = linux_menu(&keys, &state());
        let outline = menu.outline();
        assert_eq!(
            &outline[..6],
            [
                "Shell ▸",
                "Edit ▸",
                "View ▸",
                "Pane ▸",
                "Window ▸",
                "Help ▸"
            ]
        );
        assert_eq!(outline[6], "---");
        assert!(outline.contains(&"Settings…".to_owned()));
        assert_eq!(outline.last().map(String::as_str), Some("Quit meltty"));
        for entry in menu.entries() {
            assert!(
                !matches!(entry.command, MenuCommand::Standard(_)),
                "{}",
                entry.title
            );
            assert!(
                !matches!(
                    entry.command,
                    MenuCommand::Action(A::Hide | A::HideOthers | A::ToggleSecureInput)
                ),
                "{}",
                entry.title
            );
        }
        let edit = menu.submenu(&[1]).unwrap();
        assert!(
            edit.outline()
                .contains(&"Paste Primary Selection".to_owned())
        );
        // Drawn on macOS (`MELTTY_DRAWN_MENU`): still nothing AppKit
        // would have to carry out.
        let table = Keybindings::defaults(Platform::MacOs);
        let keys = Keys {
            keybindings: &table,
            platform: Platform::MacOs,
        };
        let drawn = linux_menu(&keys, &state());
        assert!(
            drawn
                .entries()
                .iter()
                .all(|e| !matches!(e.command, MenuCommand::Standard(_)))
        );
        // No separator at either end of any menu, nor two in a row.
        fn tidy(menu: &Menu) {
            let outline = menu.outline();
            assert_ne!(outline.first().map(String::as_str), Some("---"));
            assert_ne!(outline.last().map(String::as_str), Some("---"));
            assert!(!outline.windows(2).any(|w| w[0] == "---" && w[1] == "---"));
            for item in &menu.items {
                if let Item::Submenu(s) = item {
                    tidy(&s.menu);
                }
            }
        }
        tidy(&menu);
    }
}
